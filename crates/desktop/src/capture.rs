//! Application-selected capture backend.
use crate::backend;
pub use ::platform::capture::*;
pub use pixels::{rotate_clockwise, rotate_rgba, transpose_rgba};

/// Freeze the desktop as displayed, without changing compositor effects.
pub fn capture_all_outputs() -> anyhow::Result<Vec<Capture>> {
    capture_with(backend())
}

pub fn probe_outputs() -> anyhow::Result<Vec<OutputInfo>> {
    backend().outputs()
}
