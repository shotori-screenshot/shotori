//! A pin can join an existing scene or elect the current process as owner.
//! Only the scene can acknowledge a request after applying it.
use async_channel::Receiver;
use geometry::{Bounds, Pixels};

pub struct PinSpec {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    pub rect: Bounds<Pixels>,
    pub opacity: Option<u8>,
    pub history_id: Option<String>,
    pub label: Option<String>,
}

impl PinSpec {
    pub fn new(w: u32, h: u32, rgba: Vec<u8>, rect: Bounds<Pixels>) -> Self {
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
pub enum ControlCommand {
    UnlockAll,
    ToggleVisibility,
    CloseAll,
    RestoreLast,
}

type Listen = Box<dyn FnOnce() -> anyhow::Result<Receiver<Request>> + Send>;

pub enum Prepared {
    Local(PinSpec),
    Forwarded,
    Owner(PinSpec, Listen),
}

pub struct Scene {
    pub spec: PinSpec,
    pub requests: Option<Receiver<Request>>,
}

impl Prepared {
    /// Start listening only after the UI initializes. Local-only platforms
    /// can still open a board without a resident command channel.
    pub fn into_scene(self) -> anyhow::Result<Option<Scene>> {
        match self {
            Self::Forwarded => Ok(None),
            Self::Local(spec) => Ok(Some(Scene {
                spec,
                requests: None,
            })),
            Self::Owner(spec, server) => Ok(Some(Scene {
                spec,
                requests: Some(server()?),
            })),
        }
    }
}

pub enum Incoming {
    Add(PinSpec),
    Control(ControlCommand),
}

pub struct Request {
    pub incoming: Incoming,
    pub reply: std::sync::mpsc::Sender<Result<(), String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_scene_needs_no_transport_and_forwarding_needs_no_window() {
        let frame = PinSpec::new(1, 1, vec![0; 4], Bounds::default());
        let local = Prepared::Local(frame).into_scene().unwrap().unwrap();
        assert!(local.requests.is_none());
        assert!(Prepared::Forwarded.into_scene().unwrap().is_none());
    }
}
