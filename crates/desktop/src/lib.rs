//! Select one driver here. The opaque return type prevents adapters from
//! accidentally using an inherent method missing on another platform.
use gpui_kit::{Bounds, Keystroke, Pixels, Point, Window, WindowOptions};
pub use platform::BackendError;
use platform::driver::Platform;

#[cfg(windows)]
mod win32;
#[cfg(windows)]
pub use win32::monitor_rects;
#[cfg(any(windows, test))]
mod windows_geometry;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
compile_error!("No Shotori desktop driver selected for this target.");

pub fn backend() -> &'static impl Platform<
    Point = Point<Pixels>,
    Bounds = Bounds<Pixels>,
    Window = Window,
    Options = WindowOptions,
    Key = Keystroke,
> {
    #[cfg(target_os = "linux")]
    {
        &wayland::capture::BACKEND
    }
    #[cfg(target_os = "macos")]
    {
        &macos::Mac
    }
    #[cfg(windows)]
    {
        &win32::Windows
    }
}

pub mod benchmark {
    pub type Converter = fn(&[u8], i32, i32, bool) -> Vec<u8>;
    pub fn xrgb_converter() -> Option<Converter> {
        #[cfg(target_os = "linux")]
        {
            Some(wayland::capture::convert_xrgb)
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }
}

pub mod capture;
pub mod display;
pub mod effects;
pub mod lifecycle;
pub mod pin;
pub mod preview;
pub mod surface;
pub mod windowsnap;
pub mod diagnostics {
    pub use platform::diagnostics::Session;
    use platform::driver::Platform;
    pub fn session() -> Session {
        super::backend().session()
    }
}

/// Set the process coordinate space before any workers or windows start.
pub fn initialize() {
    #[cfg(windows)]
    win32::initialize();
}
