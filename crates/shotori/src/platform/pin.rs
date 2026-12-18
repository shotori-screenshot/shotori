//! Keep the scene independent of native session ownership.
pub(crate) use ::platform::pin::ControlCommand;
use gpui_kit::{Bounds, Pixels};
pub(crate) type PinSpec = ::platform::pin::PinSpec<Bounds<Pixels>>;
pub(crate) type Incoming = ::platform::pin::Incoming<Bounds<Pixels>>;
pub(crate) type Prepared = ::platform::pin::Prepared<Bounds<Pixels>>;

#[cfg(target_os = "linux")]
pub(crate) use super::native::pin::{prepare, send_control};

#[cfg(not(target_os = "linux"))]
pub(crate) fn prepare(spec: PinSpec) -> anyhow::Result<Prepared> {
    Ok(Prepared::Local(spec))
}
#[cfg(not(target_os = "linux"))]
pub(crate) fn send_control(_: ControlCommand) -> anyhow::Result<bool> {
    Ok(false)
}
