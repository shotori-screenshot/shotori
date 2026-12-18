//! Desktop contracts shared by applications and native drivers.
pub mod capture;
pub mod clipboard;
pub mod diagnostics;
pub mod driver;
pub mod effects;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(test, feature = "test-support"))]
pub mod mock;
pub mod pin;
pub mod preview;
pub mod scroll;
pub mod surface;
pub mod system;
pub mod windowsnap;

pub const APP_ID: &str = "shotori";
pub const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;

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

/// Boot timing trace for startup profiling, gated on `SHOTORI_BOOT=1`.
/// The epoch is the first call (main entry); every `boot_mark` prints
/// cumulative milliseconds since then, so consecutive labels read as a
/// phase breakdown of "exec to selectable layer".
pub fn boot_mark(label: &str) {
    use std::sync::OnceLock;
    use std::time::Instant;
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    if std::env::var_os("SHOTORI_BOOT").is_none() {
        return;
    }
    let epoch = *EPOCH.get_or_init(Instant::now);
    eprintln!(
        "[boot] {:>8.1} ms  {}",
        epoch.elapsed().as_secs_f64() * 1e3,
        label
    );
}

/// A tray or pin board can outlive many helpers. Wait without holding up
/// the UI; on parent exit the OS adopts any children still serving data.
pub fn reap_child(mut child: std::process::Child) {
    if let Err(error) = std::thread::Builder::new()
        .name("shotori-reaper".into())
        .spawn(move || {
            if let Err(error) = child.wait() {
                eprintln!("[shotori] reaping child failed: {error}");
            }
        })
    {
        eprintln!("[shotori] starting child reaper failed: {error}");
    }
}
