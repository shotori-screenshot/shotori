//! Select the OS independently of the display driver.
pub use platform::system::*;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use unix_system::UnixSystem as System;
pub mod clipboard_files;
pub mod effects;
pub mod process;
#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::System;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("No Shotori system backend selected for this target.");
#[cfg(unix)]
pub use unix_system::ipc;
