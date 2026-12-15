//! Window-level event routing during implicit pointer grabs.

use super::*;

/// The invisible canvas that owns the window-level pointer listeners.
///
/// `window.on_mouse_event` registrations live for one frame's event
/// dispatch, so they must be re-attached during every paint — a canvas
/// whose paint closure registers them is the sanctioned hook. Element-
/// level mouse handlers are not an alternative: under Wayland's
/// implicit grab a drag's events keep arriving at the PRESS window
/// even outside its bounds, and element hit-testing would drop exactly
/// those events. Deferred menus own pointer interaction while open: occlusion
/// excludes elements underneath, but does not exclude these window listeners.
pub(super) fn pointer_event_sink(input_view: WeakEntity<Overlay>) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let view = input_view.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                    || GlobalState::is_in_deferred_context(cx)
                {
                    return;
                }
                let Some(view) = view.upgrade() else {
                    return;
                };
                view.update(cx, |this, cx| {
                    // Why window-level and not an element handler: after a
                    // cross-screen release the compositor may keep pointer
                    // focus on the PRESS window while the pointer sits over
                    // another output (niri re-focuses only on the next
                    // motion). The down then arrives with OUT-OF-BOUNDS
                    // local coordinates — element hit-testing drops it, and
                    // the press silently vanished. The session converts via
                    // the RECEIVING window's origin, so the position lands
                    // correctly no matter which window delivered it.
                    // Toolbar/buttons still own their presses: their element
                    // handlers stop propagation before this root listener.
                    if this.text_editing.is_some() {
                        this.finish_text(true, window, cx);
                        return;
                    }
                    if this.session.read(cx).blocked() {
                        return; // modal dialog: no new selections
                    }
                    let p = this
                        .session
                        .read(cx)
                        .to_global(&this.capture.output_name, event.position);
                    // Double-click on an existing Text shape → inline
                    // edit. Gated to the select and text tools since
                    // the select-tool flip: a draw tool's first click
                    // would ink over the shape, stranding a stray mark
                    // next to the editor. (The text tool's own press
                    // on an existing shape is a no-op — `begin`
                    // refuses Text — which is why it stays allowed.)
                    let tool = this.session.read(cx).annotations().tool();
                    if event.click_count >= 2
                        && matches!(
                            tool,
                            None | Some(
                                crate::annotation::ShapeKind::Select
                                    | crate::annotation::ShapeKind::Text
                            )
                        )
                    {
                        let hit_text =
                            this.session
                                .read(cx)
                                .annotations()
                                .hit_test(p)
                                .and_then(|ix| {
                                    (this.session.read(cx).annotations().shape_kind(ix)
                                        == Some(crate::annotation::ShapeKind::Text))
                                    .then_some(ix)
                                });
                        if let Some(ix) = hit_text {
                            this.start_edit_text(ix, event.position, window, cx);
                            return;
                        }
                    }
                    if this.session.read(cx).annotations().tool()
                        == Some(crate::annotation::ShapeKind::Text)
                        && this
                            .session
                            .read(cx)
                            .annotations()
                            .interaction_hit_test(p)
                            .is_none()
                    {
                        // The first click of a double-click must select the
                        // existing mark, not open an empty editor over it.
                        this.start_text(event.position, window, cx);
                        return;
                    }
                    // Double-click on a curved Line/Arrow bend handle straightens it.
                    if event.click_count == 2 {
                        let straightened = this.session.update(cx, |s, cx| {
                            let ok = s.straighten_at_double_click(
                                &this.capture.output_name,
                                event.position,
                            );
                            if ok {
                                cx.notify();
                            }
                            ok
                        });
                        if straightened {
                            return;
                        }
                    }
                    // Double-click on a badge opens the value editor
                    // (issue #2); select-tool only — the gate lives in
                    // `number_at_double_click`, same reasoning as the
                    // text gate above.
                    if event.click_count == 2
                        && let Some((ix, badge_local)) = this
                            .session
                            .read(cx)
                            .number_at_double_click(&this.capture.output_name, event.position)
                    {
                        this.start_number_edit(ix, badge_local, window, cx);
                        return;
                    }
                    if event.click_count == 2
                        && crate::model::settings::current()
                            .capture()
                            .double_click_copy
                        && matches!(tool, None | Some(crate::annotation::ShapeKind::Select))
                        && this
                            .session
                            .read(cx)
                            .selection()
                            .bounds()
                            .is_some_and(|b| b.contains(&p))
                        && this
                            .session
                            .read(cx)
                            .annotations()
                            .interaction_hit_test(p)
                            .is_none()
                    {
                        this.copy_selection(window, cx);
                        return;
                    }
                    window.focus(&this.focus_handle, cx);
                    this.session.update(cx, |s, cx| {
                        s.pointer_down(
                            &this.capture.output_name,
                            event.position,
                            event.modifiers.alt,
                            event.modifiers.shift,
                        );
                        cx.notify(); // repaint re-derives the cursor in render
                    });
                });
            });
            let view = input_view.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble || GlobalState::is_in_deferred_context(cx) {
                    return;
                }
                let Some(view) = view.upgrade() else {
                    return;
                };
                view.update(cx, |this, cx| {
                    // Apply the event to the session FIRST — state and the
                    // tracked pointer position both current — THEN derive
                    // the cursor. Deriving first would compute the
                    // affordance from the previous position: one event of
                    // lag on every move.
                    let repaint = this.session.update(cx, |s, cx| {
                        let repaint = if s.toolbar_drag_active() {
                            s.toolbar_drag_move(&this.capture.output_name, event.position)
                        } else {
                            let previous_pointer = s.pointer_global();
                            let previous_annotation = s.hovered_annotation();
                            let previous_radius_handle = s.revealed_radius_handle();
                            let changed = s.pointer_move_with(
                                &this.capture.output_name,
                                event.position,
                                event.modifiers.shift,
                                event.modifiers.alt,
                            );
                            let pointer_moved = previous_pointer != s.pointer_global();
                            let hovered = s.hover_at(&this.capture.output_name, event.position);
                            changed
                                || hovered
                                || previous_annotation != s.hovered_annotation()
                                || previous_radius_handle != s.revealed_radius_handle()
                                || (pointer_moved
                                    && (s.eraser_ring_follows_pointer()
                                        || s.pointer_hud_follows_pointer()))
                        };
                        if repaint {
                            cx.notify();
                        }
                        repaint
                    });
                    // A session repaint already re-derives the cursor in
                    // render. Only cursor-only transitions need a local redraw.
                    if !repaint && this.refresh_cursor(cx) {
                        cx.notify();
                    }
                });
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                    || GlobalState::is_in_deferred_context(cx)
                {
                    return;
                }
                let Some(input_view) = input_view.upgrade() else {
                    return;
                };
                input_view.update(cx, |this, cx| {
                    this.session.update(cx, |s, cx| {
                        if s.toolbar_drag_active() {
                            s.toolbar_drag_end();
                            cx.notify();
                            return;
                        }
                        let finish = event.click_count >= 2 && s.annotations().is_pressed();
                        s.pointer_up_with(
                            &this.capture.output_name,
                            event.position,
                            event.modifiers.shift,
                            event.modifiers.alt,
                        );
                        if finish {
                            s.edit_annotations(|a| a.finish_polyline());
                        }
                        cx.notify();
                    });
                });
            });
        },
    )
    .absolute()
    .size_full()
}
