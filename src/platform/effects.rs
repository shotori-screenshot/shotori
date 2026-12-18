//! Capture policy is shared. Each native driver owns any temporary
//! desktop changes and restores them when its capture scope ends.
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::{EFFECTS_SETTLE_DELAY, EffectsGuard, detected_builtin_compositor};

/// How Shotori disables compositor window transparency and background blur.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum EffectsMode {
    /// Automatically disable and restore transparency/blur on supported
    /// compositors (Hyprland IPC, niri IPC, KDE KWin D-Bus).
    Auto,
    /// Execute user-configured shell commands on capture start and end.
    Custom,
    /// Leave compositor transparency and blur untouched.
    #[default]
    Off,
}

/// Platform-level transparency/blur guard configuration.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct EffectsConfig {
    pub mode: EffectsMode,
    pub enter_command: Option<String>,
    pub exit_command: Option<String>,
}

impl EffectsConfig {
    /// Disabled configuration (no compositor IPC or shell hooks run).
    pub const fn off() -> Self {
        Self {
            mode: EffectsMode::Off,
            enter_command: None,
            exit_command: None,
        }
    }
}

/// Output-local logical region passed for scroll-capture scoping and custom
/// `SHOTORI_SCROLL_*` hook variables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureRegion {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Whether the effects guard covers all outputs (one-shot capture) or a
/// single scroll-capture selection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EffectsScope {
    AllOutputs,
    ScrollRegion { output: String, rect: CaptureRegion },
}
