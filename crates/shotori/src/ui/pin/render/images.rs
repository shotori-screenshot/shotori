//! Visible pin bodies, ghost chips, collapsed cards and per-pin gestures.

use super::*;

impl PinSurface {
    pub(super) fn pin_images(&self, active: bool, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let output = self.output.bounds;
        let board = self.board.read(cx);
        let focused = board.selected_id();
        let annotating_id = board.annotating_id();
        let settings = crate::model::settings::current();
        let pin_cfg = settings.pin();
        let show_border = pin_cfg.show_border;
        let show_shadow = pin_cfg.shadow;
        let double_click_action = pin_cfg.double_click;
        let c = theme::c();

        board
            .pins
            .iter()
            .filter_map(|pin| {
                let slice = pin.rect.intersect(&output);
                if slice.size.width <= px(0.) || slice.size.height <= px(0.) {
                    return None;
                }
                let id = pin.id;
                let is_focused = active && focused == Some(id);
                let local = pin.rect.origin - output.origin;
                let pin_opacity = (f32::from(pin.opacity) / 100.).clamp(0.2, 1.0);
                let is_annotating_this = annotating_id == Some(id);
                let hud_text = pin.hud.as_ref().map(|(_, t)| t.clone());

                // ── Ghost (click-through) pin ─────────────────────────────
                if pin.ghost {
                    let frame = if show_border { px(1.) } else { px(0.) };
                    let chip_local = ghost_chip_bounds(pin.rect).origin - output.origin;
                    let board_unlock = self.board.clone();
                    let mut ghost_box = div()
                        .id(("pin-image", id))
                        .debug_selector(move || format!("pin-image-{id}"))
                        .absolute()
                        .left(local.x - frame)
                        .top(local.y - frame)
                        .w(pin.rect.size.width + frame * 2.)
                        .h(pin.rect.size.height + frame * 2.)
                        .opacity(pin_opacity)
                        .overflow_hidden();
                    if show_border {
                        let ghost_border = (c.pin_border & 0xFFFF_FF00) | 0x66;
                        ghost_box = ghost_box.border_1().border_color(rgba(ghost_border));
                    }
                    let unlock_btn = Button::new(("pin-ghost-unlock", id))
                        .debug_selector(move || format!("pin-ghost-unlock-{id}"))
                        .accessibility_label(crate::i18n::t!("pin.menu.unlock_all").as_ref())
                        .absolute()
                        .left(chip_local.x)
                        .top(chip_local.y)
                        .w(px(GHOST_CHIP_SIDE))
                        .h(px(GHOST_CHIP_SIDE))
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgba(c.capsule_surface()))
                        .border_1()
                        .border_color(rgba(c.capsule_border()))
                        .opacity(0.65)
                        .hover(|s| s.opacity(1.0).border_color(rgba(c.accent)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(move |_, _, cx| {
                            board_unlock.update(cx, |b, cx| b.toggle_ghost(id, cx));
                        })
                        .child(
                            Icon::new(IconName::Lock)
                                .size_3()
                                .text_color(rgba(c.accent)),
                        );

                    return Some(
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(0.))
                            .size_full()
                            .child(
                                ghost_box
                                    .child(
                                        div()
                                            .size_full()
                                            .debug_selector(move || format!("pin-img-{id}"))
                                            .child(
                                                img(pin.image.clone())
                                                    .size_full()
                                                    .object_fit(ObjectFit::Fill),
                                            ),
                                    )
                                    .children(hud_text.as_deref().map(render_hud_pill)),
                            )
                            .child(unlock_btn)
                            .into_any_element(),
                    );
                }

                // ── Collapsed thumbnail pin ───────────────────────────────
                if pin.collapsed.is_some() {
                    let thumb_card = div()
                        .id(("pin-image", id))
                        .debug_selector(move || format!("pin-image-{id}"))
                        .absolute()
                        .left(local.x)
                        .top(local.y)
                        .w(pin.rect.size.width)
                        .h(pin.rect.size.height)
                        .rounded(px(10.))
                        .overflow_hidden()
                        .opacity(pin_opacity)
                        .border(if show_border { px(1.) } else { px(0.) })
                        .border_color(rgba(c.pin_border))
                        .bg(rgba(c.capsule_surface()))
                        .shadow(if !show_shadow {
                            Vec::new()
                        } else if is_focused {
                            vec![
                                BoxShadow::new(px(0.), px(8.), rgba(0x0000_0059).into())
                                    .blur_radius(px(28.))
                                    .spread_radius(px(-2.)),
                                BoxShadow::new(
                                    px(0.),
                                    px(0.),
                                    rgba((c.accent & 0xFFFF_FF00) | 0x55).into(),
                                )
                                .blur_radius(px(10.)),
                            ]
                        } else {
                            theme::capsule_floating_shadow()
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                let global = event.position + output.origin;
                                this.board.update(cx, |b, cx| {
                                    b.raise(id);
                                    b.menu = None;
                                    if event.click_count == 2 {
                                        b.toggle_collapse(id, cx);
                                    } else if let Some(p) = b.pins.last() {
                                        b.drag = Some(PinDrag {
                                            id,
                                            grab: global - p.rect.origin,
                                            press_global: global,
                                            moved: false,
                                        });
                                        cx.notify();
                                    }
                                });
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                this.board.update(cx, |b, cx| b.toggle_collapse(id, cx));
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                if this.board.read(cx).annotating_id().is_some() {
                                    this.handle_annot_right_click(window, cx);
                                    cx.stop_propagation();
                                    return;
                                }
                                this.board.update(cx, |b, cx| {
                                    b.raise(id);
                                    b.drag = None;
                                    b.menu = Some((id, event.position + output.origin));
                                    cx.notify();
                                });
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .size_full()
                                .debug_selector(move || format!("pin-img-{id}"))
                                .child(
                                    img(pin.thumb_image.clone())
                                        .size_full()
                                        .object_fit(ObjectFit::Cover),
                                ),
                        )
                        .child(
                            div()
                                .absolute()
                                .right(px(3.))
                                .bottom(px(3.))
                                .w(px(16.))
                                .h(px(16.))
                                .rounded_sm()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(rgba(c.capsule_surface()))
                                .child(
                                    Icon::new(IconName::Maximize2)
                                        .size_2p5()
                                        .text_color(rgba(c.toolbar_text)),
                                ),
                        );
                    return Some(thumb_card.into_any_element());
                }

                // ── Full floating pin (standard or annotating) ────────────
                // The frame is drawn AROUND the image, not inside it: the
                // div is grown by the 1px border width on every side, so
                // the border box's CONTENT area is exactly the pin rect
                // and the bitmap lands pixel-perfect over the desktop it
                // froze.
                let frame = if show_border || is_annotating_this {
                    px(1.)
                } else {
                    px(0.)
                };

                let mut container = div()
                    .id(("pin-image", id))
                    .debug_selector(move || format!("pin-image-{id}"))
                    .absolute()
                    .left(local.x - frame)
                    .top(local.y - frame)
                    .w(pin.rect.size.width + frame * 2.)
                    .h(pin.rect.size.height + frame * 2.)
                    .opacity(pin_opacity)
                    .overflow_hidden();
                if show_border || is_annotating_this {
                    let border_col = if is_annotating_this {
                        c.accent
                    } else {
                        c.pin_border
                    };
                    container = container.border_1().border_color(rgba(border_col));
                }
                let shadows = if !show_shadow {
                    Vec::new()
                } else if is_focused || is_annotating_this {
                    vec![
                        BoxShadow::new(px(0.), px(8.), rgba(0x0000_0059).into())
                            .blur_radius(px(28.))
                            .spread_radius(px(-2.)),
                        BoxShadow::new(
                            px(0.),
                            px(0.),
                            rgba((c.accent & 0xFFFF_FF00) | 0x55).into(),
                        )
                        .blur_radius(px(10.)),
                    ]
                } else {
                    theme::capsule_floating_shadow()
                };

                Some(
                    container
                        .shadow(shadows)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                if GlobalState::is_in_deferred_context(cx) {
                                    return;
                                }
                                let is_annot = this.board.read(cx).annotating_id() == Some(id);
                                if is_annot {
                                    this.board.update(cx, |b, cx| {
                                        b.raise(id);
                                        b.menu = None;
                                        cx.notify();
                                    });
                                    if this.handle_annot_mouse_down(id, event, window, cx) {
                                        cx.stop_propagation();
                                        return;
                                    }
                                } else {
                                    this.finish_pin_text(true, window, cx);
                                    this.board.update(cx, |b, cx| {
                                        b.raise(id);
                                        b.menu = None;
                                        cx.notify();
                                    });
                                    if event.click_count == 2 {
                                        match double_click_action {
                                            PinDoubleClick::None => {}
                                            PinDoubleClick::Close => {
                                                this.close_selected(window, cx);
                                                cx.stop_propagation();
                                                return;
                                            }
                                            PinDoubleClick::CopyAndClose => {
                                                this.copy_selected(cx);
                                                this.close_selected(window, cx);
                                                cx.stop_propagation();
                                                return;
                                            }
                                            PinDoubleClick::ResetZoom => {
                                                this.board.update(cx, |b, cx| {
                                                    b.reset_zoom(id, cx);
                                                    cx.notify();
                                                });
                                                cx.stop_propagation();
                                                return;
                                            }
                                            PinDoubleClick::Collapse => {
                                                this.board.update(cx, |b, cx| {
                                                    b.toggle_collapse(id, cx);
                                                });
                                                cx.stop_propagation();
                                                return;
                                            }
                                        }
                                    }
                                }
                                let global = event.position + output.origin;
                                this.board.update(cx, |b, cx| {
                                    let Some(p) = b.pins.last() else {
                                        return;
                                    };
                                    b.drag = Some(PinDrag {
                                        id,
                                        grab: global - p.rect.origin,
                                        press_global: global,
                                        moved: false,
                                    });
                                    cx.notify();
                                });
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                this.board.update(cx, |b, cx| {
                                    b.raise(id);
                                    b.toggle_collapse(id, cx);
                                });
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                window.focus(&this.focus_handle, cx);
                                if this.board.read(cx).annotating_id().is_some() {
                                    this.handle_annot_right_click(window, cx);
                                    cx.stop_propagation();
                                    return;
                                }
                                this.board.update(cx, |b, cx| {
                                    b.raise(id);
                                    b.drag = None;
                                    b.menu = Some((id, event.position + output.origin));
                                    cx.notify();
                                });
                                cx.stop_propagation();
                            }),
                        )
                        .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                            if GlobalState::is_in_deferred_context(cx)
                                || this.text_editing.is_some()
                            {
                                cx.propagate();
                                return;
                            }
                            let settings = crate::model::settings::current();
                            let cfg = settings.pin();
                            let Some(wheel_action) = resolve_pin_wheel_action(
                                &event.modifiers,
                                cfg.zoom_modifier,
                                cfg.opacity_modifier,
                            ) else {
                                return;
                            };
                            let lines = match event.delta {
                                ScrollDelta::Lines(lines) => lines.y,
                                ScrollDelta::Pixels(pixels) => f32::from(pixels.y) / 40.,
                            };
                            if lines.abs() < 1e-4 {
                                return;
                            }
                            let cursor = event.position + output.origin;
                            match wheel_action {
                                PinWheelAction::Zoom => {
                                    this.board.update(cx, |b, cx| {
                                        b.zoom_at_with_hud(id, lines, cursor, cx);
                                        cx.notify();
                                    });
                                }
                                PinWheelAction::Opacity => {
                                    let delta = (lines * 5.0).round() as i16;
                                    let step = if delta == 0 {
                                        if lines > 0. { 5 } else { -5 }
                                    } else {
                                        delta
                                    };
                                    this.board.update(cx, |b, cx| {
                                        b.step_opacity(id, step, cx);
                                    });
                                }
                            }
                            cx.stop_propagation();
                        }))
                        .child(
                            div()
                                .relative()
                                .size_full()
                                .debug_selector(move || format!("pin-img-{id}"))
                                .child(
                                    img(pin.image.clone())
                                        .size_full()
                                        .object_fit(ObjectFit::Fill),
                                )
                                .children(hud_text.as_deref().map(render_hud_pill)),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }
}
