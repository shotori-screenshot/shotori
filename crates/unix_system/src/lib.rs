//! OS services shared by Linux and macOS.
#![cfg(any(target_os = "linux", target_os = "macos"))]
pub struct UnixSystem;
#[cfg(feature = "dialogs")]
mod dialog;
mod directory;
pub mod ipc;
mod process;
