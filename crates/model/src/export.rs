//! # Export pipeline: logical selection → physical-pixel crop → image encode → disk
//!
//! A collection of pure functions (no Wayland/UI window access) → unit
//! testable with synthetic pixels. Callers (the overlay) only pass the window
//! scale factor and handle error reporting.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use ::geometry::*;
use anyhow::Context as _;

use crate::settings::{
    DEFAULT_FILENAME_TEMPLATE, ExportFormat, ExportSettings, validate_filename_template,
};

/// Logical selection → physical-pixel crop.
/// Coordinates are scaled, rounded and clamped into the capture; an empty
/// selection returns `None`.
pub fn crop(
    rgba: &[u8],
    cap_w: u32,
    cap_h: u32,
    bounds: Bounds<Pixels>,
    scale: f32,
) -> Option<(u32, u32, Vec<u8>)> {
    let area = PixelCrop::new(cap_w, cap_h, bounds, scale)?;
    Some((area.width, area.height, area.copy_from(rgba)?))
}

/// Keep the rounded origin with the crop. The image editor needs it for
/// native-resolution ink and can check for an empty crop before allocating.
pub(crate) struct PixelCrop {
    pub(crate) x: u32,
    pub(crate) y: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    source: (u32, u32),
}

impl PixelCrop {
    pub(crate) fn new(cap_w: u32, cap_h: u32, bounds: Bounds<Pixels>, scale: f32) -> Option<Self> {
        let clamp =
            |edge: Pixels, max: u32| (f32::from(edge) * scale).round().clamp(0., max as f32) as u32;
        let x = clamp(bounds.left(), cap_w);
        let y = clamp(bounds.top(), cap_h);
        let width = clamp(bounds.right(), cap_w).saturating_sub(x);
        let height = clamp(bounds.bottom(), cap_h).saturating_sub(y);
        (width > 0 && height > 0).then_some(Self {
            x,
            y,
            width,
            height,
            source: (cap_w, cap_h),
        })
    }

    pub(crate) fn copy_from(&self, rgba: &[u8]) -> Option<Vec<u8>> {
        let stride = (self.source.0 as usize).checked_mul(4)?;
        if stride.checked_mul(self.source.1 as usize)? != rgba.len() {
            return None;
        }
        let row_bytes = self.width as usize * 4;
        let mut out = Vec::new();
        out.try_reserve_exact(self.height as usize * row_bytes)
            .ok()?;
        for row in 0..self.height as usize {
            let start = (self.y as usize + row) * stride + self.x as usize * 4;
            out.extend_from_slice(&rgba[start..start + row_bytes]);
        }
        Some(out)
    }
}

pub use ::fs::save_png;
pub use image_codec::{encode_clipboard_png, encode_image, encode_png, encode_png_fast};

/// Infer the image format from `path`'s extension, falling back to `fallback`
/// when unknown or missing.
pub fn format_for_path(path: &Path, fallback: ExportFormat) -> ExportFormat {
    path.extension()
        .and_then(|ext| ext.to_str())
        .and_then(ExportFormat::from_id)
        .unwrap_or(fallback)
}

/// Format a filename stem (without extension) from a template, timestamp, and
/// physical dimensions. Never panics and never produces path separators: any
/// invalid template or formatting failure degrades to `DEFAULT_FILENAME_TEMPLATE`.
pub fn format_filename_stem(
    template: &str,
    now: chrono::DateTime<chrono::Local>,
    w: u32,
    h: u32,
) -> String {
    let try_render = |tpl: &str| -> Option<String> {
        validate_filename_template(tpl).ok()?;
        let sub = tpl
            .replace("{w}", &w.to_string())
            .replace("{h}", &h.to_string());
        let mut out = String::new();
        write!(&mut out, "{}", now.format(&sub)).ok()?;
        let trimmed = out.trim();
        if trimmed.is_empty()
            || trimmed == "."
            || trimmed == ".."
            || trimmed.contains(['/', '\\', '\0'])
        {
            return None;
        }
        Some(trimmed.to_owned())
    };
    try_render(template)
        .or_else(|| try_render(DEFAULT_FILENAME_TEMPLATE))
        .unwrap_or_else(|| format!("Shotori_{w}x{h}"))
}

/// Match the suggested extension to the format a direct save would use.
pub fn suggested_filename_for(
    export: &ExportSettings,
    now: chrono::DateTime<chrono::Local>,
    w: u32,
    h: u32,
) -> String {
    let stem = format_filename_stem(&export.filename_template, now, w, h);
    format!("{stem}.{}", export.format.for_dimensions(w, h).extension())
}

/// Format a suggested filename using the active `[export]` settings.
pub fn suggested_filename(w: u32, h: u32) -> String {
    suggested_filename_for(
        crate::settings::current().export(),
        chrono::Local::now(),
        w,
        h,
    )
}

fn encode_for_path(
    path: &Path,
    w: u32,
    h: u32,
    rgba: &[u8],
    export: &ExportSettings,
) -> anyhow::Result<Vec<u8>> {
    encode_image(
        w,
        h,
        rgba,
        format_for_path(path, export.format),
        export.png_compression,
        export.jpeg_quality,
    )
}

/// Encode and write `rgba` to `path`, choosing format from `path`'s extension
/// (or `export.format` when extensionless/unrecognized).
pub fn save_image_with(
    path: &Path,
    w: u32,
    h: u32,
    rgba: &[u8],
    export: &ExportSettings,
) -> anyhow::Result<()> {
    let bytes = encode_for_path(path, w, h, rgba, export)?;
    ::fs::write_image(path, &bytes)
}

/// A picker that returned an extensionless path cannot have confirmed
/// replacing the file that matches the completed name.
pub fn save_new_image(path: &Path, w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<()> {
    let bytes = encode_for_path(path, w, h, rgba, crate::settings::current().export())?;
    ::fs::write_new_image(path, &bytes)
}

/// Encode and write `rgba` to `path` using the active `[export]` settings.
pub fn save_image(path: &Path, w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<()> {
    save_image_with(path, w, h, rgba, crate::settings::current().export())
}

/// Atomically create a uniquely named file inside `dir` (`{stem}.{ext}`, then
/// `{stem}_1.{ext}`, `{stem}_2.{ext}`, …) so rapid consecutive direct saves
/// never overwrite an existing screenshot (issue #42).
pub fn save_to_dir_with(
    dir: &Path,
    stem: &str,
    w: u32,
    h: u32,
    rgba: &[u8],
    export: &ExportSettings,
) -> anyhow::Result<PathBuf> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("creating save directory {}", dir.display()))?;
    let format = export.format.for_dimensions(w, h);
    let bytes = encode_image(
        w,
        h,
        rgba,
        format,
        export.png_compression,
        export.jpeg_quality,
    )?;
    let ext = format.extension();
    let names = (0..10_000).map(|attempt| {
        if attempt == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}_{attempt}.{ext}")
        }
    });
    ::fs::write_unique_image(dir, names, &bytes)
}

/// Use the same generated-name policy for explicit CLI directories and automatic saves.
pub fn save_to_dir(
    dir: &Path,
    w: u32,
    h: u32,
    rgba: &[u8],
    export: &ExportSettings,
) -> anyhow::Result<PathBuf> {
    let stem = format_filename_stem(&export.filename_template, chrono::Local::now(), w, h);
    save_to_dir_with(dir, &stem, w, h, rgba, export)
}

/// Save directly into the configured default folder without opening a file
/// dialog (issue #42).
pub fn save_to_default_dir(w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<PathBuf> {
    let settings = crate::settings::current();
    let export = settings.export();
    save_to_dir(&export.resolved_save_dir()?, w, h, rgba, export)
}

#[cfg(test)]
mod tests {
    use super::{
        crop, encode_image, format_filename_stem, format_for_path, save_image_with, save_png,
        save_to_dir_with, suggested_filename_for,
    };
    use crate::settings::{ExportFormat, ExportSettings, PngCompression};
    use ::geometry::{Bounds, Pixels, point, px, size};
    use chrono::TimeZone as _;
    use std::path::Path;

    /// 4×3 synthetic image: pixel value = (x, y, 0, 255) for easy
    /// coordinate-mapping assertions
    fn gradient_4x3() -> (u32, u32, Vec<u8>) {
        let (w, h) = (4u32, 3u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                rgba[i] = x as u8;
                rgba[i + 1] = y as u8;
                rgba[i + 2] = 0;
                rgba[i + 3] = 255;
            }
        }
        (w, h, rgba)
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    #[test]
    fn crop_scale1_extracts_exact_pixels() {
        let (w, h, rgba) = gradient_4x3();
        let (cw, ch, out) = crop(&rgba, w, h, bounds(1., 1., 2., 1.), 1.0).unwrap();
        assert_eq!((cw, ch), (2, 1));
        // two pixels: (1,1) and (2,1)
        assert_eq!(&out[..4], &[1, 1, 0, 255]);
        assert_eq!(&out[4..8], &[2, 1, 0, 255]);
    }

    #[test]
    fn crop_scale2_logical_to_physical() {
        let (w, h, rgba) = gradient_4x3();
        // logical (0.5, 0.5) size 1×1 → physical x∈[1,3) y∈[1,3) → 2×2 pixels
        let (cw, ch, out) = crop(&rgba, w, h, bounds(0.5, 0.5, 1., 1.), 2.0).unwrap();
        assert_eq!((cw, ch), (2, 2));
        assert_eq!(&out[..4], &[1, 1, 0, 255]); // first row, leftmost (1,1)
        assert_eq!(&out[4..8], &[2, 1, 0, 255]); // (2,1)
    }

    #[test]
    fn crop_clamps_out_of_bounds() {
        let (w, h, rgba) = gradient_4x3();
        // bottom-right beyond the capture: clamped to (4,3), yields 2×2
        let (cw, ch, _) = crop(&rgba, w, h, bounds(2., 1., 99., 99.), 1.0).unwrap();
        assert_eq!((cw, ch), (2, 2));
    }

    #[test]
    fn crop_empty_selection_returns_none() {
        let (w, h, rgba) = gradient_4x3();
        assert!(crop(&rgba, w, h, bounds(4., 0., 4., 3.), 1.0).is_none()); // zero width
        assert!(crop(&rgba, w, h, bounds(0., 3., 4., 0.), 1.0).is_none()); // zero height
    }

    #[test]
    fn clipboard_png_roundtrips_alpha_and_rejects_short_rows() {
        let (w, h, mut pixels) = gradient_4x3();
        pixels[3] = 0;
        pixels[7] = 127;
        let png = super::encode_clipboard_png(w, h, &pixels).unwrap();
        let decoded = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!(decoded.dimensions(), (w, h));
        assert_eq!(decoded.into_raw(), pixels);
        assert!(super::encode_clipboard_png(w, h, &pixels[1..]).is_err());
    }

    #[test]
    fn png_encodes_and_reads_back() {
        let (w, h, rgba) = gradient_4x3();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("roundtrip.png");
        save_png(&path, w, h, &rgba).unwrap();

        let img = image::open(&path).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (w, h));
        assert_eq!(img.get_pixel(2, 1).0, [2, 1, 0, 255]);
    }

    #[test]
    fn jpeg_and_webp_encode_and_decode_cleanly() {
        let (w, h, _) = gradient_4x3();
        // Translucent red pixel (255, 0, 0, 0) composites to white in JPEG
        // while staying lossless RGBA in WebP.
        let mut rgba = vec![200u8; (w * h * 4) as usize];
        rgba[..4].copy_from_slice(&[255, 0, 0, 0]);

        let jpg = encode_image(w, h, &rgba, ExportFormat::Jpeg, PngCompression::Fast, 95).unwrap();
        let decoded_jpg = image::load_from_memory(&jpg).unwrap().to_rgb8();
        assert_eq!(decoded_jpg.dimensions(), (w, h));
        assert!(decoded_jpg.get_pixel(0, 0).0.iter().all(|&c| c >= 250));

        let webp = encode_image(w, h, &rgba, ExportFormat::Webp, PngCompression::Best, 90).unwrap();
        let decoded_webp = image::load_from_memory(&webp).unwrap().to_rgba8();
        assert_eq!(decoded_webp.dimensions(), (w, h));
        assert_eq!(decoded_webp.get_pixel(0, 0).0, [255, 0, 0, 0]);
    }

    #[test]
    fn format_for_path_honors_extension_and_fallback() {
        assert_eq!(
            format_for_path(Path::new("shot.jpg"), ExportFormat::Png),
            ExportFormat::Jpeg
        );
        assert_eq!(
            format_for_path(Path::new("shot.JPEG"), ExportFormat::Png),
            ExportFormat::Jpeg
        );
        assert_eq!(
            format_for_path(Path::new("shot.webp"), ExportFormat::Png),
            ExportFormat::Webp
        );
        assert_eq!(
            format_for_path(Path::new("shot.unknown"), ExportFormat::Webp),
            ExportFormat::Webp
        );
    }

    #[test]
    fn filename_stem_substitutes_dimensions_and_falls_back_on_bad_template() {
        let now = chrono::Local
            .with_ymd_and_hms(2026, 11, 14, 9, 5, 7)
            .single()
            .unwrap();
        assert_eq!(
            format_filename_stem("Clip_%Y%m%d_{w}x{h}", now, 1920, 1080),
            "Clip_20261114_1920x1080"
        );
        // Invalid template (contains path separator) degrades safely to factory
        let fallback = format_filename_stem("../escape", now, 800, 600);
        assert!(fallback.starts_with("Shotori_2026-11-14_09-05-07"));
    }

    #[test]
    fn oversized_exports_preserve_pixels_and_avoid_png_collisions() -> anyhow::Result<()> {
        for (format, w, h) in [
            (ExportFormat::Webp, 1, 16_385),
            (ExportFormat::Jpeg, 65_536, 1),
        ] {
            let root = tempfile::tempdir()?;
            let export = ExportSettings {
                format,
                filename_template: "Shot_{w}x{h}".into(),
                ..Default::default()
            };
            let stem = format!("Shot_{w}x{h}");
            let now = chrono::Local::now();
            let name = suggested_filename_for(&export, now, w, h);
            assert_eq!(name, format!("{stem}.png"));
            let existing = root.path().join(name);
            std::fs::write(&existing, b"original")?;
            let rgba = [120, 30, 210, 70].repeat((w * h) as usize);
            let saved = save_to_dir_with(root.path(), &stem, w, h, &rgba, &export)?;
            assert_eq!(saved, root.path().join(format!("{stem}_1.png")));
            assert_eq!(std::fs::read(existing)?, b"original");
            let image = image_codec::decode_history(&std::fs::read(saved)?)?.into_rgba8();
            assert_eq!(image.dimensions(), (w, h));
            assert_eq!(image.into_raw(), rgba);
            assert_eq!(
                suggested_filename_for(&export, now, 1, 1),
                format!("Shot_1x1.{}", format.extension())
            );
        }
        Ok(())
    }

    #[test]
    fn oversized_explicit_exports_leave_existing_files_untouched() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        for (name, h) in [("chosen.webp", 16_385), ("chosen.JPEG", 65_536)] {
            let file = root.path().join(name);
            std::fs::write(&file, b"original")?;
            let rgba = vec![255; h as usize * 4];
            assert!(save_image_with(&file, 1, h, &rgba, &ExportSettings::default()).is_err());
            assert_eq!(std::fs::read(file)?, b"original");
        }
        assert_eq!(std::fs::read_dir(root.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn appended_image_extension_never_overwrites_or_renames() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("chosen.png");
        let (w, h, rgba) = gradient_4x3();
        super::save_new_image(&path, w, h, &rgba)?;
        assert_eq!(image::open(&path)?.into_rgba8().into_raw(), rgba);
        let first = std::fs::read(&path)?;
        let err = super::save_new_image(&path, 1, 1, &[0; 4]).unwrap_err();
        assert_eq!(
            err.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(path)?, first);
        assert_eq!(std::fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn concurrent_directory_exports_keep_every_image() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path();
        let start = std::sync::Barrier::new(8);
        let original = dir.join("same.png");
        std::fs::write(&original, b"existing")?;
        std::thread::scope(|scope| {
            for i in 0..8 {
                let start = &start;
                scope.spawn(move || {
                    let pixels = [i, 42, 100, 255];
                    let export = ExportSettings {
                        filename_template: "same".into(),
                        ..Default::default()
                    };
                    start.wait();
                    let path = super::save_to_dir(dir, 1, 1, &pixels, &export).unwrap();
                    assert_eq!(image::open(path).unwrap().to_rgba8().into_raw(), pixels);
                });
            }
        });
        assert_eq!(std::fs::read(original)?, b"existing");
        let mut tones = Vec::new();
        for n in 1..=8 {
            let image = image::open(dir.join(format!("same_{n}.png")))?.into_rgba8();
            tones.push(image.get_pixel(0, 0)[0]);
        }
        tones.sort_unstable();
        assert_eq!(tones, (0..8).collect::<Vec<_>>());
        assert_eq!(std::fs::read_dir(dir)?.count(), 9);
        Ok(())
    }

    #[test]
    fn save_to_dir_creates_missing_folders_and_suffixes_collisions() {
        let (w, h, rgba) = gradient_4x3();
        let root = tempfile::tempdir().unwrap();
        let nested = root.path().join("sub/shots");
        let export = ExportSettings {
            format: ExportFormat::Webp,
            ..ExportSettings::default()
        };

        let p0 = save_to_dir_with(&nested, "Shot_test", w, h, &rgba, &export).unwrap();
        let p1 = save_to_dir_with(&nested, "Shot_test", w, h, &rgba, &export).unwrap();
        let p2 = save_to_dir_with(&nested, "Shot_test", w, h, &rgba, &export).unwrap();

        assert_eq!(p0.file_name().unwrap(), "Shot_test.webp");
        assert_eq!(p1.file_name().unwrap(), "Shot_test_1.webp");
        assert_eq!(p2.file_name().unwrap(), "Shot_test_2.webp");

        // Explicit extension override on save_image_with writes valid JPEG
        let jpg_path = nested.join("custom.jpg");
        save_image_with(&jpg_path, w, h, &rgba, &export).unwrap();
        assert_eq!(image::open(&jpg_path).unwrap().width(), w);
    }
}
