//! Pre-capture native permission prompts. Only macOS gates interactive
//! capture behind a system grant; other backends report access as granted.

/// Localized labels shown by the native Screen Recording guide.
pub struct ScreenRecordingGuide<'a> {
    pub title: &'a str,
    pub message: &'a str,
    pub open_settings: &'a str,
    pub quit: &'a str,
}

/// Whether the backend can capture without asking for another grant.
pub fn screen_recording_granted() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::screen_recording_granted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Whether the native guide can offer drag-to-add. macOS 27.3 dropped
/// app drops from the Screen & System Audio Recording list.
pub fn screen_recording_drag_supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::screen_recording_drag_supported()
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// Show the OS permission guide and wait until the grant is present or the
/// user dismisses it. Returns true when capture may proceed.
pub fn request_screen_recording(guide: &ScreenRecordingGuide<'_>) -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::ask_screen_recording(guide.title, guide.message, guide.open_settings, guide.quit)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = guide;
        true
    }
}
