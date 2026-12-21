//! Login-item registration. macOS registers the main app through
//! `SMAppService`; other backends report unsupported so the settings
//! window hides the toggle until they grow a native implementation.

/// Whether the backend can register Shotori to start at login.
pub fn supported() -> bool {
    cfg!(target_os = "macos")
}

/// Enable or disable the OS login item. The error is a localized OS
/// message suitable for the settings status line.
#[cfg(target_os = "macos")]
pub fn set_enabled(enabled: bool) -> Result<(), String> {
    macos::set_login_item(enabled)
}

#[cfg(not(target_os = "macos"))]
pub fn set_enabled(_enabled: bool) -> Result<(), String> {
    Err("launch at login is only supported on macOS".to_owned())
}
