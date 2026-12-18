//! Layer-shell realization of the shared window and input policies.
use super::*;

pub(super) fn restrict_input(window: &Window, regions: &[Bounds<Pixels>]) {
    // None restores full-surface input, the opposite of an empty hit list.
    window.set_input_region(Some(regions));
}

impl SurfaceRole {
    pub(super) fn native_kind(self, keyboard: Keyboard) -> gpui_kit::WindowKind {
        use gpui_kit::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
        use gpui_kit::{WindowKind, px};

        let namespace = match self {
            Self::Overlay => "shotori-overlay",
            Self::Pin => "shotori-pin",
            Self::ScrollFrame { .. } => "shotori-scroll-frame",
            Self::ScrollPreview { .. } => "shotori-scroll-preview",
            Self::Progress => "shotori-ocr-osd",
        };
        let keyboard = match keyboard {
            Keyboard::Capture => KeyboardInteractivity::Exclusive,
            Keyboard::OnDemand => KeyboardInteractivity::OnDemand,
            Keyboard::None => KeyboardInteractivity::None,
        };
        let mut shell = LayerShellOptions {
            namespace: namespace.into(),
            keyboard_interactivity: keyboard,
            layer: Layer::Overlay,
            anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            exclusive_zone: Some(px(-1.)),
            ..Default::default()
        };
        match self {
            Self::Overlay | Self::ScrollFrame { .. } => {}
            Self::Pin => shell.layer = Layer::Top,
            Self::ScrollPreview { origin } => {
                shell.anchor = Anchor::TOP | Anchor::LEFT;
                shell.margin = Some((origin.y, px(0.), px(0.), origin.x));
            }
            Self::Progress => {
                // Top alone centers the chip. Zone zero respects space
                // reserved by a desktop panel without claiming any itself.
                shell.anchor = Anchor::TOP;
                shell.exclusive_zone = Some(px(0.));
                shell.margin = Some((px(14.), px(0.), px(0.), px(0.)));
            }
        }

        WindowKind::LayerShell(shell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::layer_shell::{Anchor, KeyboardInteractivity as Keys, Layer, LayerShellOptions};
    use gpui_kit::{Bounds, WindowBackgroundAppearance, WindowBounds, WindowKind, point, px, size};

    fn shell(role: SurfaceRole, focus: bool) -> LayerShellOptions {
        let display = Some(DisplayId::new(7));
        let logical = size(px(720.), px(1280.));
        let options = role.window_options(display, logical);
        assert_eq!(options.display_id, display);
        assert_eq!(
            options.window_bounds,
            Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                logical
            )))
        );
        assert_eq!(options.focus, focus);
        assert!(options.titlebar.is_none());
        assert_eq!(
            options.window_background,
            WindowBackgroundAppearance::Transparent
        );
        let WindowKind::LayerShell(shell) = options.kind else {
            panic!("desktop surfaces require layer-shell");
        };
        shell
    }

    #[test]
    fn overlay_and_pin_cover_the_output_but_only_capture_takes_focus() {
        let overlay = shell(SurfaceRole::Overlay, true);
        let pin = shell(SurfaceRole::Pin, false);
        assert_eq!(overlay.namespace, "shotori-overlay");
        assert_eq!(pin.namespace, "shotori-pin");
        assert_eq!(overlay.layer, Layer::Overlay);
        assert_eq!(pin.layer, Layer::Top);
        assert_eq!(overlay.keyboard_interactivity, Keys::Exclusive);
        assert_eq!(pin.keyboard_interactivity, Keys::OnDemand);
        for surface in [overlay, pin] {
            assert_eq!(surface.anchor, Anchor::all());
            assert_eq!(surface.exclusive_zone, Some(px(-1.)));
            assert_eq!(surface.margin, None);
        }
    }

    #[test]
    fn scroll_frame_takes_keyboard_only_without_preview() {
        for chrome_free in [false, true] {
            let frame = shell(SurfaceRole::ScrollFrame { chrome_free }, chrome_free);
            assert_eq!(frame.anchor, Anchor::all());
            assert_eq!(
                frame.keyboard_interactivity,
                if chrome_free {
                    Keys::Exclusive
                } else {
                    Keys::None
                }
            );
        }
        let panel = shell(
            SurfaceRole::ScrollPreview {
                origin: point(px(43.), px(17.)),
            },
            true,
        );
        assert_eq!(panel.keyboard_interactivity, Keys::Exclusive);
        assert_eq!(panel.anchor, Anchor::TOP | Anchor::LEFT);
        assert_eq!(panel.margin, Some((px(17.), px(0.), px(0.), px(43.))));
    }

    #[test]
    fn progress_respects_panels_without_taking_keyboard() {
        let chip = shell(SurfaceRole::Progress, false);
        assert_eq!(chip.anchor, Anchor::TOP);
        assert_eq!(chip.exclusive_zone, Some(px(0.)));
        assert_eq!(chip.margin, Some((px(14.), px(0.), px(0.), px(0.))));
        assert_eq!(chip.keyboard_interactivity, Keys::None);
    }
}
