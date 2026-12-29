use super::*;

const ISLAND_INSET: f32 = 12.;
const ISLAND_RADIUS: f32 = 18.;
const PADDING: f32 = 11.;
const EXPANDED_WIDTH: f32 = 232.;
/// The collapsed rail keeps the original 60-point content box. macOS widens
/// it by 24 points so all three native traffic lights, shifted into the
/// floating card, clear its rounded corner and right edge.
#[cfg(target_os = "macos")]
const COLLAPSED_WIDTH: f32 = 84.;
#[cfg(not(target_os = "macos"))]
const COLLAPSED_WIDTH: f32 = 60.;

/// Where AppKit's traffic lights sit in window coordinates. Each button is
/// a 14-point square with 23-point spacing. The first starts one sidebar
/// inset in from the card's left edge and the row centers in the header, so
/// the card's rounded corner never crosses a button.
#[cfg(target_os = "macos")]
pub(super) fn controls_offset() -> (f32, f32) {
    const BUTTON: f32 = 14.;
    (
        ISLAND_INSET + 12.,
        (crate::panels::HEADER_HEIGHT - BUTTON) / 2.,
    )
}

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
            let t = (now.saturating_duration_since(begin).as_secs_f32() * 1000.
                / crate::capsule::SIDEBAR_MS)
                .min(1.);
            progress.set(end + (start - end) * (1. - t).powi(3));
            if t >= 1. {
                break;
            }
        }
    });
}

fn matches_page(index: usize, query: &str) -> bool {
    i18n::search_matches(&[TABS[index].1], query)
        || (index == PAGE_APPEARANCE
            && i18n::search_matches(
                &[
                    "settings.appearance.base_palette",
                    "settings.preferences.custom_colors",
                ],
                query,
            ))
        || GROUPS.iter().any(|g| {
            g.page == index
                && (i18n::search_matches(&[g.heading], query)
                    || g.rows
                        .iter()
                        .any(|&(_, key, _)| i18n::search_matches(&[key], query)))
        })
}

pub(super) fn navigation(
    e: Editor,
    current: Signal<usize>,
    query: Signal<String>,
) -> impl IntoElement {
    let revision = e.revision;
    dynamic(move || {
        revision.get();
        let animate_controls = e.motion_enabled();
        nsh_core::element::provide_context(PanelMotion(animate_controls));
        let p = surfaces();
        let collapsed = toml::from_str::<toml::Table>(&e.doc.borrow().sections[PAGE_GENERAL])
            .ok()
            .and_then(|v| v.get("sidebar_collapsed")?.as_bool())
            .unwrap_or(false);
        let editor = e.clone();
        let target = signal(collapsed);
        let progress = signal(if collapsed { 0_f32 } else { 1. });
        let visible = nsh_core::element::computed(move || progress.get() > 0.);
        let fade = move || ((progress.get() - 0.35) / 0.65).clamp(0., 1.);
        let brand = view()
            .window_drag(true)
            .h(px(HEADER_HEIGHT - 24.))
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
            .w(move || px(COLLAPSED_WIDTH + (EXPANDED_WIDTH - COLLAPSED_WIDTH) * progress.get()))
            .flex_shrink_0()
            .bg(p.sidebar_bg)
            .when(cfg!(target_os = "macos"), |s| {
                let mut backdrop = nsh_core::MacOsBackdrop::default();
                backdrop.material = nsh_core::MacOsBackdropMaterial::Sidebar;
                let tint = if theme::native_material() { 0.10 } else { 0.58 };
                s.macos_backdrop(Some(backdrop))
                    .bg(p.sidebar_bg.opacity(tint))
            })
            .ml(px(ISLAND_INSET))
            .my(px(ISLAND_INSET))
            .shadow(p.card_shadow.clone())
            .rounded(px(ISLAND_RADIUS))
            .border_1()
            .border_color(p.hairline)
            // Keep the collapsed content box centered as the card widens for
            // the macOS traffic lights, easing back to the normal gutter.
            .px(move || px(PADDING + (COLLAPSED_WIDTH - 60.) * 0.5 * (1. - progress.get())))
            .pb(px(PADDING))
            .pt(|| {
                let area = nsh_core::element::desktop::title_bar();
                // The outer margin already contributes to title-bar clearance.
                px(if area.left.0 > 0. {
                    (area.top.0 - ISLAND_INSET).max(0.)
                } else {
                    0.
                })
            })
            .child(
                brand.child(
                    icon_button("panel-left", tr("settings.preferences.toggle_sidebar"))
                        .expanded(move || Some(!target.get()))
                        .size(px(34.))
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
                                    .label(tr("settings.preferences.search"))
                                    .placeholder(tr("settings.preferences.search"))
                                    .default_value(query.get_untracked())
                                    .on_change(move |s: &str| query.set(s.to_owned())),
                            )
                    })
                })),
        );
        let side = p.clone();
        let editor = e.clone();
        nav.child(dynamic(move || {
            let q = query.get();
            // Keep one indicator below every button. A shared-element overlay
            // would cover labels on the way to a distant row.
            let positions = signal([None::<f32>; TAB_COUNT]);
            let selected = move || positions.get()[current.get()];
            let animate = signal(false);
            let indicator = view()
                .absolute()
                .left_0()
                .top_0()
                .w_full()
                .h(px(36.))
                .rounded(px(10.))
                .bg(side.selected_card_bg)
                .border_1()
                .border_color(side.primary.opacity(0.45))
                .opacity(move || if selected().is_some() { 1_f32 } else { 0. })
                .translate_y(move || px(selected().unwrap_or_default()))
                .transition_transform()
                .duration(move || {
                    if animate.get() {
                        crate::capsule::NAVIGATION_MS
                    } else {
                        0.
                    }
                })
                .ease_out();
            let mut rows = view().flex_1().gap(px(4.)).child(indicator);
            for (j, &(_, key, glyph)) in TABS.iter().enumerate() {
                if !q.is_empty() && !matches_page(j, &q) {
                    continue;
                }
                if j == PAGE_ABOUT {
                    rows = rows.child(view().flex_1())
                }
                let hover = side.pill_hover;
                let owner = editor.clone();
                let b = nsh_base::button()
                    .selected(move || current.get() == j)
                    .accessibility_label(tr(key))
                    .group()
                    .active(|s| s.opacity(0.72))
                    .focus_visible(move |s| s.outline(px(2.)).outline_color(side.primary))
                    .when(animate_controls, |b| {
                        b.transition_colors().duration(capsule::HOVER_MS).ease_out()
                    })
                    .h(px(36.))
                    .rounded(px(10.))
                    .px(px(10.))
                    .gap(px(10.))
                    .flex_row()
                    .items_center()
                    .hover(move |s| {
                        s.bg(move || {
                            if current.get() == j {
                                hover.opacity(0.)
                            } else {
                                hover
                            }
                        })
                    })
                    .on_layout(move |frame: &Bounds<Points>| {
                        let y = Some(frame.origin.y.0);
                        if positions.get_untracked()[j] != y {
                            // The bottom row must follow resizing without a second easing.
                            animate.set(false);
                            positions.update(|ys| ys[j] = y);
                        }
                    })
                    .on_press(move || {
                        let from = current.get_untracked();
                        if from != j {
                            animate.set(
                                positions.get_untracked()[from].is_some() && owner.motion_enabled(),
                            );
                            current.set(j);
                        }
                    })
                    .child(
                        view()
                            .size(px(16.))
                            .flex_shrink_0()
                            .when(animate_controls, capsule::press_child)
                            .child(icon(glyph, 16.)),
                    );
                let b = b.overflow_hidden().child(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn traffic_lights_clear_the_floating_card_corner() {
        // AppKit's standard button frames: 14-point squares spaced 23 points.
        const BUTTON: f32 = 14.;
        const SPACING: f32 = 23.;
        let (x, y) = controls_offset();
        let card_right = ISLAND_INSET + COLLAPSED_WIDTH;
        let lights_right = x + 2. * SPACING + BUTTON;
        assert_eq!(x - ISLAND_INSET, 12.);
        assert_eq!(card_right - lights_right, 12.);
        assert_eq!(y + BUTTON / 2., HEADER_HEIGHT / 2.);
        // The first button's top-left corner must sit inside the rounded
        // corner arc centered at (inset + radius, inset + radius).
        let corner = ISLAND_INSET + ISLAND_RADIUS;
        let distance = (corner - x).hypot(corner - y);
        assert!(
            distance <= ISLAND_RADIUS,
            "traffic light overlaps card corner: {distance} > {ISLAND_RADIUS}"
        );
    }

    #[test]
    fn search_routes_language_startup_and_palette_to_their_pages() {
        for query in ["language", "开机启动", "reduce motion"] {
            assert!(matches_page(PAGE_GENERAL, query));
            assert!(!matches_page(PAGE_APPEARANCE, query));
        }
        for query in ["配色", "palette", "跟随系统外观"] {
            assert!(matches_page(PAGE_APPEARANCE, query));
            assert!(!matches_page(PAGE_GENERAL, query));
        }
    }
}
