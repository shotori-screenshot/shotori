//! Project session-wide annotation and pointer state onto a single output.

use super::{ScreenshotSession, global_rect};
use crate::selection::Selection;
use crate::session::{EraserChrome, Loupe};
use ::geometry::*;

impl ScreenshotSession {
    /// Whether the body-move drag (phase B) is in flight.
    pub fn is_body_moving(&self) -> bool {
        self.moving.is_some()
    }

    /// The shape kind and anchor of the in-flight handle drag, if any.
    pub fn handle_drag_anchor(&self) -> Option<(annotation::ShapeKind, usize)> {
        self.handle_drag.as_ref().map(|d| (d.before.kind, d.anchor))
    }

    /// The handle of the selected annotation under the pointer, if
    /// any — the hover probe for the directional cursor.
    pub fn annotation_handle_hover(&self) -> Option<(annotation::ShapeKind, usize)> {
        // a multi-selection carries no handles — they would edit one
        // member out of the group — so hovering offers nothing to grab
        if self.annotations.selected_count() != 1 {
            return None;
        }
        let p = self.pointer_global?;
        let shape = self.annotations.selected()?;
        let anchor = shape.handle_at(p)?;
        Some((shape.kind, anchor))
    }

    /// Which rectangle corner-radius handle (`8..=11`), if any, is currently
    /// revealed on the sole selected annotation by pointer proximity or drag.
    pub fn revealed_radius_handle(&self) -> Option<usize> {
        if self.annotations.selected_count() != 1 {
            return None;
        }
        let shape = self.annotations.selected()?;
        let active = self.handle_drag.as_ref().map(|d| d.anchor);
        shape.revealed_radius_anchor(self.pointer_global, active)
    }

    pub fn local_annotations(&self, name: &str) -> Vec<annotation::Shape> {
        let origin = self.screen_origin(name);
        self.annotations
            .visible()
            .cloned()
            .map(|mut shape| {
                shape.translate(-origin);
                shape
            })
            .collect()
    }

    /// The in-flight freehand draft (Pencil/Highlighter) in window-local
    /// coordinates. While the raster preview owns the committed marks,
    /// the live stroke paints as a vector union path on top instead of
    /// being baked into the selection image — baking meant re-uploading
    /// the whole crop to the atlas on every pointer move, and that
    /// per-frame cost is what broke strokes into visible dots.
    pub fn local_draft(&self, name: &str) -> Option<annotation::Shape> {
        let origin = self.screen_origin(name);
        let mut shape = self.annotations.draft_shape()?.clone();
        if !shape.is_freehand() || self.annotations.composite_draft() {
            return None;
        }
        shape.translate(-origin);
        Some(shape)
    }

    /// Immediate source geometry; independent of background preview jobs.
    pub fn local_lens_draft_outline(&self, name: &str) -> Option<annotation::Shape> {
        let mut shape = self.annotations.draft_shape()?.lens_source_outline()?;
        shape.translate(-self.screen_origin(name));
        Some(shape)
    }

    /// The selected shapes cloned into the output's local coordinates —
    /// the highlight layer paints every selection frame from this.
    /// Selection order is preserved, so the PRIMARY (the one that owns
    /// handle dots and size/number edits) is the last element.
    pub fn selected_shapes_local(&self, name: &str) -> Vec<annotation::Shape> {
        let origin = self.screen_origin(name);
        self.annotations
            .selected_shapes()
            .into_iter()
            .map(|shape| {
                let mut s = shape.clone();
                s.translate(-origin);
                s
            })
            .collect()
    }

    /// The live marquee rectangle in `name`'s window-local coordinates.
    /// None while no marquee is live, or when the drag sits entirely on
    /// another output — each overlay paints only what it froze.
    pub fn marquee_bounds_local(&self, name: &str) -> Option<Bounds<Pixels>> {
        let marquee = self.marquee.as_ref()?;
        let screen = self.screen_bounds(name)?;
        let rect = global_rect(marquee.start, marquee.current);
        // clip to this output: a marquee dragged across monitors keeps
        // the band it actually covers here instead of vanishing
        let left = if rect.origin.x < screen.left() {
            screen.left()
        } else {
            rect.origin.x
        };
        let top = if rect.origin.y < screen.top() {
            screen.top()
        } else {
            rect.origin.y
        };
        let right = if rect.bottom_right().x > screen.right() {
            screen.right()
        } else {
            rect.bottom_right().x
        };
        let bottom = if rect.bottom_right().y > screen.bottom() {
            screen.bottom()
        } else {
            rect.bottom_right().y
        };
        (right > left && bottom > top).then(|| {
            Bounds::from_corners(
                point(left - screen.origin.x, top - screen.origin.y),
                point(right - screen.origin.x, bottom - screen.origin.y),
            )
        })
    }

    /// The unselected mark a press would pick at the shared pointer.
    pub fn hovered_annotation(&self) -> Option<usize> {
        if self.blocked
            || !self.selection.is_selected()
            || self.selection_gesture.is_some()
            || self.moving.is_some()
            || self.handle_drag.is_some()
            || self.toolbar_drag.is_some()
            || self.marquee.is_some()
            || !matches!(
                self.annotations.tool(),
                None | Some(annotation::ShapeKind::Select)
            )
        {
            return None;
        }
        let p = self.pointer_global?;
        if !self.selection.bounds()?.contains(&p) {
            return None;
        }
        let ix = self.annotations.hit_test(p)?;
        (!self.annotations.is_selected(ix)).then_some(ix)
    }

    pub fn annotation_hover_bounds(&self, name: &str) -> Option<[Point<Pixels>; 4]> {
        let ix = self.hovered_annotation()?;
        let origin = self.screen_origin(name);
        Some(
            self.annotations
                .shape(ix)
                .filter(|shape| shape.kind != annotation::ShapeKind::Spotlight)?
                .frame_corners()
                .map(|p| p - origin),
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_crosshair_for_test(&mut self, enabled: bool) {
        self.crosshair_enabled = enabled;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn set_hud_options_for_test(
        &mut self,
        crosshair: bool,
        loupe: bool,
        loupe_on_select: bool,
    ) {
        self.crosshair_enabled = crosshair;
        self.loupe_enabled = loupe;
        self.loupe_on_select_enabled = loupe_on_select;
    }

    /// Alignment crosshair coordinates, window-local for `name`'s output.
    /// Shown while aiming or dragging before a selection is finalized, and
    /// pinned strictly to the output containing the global pointer.
    pub fn local_crosshair(&self, name: &str) -> Option<Point<Pixels>> {
        if !self.crosshair_enabled || self.blocked || self.selection.is_selected() {
            return None;
        }
        let global = self.pointer_global?;
        let screen = self.screen_bounds(name)?;
        if !screen.contains(&global) {
            return None;
        }
        Some(global - screen.origin)
    }

    /// Whether pointer moves must repaint for pointer-tracking HUD chrome
    /// (alignment crosshairs, or the aim/drag magnifier loupe) even when
    /// neither selection nor hover state changed.
    pub fn pointer_hud_follows_pointer(&self) -> bool {
        if self.blocked {
            return false;
        }
        if self.crosshair_enabled && !self.selection.is_selected() {
            return true;
        }
        self.loupe_enabled
            && self.loupe_on_select_enabled
            && matches!(self.selection, Selection::Idle | Selection::Dragging { .. })
    }

    /// The live loupe target, window-local for `name`'s output. None
    /// when no precision drag is live, or when the focus sits on
    /// another output — each overlay magnifies only the pixels it
    /// froze, so the loupe renders on the output that owns the focus.
    pub fn local_loupe(&self, name: &str) -> Option<Loupe> {
        let mut loupe = self.loupe()?;
        let screen = self.screen_bounds(name)?;
        if !screen.contains(&loupe.focus) {
            return None;
        }
        loupe.focus -= screen.origin;
        Some(loupe)
    }

    /// The gesture-level loupe target (desktop-global). Selection
    /// corner resizes and shape handle drags always trigger it when `loupe`
    /// is enabled; aiming (`Idle`) and initial dragging (`Dragging`) also
    /// trigger it when `loupe_on_select` is enabled.
    fn loupe(&self) -> Option<Loupe> {
        if !self.loupe_enabled || self.blocked {
            return None;
        }
        match self.selection {
            Selection::Resizing { bounds, handle, .. } => {
                let (hx, hy) = handle.axes();
                let (Some(hx), Some(hy)) = (hx, hy) else {
                    return None; // edge handle: aims a line, not a pixel
                };
                let focus = match (hx, hy) {
                    (false, false) => bounds.origin,
                    (true, false) => point(bounds.right(), bounds.top()),
                    (false, true) => point(bounds.left(), bounds.bottom()),
                    (true, true) => bounds.bottom_right(),
                };
                return Some(Loupe {
                    focus,
                    outward: (if hx { 1. } else { -1. }, if hy { 1. } else { -1. }),
                });
            }
            Selection::Dragging { start, current } if self.loupe_on_select_enabled => {
                return Some(Loupe {
                    focus: current,
                    outward: (
                        if f32::from(current.x) >= f32::from(start.x) {
                            1.
                        } else {
                            -1.
                        },
                        if f32::from(current.y) >= f32::from(start.y) {
                            1.
                        } else {
                            -1.
                        },
                    ),
                });
            }
            Selection::Idle if self.loupe_on_select_enabled => {
                return Some(Loupe {
                    focus: self.pointer_global?,
                    outward: (1., 1.),
                });
            }
            _ => {}
        }
        let drag = self.handle_drag.as_ref()?;
        let shape = self.annotations.shape(drag.ix)?;
        let focus = *shape.handle_points().get(drag.anchor)?;
        // Away from the shape's body: the diagonal the handle sits on
        // relative to the bounds center (a centered axis picks +1 —
        // deterministic; degenerate shapes barely have off-diagonal
        // handles anyway).
        let center = shape.bounds.center();
        Some(Loupe {
            focus,
            outward: (
                if f32::from(focus.x) >= f32::from(center.x) {
                    1.
                } else {
                    -1.
                },
                if f32::from(focus.y) >= f32::from(center.y) {
                    1.
                } else {
                    -1.
                },
            ),
        })
    }

    /// What a press at the pointer would do to an annotation shape:
    /// pick an unselected one, move the selected one — the hover
    /// probe the cursor maps onto pointing hand / open hand (issue
    /// #17).
    pub fn annotation_hover(&self) -> Option<annotation::ShapeHover> {
        // the marquee owns the pointer: no per-shape hover while it is
        // sweeping (the marquee rectangle is the feedback)
        if self.blocked
            || !self.selection.is_selected()
            || self.selection_gesture.is_some()
            || self.marquee.is_some()
        {
            return None;
        }
        let p = self.pointer_global?;
        self.selection
            .bounds()?
            .contains(&p)
            .then(|| self.annotations.shape_hover(p))
            .flatten()
    }

    /// Whether pointer moves must repaint for the eraser's ring
    /// chrome even when nothing else changed: the ring follows the
    /// cursor while the brush tool is live (issue #14).
    pub fn eraser_ring_follows_pointer(&self) -> bool {
        !self.blocked
            && self.selection.bounds().is_some()
            && self.annotations.tool() == Some(annotation::ShapeKind::Eraser)
    }

    /// The brush eraser's pointer chrome for one output (issue #14):
    /// the brush ring while the tool is live (center in this window's
    /// local coordinates). None when the eraser is inactive or blocked,
    /// or when the ring's pointer sits outside the selection.
    pub fn eraser_chrome(&self, name: &str) -> Option<EraserChrome> {
        use annotation::ShapeKind;
        if self.blocked || self.annotations.tool() != Some(ShapeKind::Eraser) {
            return None;
        }
        let selection = self.selection.bounds()?;
        let center = self.pointer_in(name)?;
        // Only the output whose window actually contains the pointer
        // rings — the unclamped mapping lies outside every other
        // window, and a cross-screen drag (implicit grab) must move
        // the ring to the output the pointer is now over.
        let size = self.overlay_size(name)?;
        let (x, y) = (f32::from(center.x), f32::from(center.y));
        let over_window =
            x >= 0. && x <= f32::from(size.width) && y >= 0. && y <= f32::from(size.height);
        let active = self.pointer_global.is_some_and(|p| selection.contains(&p))
            || self.annotations.is_pressed();
        (over_window && active).then(|| EraserChrome {
            center,
            radius: self.annotations.erase_radius(),
        })
    }
}
