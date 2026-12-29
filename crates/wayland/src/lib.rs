//! Linux Wayland desktop driver. No editor, settings or stitching dependency.
#![cfg(target_os = "linux")]
#[cfg(target_endian = "big")]
compile_error!("Wayland capture requires little-endian wl_shm pixel layouts.");
pub mod a11y;
pub mod capture;
pub mod clipboard;
pub mod diagnostics;
mod driver;
pub mod effects;
pub mod ipc;
mod niri;
mod notification;
pub(crate) mod record;
pub mod scroll;
mod umbriel;
mod wayland_wait;
pub mod windowsnap;
