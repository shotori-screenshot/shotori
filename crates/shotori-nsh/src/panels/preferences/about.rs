use super::*;

fn action(
    p: &SettingsSurfaces,
    glyph: &str,
    key: &str,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    let label = tr(key);
    let hover = p.pill_hover;
    command(
        view()
            .flex_row()
            .items_center()
            .gap(px(6.))
            .child(icon(glyph, 14.))
            .child(
                text(label.clone())
                    .text_size(px(13.))
                    .text_color(p.sidebar_text),
            ),
    )
    .accessibility_label(label)
    .h(px(34.))
    .px(px(10.))
    .rounded(px(17.))
    .border_1()
    .border_color(p.hairline)
    .bg(p.card_bg)
    .hover(move |b| b.bg(hover))
    .on_press(run)
}

fn links(p: &SettingsSurfaces) -> impl IntoElement {
    let repo = env!("CARGO_PKG_REPOSITORY");
    let (site, docs) = about_links(env!("CARGO_PKG_HOMEPAGE"), &rust_i18n::locale());
    let mut row = view().flex_row().flex_wrap().justify_center().gap_2();
    let actions = [
        ("globe", "settings.about.website", site),
        ("external-link", "settings.about.docs", docs),
        ("code", "settings.about.repository", repo.to_owned()),
        (
            "message-square-text",
            "settings.about.issues",
            format!("{repo}/issues"),
        ),
    ];
    // Wrap by pairs to keep a lone action off the last line.
    for group in actions.chunks(2) {
        let mut pair = view().flex_row().flex_wrap().justify_center().gap_2();
        for (glyph, key, url) in group {
            let url = url.clone();
            pair = pair.child(action(p, glyph, key, move || {
                let result = nsh_core::element::open_url(url.clone());
                let url = url.clone();
                spawn(async move {
                    if !result.await {
                        open_error(url);
                    }
                });
            }));
        }
        row = row.child(pair);
    }
    row
}

pub(super) fn page(e: &Editor, p: &SettingsSurfaces, height: Signal<f32>) -> impl IntoElement {
    let logo = image(ImageSrc::svg_markup(include_str!(
        "../../../../../assets/app/shotori.svg"
    )))
    .size(px(96.));
    let title = view()
        .flex_row()
        .items_center()
        .gap_3()
        .child(
            text("Shotori")
                .text_size(px(28.))
                .font_weight(FontWeight::BOLD)
                .text_color(p.sidebar_text),
        )
        .child(
            view()
                .rounded(px(12.))
                .bg(p.selected_card_bg)
                .px_2()
                .py(px(3.))
                .child(
                    text(format!("v{}", env!("CARGO_PKG_VERSION")))
                        .text_color(p.primary)
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM),
                ),
        );
    let mut info = view()
        .w_full()
        .rounded(px(18.))
        .bg(p.card_bg)
        .border_1()
        .border_color(p.hairline)
        .p(px(20.))
        .gap(px(16.))
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(
                    text(tr("settings.about.tech_title"))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.sidebar_text),
                )
                .child(action(
                    p,
                    "copy",
                    "settings.about.copy_info",
                    advanced::copy_diagnostics(e),
                )),
        );
    for (glyph, key) in [
        ("panel-left", "settings.about.tech_ui"),
        ("scan-text", "settings.about.tech_ocr"),
        ("palette", "settings.about.tech_themes"),
    ] {
        info = info.child(
            view()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    view()
                        .size(px(30.))
                        .flex_shrink_0()
                        .items_center()
                        .justify_center()
                        .rounded(px(9.))
                        .bg(p.selected_card_bg)
                        .child(icon(glyph, 16.)),
                )
                .child(
                    text(tr(key))
                        .flex_1()
                        .text_size(px(13.))
                        .text_color(p.muted),
                ),
        );
    }
    view()
        .w_full()
        .max_w(px(528.))
        .min_h(move || px(height.get()))
        .py(px(32.))
        .items_center()
        .justify_center()
        .gap(px(22.))
        .child(
            view()
                .items_center()
                .gap_3()
                .child(logo)
                .child(title)
                .child(
                    text(tr("settings.about.tagline"))
                        .text_center()
                        .text_sm()
                        .text_color(p.muted),
                ),
        )
        .child(links(p))
        .child(info)
        .child(
            text(tr("settings.about.license"))
                .text_size(px(12.))
                .text_color(p.muted),
        )
}
fn about_links(homepage: &str, locale: &str) -> (String, String) {
    let base = homepage.trim_end_matches('/');
    if locale.to_ascii_lowercase().starts_with("zh") {
        (
            format!("{base}/zh-cn/"),
            format!("{base}/zh-cn/getting-started/installation/"),
        )
    } else {
        (
            base.to_string(),
            format!("{base}/getting-started/installation/"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_follow_the_language_with_or_without_a_trailing_slash() {
        for root in ["https://example.org/", "https://example.org"] {
            let (site, docs) = about_links(root, "zh-CN");
            assert_eq!(site, "https://example.org/zh-cn/");
            assert_eq!(
                docs,
                "https://example.org/zh-cn/getting-started/installation/"
            );
            let (site, docs) = about_links(root, "en");
            assert_eq!(site, "https://example.org");
            assert_eq!(docs, "https://example.org/getting-started/installation/");
        }
    }
}
