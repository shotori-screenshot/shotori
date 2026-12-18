//! A pin can join an existing scene or elect the current process as owner.
//! Only the scene can acknowledge a request after applying it.
use async_channel::Receiver;
use gpui_kit::{Bounds, Pixels};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::{prepare, send_control};

pub(crate) struct PinSpec {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    pub rect: Bounds<Pixels>,
    pub opacity: Option<u8>,
    pub history_id: Option<String>,
    pub label: Option<String>,
}

impl PinSpec {
    pub(crate) fn new(w: u32, h: u32, rgba: Vec<u8>, rect: Bounds<Pixels>) -> Self {
        Self {
            w,
            h,
            rgba,
            rect,
            opacity: None,
            history_id: None,
            label: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ControlCommand {
    UnlockAll,
    ToggleVisibility,
    CloseAll,
    RestoreLast,
}

pub(crate) enum Prepared {
    Forwarded,
    #[cfg(target_os = "linux")]
    Owner(PinSpec, linux::Server),
    #[cfg(not(target_os = "linux"))]
    Local(PinSpec),
}

pub(crate) struct Scene {
    pub spec: PinSpec,
    pub requests: Option<Receiver<Request>>,
}

impl Prepared {
    /// Start listening only after GPUI initializes. Local-only platforms
    /// can still open a board without a resident command channel.
    pub(crate) fn into_scene(self) -> anyhow::Result<Option<Scene>> {
        match self {
            Self::Forwarded => Ok(None),
            #[cfg(target_os = "linux")]
            Self::Owner(spec, server) => Ok(Some(Scene {
                spec,
                requests: Some(server.start()?),
            })),
            #[cfg(not(target_os = "linux"))]
            Self::Local(spec) => Ok(Some(Scene {
                spec,
                requests: None,
            })),
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn prepare(spec: PinSpec) -> anyhow::Result<Prepared> {
    Ok(Prepared::Local(spec))
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn send_control(_cmd: ControlCommand) -> anyhow::Result<bool> {
    Ok(false)
}

pub(crate) enum Incoming {
    Add(PinSpec),
    Control(ControlCommand),
}

pub(crate) struct Request {
    pub incoming: Incoming,
    pub reply: std::sync::mpsc::Sender<Result<(), String>>,
}
