//! Limits at the point where external bytes enter Shotori.
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use rustix::fs::{Mode, OFlags, open};
use std::fs::{DirBuilder, File, Permissions};
use std::io::{self, Cursor, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::Path;

pub(crate) const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
pub(crate) const MAX_CONFIG_BYTES: u64 = 2 * 1024 * 1024;

pub(crate) fn read_limited(reader: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("input exceeds {limit} bytes"),
        ));
    }
    Ok(bytes)
}

pub(crate) fn config_text(path: &Path) -> io::Result<String> {
    let file = File::from(open(path, read_flags(), Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    String::from_utf8(read_limited(file, MAX_CONFIG_BYTES)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn read_flags() -> OFlags {
    OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY
}

fn check_owner(file: &File) -> io::Result<()> {
    if file.metadata()?.uid() != rustix::process::geteuid().as_raw() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a file owned by the current user",
        ));
    }
    Ok(())
}

pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected absolute directory",
        ));
    }
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    // Check ownership and change permissions on the same open directory.
    let dir = File::from(open(
        path,
        read_flags() | OFlags::NOFOLLOW | OFlags::DIRECTORY,
        Mode::empty(),
    )?);
    check_owner(&dir)?;
    if dir.metadata()?.mode() & 0o777 != 0o700 {
        dir.set_permissions(Permissions::from_mode(0o700))?;
    }
    Ok(())
}

// Action scripts already run as the user. Keep ordinary paths and symlinks
// working, but never block the editor opening a FIFO returned by a script.
pub(crate) fn regular_image(path: &Path) -> anyhow::Result<Vec<u8>> {
    let file = File::from(open(path, read_flags(), Mode::empty())?);
    anyhow::ensure!(file.metadata()?.is_file(), "expected a regular image file");
    Ok(read_limited(file, MAX_IMAGE_BYTES)?)
}

pub(crate) fn decode(bytes: &[u8]) -> anyhow::Result<DynamicImage> {
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_IMAGE_BYTES,
        "encoded image exceeds 128 MiB"
    );
    decode_with_budget(bytes, 256 * 1024 * 1024, false)
}

pub(crate) fn history_png(path: &Path) -> anyhow::Result<DynamicImage> {
    // History must round-trip the largest long capture. Allow a little
    // overhead for incompressible PNG rows and chunk headers.
    let file = File::from(open(path, read_flags() | OFlags::NOFOLLOW, Mode::empty())?);
    anyhow::ensure!(
        file.metadata()?.is_file(),
        "expected a regular history image"
    );
    let bytes = read_limited(file, 520 * 1024 * 1024)?;
    decode_with_budget(&bytes, 512 * 1024 * 1024, true)
}

fn decode_with_budget(bytes: &[u8], budget: u64, png: bool) -> anyhow::Result<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    anyhow::ensure!(
        !png || reader.format() == Some(image::ImageFormat::Png),
        "expected a PNG history image"
    );
    let mut limits = Limits::default();
    // Long captures may span 20k logical pixels at up to 4x.
    limits.max_image_width = Some(80_000);
    limits.max_image_height = Some(80_000);
    limits.max_alloc = Some(budget);
    reader.limits(limits);
    let decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    // Grayscale or indexed inputs expand when converted for display.
    anyhow::ensure!(
        w > 0
            && h > 0
            && u64::from(w) * u64::from(h) <= budget / 4
            && decoder.total_bytes() <= budget,
        "image dimensions {w}x{h} exceed the pixel budget"
    );
    Ok(DynamicImage::from_decoder(decoder)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_reads_and_pixel_expansion() {
        assert_eq!(read_limited(&b"abc"[..], 3).unwrap(), b"abc");
        assert!(read_limited(&b"abcd"[..], 3).is_err());
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_luma8(12, 12)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        assert!(decode_with_budget(png.get_ref(), 512, false).is_err());
        assert_eq!(decode(png.get_ref()).unwrap().width(), 12);
        assert!(decode(b"invalid").is_err());
    }
    #[test]
    fn action_images_accept_regular_symlinks_but_reject_special_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image");
        let alias = dir.path().join("alias");
        std::fs::write(&path, b"image").unwrap();
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        assert_eq!(regular_image(&alias).unwrap(), b"image");
        assert!(regular_image(Path::new("/dev/null")).is_err());
        assert!(regular_image(dir.path()).is_err());
        assert!(history_png(&alias).is_err());
    }

    #[test]
    fn cache_directory_is_private_and_does_not_follow_links() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("cache");
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(private_dir(&link).is_err());
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o755);
        private_dir(&path).unwrap();
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o700);
    }
}
