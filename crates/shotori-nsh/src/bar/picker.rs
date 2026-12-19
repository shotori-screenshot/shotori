//! Keep the palette in the editor surface so the capture's exclusive grab
//! and the pin editor both deliver drags and keyboard input to its controls.
use super::render::{post, shadow};
use super::*;
use nsh_base::{
    ColorChannel, ColorPickerEvent, ColorSpace, button, color_field, color_picker, color_slider,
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

fn grid(ix: usize, color: u32, tx: Sender, w: f32, h: f32) -> impl IntoElement {
    let t = theme::c();
    let step = ((w - 24.) / 11.).min((h - 60.) / 10.).max(1.);
    let tile = |value: u32| {
        let tx = tx.clone();
        button()
            .size(px(step))
            .items_center()
            .justify_center()
            .accessibility_label(format!("#{:06X}", value >> 8))
            .selected(value == color)
            .on_press(move || post(&tx, Action::Pick(ix, value)))
            .rounded(px(6.))
            .border_1()
            .border_color(rgba(if value == color { t.accent } else { 0 }))
            .hover(move |s| s.border_color(rgba(t.toolbar_text)))
            .child(
                view()
                    .size(px((step - 4.).max(1.)))
                    .rounded(px(4.))
                    .bg(rgba(value))
                    .border_1()
                    .border_color(rgba(t.swatch_border)),
            )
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

fn custom(ix: usize, color: u32, tx: Sender, w: f32) -> impl IntoElement {
    let t = theme::c();
    let initial = Hsla::from(rgba(color));
    let draft = signal(initial);
    let mut channels = view().gap(px(6.));
    for channel in [
        ColorChannel::Hue,
        ColorChannel::Saturation,
        ColorChannel::Lightness,
    ] {
        channels = channels.child(
            color_slider()
                .channel(channel)
                .color_space(ColorSpace::Hsl)
                .w(px((w - 30.).max(1.)))
                .h(px(32.))
                .justify_center()
                .track_style(|s| s.h(px(14.)).rounded(px(7.)))
                .thumb_style(|s| {
                    s.size(px(16.))
                        .rounded(px(8.))
                        .border_2()
                        .border_color(rgb(0xffffff))
                }),
        );
    }
    color_picker()
        .default_value(initial)
        .on_change(move |event: &ColorPickerEvent| {
            if let ColorPickerEvent::Change(c, _) = event {
                draft.set(*c)
            }
        })
        .on_change_end(move |event: &ColorPickerEvent| {
            if let ColorPickerEvent::ChangeEnd(c, _) = event {
                draft.set(*c)
            }
        })
        .child(channels)
        .child(
            view()
                .flex_row()
                .items_center()
                .mt_3()
                .gap_2()
                .child(
                    view()
                        .size(px(26.))
                        .rounded(px(13.))
                        .bg(move || draft.get()),
                )
                .child(
                    color_field()
                        .w(px(112.))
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
}

pub(super) fn view_picker(ix: usize, color: u32, tx: Sender, w: f32, h: f32) -> impl IntoElement {
    let t = theme::c();
    let hsl = signal(false);
    let mut tabs = view().flex_row().w_full().gap_1();
    for (mode, key) in [(false, "toolbar.color_grid"), (true, "toolbar.color_hsl")] {
        tabs = tabs.child(
            button()
                .flex_1()
                .h(px(30.))
                .rounded(px(8.))
                .items_center()
                .justify_center()
                .bg(move || {
                    rgba(if hsl.get() == mode {
                        t.capsule_hover()
                    } else {
                        0
                    })
                })
                .on_press(move || hsl.set(mode))
                .child(
                    text(i18n::t!(key).into_owned())
                        .text_sm()
                        .text_color(rgba(t.toolbar_text)),
                ),
        );
    }
    view()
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
        .child(tabs)
        .child(dynamic(move || {
            if hsl.get() {
                custom(ix, color, tx.clone(), w).into_element()
            } else {
                grid(ix, color, tx.clone(), w, h).into_element()
            }
        }))
}
