//! Native surface requests use display-local logical coordinates. The driver
//! never interprets the stable name, which users can target in window rules.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceSpec<P> {
    pub name: &'static str,
    pub placement: Placement<P>,
    pub level: Level,
    pub keyboard: Keyboard,
    pub pointer: Pointer,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement<P> {
    /// Cover reserved areas as well as the work area.
    FillDisplay,
    At(P),
    /// Respect reserved panels. Offset is in logical pixels.
    WorkAreaTopCenter {
        offset: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Floating,
    Overlay,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keyboard {
    Capture,
    OnDemand,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointer {
    Interactive,
    /// Start with an empty hit region until the view publishes its controls.
    Passthrough,
}
