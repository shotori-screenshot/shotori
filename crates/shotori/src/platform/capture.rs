//! Application-selected capture backend.
use super::effects::EffectsConfig;
pub(crate) use super::native::capture::BACKEND;
pub(crate) use super::native::capture::convert_xrgb;
pub use ::platform::capture::*;
pub(crate) use pixels::{rotate_clockwise, rotate_rgba, transpose_rgba};

/// Capture through the selected backend, restoring temporary effects before
/// handing frames to the editor.
pub fn capture_all_outputs_with_effects(effects: &EffectsConfig) -> anyhow::Result<Vec<Capture>> {
    capture_with(&BACKEND, effects)
}

pub fn capture_all_outputs() -> anyhow::Result<Vec<Capture>> {
    capture_all_outputs_with_effects(&EffectsConfig::off())
}

pub fn probe_outputs() -> anyhow::Result<Vec<OutputInfo>> {
    BACKEND.outputs()
}
