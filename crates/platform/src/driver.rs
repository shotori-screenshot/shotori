//! Static dispatch keeps the driver and its thread-local resources opaque.
//! The frontend binds the window types without introducing a UI dependency.
use crate::{
    capture::DesktopBackend,
    clipboard::{ClipboardBackend, ClipboardData},
    diagnostics::Session,
    ipc::{Channel, Stream},
    scroll::{FrameSource, ScrollRect, StartupError},
    windowsnap::CompositorSnapshot,
};
use std::{
    ffi::OsStr,
    path::Path,
    time::{Duration, Instant},
};

pub type Decoder = fn(&[u8]) -> anyhow::Result<ClipboardData>;
#[derive(Default, Clone, Copy, Debug)]
pub struct DesktopCapabilities {
    pub custom_window_controls: bool,
    pub floating_covers_dialogs: bool,
    pub close_delay: Duration,
    pub overlay_settle: Duration,
    pub effects_settle: Duration,
}

pub trait ScrollBackend {
    /// Called on the sampling worker. The source need never be Send.
    fn open_region(
        &self,
        output: String,
        rect: ScrollRect,
    ) -> Result<impl FrameSource + 'static, StartupError>;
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
pub trait Platform: DesktopBackend + ScrollBackend + NotificationBackend + Sync {
    /// Connect without claiming ownership. None means no owner or local-only.
    fn connect(&self, _name: &str, _timeout: Duration) -> anyhow::Result<Option<Box<dyn Stream>>> {
        Ok(None)
    }
    /// Elect exactly one listener, or join the existing owner.
    fn connect_or_bind(&self, _name: &str, _timeout: Duration) -> anyhow::Result<Channel> {
        Ok(Channel::LocalOnly)
    }
    fn tray_hint(&self) -> Option<&'static str> {
        None
    }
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
    fn capabilities(&self) -> DesktopCapabilities {
        DesktopCapabilities::default()
    }
    fn auto_effects(&self, _: &crate::effects::EffectsScope) -> Option<crate::effects::Restore> {
        None
    }
    #[cfg(unix)]
    fn open_dmabuf_capture(
        &self,
        _output: &str,
        _region: crate::record::RecordRegion,
        _show_cursor: bool,
    ) -> Result<Box<dyn crate::record::DmabufCaptureSource>, crate::record::RecordStartupError>
    {
        Err(crate::record::RecordStartupError::Unsupported(
            "dmabuf video capture".into(),
        ))
    }
}
