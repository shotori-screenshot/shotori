//! The only native bindings the GPUI application needs to select.
use crate::{
    capture::Wayland, clipboard, diagnostics, effects, ipc, preview, scroll, surface, windowsnap,
};
use gpui_kit::{Bounds, Keystroke, Pixels, Point, Window, WindowOptions};
use platform::{
    clipboard::ClipboardBackend,
    driver::{
        Decoder, DesktopCapabilities, Platform, PreviewBackend, Producer, ScrollBackend,
        SurfaceBackend,
    },
    ipc::{Channel, Stream},
    scroll::{FrameSource, ScrollRect, StartupError},
    surface::SurfaceSpec,
    windowsnap::CompositorSnapshot,
};
use std::{
    ffi::OsStr,
    time::{Duration, Instant},
};

impl Platform for Wayland {
    fn connect(&self, name: &str, timeout: Duration) -> anyhow::Result<Option<Box<dyn Stream>>> {
        ipc::connect_at(&ipc::endpoint(name)?, timeout)
    }
    fn connect_or_bind(&self, name: &str, timeout: Duration) -> anyhow::Result<Channel> {
        ipc::bind_or_join_at(&ipc::endpoint(name)?, timeout)
    }
    fn tray_hint(&self) -> Option<&'static str> {
        Some(
            "A StatusNotifierItem host is required (waybar, KDE Plasma, or a GNOME appindicator extension)",
        )
    }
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
    fn capabilities(&self) -> DesktopCapabilities {
        DesktopCapabilities {
            custom_window_controls: true,
            floating_covers_dialogs: true,
            // GPUI may quit before wl_surface.destroy reaches the compositor.
            close_delay: Duration::from_millis(150),
            // Leave time for the editor to unmap before seeding a live capture.
            overlay_settle: Duration::from_millis(400),
            effects_settle: effects::EFFECTS_SETTLE_DELAY,
        }
    }
    fn auto_effects(
        &self,
        scope: &platform::effects::EffectsScope,
    ) -> Option<platform::effects::Restore> {
        effects::enter_auto(scope)
    }
}

impl ScrollBackend for Wayland {
    fn open_region(
        &self,
        output: String,
        rect: ScrollRect,
    ) -> Result<impl FrameSource + 'static, StartupError> {
        scroll::open(&output, rect)
    }
}

impl SurfaceBackend for Wayland {
    type Window = Window;
    type Options = WindowOptions;
    type Point = Point<Pixels>;
    type Bounds = Bounds<Pixels>;

    fn configure(
        &self,
        spec: SurfaceSpec<Self::Point>,
        options: &mut WindowOptions,
    ) -> anyhow::Result<()> {
        options.kind = surface::native_kind(spec);
        Ok(())
    }
    fn restrict_input(&self, window: &Window, regions: &[Self::Bounds]) -> anyhow::Result<()> {
        surface::restrict_input(window, regions);
        Ok(())
    }
}
impl PreviewBackend for Wayland {
    type Key = Keystroke;
    fn preview(&self) -> Option<Producer<Self::Point, Self::Key>> {
        Some(preview::show)
    }
}
