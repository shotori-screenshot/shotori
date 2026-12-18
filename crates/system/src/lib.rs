//! Select the OS independently of the display driver.
#[cfg(target_os = "linux")]
pub use linux::Linux as System;
pub use platform::system::*;
pub mod clipboard_files;
pub mod effects;
pub mod process;
#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::System;
#[cfg(not(any(target_os = "linux", windows)))]
compile_error!("No Shotori system backend selected for this target.");
