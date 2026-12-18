//! Backend selection and GPUI adapters. The external platform crate owns
//! portable contracts, and the application owns the scroll coordinator.
#[cfg(target_os = "linux")]
use wayland as native;

pub mod capture;
pub use native::{clipboard, diagnostics, scroll};
pub mod display;
pub mod effects;
pub mod pin;
pub mod preview;
pub use ::platform::process;
pub mod surface;

pub mod windowsnap;

pub use ::platform::BackendError;
