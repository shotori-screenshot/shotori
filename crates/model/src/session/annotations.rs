//! Annotation glue: the session-side half of the annotation tools —
//! routing pointer gestures into the shared [`Annotations`] state,
//! text and badge editing, and [`projection`] for local canvas coordinates. The tools' own logic lives in
//! [`annotation`]; everything here is session plumbing around
//! it.

mod projection;

use super::{CLICK_SLOP, HandleDrag, MoveDrag, ScreenshotSession};
use ::geometry::*;

// One inset for placement, editing and movement; the outline is painted inside
// the text bounds, so no separate border outset may consume this breathing room.
const TEXT_INSET: f32 = 2.;

/// Axis-aligned rectangle spanned by two desktop-global points (the
/// marquee's anchor and its live corner).
fn global_rect(a: Point<Pixels>, b: Point<Pixels>) -> Bounds<Pixels> {
    let (left, right) = if a.x < b.x { (a.x, b.x) } else { (b.x, a.x) };
    let (top, bottom) = if a.y < b.y { (a.y, b.y) } else { (b.y, a.y) };
    Bounds::from_corners(point(left, top), point(right, bottom))
}

/// Union of movement bounds, preserving each mark's frame and text inset.
/// One clamped delta keeps the group's internal spacing unchanged.
pub(super) fn group_movement_bounds(
    before: &[(usize, annotation::Shape)],
) -> Option<Bounds<Pixels>> {
    let mut bounds = before.iter().map(|(_, shape)| {
        if shape.kind == annotation::ShapeKind::Text {
            let inset = point(px(TEXT_INSET), px(TEXT_INSET));
            let ink = shape.ink_bounds();
            Bounds::from_corners(ink.origin - inset, ink.bottom_right() + inset)
        } else {
            shape.selection_box()
        }
    });
    let first = bounds.next()?;
    Some(bounds.fold(first, |acc, b| acc.union(&b)))
}

pub(super) fn text_area(selection: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
    let inset = point(px(TEXT_INSET), px(TEXT_INSET));
    (selection.size.width > px(TEXT_INSET * 2.) && selection.size.height > px(TEXT_INSET * 2.))
        .then(|| Bounds::from_corners(selection.origin + inset, selection.bottom_right() - inset))
}

impl ScreenshotSession {
    /// Switching tools cancels the previous gesture before arming the new one.
    pub fn toggle_annotation_tool(&mut self, kind: annotation::ShapeKind) {
        if self.blocked || !self.selection.is_selected() {
            return;
        }
        self.cancel_annotation_gesture();
        if self.toolbar_drag_active() {
            self.cancel_drag();
        }
        self.edit_annotations(|a| a.toggle(kind));
    }

    /// Delete the selected marks after cancelling uncommitted pointer geometry.
    pub fn delete_selected_annotations(&mut self) {
        if self.blocked || !self.selection.is_selected() {
            return;
        }
        self.cancel_annotation_gesture();
        self.edit_annotations(|a| {
            a.delete_selected();
        });
    }

    /// Clear marks as one undo step without leaving stale drag indices behind.
    pub fn clear_annotations(&mut self) {
        if self.blocked || !self.selection.is_selected() {
            return;
        }
        self.cancel_annotation_gesture();
        self.edit_annotations(|a| {
            a.clear_all();
        });
    }

    /// Duplicate every selected mark within the active crop as one undo step.
    pub fn duplicate_selected_annotations(&mut self) -> bool {
        if self.blocked || !self.selection.is_selected() {
            return false;
        }
        self.cancel_annotation_gesture();
        let Some(area) = self.selection.bounds() else {
            return false;
        };
        self.finish_nudge();
        self.annotations.duplicate_selected(area)
    }

    /// Reorder every selected mark in the layer stack as one undo step.
    pub fn reorder_selected_annotations(&mut self, order: annotation::LayerOrder) -> bool {
        if self.blocked || !self.selection.is_selected() {
            return false;
        }
        self.cancel_annotation_gesture();
        self.finish_nudge();
        self.annotations.reorder_selected(order)
    }

    /// Pop the most recently confirmed polyline vertex on Backspace.
    pub fn pop_polyline_vertex(&mut self) -> bool {
        if self.blocked || !self.selection.is_selected() {
            return false;
        }
        self.annotations.pop_polyline_vertex()
    }

    /// Double-clicking the bend handle of a selected curved Line/Arrow
    /// straightens it back to 2 endpoints as one undo step.
    pub fn straighten_at_double_click(&mut self, name: &str, local: Point<Pixels>) -> bool {
        if self.blocked
            || !self.annotations.parks_click_select()
            || self.selection.bounds().is_none()
        {
            return false;
        }
        let p = local + self.screen_origin(name);
        self.finish_nudge();
        self.annotations.straighten_curved_handle(p)
    }

    /// Live badge editing is allowed while ordinary canvas gestures are blocked.
    /// The editor retains the original value for a single commit or cancellation.
    pub fn preview_number_edit(&mut self, ix: usize, value: u32) {
        if self.blocked
            && value > 0
            && self.annotations.shape_kind(ix) == Some(annotation::ShapeKind::Number)
        {
            self.annotations.preview_number(ix, value);
        }
    }

    pub fn edit_annotations(&mut self, edit: impl FnOnce(&mut annotation::Annotations)) {
        if !self.blocked && self.selection.is_selected() {
            self.finish_nudge();
            if let Some(area) = self.selection.bounds() {
                let area = if self.annotations.edit_kind() == Some(annotation::ShapeKind::Text) {
                    text_area(area).unwrap_or(area)
                } else {
                    area
                };
                self.annotations.edit_within(area, edit);
            }
        }
    }

    pub fn edit_annotation_settings(&mut self, edit: impl FnOnce(&mut annotation::Annotations)) {
        if self.annotations.editing_text().is_some() {
            edit(&mut self.annotations);
        } else {
            self.edit_annotations(edit);
        }
    }

    pub fn preview_text(&mut self, bounds: Bounds<Pixels>, value: String) {
        self.annotations.preview_text(bounds, value);
    }
    pub fn begin_text_edit(&mut self, ix: usize) -> bool {
        self.finish_nudge();
        if self.blocked || !self.selection.is_selected() || !self.annotations.begin_text_edit(ix) {
            return false;
        }
        self.blocked = true;
        true
    }

    pub fn finish_text_edit(&mut self, commit: bool) {
        self.annotations.finish_text_edit(commit);
        self.blocked = false;
    }

    /// Available space from an existing label's top left when reopening it.
    pub fn text_bounds(
        &self,
        output: &str,
        local: Point<Pixels>,
        font_size: f32,
    ) -> Option<Bounds<Pixels>> {
        if self.blocked || !self.selection.is_selected() {
            return None;
        }
        let bounds = self.selection.bounds()?;
        let origin = local + self.screen_origin(output);
        if !bounds.contains(&origin) {
            return None;
        }
        let area = text_area(bounds)?;
        let origin = point(origin.x.max(area.left()), origin.y.max(area.top()));
        let available = Bounds::from_corners(origin, area.bottom_right());
        (origin.x <= area.right()
            && origin.y <= area.bottom()
            && available.size.width >= px(16.)
            && origin.y + px(font_size * 1.35) <= area.bottom())
        .then_some(available)
    }

    /// A double-click landing on a NUMBER badge: the shape index (for
    /// the overlay's value editor) plus the badge origin in the
    /// RECEIVING window's local coordinates (for the editor box).
    /// None for every other kind or place. The select tool gates it:
    /// a draw tool's first click would ink over the badge, so value
    /// editing belongs to the mode whose clicks select.
    pub fn number_at_double_click(
        &self,
        name: &str,
        local: Point<Pixels>,
    ) -> Option<(usize, Point<Pixels>)> {
        if !self.annotations.parks_click_select() || self.selection.bounds().is_none() {
            return None;
        }
        let origin = self.screen_origin(name);
        let p = local + origin;
        let ix = self.annotations.hit_test(p)?;
        let shape = self.annotations.committed().get(ix)?;
        (shape.kind == annotation::ShapeKind::Number).then(|| (ix, shape.bounds.origin - origin))
    }

    /// Whether a press at `base_pt` inside a pin's `(0..w, 0..h)` bounds
    /// belongs to annotation interaction (draw tool, select/marquee, handle, or
    /// existing mark) rather than moving the floating pin itself.
    pub fn pin_consumes_press(&self, base_pt: Point<Pixels>, shift: bool) -> bool {
        if self.blocked {
            return false;
        }
        let Some(selection) = self.selection.bounds() else {
            return false;
        };
        if !shift
            && self.annotations.selected_count() == 1
            && self
                .annotations
                .selected()
                .and_then(|s| s.handle_at(base_pt))
                .is_some()
        {
            return true;
        }
        if selection.contains(&base_pt)
            && self.annotations.parks_click_select()
            && if shift && !self.annotations.enabled() {
                self.annotations
                    .hit_test(base_pt)
                    .or_else(|| self.annotations.interaction_hit_test(base_pt))
            } else {
                self.annotations.interaction_hit_test(base_pt)
            }
            .is_some()
        {
            return true;
        }
        self.annotations.enabled()
            || ((self.annotations.tool() == Some(annotation::ShapeKind::Select) || shift)
                && selection.contains(&base_pt))
    }

    /// `shift` is the multi-select modifier: Shift+click toggles the
    /// hit shape in/out of the selection, and Shift+drag on blank
    /// canvas adds the marquee's hits to the existing selection.
    pub fn pointer_down(&mut self, name: &str, local: Point<Pixels>, alt: bool, shift: bool) {
        if self.blocked {
            return;
        }
        self.finish_nudge();
        self.pointer_global = Some(self.to_global(name, local));
        if let Some(selection) = self.selection.bounds() {
            let p = local + self.screen_origin(name);
            // a handle of the SELECTED shape grabs first (phase C);
            // the handles sit on the shape's body, so this must run
            // before the shape hit-test parks a click. A multi-selection
            // owns no handles (they would edit one member out of the
            // group) — the frame is the affordance, the body moves.
            //
            // Shift never grabs: it is the toggle modifier, and a small
            // shape's body lies almost entirely inside some handle's
            // GRAB_RADIUS, so grabbing first made Shift+click fail to
            // deselect exactly the marks the user meant to toggle out.
            if !shift
                && self.annotations.selected_count() == 1
                && let Some(anchor) = self.annotations.selected().and_then(|s| s.handle_at(p))
            {
                // handle_at only reports handles of the selected shape —
                // the same lookup this branch condition just proved — so
                // zip the index and the copy instead of unwrapping twice.
                let Some((ix, before)) = self
                    .annotations
                    .selected_index()
                    .zip(self.annotations.selected())
                else {
                    return;
                };
                let before = before.clone();
                self.handle_drag = Some(HandleDrag {
                    ix,
                    anchor,
                    before,
                    press: p,
                });
                return;
            }
            // press on a shape: click-or-drag resolves on the
            // following move/up events — and only the select tool
            // parks (draw tools draw right over existing ink)
            if selection.contains(&p)
                && self.annotations.parks_click_select()
                && let Some(ix) = if shift && !self.annotations.enabled() {
                    self.annotations
                        .hit_test(p)
                        .or_else(|| self.annotations.interaction_hit_test(p))
                } else {
                    self.annotations.interaction_hit_test(p)
                }
            {
                if shift {
                    // toggle on PRESS: the added/removed highlight is
                    // the feedback, and a drag that follows moves what
                    // is still selected
                    self.annotations.toggle_index(ix);
                }
                self.pending_click = Some((ix, p, shift, alt));
                return;
            }
            if self.annotations.enabled() {
                self.annotations.deselect(); // click on blank canvas
                self.annotations.begin(p, selection, alt);
                return;
            }
            if (self.annotations.tool() == Some(annotation::ShapeKind::Select) || shift)
                && selection.contains(&p)
            {
                // blank canvas under the select tool: the marquee. A
                // plain press clears the selection now — release
                // without motion is a click on empty canvas (deselect),
                // and a drag starts from nothing, replacing the old
                // selection; Shift keeps it as the additive base.
                let base = if shift {
                    self.annotations.selected_indices().to_vec()
                } else {
                    self.annotations.deselect();
                    Vec::new()
                };
                let press = self.to_global(name, local);
                self.marquee = Some(super::MarqueeDrag {
                    start: press,
                    current: press,
                    additive: shift,
                    base,
                });
                self.set_active_output(name);
                return;
            }
        }
        self.annotations.deselect();
        let before = self.selection_snapshot();
        // A finalized selection is editable in place: an edge/corner
        // band grabs a resize handle, the interior starts a move. A
        // press outside waits for a deliberate drag before reselecting.
        if self.selection.begin_edit(local + self.screen_origin(name)) {
            if let Some(before) = before {
                self.selection_gesture = Some(super::editing::SelectionGesture::Edit(before));
            }
            self.hovered = None;
            self.set_active_output(name);
            return;
        }
        if let Some(before) = before {
            self.selection_gesture = Some(super::editing::SelectionGesture::Pending {
                press: self.to_global(name, local),
                before,
            });
        } else {
            self.begin(name, local);
            if shift && !alt {
                self.begin_smart_range(self.to_global(name, local));
            }
        }
    }

    pub fn pointer_move(&mut self, name: &str, local: Point<Pixels>, square: bool) -> bool {
        self.pointer_move_with(name, local, square, false)
    }

    pub fn pointer_move_with(
        &mut self,
        name: &str,
        local: Point<Pixels>,
        square: bool,
        alt: bool,
    ) -> bool {
        if self.blocked {
            return false;
        }
        self.pointer_global = Some(self.to_global(name, local));
        if self.marquee.is_some() {
            let p = self.to_global(name, local);
            let Some(selection) = self.selection.bounds() else {
                return false;
            };
            let clamped = point(
                p.x.clamp(selection.left(), selection.right()),
                p.y.clamp(selection.top(), selection.bottom()),
            );
            let Some(marquee) = self.marquee.as_mut() else {
                return false;
            };
            let changed = clamped != marquee.current;
            marquee.current = clamped;
            return changed;
        }
        if matches!(
            self.selection_gesture,
            Some(
                super::editing::SelectionGesture::Pending { .. }
                    | super::editing::SelectionGesture::Reselect(_)
            )
        ) {
            return self.drag_to(name, local);
        }
        if self.annotations.enabled()
            || self.moving.is_some()
            || self.handle_drag.is_some()
            || self.pending_click.is_some()
        {
            if let Some(selection) = self.selection.bounds() {
                let p = local + self.screen_origin(name);
                // handle grab wins over everything: handles only exist
                // for the selected shape, and catching one must not
                // fall through to selecting/drawing on the body
                if let Some(drag) = &self.handle_drag {
                    let clamped_p = point(
                        p.x.clamp(selection.left(), selection.right()),
                        p.y.clamp(selection.top(), selection.bottom()),
                    );
                    if drag.anchor == annotation::ROTATION_HANDLE {
                        self.annotations.rotate_shape(
                            drag.ix,
                            &drag.before,
                            drag.press,
                            p,
                            selection,
                            square,
                        );
                        return true;
                    }
                    self.annotations.place_handle_with(
                        drag.ix,
                        drag.anchor,
                        &drag.before,
                        clamped_p,
                        selection,
                        square,
                    );
                    return true;
                }
                if let Some((ix, press, shift, press_alt)) = self.pending_click {
                    let dx = f32::from(p.x - press.x);
                    let dy = f32::from(p.y - press.y);
                    if dx * dx + dy * dy <= CLICK_SLOP * CLICK_SLOP {
                        return false; // still within click slop
                    }
                    self.pending_click = None;
                    if !self.annotations.is_selected(ix) {
                        // a Shift+press that REMOVED the shape has
                        // nothing to drag; an unselected shape under a
                        // plain press becomes the single selection and
                        // then moves (the pre-marquee behavior)
                        if shift {
                            return false;
                        }
                        self.annotations.select_index(ix);
                    }
                    if (press_alt || alt) && !shift {
                        if let Some((cloned, before)) = self.annotations.begin_clone_drag() {
                            self.moving = Some(MoveDrag {
                                movement_bounds: group_movement_bounds(&before),
                                before,
                                press,
                                cloned: Some(cloned),
                            });
                        }
                    } else {
                        // dragging a shape with a live selection moves the
                        // WHOLE selection — one snapshot per member, primary
                        // last (`selected_indices` order)
                        let before: Vec<(usize, annotation::Shape)> = self
                            .annotations
                            .selected_indices()
                            .iter()
                            .filter_map(|ix| self.annotations.shape(*ix).map(|s| (*ix, s.clone())))
                            .collect();
                        if !before.is_empty() {
                            self.moving = Some(MoveDrag {
                                movement_bounds: group_movement_bounds(&before),
                                before,
                                press,
                                cloned: None,
                            });
                        }
                    }
                }
                if let Some(drag) = &self.moving {
                    if drag.cloned.is_none()
                        && let [(ix, before)] = drag.before.as_slice()
                        && before.kind == annotation::ShapeKind::Magnifier
                        && !before.bounds.contains(&drag.press)
                        && let Some(bounds) = before
                            .magnified_bounds()
                            .filter(|b| b.contains(&drag.press))
                    {
                        let delta =
                            super::editing::movement_delta(bounds, selection, p - drag.press);
                        self.annotations
                            .place_shape(*ix, before, point(px(0.), px(0.)));
                        self.annotations.move_selected_lens(delta);
                        return true;
                    }
                    let Some(ink) = drag.movement_bounds else {
                        return false;
                    };
                    let clamped_delta =
                        super::editing::movement_delta(ink, selection, p - drag.press);
                    self.annotations.place_shapes(&drag.before, clamped_delta);
                    return true;
                }
                if self.annotations.enabled() {
                    return self.annotations.drag_to_with(p, selection, square, alt);
                }
            }
            false
        } else if self.selection.is_editing() {
            let Some(desktop) = self.desktop_bounds() else {
                return false;
            };
            self.selection
                .edit_to(local + self.screen_origin(name), desktop)
        } else {
            self.drag_to(name, local)
        }
    }

    pub fn pointer_up(&mut self, name: &str, local: Point<Pixels>, square: bool) {
        self.pointer_up_with(name, local, square, false);
    }

    pub fn pointer_up_with(&mut self, name: &str, local: Point<Pixels>, square: bool, alt: bool) {
        if self.blocked {
            return;
        }
        self.pointer_global = Some(self.to_global(name, local));
        if self.marquee.is_some() {
            // track the final position before resolving the rectangle
            self.pointer_move_with(name, local, square, alt);
            let Some(marquee) = self.marquee.take() else {
                return;
            };
            let rect = global_rect(marquee.start, marquee.current);
            // A press that never left the click slop is a click on
            // empty canvas — the press already cleared a plain
            // selection. Picking from a sliver would delete nothing and
            // select accidental shapes the pointer merely crossed.
            let spanned =
                f32::from(rect.size.width) > CLICK_SLOP || f32::from(rect.size.height) > CLICK_SLOP;
            if !spanned {
                return;
            }
            let hits = self.annotations.shapes_in(rect);
            if marquee.additive {
                // Shift+drag adds to what was selected at press time;
                // the marquee's hits come after the base so the topmost
                // hit takes primary, like a click would
                let mut all = marquee.base;
                all.extend(hits);
                self.annotations.select_indices(all);
            } else {
                self.annotations.select_indices(hits);
            }
            return;
        }
        if self.moving.is_some() || self.handle_drag.is_some() || self.pending_click.is_some() {
            self.pointer_move_with(name, local, square, alt);
        }
        if self.annotations.enabled()
            || self.moving.is_some()
            || self.handle_drag.is_some()
            || self.pending_click.is_some()
        {
            // a press-release without drag = click-select (a Shift+press
            // already toggled on the way down)
            if let Some((ix, _, shift, _)) = self.pending_click.take() {
                if !shift {
                    self.annotations.select_index(ix);
                }
                return;
            }
            // release of a move drag: one Edit/EditMany or AddMany (for Alt-clone)
            if let Some(drag) = self.moving.take() {
                if let Some(cloned) = drag.cloned {
                    self.annotations.commit_clone_drag(cloned);
                } else {
                    self.annotations.commit_moves(&drag.before);
                }
                return;
            }
            // release of a handle drag: one Edit entry when it changed
            if let Some(drag) = self.handle_drag.take() {
                self.annotations.commit_move(drag.ix, drag.before);
                return;
            }
            if self.annotations.enabled() {
                self.pointer_move_with(name, local, square, alt);
                self.annotations.end();
                return;
            }
        }
        if self.selection.is_editing() {
            self.pointer_move_with(name, local, square, alt);
            self.finish_selection_edit();
        } else {
            self.end(name, local);
        }
    }

    /// Finish an active polyline first; otherwise leave annotation mode.
    pub fn finish_or_exit_annotation(&mut self) {
        if self.blocked
            || (self.annotations.tool().is_none() && self.annotations.selected_index().is_none())
        {
            return;
        }
        if self.annotations.is_drawing_polyline() {
            self.annotations.finish_polyline();
            return;
        }
        self.cancel_annotation();
        self.annotations.finish_interaction();
    }

    /// Cancel one interaction level before allowing Escape to close the screenshot.
    pub fn escape_interaction(&mut self) -> bool {
        if self.blocked {
            return true;
        }
        self.finish_nudge();
        if self.annotations.is_pressed()
            || self.annotations.is_drawing_polyline()
            || self.moving.is_some()
            || self.handle_drag.is_some()
            || self.pending_click.is_some()
            || self.marquee.is_some()
        {
            self.cancel_annotation();
            return true;
        }
        if self.selection.is_dragging()
            || self.selection.is_editing()
            || self.toolbar_drag_active()
            || self.selection_gesture.is_some()
        {
            self.cancel_drag();
            return true;
        }
        if self.annotations.tool().is_some() || self.annotations.selected_index().is_some() {
            self.annotations.finish_interaction();
            return true;
        }
        false
    }

    pub fn cancel_annotation(&mut self) -> bool {
        if self.blocked {
            return false;
        }
        self.cancel_annotation_gesture() || self.annotations.cancel()
    }

    fn cancel_annotation_gesture(&mut self) -> bool {
        self.finish_nudge();
        // the marquee lives in its own slot, so it must be taken before
        // the gesture chain below can answer "nothing active"
        if self.marquee.take().is_some() {
            return true;
        }
        if self.cancel_selection_gesture() || self.pending_click.take().is_some() {
            return true;
        }
        // Escape interrupts an in-flight edit drag (move or handle):
        // restore the snapshot or drop uncommitted Alt-drag clones
        if let Some(drag) = self.moving.take() {
            if let Some(cloned) = drag.cloned {
                self.annotations.cancel_clone_drag(cloned);
            } else {
                self.annotations
                    .place_shapes(&drag.before, point(px(0.), px(0.)));
            }
            return true;
        }
        if let Some(drag) = self.handle_drag.take() {
            self.annotations
                .place_shape(drag.ix, &drag.before, point(px(0.), px(0.)));
            return true;
        }
        if self.annotations.is_pressed() || self.annotations.is_drawing_polyline() {
            return self.annotations.cancel();
        }
        false
    }
}
