//! Keep the scene independent of native session ownership.
pub use ::platform::pin::ControlCommand;
use gpui_kit::{Bounds, Pixels};
use platform::driver::PinBackend;
pub type PinSpec = ::platform::pin::PinSpec<Bounds<Pixels>>;
pub type Incoming = ::platform::pin::Incoming<Bounds<Pixels>>;
pub type Prepared = ::platform::pin::Prepared<Bounds<Pixels>>;

pub fn prepare(spec: PinSpec) -> anyhow::Result<Prepared> {
    crate::backend().prepare_pin(spec)
}

pub fn send_control(command: ControlCommand) -> anyhow::Result<bool> {
    crate::backend().send_control(command)
}
