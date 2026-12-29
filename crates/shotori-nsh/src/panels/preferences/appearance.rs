use super::*;

pub(super) fn gallery(e: &Editor, t: &load::ThemeFile, p: &SettingsSurfaces) -> impl IntoElement {
    let animate = e.motion_enabled();
    let mut list = view().gap(px(10.));
    let halves: &[Option<load::Half>] = if t.follow_system {
        &[Some(load::Half::Light), Some(load::Half::Dark)]
    } else {
        &[None]
    };
    for &half in halves {
        let selected = if let Some(h) = half {
            let key = match h {
                load::Half::Light => "settings.appearance.light_appearance",
                load::Half::Dark => "settings.appearance.dark_appearance",
            };
            list = list.child(text(tr(key)).text_sm().text_color(p.sidebar_text));
            t.half_base(h)
        } else {
            t.base.as_deref().unwrap_or("shotori-dark")
        };
        #[cfg(target_os = "macos")]
        let selected = if theme::native::unnamed(t, half) {
            "system"
        } else {
            selected
        };
        let selected = match selected {
            "shotori" | "auto" => "shotori-dark",
            v => v,
        };
        let mut choices = vec![
            ("shotori-light", tr("settings.appearance.shotori_light")),
            ("shotori-dark", tr("settings.appearance.shotori_dark")),
        ];
        #[cfg(target_os = "macos")]
        choices.insert(0, ("system", tr("settings.appearance.system_palette")));
        choices.extend(
            load::BUILT_INS
                .iter()
                .map(|it| (it.name, it.display.to_owned())),
        );
        // Cap at three columns inside the 840 pt page and wrap before
        // long palette names collide with the check mark.
        let mut row = view().flex_row().flex_wrap().gap(px(10.));
        for (name, display) in choices {
            let palette = match name {
                #[cfg(target_os = "macos")]
                "system" => Ok(theme::native::preview()),
                _ => load::built_in(name),
            };
            let Ok(t) = palette else {
                continue;
            };
            let active = name == selected;
            let editor = e.clone();
            let hover = p.pill_hover;
            let over = signal(false);
            let mut card = nsh_base::button()
                .accessibility_label(display.clone())
                .selected(active)
                .focus_visible({
                    let primary = p.primary;
                    move |s| s.outline(px(2.)).outline_color(primary)
                })
                .active(|s| s.opacity(0.72))
                .group()
                .flex_1()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .h(px(58.))
                .px_3()
                .rounded(px(14.))
                .border_1()
                .border_color(if active { p.primary } else { p.hairline })
                .bg(if active {
                    p.selected_card_bg
                } else {
                    p.card_bg
                })
                .hover(move |s| s.bg(hover))
                .when(animate, |b| {
                    b.transition_colors()
                        .duration(crate::capsule::HOVER_MS)
                        .ease_out()
                })
                .on_press(move || {
                    editor.theme(|file| {
                        let base = (name != "system").then(|| name.into());
                        if let Some(h) = half {
                            file.set_half_base(h, base)
                        } else {
                            file.base = base
                        }
                    })
                })
                .child(
                    view()
                        .when(animate, capsule::press_child)
                        .child(theme_preview(&t, p, over, animate)),
                )
                .child(text(display).text_color(p.sidebar_text).text_sm().flex_1());
            if active {
                card = card.child(
                    view()
                        .size(px(20.))
                        .bg(p.primary)
                        .rounded(px(10.))
                        .items_center()
                        .justify_center()
                        .child(icon("check", 14.)),
                )
            }
            row = row.child(
                view()
                    .flex_1()
                    .min_w(px(208.))
                    .on_mouse_enter(move |_: &MouseEvent| over.set(true))
                    .on_mouse_leave(move |_: &MouseEvent| over.set(false))
                    .child(card),
            );
        }
        list = list.child(row);
    }
    let mut custom = view().gap_3().p_4().rounded(px(16.)).bg(p.card_bg);
    for key in theme::ColorKey::ALL {
        let editor = e.clone();
        let reset = e.clone();
        custom = custom.child(
            view()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    text(key.label().into_owned())
                        .text_color(p.sidebar_text)
                        .text_sm()
                        .flex_1(),
                )
                .child(color_button(key.get(&theme::c()), move |s| {
                    editor.theme(|t| t.set_color(key, Some(s)))
                }))
                .child(
                    icon_button(
                        "rotate-ccw",
                        format!(
                            "{} · {}",
                            tr("settings.appearance.reset_colors"),
                            key.label()
                        ),
                    )
                    .on_press(move || reset.theme(|t| t.set_color(key, None))),
                ),
        );
    }
    let editor = e.clone();
    list.child(
        view()
            .flex_row()
            .items_center()
            .child(
                text(tr("settings.preferences.custom_colors"))
                    .text_color(p.muted)
                    .flex_1(),
            )
            .child(button(tr("settings.appearance.reset_colors"), move || {
                editor.theme(|t| {
                    for key in theme::ColorKey::ALL {
                        t.set_color(key, None)
                    }
                })
            })),
    )
    .child(custom)
}
fn theme_preview(
    t: &theme::Theme,
    p: &SettingsSurfaces,
    over: Signal<bool>,
    animate: bool,
) -> impl IntoElement {
    let line = |width, height, color| {
        view()
            .w(px(width))
            .h(px(height))
            .rounded(px(2.))
            .bg(rgba(color))
    };
    view()
        .w(px(48.))
        .h(px(36.))
        .rounded(px(7.))
        .overflow_hidden()
        .when(animate, |v| {
            v.transition_transform()
                .duration(crate::capsule::RESPONSE_MS)
                .ease_out()
                .scale(move || if over.get() { 1.07_f32 } else { 1_f32 })
        })
        .border_1()
        .border_color(p.hairline)
        .bg(rgba(t.toolbar_bg | 255))
        .flex_row()
        .child(
            view()
                .w(px(12.))
                .h_full()
                .bg(rgba(t.chip_bg | 255))
                .items_center()
                .justify_center()
                .gap(px(4.))
                .child(line(6., 3., t.accent))
                .child(line(6., 2., theme::alpha(t.toolbar_text, 100)))
                .child(line(6., 2., theme::alpha(t.toolbar_text, 100))),
        )
        .child(
            view()
                .flex_1()
                .pl(px(5.))
                .justify_center()
                .gap(px(4.))
                .child(line(16., 2.5, t.toolbar_text))
                .child(line(23., 2., theme::alpha(t.toolbar_text, 110)))
                .child(line(13., 5., t.accent)),
        )
}
