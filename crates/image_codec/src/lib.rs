//! Bounded image decoding and PNG, JPEG and WebP encoding.

pub use image::DynamicImage;
use image::{ImageDecoder, ImageReader, Limits};
use std::io::Cursor;

pub use ::platform::MAX_IMAGE_BYTES;
/// Long captures may span 20k logical pixels at up to 4x. Generated
/// collages must also be readable when reopened from history.
pub const MAX_IMAGE_SIDE: u32 = 80_000;
pub const HISTORY_PIXEL_BUDGET: u64 = 512 * 1024 * 1024;

pub fn decode(bytes: &[u8]) -> anyhow::Result<DynamicImage> {
    anyhow::ensure!(
        bytes.len() as u64 <= MAX_IMAGE_BYTES,
        "encoded image exceeds 128 MiB"
    );
    decode_with_budget(bytes, 256 * 1024 * 1024, false)
}

/// Check the already-encoded clipboard PNG before it can displace an
/// older snapshot. Consume through IEND with chunk checksums enabled,
/// without allocating another full-size RGBA image.
pub fn check_history_png(bytes: &[u8], width: u32, height: u32) -> anyhow::Result<()> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.ignore_checksums(false);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info()?;
    anyhow::ensure!(
        reader.info().size() == (width, height),
        "PNG dimensions do not match"
    );
    reader.finish()?;
    Ok(())
}

/// History can contain a full long capture, but only PNG is accepted.
pub fn decode_history(bytes: &[u8]) -> anyhow::Result<DynamicImage> {
    decode_with_budget(bytes, HISTORY_PIXEL_BUDGET, true)
}
fn decode_with_budget(bytes: &[u8], budget: u64, png: bool) -> anyhow::Result<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    anyhow::ensure!(
        !png || reader.format() == Some(image::ImageFormat::Png),
        "expected a PNG history image"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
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

    /// Choose a format before generating a name for a long capture or collage.
    /// Lossless WebP stores each dimension minus one in 14 bits. JPEG stores
    /// the dimension itself in 16 bits. PNG preserves the full raster.
    pub fn for_dimensions(self, w: u32, h: u32) -> Self {
        let side = w.max(h);
        match self {
            Self::Webp if side > 1 << 14 => Self::Png,
            Self::Jpeg if side > u32::from(u16::MAX) => Self::Png,
            _ => self,
        }
    }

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

/// Encode RGBA8 pixels into PNG, JPEG (composited over white), or lossless WebP.
pub fn encode_image(
    w: u32,
    h: u32,
    rgba: &[u8],
    format: ExportFormat,
    png_compression: PngCompression,
    jpeg_quality: u8,
) -> anyhow::Result<Vec<u8>> {
    // Explicit paths must keep their format. Reject an impossible JPEG
    // before allocating an RGB copy of the entire sheet.
    anyhow::ensure!(
        w > 0 && h > 0 && format.for_dimensions(w, h) == format,
        "unsupported {} dimensions {w}x{h}",
        format.id()
    );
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

    #[test]
    fn export_format_keeps_inclusive_encoder_limits_on_both_axes() {
        for (format, limit, expected) in [
            (ExportFormat::Webp, 16_384, image::ImageFormat::WebP),
            (ExportFormat::Jpeg, 65_535, image::ImageFormat::Jpeg),
        ] {
            for (w, h) in [(limit, 1), (1, limit)] {
                assert_eq!(format.for_dimensions(w, h), format);
                let rgba = vec![255; limit as usize * 4];
                let encoded = encode_image(w, h, &rgba, format, PngCompression::Fast, 90).unwrap();
                assert_eq!(image::guess_format(&encoded).unwrap(), expected);
            }
            for (w, h) in [(limit + 1, 1), (1, limit + 1)] {
                assert_eq!(format.for_dimensions(w, h), ExportFormat::Png);
                let rgba = vec![255; (limit + 1) as usize * 4];
                assert!(encode_image(w, h, &rgba, format, PngCompression::Fast, 90).is_err());
            }
        }
        for format in ExportFormat::ALL {
            assert!(encode_image(0, 1, &[], format, PngCompression::Fast, 90).is_err());
        }
    }

    #[test]
    fn bounded_pixel_expansion() {
        let mut png = Cursor::new(Vec::new());
        DynamicImage::new_luma8(12, 12)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        assert!(decode_with_budget(png.get_ref(), 512, false).is_err());
        assert_eq!(decode(png.get_ref()).unwrap().width(), 12);
        assert!(decode(b"invalid").is_err());
    }
}
