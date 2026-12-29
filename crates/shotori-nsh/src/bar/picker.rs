//! Keep the palette in the editor surface so the capture's exclusive grab
//! and the pin editor both deliver drags and keyboard input to its controls.
use super::render::{marker, post};
use super::*;
use crate::capsule;
use nsh_base::{
    ColorChannel, ColorPickerEvent, ColorSpace, color_area, color_eye_dropper, color_field,
    color_picker, color_slider, color_swatch, tab, tabs,
};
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
        let below = top + self.content.sizes[cell.panel][1] + ROW_GAP;
        let above = self.origins.iter().map(|p| p[1]).fold(top, f32::min) - h - ROW_GAP;
        let y = if below + h + 4. <= screen[1] {
            below
        } else {
            above.max(4.)
        };
        self.content.picker = Some((ix, color));
        self.panel(x, y, w, h);
    }
}

fn grid(ix: usize, tx: Sender, w: f32, h: f32, current: Hsla) -> impl IntoElement {
    let animate = capsule::enabled();
    let selected = Rgba::from(current).to_packed().0;
    let t = crate::appearance::current();
    let step = ((w - 24.) / 11.).min((h - 60.) / 10.).max(1.);
    let tile = |value: u32| {
        let tx = tx.clone();
        // Presets commit and close on release. Keep the border on the
        // target while only the color inside responds to pressure.
        let sample = view()
            .size(px((step - 4.).max(1.)))
            .rounded(px(4.))
            .bg(rgba(value))
            .border_1()
            .border_color(rgba(t.swatch_border));
        capsule::pressable(animate, sample)
            .accessibility_label(format!("#{:06X}", value >> 8))
            .selected(value == selected)
            .size(px(step))
            .rounded(px(6.))
            .border_1()
            .border_color(rgba(0))
            .hover(move |s| s.border_color(rgba(t.toolbar_text)))
            .selected_style(move |s| s.border_color(rgba(t.accent)))
            .on_press(move || post(&tx, Action::Pick(ix, value)))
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
    let t = crate::appearance::current();
    let width = px((w - 30.).max(1.));
    let animate = capsule::enabled();
    let label = i18n::t!("common.save").into_owned();
    let style = capsule::ButtonStyle::Solid { selected: false };
    let save = capsule::button(
        label.clone(),
        style,
        text(label)
            .text_size(px(capsule::LABEL))
            .text_color(rgba(style.ink())),
    )
    .px_3()
    .h(px(BTN_SIZE))
    .on_press(move || {
        post(
            &tx,
            Action::Pick(ix, Rgba::from(draft.get()).to_packed().0 | 255),
        )
    });
    let field = || {
        color_field()
            .px_2()
            .h(px(BTN_SIZE))
            .rounded(px(capsule::CONTROL_RADIUS))
            .bg(rgba(t.capsule_hover()))
            .text_size(px(capsule::LABEL))
            .text_color(rgba(t.toolbar_text))
    };
    let mut channels = view().gap(px(6.));
    let sliders: &[_] = if mode == Mode::Spectrum {
        channels = channels.child(
            color_area()
                .w(width)
                .h(px(116.))
                .panel_style(|s| s.rounded(px(capsule::CONTROL_RADIUS)))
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
            .h(px(BTN_SIZE))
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
            row = row.child(field().channel(channel).color_space(space).w(px(50.)));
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
                    color_swatch()
                        .size(px(26.))
                        .rounded(px(13.))
                        .border_1()
                        .border_color(rgba(t.swatch_border)),
                )
                .child(field().flex_1())
                .child(save),
        )
        .child(dynamic(move || {
            (mode == Mode::Hsl && nsh_core::element::can_pick_screen_color()).then(|| {
                let label = i18n::t!("common.pick_screen_color").into_owned();
                color_eye_dropper()
                    .accessibility_label(label.clone())
                    .group()
                    .w(width)
                    .h(px(BTN_SIZE))
                    .rounded(px(capsule::CONTROL_RADIUS))
                    .items_center()
                    .justify_center()
                    .when(animate, |v| {
                        v.transition_colors().duration(capsule::HOVER_MS).ease_out()
                    })
                    .hover(move |s| s.bg(rgba(t.capsule_hover())))
                    .active(|s| s.opacity(0.72))
                    .child(press_label(label, animate))
                    .into_element()
            })
        }))
}

fn press_label(label: String, animate: bool) -> impl IntoElement {
    view()
        .pointer_events(PointerEvents::None)
        .when(animate, capsule::press_child)
        .child(
            text(label)
                .text_size(px(capsule::LABEL))
                .text_color(rgba(crate::appearance::current().toolbar_text)),
        )
}

const MODES: [(Mode, &str); 3] = [
    (Mode::Grid, "toolbar.color_grid"),
    (Mode::Spectrum, "toolbar.color_spectrum"),
    (Mode::Hsl, "toolbar.color_hsl"),
];

fn tab_width(width: f32) -> f32 {
    let count = MODES.len() as f32;
    ((width - 2. * (BAR_PAD + 1.) - BTN_GAP * (count - 1.)) / count).max(1.)
}

pub(super) fn view_picker(ix: usize, color: u32, tx: Sender, w: f32, h: f32) -> impl IntoElement {
    let t = crate::appearance::current();
    let mode = signal(Mode::Grid);
    let initial = Hsla::from(rgba(color));
    let draft = signal(initial);
    let animate = capsule::enabled();
    // Base Tabs owns keyboard navigation. Its optional indicator uses
    // a fixed spring, so share the toolbar marker and travel time here.
    let width = tab_width(w);
    let x = animated_value(0.);
    let mut list = tabs()
        .orientation(Some(nsh_core::geometry::Axis::Horizontal))
        .flex_row()
        .w_full()
        .gap(px(BTN_GAP))
        .child(marker().left_0().top_0().w(px(width)).bind_translate_x(&x));
    for (index, (page, key)) in MODES.into_iter().enumerate() {
        let left = index as f32 * (width + BTN_GAP);
        let label = i18n::t!(key).into_owned();
        list = list.child(
            tab()
                .group()
                .accessibility_label(label.clone())
                .w(px(width))
                .h(px(BTN_SIZE))
                .rounded(px(capsule::CONTROL_RADIUS))
                .items_center()
                .justify_center()
                .selected(move || mode.get() == page)
                .when(animate, |v| {
                    v.transition_colors().duration(capsule::HOVER_MS).ease_out()
                })
                .hover(move |s| {
                    s.bg(move || {
                        rgba(if mode.get() == page {
                            0
                        } else {
                            t.capsule_hover()
                        })
                    })
                })
                .active(|s| s.opacity(0.72))
                .on_press(move || {
                    if mode.get_untracked() == page {
                        return;
                    }
                    mode.set(page);
                    if animate {
                        x.timing(left, capsule::SLIDE_MS, Easing::EASE);
                    } else {
                        x.set(left);
                    }
                })
                .child(press_label(label, animate)),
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
        .p(px(BAR_PAD))
        .gap_2()
        .items_center()
        .cursor(Cursor::Default)
        .rounded(px(capsule::PANEL_RADIUS))
        .bg(rgba(t.capsule_sheet_surface() | 255))
        .border_1()
        .border_color(rgba(t.capsule_border()))
        .shadow(capsule::floating_shadow())
        .child(list)
        .child(dynamic(move || match mode.get() {
            Mode::Grid => grid(ix, tx.clone(), w, h, draft.get_untracked()).into_element(),
            page => custom(ix, tx.clone(), w, draft, page).into_element(),
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_marker_fits_the_inset_track_at_fractional_widths() {
        for width in [268., 245.5, 180.25] {
            let tab = tab_width(width);
            let last = (tab + BTN_GAP) * (MODES.len() - 1) as f32;
            assert!((last + tab + 2. * (BAR_PAD + 1.) - width).abs() < 0.001);
        }
        assert_eq!(tab_width(0.), 1.);
    }
}
