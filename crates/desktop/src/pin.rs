//! Keep the scene independent of native session ownership.
pub use ::platform::pin::ControlCommand;
use gpui_kit::{Bounds, Pixels};
pub type PinSpec = ::platform::pin::PinSpec<Bounds<Pixels>>;
pub type Incoming = ::platform::pin::Incoming<Bounds<Pixels>>;
pub type Prepared = ::platform::pin::Prepared<Bounds<Pixels>>;

#[cfg(target_os = "linux")]
pub use super::native::pin::{prepare, send_control};

#[cfg(not(target_os = "linux"))]
pub fn prepare(spec: PinSpec) -> anyhow::Result<Prepared> {
    Ok(Prepared::Local(spec))
}
#[cfg(not(target_os = "linux"))]
pub fn send_control(_: ControlCommand) -> anyhow::Result<bool> {
    Ok(false)
}
