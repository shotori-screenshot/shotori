//! Clipboard operations are independent of screen capture. A successful
//! write must survive the caller exiting, including after a single CLI copy.

pub use ::platform::clipboard::{ClipboardBackend, ClipboardData};

use platform::driver::Platform;

fn backend() -> impl ClipboardBackend {
    desktop::backend().clipboard(decode_image)
}

fn decode_image(bytes: &[u8]) -> anyhow::Result<ClipboardData> {
    let rgba = image_codec::decode(bytes)?.into_rgba8();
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
    desktop::backend().clipboard_helper(arg)
}

pub fn copy_image(w: u32, h: u32, rgba: &[u8], png: &[u8]) -> anyhow::Result<()> {
    let file_uri = settings::current().export().clipboard_file_uri;
    backend().copy_image(w, h, rgba, png, file_uri)
}

pub fn copy_text(text: String) -> anyhow::Result<()> {
    backend().copy_text(&text)
}

pub fn copy_file(path: &std::path::Path) -> anyhow::Result<()> {
    backend().copy_file(path)
}

pub fn read_clipboard() -> anyhow::Result<ClipboardData> {
    use platform::clipboard::Format::*;
    backend().read(&[Png, Webp, Jpeg, Bmp, Tiff, Text])
}
