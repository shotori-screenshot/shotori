//! Shared settings form anatomy. The scroll owner spans the pane; its
//! inner column owns the gutter so the scrollbar stays at the pane edge.
use super::*;
use gpui_kit::prelude::FluentBuilder;

#[derive(Clone, Copy)]
struct SwitchGeometry {
    width: Pixels,
    height: Pixels,
    thumb: Pixels,
    inset: Pixels,
}

fn switch_geometry(rem: Pixels, scale: f32) -> SwitchGeometry {
    // Equal device-pixel insets keep both edges symmetric at fractional scale.
    let snap = |value: Pixels| px((f32::from(value) * scale).round() / scale);
    let height = snap(rem * 1.25);
    let inset = snap(rem * 0.125);
    SwitchGeometry {
        width: snap(rem * 2.25),
        height,
        thumb: height - inset * 2.,
        inset,
    }
}

/// Native switch interaction with symmetric, device-aligned track and thumb bounds.
pub(super) fn settings_switch(
    reduce_motion: bool,
    id: &'static str,
    checked: bool,
    label: String,
    window: &mut Window,
    cx: &mut App,
) -> gpui_kit::base::Switch {
    use gpui_kit::base::{Switch, SwitchThumb, SwitchTrack, spring};

    let id = ElementId::from(id);
    let focus = window
        .use_keyed_state((id.clone(), "focus"), cx, |_, cx| cx.focus_handle())
        .read(cx)
        .clone();
    let focused = focus.is_focused(window) && window.last_input_was_keyboard();
    let geometry = switch_geometry(window.rem_size(), window.scale_factor());
    let target_x = if checked {
        geometry.width - geometry.inset - geometry.thumb
    } else {
        geometry.inset
    };
    let thumb_x = if reduce_motion {
        target_x
    } else {
        spring(
            (id.clone(), "thumb"),
            target_x,
            cx.theme().motion_tokens().spring_move,
            window,
            cx,
        )
    };
    let s = super::palette::surfaces(cx);
    let dark = cx.theme().is_dark();
    let white: Hsla = rgba(0xFFFF_FFFF).into();
    let thumb_bg = if checked {
        if super::palette::is_light_color(cx.theme().slider_bar) {
            s.card_bg
        } else if dark {
            cx.theme().switch_thumb.blend(white.opacity(0.32))
        } else {
            white
        }
    } else if dark {
        cx.theme().switch_thumb.opacity(0.84)
    } else {
        cx.theme().switch_thumb
    };
    Switch::new(id.clone())
        .checked(checked)
        .accessibility_label(label)
        .track_focus(&focus)
        .child(
            SwitchTrack::new((id, "track"))
                .debug_selector(|| "settings-switch-track".into())
                .relative()
                .w(geometry.width)
                .h(geometry.height)
                .rounded_full()
                .bg(if checked {
                    cx.theme().slider_bar
                } else {
                    cx.theme().switch
                })
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .rounded_full()
                        .border_1()
                        .border_color(if checked {
                            cx.theme().primary.opacity(0.35)
                        } else {
                            s.hairline
                        }),
                )
                .child(
                    div()
                        .absolute()
                        .debug_selector(|| "settings-switch-thumb".into())
                        .top(geometry.inset)
                        .left(thumb_x)
                        .size(geometry.thumb)
                        .child(
                            SwitchThumb::new(checked)
                                .size_full()
                                .rounded_full()
                                .bg(thumb_bg)
                                .border_1()
                                .border_color(rgba(if dark { 0x0000_0024 } else { 0x0000_0014 }))
                                .shadow(vec![
                                    BoxShadow::new(px(0.), px(1.), rgba(0x0000_0020).into())
                                        .blur_radius(px(1.5)),
                                ]),
                        ),
                )
                .when(focused, |track| {
                    track.child(
                        div()
                            .absolute()
                            .top(-geometry.inset)
                            .bottom(-geometry.inset)
                            .left(-geometry.inset)
                            .right(-geometry.inset)
                            .rounded_full()
                            .border_2()
                            .border_color(cx.theme().ring.opacity(0.6)),
                    )
                }),
        )
}

/// Checked indicator circle rendered on active selection cards.
pub(super) fn selection_circle(selected: bool, cx: &App) -> Div {
    let mut circle = div()
        .size_5()
        .flex_shrink_0()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center();
    if selected {
        circle = circle.bg(cx.theme().primary).child(
            Icon::new(IconName::Check)
                .size_3()
                .text_color(cx.theme().primary_foreground),
        );
    }
    circle
}

pub(super) fn content_column() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w_full()
        .max_w(rems(CONTENT_MAX))
        .mx_auto()
        .px_7()
        .pt_0()
        .pb_8()
        .gap_5()
}

/// Page title with an optional inline [`super::help_tooltip`] mark.
/// Both arguments are i18n keys. Only pages whose blurb teaches
/// something the page itself does not show (an interaction, a restart
/// question) keep a mark: a subtitle that restates the title next to
/// the rows that already say it is noise, not help.
pub(super) fn page_header(
    cx: &App,
    title_key: &'static str,
    hint_key: Option<&'static str>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_2xl()
                .font_weight(FontWeight::BOLD)
                .text_color(cx.theme().foreground)
                .child(crate::i18n::t!(title_key).to_string()),
        )
        .children(hint_key.map(|key| super::help_tooltip(key, cx)))
}

/// Section header with an optional trailing action control, used above both
/// surface form cards ([`card_group`]) and standalone card grids (`section_block`).
fn group_heading(cx: &App, caption: Option<&str>, action: Option<AnyElement>) -> Option<Div> {
    if caption.is_none() && action.is_none() {
        return None;
    }
    Some(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .w_full()
            .px_1()
            .children(caption.map(|text| {
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().muted_foreground)
                    .child(text.to_owned())
            }))
            .children(action),
    )
}

/// Freeform section wrapper (for multi-card grids like base palettes or OCR
/// models that already draw their own card borders).
pub(super) fn section_block(
    cx: &App,
    caption: Option<&str>,
    action: Option<AnyElement>,
    content: impl IntoElement,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .min_w_0()
        .children(group_heading(cx, caption, action))
        .child(content)
}

/// Bordered surface card grouping related form rows with subtle dividers.
pub(super) fn card_group(
    cx: &App,
    caption: Option<&str>,
    rows: impl IntoIterator<Item = impl IntoElement>,
) -> Div {
    card_group_with_action(cx, caption, None, rows)
}

/// Bordered surface card with an optional header action button on the right.
pub(super) fn card_group_with_action(
    cx: &App,
    caption: Option<&str>,
    action: Option<AnyElement>,
    rows: impl IntoIterator<Item = impl IntoElement>,
) -> Div {
    let s = super::palette::surfaces(cx);
    let mut body = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .rounded(px(16.))
        .border_1()
        .border_color(s.hairline)
        .bg(s.card_bg)
        .shadow(s.card_shadow);
    for (ix, row) in rows.into_iter().enumerate() {
        if ix > 0 {
            body = body.child(div().mx(px(18.)).h(px(1.)).bg(s.divider));
        }
        body = body.child(div().w_full().min_w_0().px(px(18.)).py_0p5().child(row));
    }
    div()
        .flex()
        .flex_col()
        .gap_2()
        .w_full()
        .min_w_0()
        .children(group_heading(cx, caption, action))
        .child(body)
}

/// Visually dims a dependent row when its parent toggle is turned off.
pub(super) fn dim_when(disabled: bool, row: Div) -> Div {
    row.when(disabled, |d| d.opacity(0.45))
}

/// Wrapping is driven by available layout width, not a cached window size.
/// At narrow widths the control drops below its label instead of squeezing it.
///
/// Rows carry two optional annotations with different jobs: `hint` is
/// a static i18n key collapsed into the label's circled-? hover
/// tooltip; `description` is live state (model readiness, the cache
/// path, a factory keystroke) that must stay visible — hiding state
/// behind a hover removes information the row exists to show.
pub(super) fn card_row(
    cx: &App,
    label: impl Into<SharedString>,
    hint: Option<&'static str>,
    description: Option<String>,
    control: impl IntoElement,
) -> Div {
    form_row(cx, label, hint, description, control, true)
}

/// Switches and icon actions reserve only their actual width; fields use a
/// shared column. Reserving a field-sized slot for a switch squeezes prose.
pub(super) fn compact_row(
    cx: &App,
    label: impl Into<SharedString>,
    hint: Option<&'static str>,
    description: Option<String>,
    control: impl IntoElement,
) -> Div {
    form_row(cx, label, hint, description, control, false)
}

fn form_row(
    cx: &App,
    label: impl Into<SharedString>,
    hint: Option<&'static str>,
    description: Option<String>,
    control: impl IntoElement,
    field: bool,
) -> Div {
    let mut heading = div()
        .flex()
        .items_center()
        .gap_1()
        .text_sm()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().foreground)
        .child(label.into());
    if let Some(key) = hint {
        heading = heading.child(super::help_tooltip(key, cx));
    }
    let mut label = div()
        .flex()
        .flex_col()
        .gap_1()
        .flex_1()
        .flex_basis(rems(18.))
        .min_w(rems(10.))
        .child(heading);
    if let Some(description) = description {
        label = label.child(
            div()
                .text_xs()
                .line_height(relative(1.45))
                .text_color(cx.theme().muted_foreground)
                .child(description),
        );
    }
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_4()
        .py_3()
        .w_full()
        .min_w_0()
        .child(label)
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .when(field, |row| row.w_56())
                .max_w_full()
                .flex_shrink_0()
                .child(control),
        )
}

pub(super) fn page_body(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .items_center()
        .size_full()
        .min_w_0()
        .min_h_0()
        .overflow_y_scroll()
    // Inner padding belongs to the content column, not the scroll viewport.
}

/// Shared slider row control: themed horizontal rail + live formatted readout.
pub(super) fn slider_control(
    state: &Entity<gpui_kit::base::slider::SliderState>,
    readout: String,
    cx: &App,
) -> Div {
    slider_control_disabled(state, readout, false, cx)
}

/// Slider row control with explicit disabled state for dependent rows.
pub(super) fn slider_control_disabled(
    state: &Entity<gpui_kit::base::slider::SliderState>,
    readout: String,
    disabled: bool,
    cx: &App,
) -> Div {
    use gpui_kit::component::slider::Slider as ThemedSlider;
    let s = super::palette::surfaces(cx);
    div()
        .flex()
        .items_center()
        .justify_end()
        .gap_3()
        .w_full()
        .child(
            div()
                .w(rems(9.))
                .flex_shrink_0()
                .child(ThemedSlider::new(state).horizontal().disabled(disabled)),
        )
        .child(
            div()
                .min_w(rems(3.75))
                .px_2()
                .py_0p5()
                .rounded_full()
                .bg(s.well_bg)
                .border_1()
                .border_color(s.hairline)
                .text_center()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().muted_foreground)
                .child(readout),
        )
}

/// Format a byte count into a compact human-readable string (`0 B`, `420 KB`, `38.4 MB`).
pub(super) fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if bytes == 0 {
        "0 B".to_owned()
    } else if b < KB {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else {
        format!("{:.2} GB", b / GB)
    }
}

/// Bordered capsule action pill used across file/folder/cache rows.
pub(super) fn action_button(
    cx: &App,
    id: impl Into<SharedString>,
    label: String,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> gpui_kit::base::Button {
    let theme = cx.theme();
    let s = super::palette::surfaces(cx);
    gpui_kit::base::Button::new(id.into())
        .accessibility_label(label.clone())
        .styles(|st| st.disabled(|d| d.opacity(0.45)))
        .flex()
        .items_center()
        .h_8()
        .px_3p5()
        .flex_shrink_0()
        .rounded_full()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme.foreground)
        .bg(s.pill_bg)
        .border_1()
        .border_color(s.hairline)
        .hover(move |st| st.bg(s.pill_hover))
        .focus_visible(|st| st.border_color(theme.ring))
        .child(label)
        .on_click(on_click)
}

#[cfg(test)]
mod tests {
    use super::{card_row, settings_switch, switch_geometry};
    use gpui_kit::{
        Context, InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers,
        ParentElement, Render, Styled, TestAppContext, Window, div, px,
    };

    struct SwitchFixture {
        checked: bool,
        reduce_motion: bool,
        rem: f32,
    }

    impl Render for SwitchFixture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            window.set_rem_size(px(self.rem));
            let entity = cx.entity();
            settings_switch(
                self.reduce_motion,
                "feature",
                self.checked,
                "Feature".into(),
                window,
                cx,
            )
            .on_change(move |checked, _, _, cx| {
                entity.update(cx, |this, cx| {
                    this.checked = checked;
                    cx.notify();
                });
            })
        }
    }

    #[test]
    fn switch_edges_keep_equal_device_pixel_insets_at_fractional_scales() {
        for rem in [16., 18., 20., 24.] {
            for scale in [1., 1.25, 1.5, 1.75, 2.] {
                let geometry = switch_geometry(px(rem), scale);
                let height = f32::from(geometry.height) * scale;
                let thumb = f32::from(geometry.thumb) * scale;
                let inset = f32::from(geometry.inset) * scale;
                assert!((height - thumb - inset * 2.).abs() < 0.001);
                assert!((height - height.round()).abs() < 0.001);
                assert!((thumb - thumb.round()).abs() < 0.001);
                assert!((inset - inset.round()).abs() < 0.001);
            }
        }
    }

    #[gpui_kit::test]
    fn reduced_motion_moves_the_switch_in_one_frame(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_kit::component::init(cx);
        });
        let (view, cx) = cx.add_window_view(|_, _| SwitchFixture {
            checked: false,
            reduce_motion: true,
            rem: 16.,
        });
        let track = cx.debug_bounds("settings-switch-track").unwrap();
        let off = cx.debug_bounds("settings-switch-thumb").unwrap();
        cx.simulate_click(track.center(), Modifiers::default());
        cx.update(|window, cx| {
            assert!(view.read(cx).checked);
            window.draw(cx).clear(cx);
        });
        let on = cx.debug_bounds("settings-switch-thumb").unwrap();
        assert!(on.left() > off.left());
        assert_eq!(track.right() - on.right(), off.left() - track.left());
    }

    #[gpui_kit::test]
    fn switch_thumb_stays_centered_and_native_activation_updates_the_value(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_kit::component::init(cx);
        });
        let (view, cx) = cx.add_window_view(|_, _| SwitchFixture {
            checked: false,
            reduce_motion: false,
            rem: 16.,
        });
        for rem in [16., 20., 24.] {
            cx.update(|window, cx| {
                view.update(cx, |view, cx| {
                    view.rem = rem;
                    cx.notify();
                });
                window.draw(cx).clear(cx);
            });
            let track = cx
                .debug_bounds("settings-switch-track")
                .expect("switch track");
            let thumb = cx
                .debug_bounds("settings-switch-thumb")
                .expect("switch thumb");
            assert!(
                (thumb.top() - track.top() - (track.bottom() - thumb.bottom())).abs() < px(0.01)
            );
            cx.simulate_click(track.center(), Modifiers::default());
            cx.update(|window, cx| {
                assert!(view.read(cx).checked);
                window.draw(cx).clear(cx);
            });
            let keystroke = Keystroke::parse("space").expect("space key");
            cx.simulate_event(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            cx.simulate_event(KeyUpEvent { keystroke });
            cx.update(|window, cx| {
                assert!(!view.read(cx).checked);
                window.draw(cx).clear(cx);
            });
        }
    }

    struct FormFixture {
        width: f32,
        rem: f32,
    }

    impl Render for FormFixture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            window.set_rem_size(px(self.rem));
            div().w(px(self.width)).child(
                card_row(
                    cx,
                    "Language",
                    None,
                    Some("Choose the interface language".to_string()),
                    div().debug_selector(|| "control".into()).w_full().h_8(),
                )
                .debug_selector(|| "row".into()),
            )
        }
    }

    #[gpui_kit::test]
    fn form_controls_wrap_without_horizontal_overflow_at_larger_type(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_kit::component::init(cx);
        });
        let (view, cx) = cx.add_window_view(|_, _| FormFixture {
            width: 700.,
            rem: 16.,
        });
        cx.run_until_parked();
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        let wide_row = cx.debug_bounds("row").expect("form row should render");
        let wide_control = cx.debug_bounds("control").expect("control should render");
        for rem in [16., 20., 24.] {
            cx.update(|_, cx| {
                view.update(cx, |view, cx| {
                    view.width = 360.;
                    view.rem = rem;
                    cx.notify();
                })
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
            });
            let row = cx
                .debug_bounds("row")
                .expect("narrow form row should render");
            let control = cx
                .debug_bounds("control")
                .expect("narrow control should render");
            assert!(control.left() >= row.left());
            assert!(control.right() <= row.right());
            assert!(control.bottom() <= row.bottom());
            assert!(
                control.top() > wide_control.top(),
                "control must wrap below its label"
            );
            assert!(row.size.height > wide_row.size.height);
        }
    }
}
