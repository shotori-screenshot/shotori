//! Linux Wayland desktop driver. No editor, settings or stitching dependency.
#![cfg(target_os = "linux")]
#[cfg(target_endian = "big")]
compile_error!("Wayland capture requires little-endian wl_shm pixel layouts.");
pub mod capture;
pub mod clipboard;
pub mod diagnostics;
#[cfg(feature = "gpui")]
mod driver;
pub mod effects;
#[cfg(feature = "gpui")]
mod notification;
#[cfg(feature = "gpui")]
pub mod pin;
#[cfg(feature = "gpui")]
pub mod preview;
pub mod scroll;
#[cfg(feature = "gpui")]
pub mod surface;
mod wayland_wait;
pub mod windowsnap;
