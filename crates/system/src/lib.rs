//! Select the OS independently of the display driver.
#[cfg(target_os = "linux")]
pub use linux::Linux as System;
pub use platform::system::*;
pub mod clipboard_files;
pub mod effects;
pub mod process;
#[cfg(not(target_os = "linux"))]
compile_error!("No Shotori system backend selected for this target.");
