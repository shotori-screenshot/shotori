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

fn post(sender: &async_channel::Sender<Action>, a: Action) {
    if let Err(e) = sender.try_send(a) {
        eprintln!("[shotori] toolbar closed: {e}");
    }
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

impl Bar {
    pub fn render(&self) -> impl IntoElement {
        let t = theme::c();
        let mut root = view().absolute().left_0().top_0().w_full().h_full();
        let Some(sender) = &self.sender else {
            return root;
        };
        for (index, &[x, y, w, h]) in self.panels.iter().enumerate() {
            let mut panel = toolbar()
                .cursor(Cursor::Default)
                .absolute()
                .left(px(x))
                .top(px(y))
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
            for (cell, action) in self
                .cells
                .iter()
                .zip(&self.actions)
                .filter(|(c, _)| c.panel == index)
            {
                let outer = view()
                    .absolute()
                    .left(px(cell.x - x - 1.))
                    .top(px(cell.y - y - 1.))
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
                    Paint::Color(color) => button()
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
                            view()
                                .size(px(18.))
                                .rounded(px(9.))
                                .bg(rgba(*color))
                                .border_1()
                                .border_color(rgba(t.swatch_border)),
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
                        let b = button()
                            .accessibility_label(cell.hint.clone())
                            .selected(active)
                            .on_press(move || post(&tx, event.clone()))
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
