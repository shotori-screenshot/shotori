//! Compositor-specific window metadata.
pub(crate) mod hyprland;
mod linux;
mod niri;
mod sway;
mod umbriel;
pub use linux::{advertised_backend, snapshot};
use platform::windowsnap::{CompositorSnapshot, SnapRect};
