//! Backend selection and GPUI adapters. The external platform crate owns
//! portable contracts, and the application owns the scroll coordinator.
#[cfg(target_os = "linux")]
pub(crate) use wayland as native;

pub mod capture;
pub(crate) use native::diagnostics;
pub mod display;
pub mod effects;
pub(crate) mod pin;
pub(crate) mod preview;
pub(crate) use ::platform::process;
pub(crate) mod surface;

pub mod windowsnap;

pub use ::platform::BackendError;
