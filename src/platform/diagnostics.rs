//! Snapshot advertised session metadata without opening IPC connections.
pub(crate) struct Session {
    pub protocol: &'static str,
    pub display: String,
    pub desktop: String,
    pub snap_backend: Option<&'static str>,
}

#[cfg(target_os = "linux")]
pub(crate) fn session() -> Session {
    let display = std::env::var("WAYLAND_DISPLAY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_default();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            std::env::var("XDG_SESSION_DESKTOP")
                .ok()
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or_default();
    Session {
        protocol: "Wayland",
        display,
        desktop,
        snap_backend: super::windowsnap::advertised_backend(),
    }
}
