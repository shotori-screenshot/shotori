//! Linux desktop acquisition and SHM normalization.
mod driver;
/// Prefer wl_output v4, retaining the xdg name on older compositors.
pub fn record_name(current: &mut String, name: String, primary: bool) {
    if !name.is_empty() && (primary || current.is_empty()) {
        *current = name;
    }
}

mod shm;
mod wayland;

pub use driver::Wayland;
use platform::capture::{BackendError, Capture, DesktopBackend, OutputInfo, Transform};
pub(crate) use wayland::transform_from_wayland;

pub(crate) use shm::convert_to_rgba;
pub use shm::convert_xrgb;
pub use shm::{PreparedBuffer, ShmLayout};

pub const BACKEND: Wayland = Wayland;

#[cfg(test)]
mod tests {
    #[test]
    fn xdg_name_survives_missing_core_name_in_either_order() {
        let mut name = String::new();
        super::record_name(&mut name, "fallback".into(), false);
        super::record_name(&mut name, String::new(), true);
        assert_eq!(name, "fallback");
        super::record_name(&mut name, "primary".into(), true);
        super::record_name(&mut name, "fallback".into(), false);
        assert_eq!(name, "primary");
    }
}
