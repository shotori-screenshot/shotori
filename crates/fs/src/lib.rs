//! Bounded file access for configuration and image inputs.
use anyhow::Context as _;
use image_codec::{MAX_IMAGE_BYTES, encode_png};
use std::{
    io::{self, Read},
    path::Path,
};
use system::{DirectoryBackend, System};
pub const MAX_CONFIG_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_HISTORY_BYTES: u64 = 520 * 1024 * 1024;

pub fn private_dir(path: &Path) -> io::Result<()> {
    System::private_dir(path)
}

/// On Unix syncing a staged file does not persist the rename in its
/// parent. Windows uses the file flush and native replacement operation.
pub fn sync_private_dir(path: &Path) -> io::Result<()> {
    if cfg!(unix) {
        System::open_history(path)?.sync_all()?;
    }
    Ok(())
}

pub fn read_limited(reader: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("input exceeds {limit} bytes"),
        ));
    }
    Ok(bytes)
}

pub fn config_text(path: &Path) -> io::Result<String> {
    let file = System::open_input(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    String::from_utf8(read_limited(file, MAX_CONFIG_BYTES)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

// Action scripts already run as the user. Keep ordinary paths and symlinks
// working, but never block the editor opening a FIFO returned by a script.
pub fn regular_image(path: &Path) -> anyhow::Result<Vec<u8>> {
    let file = System::open_input(path)?;
    anyhow::ensure!(file.metadata()?.is_file(), "expected a regular image file");
    Ok(read_limited(file, MAX_IMAGE_BYTES)?)
}

pub fn history_png(path: &Path) -> anyhow::Result<image_codec::DynamicImage> {
    // History must round-trip the largest long capture. Allow a little
    // overhead for incompressible PNG rows and chunk headers.
    let file = System::open_history(path)?;
    anyhow::ensure!(
        file.metadata()?.is_file(),
        "expected a regular history image"
    );
    let bytes = read_limited(file, MAX_HISTORY_BYTES)?;
    image_codec::decode_history(&bytes)
}

/// Encode RGBA8 pixels as PNG and write to `path` — the user-chosen save
/// location from the file dialog. Overwrites plainly: the dialog has
/// already asked for confirmation. (The pre-dialog fixed-path writer used
/// atomic `create_new` + suffixes against concurrent instances; with a
/// picker in front, collisions are the dialog's business.)
pub fn save_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<()> {
    // Balanced tier on purpose: saved files are kept and shared, so size
    // beats encode time (sub-second anyway, ~0.2 s on a 1440p screen).
    // Fast tier measured +14% on real desktop content, up to multi-MB on
    // gradients/photos.
    let bytes = encode_png(w, h, rgba)?;
    std::fs::write(path, &bytes)
        .with_context(|| format!("writing {} ({} KB)", path.display(), bytes.len() / 1024))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_reads() {
        assert_eq!(read_limited(&b"abc"[..], 3).unwrap(), b"abc");
        assert!(read_limited(&b"abcd"[..], 3).is_err());
    }
    #[test]
    fn action_images_accept_regular_symlinks_but_reject_special_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image");
        let alias = dir.path().join("alias");
        std::fs::write(&path, b"image").unwrap();
        System::symlink(&path, &alias).unwrap();
        assert_eq!(regular_image(&alias).unwrap(), b"image");
        assert!(regular_image(Path::new("/dev/null")).is_err());
        assert!(regular_image(dir.path()).is_err());
        assert!(history_png(&alias).is_err());
    }
}
