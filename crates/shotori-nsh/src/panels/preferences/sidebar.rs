use super::*;

fn toggle(editor: &Editor, collapsed: Signal<bool>, progress: Signal<f32>) {
    let next = !collapsed.get_untracked();
    editor.set("sidebar_collapsed", next);
    if !editor.status.get_untracked().is_empty() {
        return;
    }
    collapsed.set(next);
    let end = if next { 0. } else { 1. };
    if !editor.motion_enabled() {
        progress.set(end);
        return;
    }
    // Use the current width on reversal. Real layout keeps the toggle and
    // content hit regions aligned with each displayed frame.
    let start = progress.get_untracked();
    spawn(async move {
        let begin = next_frame().await;
        while collapsed.get_untracked() == next {
            let now = next_frame().await;
            if collapsed.get_untracked() != next {
                break;
            }
            let t = (now.saturating_duration_since(begin).as_secs_f32() / 0.18).min(1.);
            progress.set(end + (start - end) * (1. - t).powi(3));
            if t >= 1. {
                break;
            }
        }
    });
}

pub(super) fn navigation(
    e: Editor,
    current: Signal<usize>,
    query: Signal<String>,
    sections: [(&'static str, SettingsPage); 9],
) -> impl IntoElement {
    let revision = e.revision;
    dynamic(move || {
        revision.get();
        let p = surfaces();
        let collapsed = toml::from_str::<toml::Table>(&e.doc.borrow().sections[0])
            .ok()
            .and_then(|v| v.get("sidebar_collapsed")?.as_bool())
            .unwrap_or(false);
        let editor = e.clone();
        let target = signal(collapsed);
        let progress = signal(if collapsed { 0_f32 } else { 1. });
        let visible = nsh_core::element::computed(move || progress.get() > 0.);
        let fade = move || ((progress.get() - 0.35) / 0.65).clamp(0., 1.);
        let brand = view()
            .h(px(36.))
            .flex_row()
            .items_center()
            .mb(px(4.))
            .child(
                view().flex_1().overflow_hidden().child(
                    view()
                        .w(px(164.))
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .opacity(fade)
                        .child(
                            image(ImageSrc::svg_markup(include_str!(
                                "../../../../../assets/app/shotori.svg"
                            )))
                            .size(px(20.)),
                        )
                        .child(
                            text("Shotori")
                                .text_color(p.sidebar_text)
                                .font_weight(FontWeight::SEMIBOLD),
                        ),
                ),
            );
        let nav = view()
            .w(move || px(60. + 172. * progress.get()))
            .flex_shrink_0()
            .bg(p.sidebar_bg)
            .when(cfg!(target_os = "macos"), |s| {
                let mut backdrop = nsh_core::MacOsBackdrop::default();
                backdrop.material = nsh_core::MacOsBackdropMaterial::Sidebar;
                s.macos_backdrop(Some(backdrop))
                    .bg(p.sidebar_bg.opacity(0.58))
            })
            .shadow(p.card_shadow.clone())
            .rounded(px(18.))
            .border_1()
            .border_color(p.hairline)
            .p(px(11.))
            .child(
                brand.child(
                    nsh_base::button()
                        .size(px(34.))
                        .items_center()
                        .justify_center()
                        .child(icon("panel-left", 16.))
                        .on_press(move || toggle(&editor, target, progress)),
                ),
            );
        let nav = nav.child(
            view()
                .h(move || px(40. * progress.get()))
                .overflow_hidden()
                .opacity(fade)
                .child(dynamic(move || {
                    visible.get().then(|| {
                        view()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .w(px(208.))
                            .h(px(28.))
                            .flex_shrink_0()
                            .rounded(px(9.))
                            .bg(p.well_bg)
                            .child(icon("search", 14.))
                            .child(
                                input()
                                    .flex_1()
                                    .h(px(28.))
                                    .text_color(p.sidebar_text)
                                    .placeholder(tr("settings.preferences.search"))
                                    .default_value(query.get_untracked())
                                    .on_change(move |s: &str| query.set(s.to_owned())),
                            )
                    })
                })),
        );
        let names = [
            "palette",
            "scan",
            "pencil",
            "save",
            "bell",
            "keyboard",
            "scan-text",
            "sliders-horizontal",
            "info",
        ];
        let side = p.clone();
        nav.child(dynamic(move || {
            let mut rows = view().flex_1().gap(px(4.));
            let q = query.get();
            let i = current.get();
            for (j, (key, _)) in sections.iter().enumerate() {
                if !q.is_empty()
                    && !i18n::search_matches(&[key], &q)
                    && !GROUPS.iter().any(|g| {
                        g.page == j
                            && g.rows
                                .iter()
                                .any(|(_, k, _)| i18n::search_matches(&[k], &q))
                    })
                {
                    continue;
                }
                if j == 8 {
                    rows = rows.child(view().flex_1())
                }
                let hover = side.pill_hover;
                let mut b = nsh_base::button()
                    .h(px(36.))
                    .rounded(px(10.))
                    .px(px(9.))
                    .gap(px(10.))
                    .flex_row()
                    .items_center()
                    .hover(move |s| s.bg(hover))
                    .on_press(move || current.set(j))
                    .child(
                        view()
                            .size(px(16.))
                            .flex_shrink_0()
                            .child(icon(names[j], 16.)),
                    );
                if j == i {
                    b = b
                        .bg(side.selected_card_bg)
                        .border_1()
                        .border_color(side.primary.opacity(0.45));
                }
                b = b.overflow_hidden().child(
                    text(tr(key))
                        .whitespace_nowrap()
                        .flex_shrink_0()
                        .text_sm()
                        .text_color(side.sidebar_text)
                        .opacity(fade),
                );
                rows = rows.child(b);
            }
            rows
        }))
    })
}
