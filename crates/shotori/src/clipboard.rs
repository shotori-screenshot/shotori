//! Clipboard operations are independent of screen capture. A successful
//! write must survive the caller exiting, including after a single CLI copy.

pub use ::platform::clipboard::{ClipboardBackend, ClipboardData};

#[cfg(target_os = "linux")]
use crate::platform::native::clipboard as native;
#[cfg(target_os = "linux")]
pub use native::{DAEMON_ARG, daemon_main};

#[cfg(target_os = "linux")]
const BACKEND: native::Backend = native::Backend { decode_image };

fn decode_image(bytes: &[u8]) -> anyhow::Result<ClipboardData> {
    let rgba = crate::model::input::decode(bytes)?.into_rgba8();
    let (w, h) = rgba.dimensions();
    anyhow::ensure!(w > 0 && h > 0, "clipboard image has zero dimensions");
    Ok(ClipboardData::Image {
        w,
        h,
        rgba: rgba.into_raw(),
    })
}

/// A resident offer is optional. Dispatch before CLI parsing so a backend
/// without a helper never needs to register a hidden command.
pub fn run_helper(arg: Option<&std::ffi::OsStr>) -> Option<anyhow::Result<()>> {
    #[cfg(target_os = "linux")]
    if arg == Some(std::ffi::OsStr::new(DAEMON_ARG)) {
        return Some(daemon_main());
    }
    None
}

pub fn copy_image(w: u32, h: u32, rgba: &[u8], png: &[u8]) -> anyhow::Result<()> {
    let file_uri = crate::model::settings::current()
        .export()
        .clipboard_file_uri;
    BACKEND.copy_image(w, h, rgba, png, file_uri)
}

pub fn copy_text(text: String) -> anyhow::Result<()> {
    BACKEND.copy_text(&text)
}

pub fn read_clipboard() -> anyhow::Result<ClipboardData> {
    BACKEND.read()
}
