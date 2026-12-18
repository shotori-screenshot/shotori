//! GPUI desktop surface roles. The UI supplies logical dimensions and the
//! matched display, and keeps ownership of the view and its live hit regions.

use gpui_kit::{Bounds, DisplayId, Pixels, Point, Size, Window, WindowOptions};

use platform::driver::SurfaceBackend;

pub type SurfaceRole = ::platform::surface::SurfaceRole<Point<Pixels>>;

pub trait DesktopWindow {
    fn window_options(
        self,
        display_id: Option<DisplayId>,
        logical_size: Size<Pixels>,
    ) -> WindowOptions;
}

impl DesktopWindow for SurfaceRole {
    fn window_options(
        self,
        display_id: Option<DisplayId>,
        logical_size: Size<Pixels>,
    ) -> WindowOptions {
        use gpui_kit::{WindowBackgroundAppearance, WindowBounds, point, px};
        let keyboard = self.keyboard();
        // niri ignores size on four-edge surfaces, Hyprland honors it.
        // Integer-scale defaults requested 960×540 for a rotated 720×1280
        // 1.5× output. Zero dimensions left Hyprland waiting for configure.
        let mut options = WindowOptions {
            app_id: Some(platform::APP_ID.into()),
            titlebar: None,
            window_background: WindowBackgroundAppearance::Transparent,
            focus: keyboard == ::platform::surface::Keyboard::Capture,
            display_id,
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                logical_size,
            ))),
            ..Default::default()
        };
        crate::backend().configure(self, &mut options);
        options
    }
}

/// Replace the interactive area with the union of these window-local
/// logical rectangles. An empty list passes every pointer event through.
pub fn restrict_input(window: &Window, regions: &[Bounds<Pixels>]) {
    crate::backend().restrict_input(window, regions);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{WindowBackgroundAppearance, WindowBounds, point, px, size};

    #[test]
    fn surface_roles_preserve_display_geometry_and_focus_policy() {
        for (role, focus) in [
            (SurfaceRole::Overlay, true),
            (SurfaceRole::Pin, false),
            (SurfaceRole::ScrollFrame { chrome_free: true }, true),
            (SurfaceRole::ScrollFrame { chrome_free: false }, false),
            (
                SurfaceRole::ScrollPreview {
                    origin: point(px(43.), px(17.)),
                },
                true,
            ),
            (SurfaceRole::Progress, false),
        ] {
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
        }
    }
}
