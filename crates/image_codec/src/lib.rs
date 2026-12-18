//! Bounded image decoding and PNG, JPEG and WebP encoding.
pub use ::platform::directory::private_dir;
use ::platform::directory::read_flags;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use rustix::fs::{Mode, OFlags, open};
use std::fs::File;
use std::io::{self, Cursor, Read};
use std::path::Path;

pub use ::platform::MAX_IMAGE_BYTES;
pub const MAX_CONFIG_BYTES: u64 = 2 * 1024 * 1024;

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

// Action scripts already run as the user. Keep ordinary paths and symlinks
// working, but never block the editor opening a FIFO returned by a script.
pub fn regular_image(path: &Path) -> anyhow::Result<Vec<u8>> {
    let file = File::from(open(path, read_flags(), Mode::empty())?);
    anyhow::ensure!(file.metadata()?.is_file(), "expected a regular image file");
    Ok(read_limited(file, MAX_IMAGE_BYTES)?)
}

pub fn decode(bytes: &[u8]) -> anyhow::Result<DynamicImage> {
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_IMAGE_BYTES,
        "encoded image exceeds 128 MiB"
    );
    decode_with_budget(bytes, 256 * 1024 * 1024, false)
}

pub fn history_png(path: &Path) -> anyhow::Result<DynamicImage> {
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

use anyhow::Context as _;
/// Supported file-save image formats. Clipboard and stdout exports stay PNG
/// (`image/png` is the Wayland clipboard contract).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ExportFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl ExportFormat {
    pub const ALL: [Self; 3] = [Self::Png, Self::Jpeg, Self::Webp];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Webp => "webp",
        }
    }

    pub const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }

    pub const fn filter_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Png => &["png"],
            Self::Jpeg => &["jpg", "jpeg"],
            Self::Webp => &["webp"],
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "png" => Some(Self::Png),
            "jpeg" | "jpg" => Some(Self::Jpeg),
            "webp" => Some(Self::Webp),
            _ => None,
        }
    }
}

/// Compression effort for saved PNG files.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PngCompression {
    Fast,
    #[default]
    Balanced,
    Best,
}

impl PngCompression {
    pub const ALL: [Self; 3] = [Self::Fast, Self::Balanced, Self::Best];

    pub const fn id(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Balanced => "balanced",
            Self::Best => "best",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|c| c.id() == id.trim())
    }

    pub const fn to_png(self) -> png::Compression {
        match self {
            Self::Fast => png::Compression::Fast,
            Self::Balanced => png::Compression::Balanced,
            Self::Best => png::Compression::High,
        }
    }
}

/// Encode RGBA8 pixels as PNG with balanced compression (the png crate's
/// default — the quality/size balance for files on disk)
pub fn encode_png(w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<Vec<u8>> {
    encode_png_with(w, h, rgba, png::Compression::Balanced)
}

/// The clipboard prioritizes latency. Both fast tiers use fdeflate,
/// but Fastest uses Up instead of trying four row filters. On the 4K UI
/// benchmark that saved ~11 ms (58 → 47 ms) at ~6% more bytes.
pub fn encode_clipboard_png(w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<Vec<u8>> {
    encode_png_with(w, h, rgba, png::Compression::Fastest)
}

/// Retain adaptive filtering for stored pin history and external actions.
pub fn encode_png_fast(w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<Vec<u8>> {
    encode_png_with(w, h, rgba, png::Compression::Fast)
}

fn encode_png_with(
    w: u32,
    h: u32,
    rgba: &[u8],
    compression: png::Compression,
) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(compression);
    let mut writer = enc.write_header().context("PNG header")?;
    writer.write_image_data(rgba).context("PNG data")?;
    writer.finish().context("PNG IEND chunk")?;
    Ok(out)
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

/// Encode RGBA8 pixels into PNG, JPEG (composited over white), or lossless WebP.
pub fn encode_image(
    w: u32,
    h: u32,
    rgba: &[u8],
    format: ExportFormat,
    png_compression: PngCompression,
    jpeg_quality: u8,
) -> anyhow::Result<Vec<u8>> {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    anyhow::ensure!(
        rgba.len() == expected,
        "RGBA buffer length {} does not match {}x{}x4",
        rgba.len(),
        w,
        h
    );
    match format {
        ExportFormat::Png => encode_png_with(w, h, rgba, png_compression.to_png()),
        ExportFormat::Jpeg => {
            let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
            for &[r, g, b, alpha] in rgba.as_chunks::<4>().0 {
                let a = u16::from(alpha);
                if a == 255 {
                    rgb.extend_from_slice(&[r, g, b]);
                } else {
                    let blend = |c: u8| ((u16::from(c) * a + 255 * (255 - a) + 127) / 255) as u8;
                    rgb.push(blend(r));
                    rgb.push(blend(g));
                    rgb.push(blend(b));
                }
            }
            let mut out = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(
                &mut out,
                jpeg_quality.clamp(1, 100),
            )
            .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .context("JPEG encode")?;
            Ok(out)
        }
        ExportFormat::Webp => {
            let mut out = Vec::new();
            image::codecs::webp::WebPEncoder::new_lossless(&mut out)
                .encode(rgba, w, h, image::ExtendedColorType::Rgba8)
                .context("WebP encode")?;
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::Permissions;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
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
