use crate::BackendError;
/// Decoded clipboard payload for `shotori pin --clipboard` / `Ctrl+V`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardData {
    Image { w: u32, h: u32, rgba: Vec<u8> },
    Text(String),
}

/// Ordered by the caller. Native backends translate each choice to local formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Webp,
    Jpeg,
    Bmp,
    Tiff,
    Text,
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

    fn copy_file(&self, _path: &std::path::Path) -> anyhow::Result<()> {
        Err(BackendError::Unsupported("clipboard file copy").into())
    }

    fn read(&self, _preferences: &[Format]) -> anyhow::Result<ClipboardData> {
        Err(BackendError::Unsupported("clipboard read").into())
    }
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
            backend.read(&[]).unwrap_err().downcast_ref(),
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
