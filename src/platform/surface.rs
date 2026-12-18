//! GPUI desktop surface roles. The UI supplies logical dimensions and the
//! matched display, and keeps ownership of the view and its live hit regions.

use gpui_kit::{Bounds, DisplayId, Pixels, Point, Size, Window, WindowOptions};

#[derive(Clone, Copy)]
pub(crate) enum SurfaceRole {
    Overlay,
    Pin,
    ScrollFrame { chrome_free: bool },
    ScrollPreview { origin: Point<Pixels> },
    Progress,
}

#[cfg(target_os = "linux")]
mod wayland;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keyboard {
    Capture,
    OnDemand,
    None,
}

impl SurfaceRole {
    fn keyboard(self) -> Keyboard {
        match self {
            Self::Overlay
            | Self::ScrollFrame { chrome_free: true }
            | Self::ScrollPreview { .. } => Keyboard::Capture,
            Self::Pin => Keyboard::OnDemand,
            Self::Progress | Self::ScrollFrame { chrome_free: false } => Keyboard::None,
        }
    }

    pub(crate) fn window_options(
        self,
        display_id: Option<DisplayId>,
        logical_size: Size<Pixels>,
    ) -> WindowOptions {
        use gpui_kit::{WindowBackgroundAppearance, WindowBounds, point, px};
        let keyboard = self.keyboard();
        // niri ignores size on four-edge surfaces, Hyprland honors it.
        // Integer-scale defaults requested 960×540 for a rotated 720×1280
        // 1.5× output. Zero dimensions left Hyprland waiting for configure.
        WindowOptions {
            app_id: Some(crate::APP_ID.into()),
            titlebar: None,
            window_background: WindowBackgroundAppearance::Transparent,
            focus: keyboard == Keyboard::Capture,
            display_id,
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                logical_size,
            ))),
            kind: self.native_kind(keyboard),
            ..Default::default()
        }
    }
}

/// Replace the interactive area with the union of these window-local
/// logical rectangles. An empty list passes every pointer event through.
#[cfg(target_os = "linux")]
pub(crate) fn restrict_input(window: &Window, regions: &[Bounds<Pixels>]) {
    wayland::restrict_input(window, regions);
}
