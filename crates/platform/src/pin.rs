//! A pin can join an existing scene or elect the current process as owner.
//! Only the scene can acknowledge a request after applying it.
use async_channel::Receiver;

pub struct PinSpec<B> {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    pub rect: B,
    pub opacity: Option<u8>,
    pub history_id: Option<String>,
    pub label: Option<String>,
}

impl<B> PinSpec<B> {
    pub fn new(w: u32, h: u32, rgba: Vec<u8>, rect: B) -> Self {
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

type Listen<B> = Box<dyn FnOnce() -> anyhow::Result<Receiver<Request<B>>> + Send>;

pub enum Prepared<B> {
    Local(PinSpec<B>),
    Forwarded,
    Owner(PinSpec<B>, Listen<B>),
}

pub struct Scene<B> {
    pub spec: PinSpec<B>,
    pub requests: Option<Receiver<Request<B>>>,
}

impl<B> Prepared<B> {
    /// Start listening only after GPUI initializes. Local-only platforms
    /// can still open a board without a resident command channel.
    pub fn into_scene(self) -> anyhow::Result<Option<Scene<B>>> {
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

pub enum Incoming<B> {
    Add(PinSpec<B>),
    Control(ControlCommand),
}

pub struct Request<B> {
    pub incoming: Incoming<B>,
    pub reply: std::sync::mpsc::Sender<Result<(), String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_scene_needs_no_transport_and_forwarding_needs_no_window() {
        let frame = PinSpec::new(1, 1, vec![0; 4], ());
        let local = Prepared::Local(frame).into_scene().unwrap().unwrap();
        assert!(local.requests.is_none());
        assert!(Prepared::<()>::Forwarded.into_scene().unwrap().is_none());
    }
}
