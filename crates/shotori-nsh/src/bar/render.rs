//! The original floating controls styled on the NSH base primitives.
use super::*;
use nsh_base::{SliderValue, button, slider, toolbar, toolbar_separator};
use ui::theme;

pub(crate) fn shadow(y: f32, blur: f32, spread: f32, color: u32) -> BoxShadow {
    BoxShadow {
        offset_y: Points(y),
        blur: Points(blur),
        spread: Points(spread),
        color: rgba(color).into(),
        ..Default::default()
    }
}

pub(super) fn post(sender: &async_channel::Sender<Action>, a: Action) {
    if let Err(e) = sender.try_send(a) {
        eprintln!("[shotori] toolbar closed: {e}");
    }
}

use nsh_core::element::desktop::{MenuItem, popup_menu};

fn font_menu(current: &Option<String>, sender: &async_channel::Sender<Action>) -> Vec<MenuItem> {
    let names = annotation::text::families();
    std::iter::once(None)
        .chain(names.iter().map(Some))
        .map(|name| {
            let label = name
                .cloned()
                .unwrap_or_else(|| i18n::t!("toolbar.text_font_default").into_owned());
            let tx = sender.clone();
            let selected = current.as_ref() == name;
            let font = name.cloned();
            MenuItem::new(label)
                .checked(selected)
                .on_select(move || post(&tx, Action::Edit(options::Edit::Font(font.clone()))))
        })
        .collect()
}

fn menu_entries(items: &[Item], sender: &async_channel::Sender<Action>) -> Vec<MenuItem> {
    let mut entries = Vec::new();
    let mut separate = false;
    for item in items {
        if item.paint == Paint::Separator {
            separate = !entries.is_empty();
            continue;
        }
        if separate {
            entries.push(MenuItem::separator());
            separate = false;
        }
        let label = match &item.paint {
            Paint::Label(s) if item.hint.is_empty() => s,
            _ => &item.hint,
        };
        let mut entry = match &item.action {
            Action::Menu(_) => MenuItem::submenu(label, menu_entries(&item.options, sender)),
            Action::Fonts(current) => MenuItem::submenu(label, font_menu(current, sender)),
            action => {
                let tx = sender.clone();
                let action = action.clone();
                let entry = MenuItem::new(label).on_select(move || post(&tx, action.clone()));
                if item.active || matches!(item.paint, Paint::Label(_)) {
                    entry.checked(item.active)
                } else {
                    entry
                }
            }
        };
        let icon = match &item.paint {
            Paint::Svg(svg) if !svg.is_empty() => Some(*svg),
            Paint::Custom(svg) => Some(svg.as_ref()),
            _ => None,
        };
        if let Some(svg) = icon {
            entry = entry.icon(ImageSrc::svg_markup(svg));
        }
        entries.push(entry);
    }
    entries
}

// A selection can rebuild the toolbar and cancel its task before the OS
// sends the close notification. Always return input to the editor.
struct MenuGuard(async_channel::Sender<Action>);

impl Drop for MenuGuard {
    fn drop(&mut self) {
        if !self.0.is_closed() {
            post(&self.0, Action::NativeMenu(false));
        }
    }
}

fn press(sender: &async_channel::Sender<Action>, action: &Action, options: &[Item]) {
    let menu = match action {
        Action::Fonts(current) => font_menu(current, sender),
        Action::Menu(_) if !options.is_empty() => menu_entries(options, sender),
        _ => return post(sender, action.clone()),
    };
    post(sender, Action::NativeMenu(true));
    let guard = MenuGuard(sender.clone());
    let closed = popup_menu(menu);
    spawn(async move {
        closed.await;
        drop(guard);
    });
}

fn size_control(
    param: Param,
    value: f32,
    min: f32,
    max: f32,
    hint: String,
    sender: async_channel::Sender<Action>,
) -> impl IntoElement {
    const TRACK_W: f32 = 108.;
    const THUMB_SIZE: f32 = 14.;
    let t = theme::c();
    let thumb_fill = if t.is_dark() { 0xDBDDE4FF } else { 0xFAFBFDFF };
    let thumb_border = if t.is_dark() { 0x0000002E } else { 0x00000020 };
    let display = signal(value);
    let change = sender.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .child(
            slider()
                .min(min as f64)
                .max(max as f64)
                .step(1.)
                .default_value(SliderValue::Single(value as f64))
                .accessibility_label(hint)
                .track_style(|s| s.w(px(TRACK_W)).h(px(20.)).justify_center())
                .indicator_style(move |s| {
                    s.h(px(4.))
                        .rounded(px(2.))
                        .bg(rgba(theme::alpha(t.toolbar_border, 0x99)))
                })
                .range_style(move |s| s.bg(rgba(t.accent)).rounded(px(2.)))
                .thumb_style(move |s| {
                    s.size(px(THUMB_SIZE))
                        .rounded(px(7.))
                        .bg(rgba(thumb_fill))
                        .border_1()
                        .border_color(rgba(thumb_border))
                        .shadow([shadow(1., 2., 0., 0x0000002B)])
                })
                .on_change(move |v: &SliderValue| {
                    display.set(v.start() as f32);
                    post(&change, Action::Value(param, v.start() as f32, false));
                })
                .on_change_end(move |v: &SliderValue| {
                    post(&sender, Action::Value(param, v.start() as f32, true))
                }),
        )
        .child(
            text(move || format!("{:.0}", display.get()))
                .text_size(px(12.))
                .text_color(rgba(t.toolbar_text)),
        )
}

// Remounting image nodes on every motion can outrun GTK's deferred SVG
// loads. Each row clamps independently, so bind its own origin to layout.
#[derive(Clone, Copy)]
pub(crate) struct Mounted {
    origins: Signal<Vec<[f32; 2]>>,
    content: Signal<Option<Content>>,
}

impl Mounted {
    pub(crate) fn new() -> Self {
        Self {
            origins: signal(Vec::new()),
            content: signal(None),
        }
    }

    pub(crate) fn update(self, bar: Option<Bar>) {
        let content = bar.map(|bar| {
            self.origins.set(bar.origins);
            bar.content
        });
        self.content.set(content);
    }

    pub(crate) fn view(self) -> impl IntoElement {
        dynamic(move || {
            self.content
                .get()
                .map(|c| c.render(self.origins).into_element())
        })
    }
}

impl Content {
    fn render(&self, origins: Signal<Vec<[f32; 2]>>) -> impl IntoElement {
        let t = theme::c();
        let mut root = view().absolute().left_0().top_0().w_full().h_full();
        let Some(sender) = &self.sender else {
            return root;
        };
        for (index, &[w, h]) in self.sizes.iter().enumerate() {
            let origin = move || origins.with(|rows| rows.get(index).copied().unwrap_or_default());
            if index + 1 == self.sizes.len()
                && let Some((ix, color)) = self.picker
            {
                root = root.child(
                    view()
                        .child(picker::view_picker(ix, color, sender.clone(), w, h))
                        .absolute()
                        .left(move || px(origin()[0]))
                        .top(move || px(origin()[1])),
                );
                continue;
            }
            let panel = toolbar()
                .cursor(Cursor::Default)
                .absolute()
                .left(move || px(origin()[0]))
                .top(move || px(origin()[1]))
                .w(px(w))
                .h(px(h))
                .rounded(px(14.))
                .bg(rgba(t.capsule_surface()))
                .border_1()
                .border_color(rgba(t.capsule_border()))
                .shadow([
                    shadow(1.5, 3., 0., 0x00000022),
                    shadow(6., 10., -2., 0x00000036),
                ]);
            let mut panel = panel.when(cfg!(target_os = "macos"), |s| {
                let native = theme::native_material();
                s.when(native, |v| v.border_color(rgba(0)).shadow_none())
                    .bg(rgba(t.capsule_surface()).opacity(if native { 0.10 } else { 0.72 }))
                    .backdrop_blur(px(14.))
                    .glass_effect(nsh_core::GlassEffect::Regular)
            });
            for (cell, action) in self
                .cells
                .iter()
                .zip(&self.actions)
                .filter(|(c, _)| c.panel == index)
            {
                let outer = view()
                    .absolute()
                    .left(px(cell.x - 1.))
                    .top(px(cell.y - 1.))
                    .w(px(cell.w))
                    .h(px(BTN_SIZE))
                    .items_center()
                    .justify_center();
                let tx = sender.clone();
                let event = action.clone();
                let active = cell.active;
                let tint = if active {
                    t.capsule_on_accent()
                } else {
                    t.toolbar_text
                };
                let child = match &cell.paint {
                    Paint::Separator => toolbar_separator()
                        .w(px(1.))
                        .h(px(20.))
                        .rounded(px(1.))
                        .bg(rgba(t.capsule_border()))
                        .into_element(),
                    Paint::Grip => view()
                        .cursor(Cursor::Grab)
                        .w(px(3.5))
                        .h(px(16.))
                        .rounded(px(2.))
                        .bg(rgba(theme::alpha(t.toolbar_text, 0x3D)))
                        .into_element(),
                    Paint::Slider(v, _) => {
                        let Action::Slider(p, min, max) = *action else {
                            continue;
                        };
                        size_control(p, *v, min, max, cell.hint.clone(), tx).into_element()
                    }
                    // ColorSwatch alone has no hit slop. Keep the full button
                    // target and let its non-interactive preview show the color.
                    Paint::Color(color) => nsh_base::color_picker()
                        .default_value(Hsla::from(rgba(*color)))
                        .child(
                            button()
                                .accessibility_label(cell.hint.clone())
                                .selected(active)
                                .on_press(move || post(&tx, event.clone()))
                                .size(px(28.))
                                .rounded(px(14.))
                                .items_center()
                                .justify_center()
                                .border_2()
                                .border_color(rgba(if active { t.accent } else { 0 }))
                                .hover(move |s| {
                                    s.border_color(rgba(if active {
                                        t.accent
                                    } else {
                                        theme::alpha(t.toolbar_text, 0x66)
                                    }))
                                })
                                .child(
                                    view().pointer_events(PointerEvents::None).child(
                                        nsh_base::color_swatch()
                                            .size(px(18.))
                                            .rounded(px(9.))
                                            .border_1()
                                            .border_color(rgba(t.swatch_border)),
                                    ),
                                ),
                        )
                        .into_element(),
                    paint => {
                        let svg_icon = |svg: &str| {
                            image(ImageSrc::svg_markup(
                                &svg.replace("currentColor", &format!("#{:06x}", tint >> 8)),
                            ))
                            .size(px(18.))
                            .into_element()
                        };
                        let content = match paint {
                            Paint::Svg(svg) => svg_icon(svg),
                            Paint::Custom(svg) => svg_icon(svg),
                            Paint::Label(label) => text(label.clone())
                                .text_size(px(12.))
                                .text_color(rgba(tint))
                                .into_element(),
                            _ => continue,
                        };
                        let options = cell.options.clone();
                        let b = button()
                            .accessibility_label(cell.hint.clone())
                            .selected(active)
                            .on_press(move || press(&tx, &event, &options))
                            .w_full()
                            .h_full()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .bg(rgba(if active { t.accent } else { 0 }))
                            .hover(move |s| {
                                s.bg(rgba(if active { t.accent } else { t.capsule_hover() }))
                            })
                            .child(content);
                        if cell.hint.is_empty() {
                            b.into_element()
                        } else {
                            b.tooltip(
                                view()
                                    .px(px(9.))
                                    .py(px(4.))
                                    .rounded(px(7.))
                                    .bg(rgba(t.capsule_sheet_surface()))
                                    .border_1()
                                    .border_color(rgba(t.capsule_border()))
                                    .shadow([shadow(3., 10., 0., 0x00000038)])
                                    .child(
                                        text(cell.hint.clone())
                                            .text_size(px(11.5))
                                            .text_color(rgba(t.toolbar_text)),
                                    ),
                            )
                            .into_element()
                        }
                    }
                };
                panel = panel.child(outer.child(child));
            }
            root = root.child(panel);
        }
        root
    }
}
