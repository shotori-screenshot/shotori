//! Keep the palette in the editor surface so the capture's exclusive grab
//! and the pin editor both deliver drags and keyboard input to its controls.
use super::render::{post, shadow};
use super::*;
use nsh_base::{
    ColorChannel, ColorPickerEvent, ColorSpace, button, color_area, color_eye_dropper, color_field,
    color_picker, color_slider, color_swatch, tab, tabs,
};
use ui::theme;
type Sender = async_channel::Sender<Action>;

impl Bar {
    pub(super) fn add_picker(&mut self, ix: usize, color: u32, screen: [f32; 2]) {
        let Some((cell, _)) = self
            .content
            .cells
            .iter()
            .zip(&self.content.actions)
            .find(|(_, a)| **a == Action::Edit(Edit::Swatch(ix)))
        else {
            return;
        };
        let [left, top] = self.origins[cell.panel];
        let w = (screen[0] - 8.).clamp(1., 268.);
        let h = (screen[1] - 8.).clamp(1., 280.);
        let x = (left + cell.x + cell.w / 2. - w / 2.).clamp(4., (screen[0] - w - 4.).max(4.));
        let below = top + self.content.sizes[cell.panel][1] + 6.;
        let above = self.origins.iter().map(|p| p[1]).fold(top, f32::min) - h - 6.;
        let y = if below + h + 4. <= screen[1] {
            below
        } else {
            above.max(4.)
        };
        self.content.picker = Some((ix, color));
        self.panel(x, y, w, h);
    }
}

fn grid(ix: usize, tx: Sender, w: f32, h: f32) -> impl IntoElement {
    let t = theme::c();
    let step = ((w - 24.) / 11.).min((h - 60.) / 10.).max(1.);
    let tile = |value: u32| {
        let tx = tx.clone();
        color_swatch()
            .color(Some(Hsla::from(rgba(value))))
            .size(px((step - 4.).max(1.)))
            .m(px(2.))
            .rounded(px(4.))
            .border_1()
            .border_color(rgba(t.swatch_border))
            .selected_style(move |s| {
                s.outline(px(1.))
                    .outline_offset(px(1.))
                    .outline_color(rgba(t.accent))
            })
            .hover(move |s| {
                s.outline(px(1.))
                    .outline_offset(px(1.))
                    .outline_color(rgba(t.toolbar_text))
            })
            .on_press(move |_: &Hsla| post(&tx, Action::Pick(ix, value)))
    };
    let mut featured = view().flex_row().mb_1();
    for value in annotation::defaults::DEFAULT_ANNOTATION_COLORS
        .into_iter()
        .chain([0x000000ff, 0x14b8a6ff, 0x9333eaff, 0xec4899ff])
    {
        featured = featured.child(tile(value));
    }
    let mut col = view().child(featured);
    for hue in [
        None,
        Some(0.),
        Some(26.),
        Some(47.),
        Some(144.),
        Some(188.),
        Some(217.),
        Some(270.),
        Some(330.),
    ] {
        let mut row = view().flex_row();
        for light in [0.1, 0.2, 0.3, 0.38, 0.45, 0.52, 0.61, 0.71, 0.81, 0.9, 0.96] {
            let c = hsla(
                hue.unwrap_or(24.) / 360.,
                if hue.is_some() { 0.84 } else { 0.05 },
                light,
                1.,
            );
            let value = Rgba::from(c).to_packed().0;
            row = row.child(tile(value));
        }
        col = col.child(row);
    }
    col
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Grid,
    Spectrum,
    Hsl,
}

fn custom(ix: usize, tx: Sender, w: f32, draft: Signal<Hsla>, mode: Mode) -> impl IntoElement {
    let t = theme::c();
    let width = px((w - 30.).max(1.));
    let mut channels = view().gap(px(6.));
    let sliders: &[_] = if mode == Mode::Spectrum {
        channels = channels.child(
            color_area()
                .w(width)
                .h(px(116.))
                .panel_style(|s| s.rounded(px(8.)))
                .thumb_style(|s| {
                    s.size(px(14.))
                        .rounded(px(7.))
                        .border_2()
                        .border_color(rgb(0xffffff))
                }),
        );
        &[ColorChannel::Hue]
    } else {
        &[
            ColorChannel::Hue,
            ColorChannel::Saturation,
            ColorChannel::Lightness,
        ]
    };
    for &channel in sliders {
        let space = if mode == Mode::Hsl {
            ColorSpace::Hsl
        } else {
            ColorSpace::Hsb
        };
        let slider = color_slider()
            .channel(channel)
            .color_space(space)
            .flex_1()
            .h(px(32.))
            .justify_center()
            .track_style(|s| s.h(px(14.)).rounded(px(7.)))
            .thumb_style(|s| {
                s.size(px(16.))
                    .rounded(px(8.))
                    .border_2()
                    .border_color(rgb(0xffffff))
            });
        let mut row = view()
            .flex_row()
            .w(width)
            .gap_3()
            .items_center()
            .child(slider);
        if mode == Mode::Hsl {
            row = row.child(
                color_field()
                    .channel(channel)
                    .color_space(space)
                    .w(px(50.))
                    .px_2()
                    .h(px(30.))
                    .rounded(px(6.))
                    .bg(rgba(t.capsule_hover()))
                    .text_color(rgba(t.toolbar_text)),
            );
        }
        channels = channels.child(row);
    }
    channels
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_2()
                .w(width)
                .mt_2()
                .child(
                    view()
                        .bg(move || Rgba::from(draft.get()))
                        .size(px(26.))
                        .rounded(px(13.))
                        .border_1()
                        .border_color(rgba(t.swatch_border)),
                )
                .child(
                    color_field()
                        .flex_1()
                        .h(px(32.))
                        .text_color(rgba(t.toolbar_text)),
                )
                .child(
                    button()
                        .px_3()
                        .h(px(32.))
                        .rounded(px(8.))
                        .justify_center()
                        .bg(rgba(t.accent))
                        .on_press(move || {
                            post(
                                &tx,
                                Action::Pick(ix, Rgba::from(draft.get()).to_packed().0 | 255),
                            )
                        })
                        .child(
                            text(i18n::t!("common.save").into_owned())
                                .text_color(rgba(t.capsule_on_accent())),
                        ),
                ),
        )
        .child(dynamic(move || {
            (mode == Mode::Hsl && nsh_core::element::can_pick_screen_color()).then(|| {
                let label = i18n::t!("common.pick_screen_color").into_owned();
                color_eye_dropper()
                    .accessibility_label(label.clone())
                    .py_1()
                    .child(text(label).text_sm().text_color(rgba(t.toolbar_text)))
                    .into_element()
            })
        }))
}

pub(super) fn view_picker(ix: usize, color: u32, tx: Sender, w: f32, h: f32) -> impl IntoElement {
    let t = theme::c();
    let mode = signal(Mode::Grid);
    let initial = Hsla::from(rgba(color));
    let draft = signal(initial);
    let animate = !reduce_motion() && !settings::current().capture().reduce_motion;
    let mut list = tabs()
        .orientation(Some(nsh_core::geometry::Axis::Horizontal))
        .flex_row()
        .w_full()
        .gap_1()
        .when(animate, |v| {
            v.indicator_style(move |s| {
                s.top_0()
                    .bottom_0()
                    .rounded(px(8.))
                    .bg(rgba(t.capsule_hover()))
            })
        });
    for (page, key) in [
        (Mode::Grid, "toolbar.color_grid"),
        (Mode::Spectrum, "toolbar.color_spectrum"),
        (Mode::Hsl, "toolbar.color_hsl"),
    ] {
        list = list.child(
            tab()
                .flex_1()
                .h(px(30.))
                .rounded(px(8.))
                .items_center()
                .justify_center()
                .selected(move || mode.get() == page)
                .when(!animate, |v| {
                    v.selected_style(move |s| s.bg(rgba(t.capsule_hover())))
                })
                .on_press(move || mode.set(page))
                .child(
                    text(i18n::t!(key).into_owned())
                        .text_sm()
                        .text_color(rgba(t.toolbar_text)),
                ),
        );
    }
    // A single picker keeps hue and uncommitted field edits across tab changes.
    color_picker()
        .default_value(initial)
        .on_change(move |event: &ColorPickerEvent| {
            if let ColorPickerEvent::Change(c, _) = event {
                draft.set(*c)
            }
        })
        .w(px(w))
        .h(px(h))
        .p_2()
        .gap_2()
        .items_center()
        .cursor(Cursor::Default)
        .rounded(px(14.))
        .bg(rgba(t.capsule_sheet_surface() | 255))
        .border_1()
        .border_color(rgba(t.capsule_border()))
        .shadow([shadow(4., 15., 0., 0x00000048)])
        .child(list)
        .child(dynamic(move || match mode.get() {
            Mode::Grid => grid(ix, tx.clone(), w, h).into_element(),
            page => custom(ix, tx.clone(), w, draft, page).into_element(),
        }))
}
