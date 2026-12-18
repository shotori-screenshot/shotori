//! Window roles keep pointer placement generic over the frontend coordinate type.
#[derive(Clone, Copy)]
pub enum SurfaceRole<P> {
    Overlay,
    Pin,
    ScrollFrame { chrome_free: bool },
    ScrollPreview { origin: P },
    Progress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keyboard {
    Capture,
    OnDemand,
    None,
}

impl<P> SurfaceRole<P> {
    pub fn keyboard(&self) -> Keyboard {
        match self {
            Self::Overlay
            | Self::ScrollFrame { chrome_free: true }
            | Self::ScrollPreview { .. } => Keyboard::Capture,
            Self::Pin => Keyboard::OnDemand,
            Self::Progress | Self::ScrollFrame { chrome_free: false } => Keyboard::None,
        }
    }
}
