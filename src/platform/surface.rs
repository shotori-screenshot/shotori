//! GPUI desktop surface roles. The UI supplies logical dimensions and the
//! matched display, and keeps ownership of the view and its live hit regions.

use gpui_kit::{DisplayId, Pixels, Point, Size, WindowOptions};

#[derive(Clone, Copy)]
pub(crate) enum SurfaceRole {
    Overlay,
    Pin,
    ScrollFrame { chrome_free: bool },
    ScrollPreview { origin: Point<Pixels> },
    Progress,
}

#[cfg(target_os = "linux")]
impl SurfaceRole {
    pub(crate) fn window_options(
        self,
        display_id: Option<DisplayId>,
        logical_size: Size<Pixels>,
    ) -> WindowOptions {
        use gpui_kit::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
        use gpui_kit::{Bounds, WindowBackgroundAppearance, WindowBounds, WindowKind, point, px};

        let (namespace, keyboard) = match self {
            Self::Overlay => ("shotori-overlay", KeyboardInteractivity::Exclusive),
            Self::Pin => ("shotori-pin", KeyboardInteractivity::OnDemand),
            Self::ScrollFrame { chrome_free } => (
                "shotori-scroll-frame",
                if chrome_free {
                    KeyboardInteractivity::Exclusive
                } else {
                    KeyboardInteractivity::None
                },
            ),
            Self::ScrollPreview { .. } => {
                ("shotori-scroll-preview", KeyboardInteractivity::Exclusive)
            }
            Self::Progress => ("shotori-ocr-osd", KeyboardInteractivity::None),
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

        // niri ignores size on four-edge surfaces, Hyprland honors it.
        // Integer-scale defaults requested 960×540 for a rotated 720×1280
        // 1.5× output. Zero dimensions left Hyprland waiting for configure.
        WindowOptions {
            app_id: Some(crate::APP_ID.into()),
            titlebar: None,
            window_background: WindowBackgroundAppearance::Transparent,
            focus: keyboard == KeyboardInteractivity::Exclusive,
            display_id,
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                logical_size,
            ))),
            kind: WindowKind::LayerShell(shell),
            ..Default::default()
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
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
