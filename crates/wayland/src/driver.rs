//! The only native bindings the GPUI application needs to select.
use crate::{
    capture::Wayland, clipboard, diagnostics, effects, pin, preview, scroll, surface, windowsnap,
};
use gpui_kit::{Bounds, Keystroke, Pixels, Point, Window, WindowOptions};
use platform::{
    clipboard::ClipboardBackend,
    driver::{Converter, Decoder, PinBackend, Platform, Producer, ScrollBackend, SurfaceBackend},
    pin::{ControlCommand, PinSpec, Prepared},
    scroll::{FrameSource, RegionRequest, StartupError},
    surface::SurfaceRole,
    windowsnap::CompositorSnapshot,
};
use std::{
    ffi::OsStr,
    time::{Duration, Instant},
};

impl Platform for Wayland {
    fn session(&self) -> diagnostics::Session {
        diagnostics::session()
    }
    fn clipboard(&self, decode_image: Decoder) -> impl ClipboardBackend {
        clipboard::Backend { decode_image }
    }
    fn clipboard_helper(&self, arg: Option<&OsStr>) -> Option<anyhow::Result<()>> {
        (arg == Some(OsStr::new(clipboard::DAEMON_ARG))).then(clipboard::daemon_main)
    }
    fn snapshot(&self, deadline: Instant) -> anyhow::Result<CompositorSnapshot> {
        windowsnap::snapshot(deadline)
    }
    fn effects_provider(&self) -> Option<&'static str> {
        effects::detected_builtin_compositor()
    }
    fn xrgb_converter(&self) -> Option<Converter> {
        Some(crate::capture::convert_xrgb)
    }
}

impl ScrollBackend for Wayland {
    fn open_region(
        &self,
        request: RegionRequest,
    ) -> Result<impl FrameSource + 'static, StartupError> {
        scroll::open(&request)
    }
}

impl SurfaceBackend for Wayland {
    type Window = Window;
    type Options = WindowOptions;
    type Point = Point<Pixels>;
    type Bounds = Bounds<Pixels>;
    type Key = Keystroke;

    fn configure(
        &self,
        role: SurfaceRole<Self::Point>,
        options: &mut WindowOptions,
    ) -> anyhow::Result<()> {
        options.kind = surface::native_kind(role);
        Ok(())
    }
    fn restrict_input(&self, window: &Window, regions: &[Self::Bounds]) -> anyhow::Result<()> {
        surface::restrict_input(window, regions);
        Ok(())
    }
    fn preview(&self) -> Option<Producer<Self::Point, Self::Key>> {
        Some(preview::show)
    }
    fn tray_hint(&self) -> Option<&'static str> {
        Some(
            "A StatusNotifierItem host is required (waybar, KDE Plasma, or a GNOME appindicator extension)",
        )
    }
    fn custom_window_controls(&self) -> bool {
        true
    }
    fn hide_pins_for_dialog(&self) -> bool {
        // Top-layer pins can cover regular portal windows.
        true
    }
    fn close_delay(&self) -> Duration {
        // GPUI may quit before wl_surface.destroy reaches the compositor.
        Duration::from_millis(150)
    }
}

impl PinBackend for Wayland {
    fn prepare_pin(&self, spec: PinSpec<Self::Bounds>) -> anyhow::Result<Prepared<Self::Bounds>> {
        pin::prepare(spec)
    }
    fn send_control(&self, cmd: ControlCommand) -> anyhow::Result<bool> {
        pin::send_control(cmd)
    }
}
