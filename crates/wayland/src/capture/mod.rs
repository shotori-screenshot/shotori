//! Linux desktop acquisition and SHM normalization.
mod driver;
mod shm;
mod wayland;

pub use driver::Wayland;
use platform::capture::{BackendError, Capture, DesktopBackend, OutputInfo, Transform};
use platform::effects::EffectsConfig;
pub use shm::convert_xrgb;
pub(crate) use shm::{convert_to_rgba, shm_bytes_per_pixel};

pub const BACKEND: Wayland = Wayland;
