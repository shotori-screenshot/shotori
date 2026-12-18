//! Linux Wayland desktop driver. No editor, settings or stitching dependency.
#![cfg(target_os = "linux")]
pub mod capture;
pub mod clipboard;
pub mod diagnostics;
pub mod effects;
#[cfg(feature = "gpui")]
pub mod pin;
#[cfg(feature = "gpui")]
pub mod preview;
pub mod scroll;
#[cfg(feature = "gpui")]
pub mod surface;
mod wayland_wait;
pub mod windowsnap;
