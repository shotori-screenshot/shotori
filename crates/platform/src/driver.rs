//! Static dispatch keeps the driver and its thread-local resources opaque.
//! The frontend binds the window types without introducing a GPUI dependency.
use crate::{
    capture::{Capture, DesktopBackend},
    clipboard::{ClipboardBackend, ClipboardData},
    diagnostics::Session,
    pin::{ControlCommand, PinSpec, Prepared},
    preview::Input,
    scroll::{FrameSource, RegionRequest, StartupError},
    surface::SurfaceRole,
    windowsnap::CompositorSnapshot,
};
use std::{
    ffi::OsStr,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};

pub type Decoder = fn(&[u8]) -> anyhow::Result<ClipboardData>;
pub type Producer<P, K> = fn(
    Arc<Capture>,
    [u8; 4],
    async_channel::Sender<Input<P, K>>,
    Arc<AtomicBool>,
) -> anyhow::Result<()>;
pub type Converter = fn(&[u8], i32, i32, bool) -> Vec<u8>;

pub trait ScrollBackend {
    /// Called on the sampling worker. The source need never be Send.
    fn open_region(
        &self,
        request: RegionRequest,
    ) -> Result<impl FrameSource + 'static, StartupError>;
}

pub trait SurfaceBackend {
    type Point;
    type Bounds;
    type Window;
    type Options;
    type Key;

    fn configure(
        &self,
        role: SurfaceRole<Self::Point>,
        options: &mut Self::Options,
    ) -> anyhow::Result<()>;
    /// An empty list passes every pointer event through to the desktop.
    fn restrict_input(&self, window: &Self::Window, regions: &[Self::Bounds])
    -> anyhow::Result<()>;
    fn preview(&self) -> Option<Producer<Self::Point, Self::Key>> {
        None
    }
    fn tray_hint(&self) -> Option<&'static str> {
        None
    }
    fn custom_window_controls(&self) -> bool {
        false
    }
    /// Topmost boards can cover the picker on some desktops.
    fn hide_pins_for_dialog(&self) -> bool {
        false
    }
    fn close_delay(&self) -> Duration {
        Duration::ZERO
    }
}

pub trait PinBackend: SurfaceBackend {
    fn prepare_pin(&self, spec: PinSpec<Self::Bounds>) -> anyhow::Result<Prepared<Self::Bounds>> {
        Ok(Prepared::Local(spec))
    }
    fn send_control(&self, _: ControlCommand) -> anyhow::Result<bool> {
        Ok(false)
    }
}

pub struct Notification<'a> {
    pub summary: &'a str,
    pub body: &'a str,
    pub icon: Option<&'a Path>,
    pub image: Option<&'a Path>,
    pub action: Option<&'a str>,
    pub timeout_secs: u8,
}

pub trait NotificationBackend {
    /// Runs in a disposable helper. Return true only on explicit activation.
    fn notify(&self, request: Notification<'_>) -> anyhow::Result<bool>;
}

/// Implement the required capabilities on the same native driver. Early
/// preview, cross-process pins, helpers and window discovery are optional.
pub trait Platform:
    DesktopBackend + ScrollBackend + PinBackend + NotificationBackend + Sync
{
    fn session(&self) -> Session;
    fn clipboard(&self, decode: Decoder) -> impl ClipboardBackend;
    fn clipboard_helper(&self, _: Option<&OsStr>) -> Option<anyhow::Result<()>> {
        None
    }
    fn snapshot(&self, _: Instant) -> anyhow::Result<CompositorSnapshot> {
        Err(crate::BackendError::Unsupported("window discovery").into())
    }
    fn effects_provider(&self) -> Option<&'static str> {
        None
    }
    /// Optional native conversion benchmark.
    fn xrgb_converter(&self) -> Option<Converter> {
        None
    }
}
