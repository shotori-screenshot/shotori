//! # Platform: compositor and desktop integration
//!
//! Everything that talks past gpui to the outside world, behind
//! platform-neutral signatures:
//! - [`capture`]: desktop backend, normalized frames and output metadata
//! - [`display`]: match backend identities to GPUI display UUIDs
//! - `surface`: desktop roles, keyboard policy and native hit regions
//! - `preview`: optional static frame and early input handoff
//! - `pin`: scene ownership and control transport
//! - `diagnostics`: advertised desktop and window discovery provider
//! - [`effects`]: temporary compositor transparency & blur guard (shared by
//!   one-shot capture and scroll capture)
//! - [`windowsnap`]: window-rect backends for click-to-capture —
//!   niri / sway / Hyprland IPC
//! - [`scroll_capture`]: manual scrolling with repeated region
//!   capture on one dedicated connection

pub mod capture;
pub(crate) mod diagnostics;
pub mod display;
pub mod effects;
pub(crate) mod pin;
pub(crate) mod preview;
pub(crate) mod process;
pub mod scroll_capture;
pub(crate) mod surface;
#[cfg(target_os = "linux")]
pub(crate) mod wayland_wait;
pub mod windowsnap;

/// Recoverable native failures. Downcast the anyhow error to distinguish
/// an explicit permission decision from an unsupported operation. Keep
/// ordinary transport and conversion errors intact for diagnostics.
#[derive(Debug, PartialEq, Eq)]
pub enum BackendError {
    PermissionDenied(&'static str),
    Unsupported(&'static str),
}

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PermissionDenied(op) => write!(f, "permission denied for {op}"),
            Self::Unsupported(op) => write!(f, "backend does not support {op}"),
        }
    }
}

impl std::error::Error for BackendError {}
