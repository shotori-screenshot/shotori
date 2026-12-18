//! Application-selected capture backend.
use super::effects::EffectsConfig;
use crate::backend;
pub use ::platform::capture::*;
pub use pixels::{rotate_clockwise, rotate_rgba, transpose_rgba};

/// Capture through the selected backend, restoring temporary effects before
/// handing frames to the editor.
pub fn capture_all_outputs_with_effects(effects: &EffectsConfig) -> anyhow::Result<Vec<Capture>> {
    let _guard = super::effects::enter(
        backend(),
        &super::effects::EffectsScope::AllOutputs,
        effects,
    );
    capture_with(backend())
}

pub fn capture_all_outputs() -> anyhow::Result<Vec<Capture>> {
    capture_all_outputs_with_effects(&EffectsConfig::off())
}

pub fn probe_outputs() -> anyhow::Result<Vec<OutputInfo>> {
    backend().outputs()
}
