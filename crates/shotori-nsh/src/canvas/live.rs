//! Live panels occupy their exact native input rectangle. Keep all motion
//! inside it, including the first frame beside a sampled region.
use crate::capsule::{self, ButtonStyle};
use nsh_core::{element::View, prelude::*};

pub(super) fn surface() -> View {
    capsule::surface(view())
        .when(cfg!(target_os = "macos"), |s| {
            let native = ui::theme::native_material();
            s.when(native, |v| v.border_color(rgba(0)))
                .bg(move || {
                    rgba(crate::appearance::current().toolbar_bg).opacity(if native {
                        0.12
                    } else {
                        0.75
                    })
                })
                .backdrop_blur(px(capsule::PANEL_RADIUS))
                .glass_effect(nsh_core::GlassEffect::Regular)
        })
        .when(cfg!(windows), |s| {
            s.bg(move || rgba(crate::appearance::current().toolbar_bg).opacity(0.88))
                .windows_backdrop(Some(nsh_core::WindowsBackdrop::default()))
        })
        .when(capsule::enabled(), |v| {
            v.bind_motion(&motion().entering(capsule::enter_in_place()))
        })
}

#[derive(Clone, Copy)]
pub(super) struct Icon(pub &'static str, pub &'static str);

fn glyph(Icon(name, _): Icon, style: ButtonStyle, side: f32) -> impl IntoElement {
    style.glyph(ui::toolbar::glyph(name), capsule::GLYPH.min(side - 6.))
}

// A native tooltip is a separate window. In particular, a recording
// bar below the crop can burn the tooltip above it into the video.
#[derive(Clone, Copy)]
pub(super) struct Controls {
    pub side: f32,
    pub hint: Option<Signal<&'static str>>,
}

impl Controls {
    pub fn command(self, icon: Icon) -> nsh_base::ButtonElement {
        let style = ButtonStyle::Plain;
        capsule::button(
            i18n::t!(icon.1).into_owned(),
            style,
            glyph(icon, style, self.side),
        )
        .size(px(self.side))
        .on_mouse_enter(move |_: &MouseEvent| {
            if let Some(hint) = self.hint {
                hint.set(icon.1);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            if let Some(hint) = self.hint {
                hint.set("");
            }
        })
    }

    /// Only the glyph and accessible state change. Keep the button, pointer
    /// grab and release animation alive when a worker acknowledges a toggle.
    pub fn toggle(
        self,
        on: Signal<bool>,
        off_icon: Icon,
        on_icon: Icon,
    ) -> nsh_base::ButtonElement {
        let animate = capsule::enabled();
        let icon = move || if on.get() { on_icon } else { off_icon };
        let hovered = signal(false);
        let mounted = std::cell::Cell::new(false);
        let content = dynamic(move || {
            let style = if on.get() {
                ButtonStyle::Solid { selected: true }
            } else {
                ButtonStyle::Plain
            };
            view()
                .when(animate && mounted.replace(true), |v| {
                    v.bind_motion(&motion().entering(capsule::enter()))
                })
                .child(glyph(icon(), style, self.side))
        });
        capsule::pressable(animate, content)
            .size(px(self.side))
            .rounded(px(capsule::CONTROL_RADIUS))
            .selected(move || on.get())
            .accessibility_label(move || Some(i18n::t!(icon().1).into_owned().into()))
            .on_mouse_enter(move |_: &MouseEvent| {
                hovered.set(true);
                if let Some(hint) = self.hint {
                    hint.set(icon().1);
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                hovered.set(false);
                if let Some(hint) = self.hint {
                    hint.set("");
                }
            })
            .bg(move || {
                let t = crate::appearance::current();
                rgba(if on.get() {
                    t.accent
                } else if hovered.get() {
                    t.capsule_hover()
                } else {
                    0
                })
            })
            .hover(|s| s.opacity(0.9))
    }
}
