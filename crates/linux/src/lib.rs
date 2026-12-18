//! OS services shared by Linux display drivers.
#![cfg(target_os = "linux")]
pub struct Linux;
#[cfg(feature = "dialogs")]
mod dialog;
mod directory;
mod process;
