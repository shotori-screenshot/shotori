//! Clipboard operations are independent of screen capture. A successful
//! write must survive the caller exiting, including after a single CLI copy.

use crate::platform::BackendError;

#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
pub use wayland::{DAEMON_ARG, daemon_main};

#[cfg(target_os = "linux")]
const BACKEND: wayland::Wayland = wayland::Wayland;

/// A resident offer is optional. Dispatch before CLI parsing so a backend
/// without a helper never needs to register a hidden command.
pub fn run_helper(arg: Option<&std::ffi::OsStr>) -> Option<anyhow::Result<()>> {
    #[cfg(target_os = "linux")]
    if arg == Some(std::ffi::OsStr::new(DAEMON_ARG)) {
        return Some(daemon_main());
    }
    None
}

/// Decoded clipboard payload for `shotori pin --clipboard` / `Ctrl+V`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardData {
    Image { w: u32, h: u32, rgba: Vec<u8> },
    Text(String),
}

/// A port can support individual clipboard operations independently.
/// Borrowed bytes are valid only for the duration of the call. Complete
/// the native handoff before returning success.
pub trait ClipboardBackend {
    /// Choose raw RGBA8 or the already encoded PNG. The optional file URI
    /// is an interoperability hint for clients unable to paste large images.
    fn copy_image(
        &self,
        _w: u32,
        _h: u32,
        _rgba: &[u8],
        _png: &[u8],
        _file_uri: bool,
    ) -> anyhow::Result<()> {
        Err(BackendError::Unsupported("clipboard image copy").into())
    }

    fn copy_text(&self, _text: &str) -> anyhow::Result<()> {
        Err(BackendError::Unsupported("clipboard text copy").into())
    }

    fn read(&self) -> anyhow::Result<ClipboardData> {
        Err(BackendError::Unsupported("clipboard read").into())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_ownership_does_not_require_image_or_read_support() {
        #[derive(Default)]
        struct TextOwner(std::cell::RefCell<String>);
        impl ClipboardBackend for TextOwner {
            fn copy_text(&self, text: &str) -> anyhow::Result<()> {
                self.0.replace(text.to_owned());
                Ok(())
            }
        }

        let owner = TextOwner::default();
        let backend: &dyn ClipboardBackend = &owner;
        let text = String::from("OCR");
        backend.copy_text(&text).unwrap();
        drop(text);
        assert_eq!(
            backend.read().unwrap_err().downcast_ref(),
            Some(&BackendError::Unsupported("clipboard read"))
        );
        assert_eq!(
            backend
                .copy_image(1, 1, &[0; 4], &[], false)
                .unwrap_err()
                .downcast_ref(),
            Some(&BackendError::Unsupported("clipboard image copy"))
        );
        assert_eq!(*owner.0.borrow(), "OCR");
    }
}
