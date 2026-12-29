//! Standalone image annotation session backed by a cached image rather than a
//! live desktop capture. Preview frames composite the image onto a neutral
//! monitor-sized backdrop so every native overlay host works identically without
//! capturing the screen, while exports rasterize directly against the original
//! full-resolution source pixels so scaled previews never lose fidelity.

use super::*;
use crate::export::PixelCrop;
use ::platform::capture::OutputInfo;
use anyhow::{Context, Result, ensure};

pub(super) struct ImageSource {
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) rgba: Arc<[u8]>,
    pub(super) anchor: Bounds<Pixels>,
}

impl ImageSource {
    fn scale(&self) -> f32 {
        self.width as f32 / f32::from(self.anchor.size.width)
    }

    pub(super) fn crop(&self, selection: Selection) -> Option<PixelCrop> {
        let mut local = selection.bounds()?;
        local.origin -= self.anchor.origin;
        PixelCrop::new(self.width, self.height, local, self.scale())
    }
}

/// Compute centered desktop-global logical bounds for editing `(width, height)`
/// on `target`, leaving breathing room for the toolbar and size badge.
pub fn compute_image_editor_bounds(width: u32, height: u32, target: &OutputInfo) -> Bounds<Pixels> {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let out_w = target.logical_size.0.max(1) as f32;
    let out_h = target.logical_size.1.max(1) as f32;
    // A 16-point minimum helps tiny images, but stretching just the short
    // side of a tall screenshot makes its ink miss the original pixels.
    // Fit both axes together and round only when painting the preview.
    let scale = target
        .effective_scale()
        .min(w.min(h) / 16.)
        .max(w / (out_w * 0.82))
        .max(h / (out_h * 0.74));
    let (logical_w, logical_h) = (w / scale, h / scale);
    let x = target.logical_pos.0 as f32 + ((out_w - logical_w) * 0.5).floor();
    let y = target.logical_pos.1 as f32 + ((out_h - logical_h) * 0.45).floor();
    Bounds::new(point(px(x), px(y)), size(px(logical_w), px(logical_h)))
}

fn fill_backdrop(width: u32, height: u32, color: [u8; 4]) -> Result<Vec<u8>> {
    let pixels = u64::from(width) * u64::from(height);
    ensure!(
        width > 0 && height > 0 && pixels <= 64 * 1024 * 1024,
        "editor canvas exceeds 64 megapixels"
    );
    let total = pixels as usize * 4;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(total)?;
    for _ in 0..pixels {
        rgba.extend_from_slice(&color);
    }
    Ok(rgba)
}

impl ScreenshotSession {
    /// Build an annotation session for a standalone cached RGBA8 image without
    /// capturing the live desktop.
    pub fn for_image(
        target: &OutputInfo,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        backdrop: [u8; 4],
    ) -> Result<(Self, Arc<Capture>)> {
        ensure!(
            width > 0
                && height > 0
                && rgba.len().is_multiple_of(4)
                && rgba.len() as u64 / 4 == u64::from(width) * u64::from(height),
            "invalid image buffer"
        );
        let phys_w = target.physical_size.0;
        let phys_h = target.physical_size.1;
        ensure!(
            phys_w > 0 && phys_h > 0 && target.logical_size.0 > 0 && target.logical_size.1 > 0,
            "invalid target output dimensions"
        );
        let anchor = compute_image_editor_bounds(width, height, target);
        let scale_x = phys_w as f32 / target.logical_size.0 as f32;
        let scale_y = phys_h as f32 / target.logical_size.1 as f32;
        let local_left = f32::from(anchor.left()) - target.logical_pos.0 as f32;
        let local_top = f32::from(anchor.top()) - target.logical_pos.1 as f32;
        let local_right = f32::from(anchor.right()) - target.logical_pos.0 as f32;
        let local_bottom = f32::from(anchor.bottom()) - target.logical_pos.1 as f32;

        let dst_l = ((local_left * scale_x).round() as i64).clamp(0, i64::from(phys_w - 1)) as u32;
        let dst_t = ((local_top * scale_y).round() as i64).clamp(0, i64::from(phys_h - 1)) as u32;
        let dst_r = ((local_right * scale_x).round() as i64).clamp(0, i64::from(phys_w)) as u32;
        let dst_b = ((local_bottom * scale_y).round() as i64).clamp(0, i64::from(phys_h)) as u32;
        let dst_w = dst_r.saturating_sub(dst_l).max(1);
        let dst_h = dst_b.saturating_sub(dst_t).max(1);

        let mut frame_rgba = fill_backdrop(phys_w, phys_h, backdrop)?;
        let src_img = image::RgbaImage::from_raw(width, height, rgba.clone())
            .context("invalid RGBA image")?;
        let preview = if dst_w == width && dst_h == height {
            src_img
        } else {
            image::imageops::resize(
                &src_img,
                dst_w,
                dst_h,
                image::imageops::FilterType::Triangle,
            )
        };
        let preview_raw = preview.as_raw();
        let row_bytes = dst_w as usize * 4;
        for row in 0..dst_h as usize {
            let src_off = row * row_bytes;
            let dst_off = ((dst_t as usize + row) * phys_w as usize + dst_l as usize) * 4;
            frame_rgba[dst_off..dst_off + row_bytes]
                .copy_from_slice(&preview_raw[src_off..src_off + row_bytes]);
        }

        let frame = Arc::new(Capture {
            output_name: target.name.clone(),
            identity: target.identity,
            logical_pos: target.logical_pos,
            logical_size: Some(target.logical_size),
            scale: target.native_scale,
            transform: target.transform,
            width: phys_w,
            height: phys_h,
            rgba: frame_rgba,
        });
        let mut session = Self::new(vec![frame.clone()], Vec::new());
        session.image_source = Some(ImageSource {
            width,
            height,
            rgba: Arc::from(rgba),
            anchor,
        });
        session.selection = Selection::Selected { bounds: anchor };
        session.active_output = Some(target.name.clone());
        Ok((session, frame))
    }

    pub fn is_image_editor(&self) -> bool {
        self.image_source.is_some()
    }

    pub fn image_anchor(&self) -> Option<Bounds<Pixels>> {
        self.image_source.as_ref().map(|s| s.anchor)
    }

    /// Normal live captures always record copied screenshots when history is
    /// enabled. When editing a cached history entry, record a fresh entry only
    /// when the user annotated or re-cropped it so an unmodified copy does not
    /// duplicate the existing entry.
    pub fn should_record_copy_history(&self) -> bool {
        match &self.image_source {
            None => true,
            Some(src) => {
                !self.annotations.committed().is_empty()
                    || self.selection.bounds() != Some(src.anchor)
            }
        }
    }

    /// Export directly from the original full-resolution source image so
    /// oversized images scaled down to fit the display keep native pixel detail.
    pub fn export_image_selection(
        &self,
        marked: bool,
        include_draft: bool,
    ) -> Option<RasterSelection> {
        let src = self.image_source.as_ref()?;
        let area = src.crop(self.selection)?;
        let scale = src.scale();
        let (out_w, out_h) = (area.width, area.height);
        let mut rgba = area.copy_from(&src.rgba)?;
        let origin =
            src.anchor.origin + point(px(area.x as f32 / scale), px(area.y as f32 / scale));
        let bounds = Bounds::new(
            origin,
            size(px(out_w as f32 / scale), px(out_h as f32 / scale)),
        );
        if marked {
            if include_draft {
                self.annotations
                    .rasterize(&mut rgba, out_w, out_h, origin, scale);
            } else {
                annotation::Annotations::rasterize_shapes(
                    self.annotations.committed().iter(),
                    &mut rgba,
                    out_w,
                    out_h,
                    origin,
                    scale,
                );
            }
        }
        Some(RasterSelection {
            scale,
            width: out_w,
            height: out_h,
            rgba,
            bounds,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::platform::capture::OutputIdentity;

    fn sample_output() -> OutputInfo {
        OutputInfo {
            name: "HEADLESS-1".into(),
            identity: OutputIdentity::Native,
            description: String::new(),
            make: String::new(),
            model: String::new(),
            logical_pos: (0, 0),
            physical_size: (1200, 800),
            logical_size: (1200, 800),
            native_scale: 1.0,
            transform: ::platform::capture::Transform::Normal,
            refresh_mhz: Some(60_000),
        }
    }

    #[test]
    fn oversized_image_exports_at_native_resolution_and_tracks_modifications() -> Result<()> {
        let output = sample_output();
        // Image larger than the output so preview must scale down, while export stays native.
        let (w, h) = (2000u32, 1000u32);
        let original: Vec<u8> = (0..(w * h)).flat_map(|_| [20, 40, 80, 255]).collect();
        let (mut session, frame) =
            ScreenshotSession::for_image(&output, w, h, original.clone(), [18, 18, 22, 255])?;
        assert!(session.is_image_editor());
        assert_eq!((frame.width, frame.height), (1200, 800));
        assert!(!session.should_record_copy_history());

        let anchor = session.image_anchor().unwrap();
        assert!(f32::from(anchor.size.width) <= 1200.0);
        assert!(f32::from(anchor.size.height) <= 800.0);

        let clean = session.export_image_selection(true, true).unwrap();
        assert_eq!((clean.width, clean.height), (w, h));
        assert_eq!(clean.rgba, original);

        // Draw a rectangle inside the image: export changes pixels and marks session modified,
        // while raw export stays untouched.
        session.edit_annotations(|a| {
            a.toggle(annotation::ShapeKind::Rectangle);
            a.set_geometry_fill(true);
            a.begin(anchor.origin + point(px(20.), px(20.)), anchor, false);
            a.drag_to(anchor.origin + point(px(120.), px(120.)), anchor, false);
            a.end();
        });
        assert!(session.should_record_copy_history());

        let marked = session.export_image_selection(true, true).unwrap();
        let raw = session.export_image_selection(false, true).unwrap();
        assert_eq!((marked.width, marked.height), (w, h));
        assert_ne!(marked.rgba, original);
        assert_eq!(raw.rgba, original);
        Ok(())
    }

    #[test]
    fn backdrop_selections_cannot_export_the_original_image() -> Result<()> {
        let output = sample_output();
        let original = [12, 34, 56, 255].repeat(400 * 200);
        let (mut session, _) =
            ScreenshotSession::for_image(&output, 400, 200, original.clone(), [0; 4])?;
        let anchor = session.image_anchor().unwrap();
        for end in [
            point(px(180.), px(120.)),
            anchor.origin,
            anchor.bottom_left(),
        ] {
            session.begin(&output.name, point(px(20.), px(20.)));
            session.end(&output.name, end);
            assert!(session.selection().is_selected());
            assert_eq!(session.selection_geometry().unwrap().physical, None);
            assert!(session.export_image_selection(true, true).is_none());
            assert!(session.export_image_selection(false, false).is_none());
        }
        session.begin(&output.name, point(px(20.), px(20.)));
        session.end(&output.name, anchor.origin + point(px(1.), px(1.)));
        let partial = session.export_image_selection(false, true).unwrap();
        assert_eq!((partial.width, partial.height), (1, 1));
        assert_eq!(partial.bounds.origin, anchor.origin);
        assert_eq!(partial.rgba, &original[..4]);
        assert!(session.cycle_select_all(&output.name));
        assert_eq!(
            session.export_image_selection(true, true).unwrap().rgba,
            original
        );
        Ok(())
    }

    #[test]
    fn long_image_marks_align_with_the_native_source_and_subcrop() -> Result<()> {
        let mut output = sample_output();
        output.logical_pos = (-1200, -40);
        output.physical_size = (1500, 1000);
        let (w, h) = (200, 20_000);
        let base = [10, 20, 30, 255];
        let (mut session, frame) =
            ScreenshotSession::for_image(&output, w, h, base.repeat((w * h) as usize), [0; 4])?;
        let anchor = session.image_anchor().unwrap();
        let at = |x, y| anchor.origin + point(px(x), px(y));
        session.edit_annotations(|a| {
            a.toggle(annotation::ShapeKind::Rectangle);
            a.set_geometry_fill(true);
            a.begin(at(1., 500.), anchor, false);
            a.drag_to(at(5., 512.), anchor, false);
            a.end();
        });
        // The mark is near the bottom of the displayed image. On the old
        // stretched preview it landed near native row 6300 instead of 17100.
        let native_row = |dy: f32| (dy * h as f32 / f32::from(anchor.size.height)).round() as usize;
        let center = |raster: &RasterSelection, row: usize| {
            let pixel = (row * raster.width as usize + w as usize / 2) * 4;
            raster.rgba[pixel..pixel + 4] != base
        };
        let marked = session.export_image_selection(true, false).unwrap();
        assert_eq!(session.selection_geometry().unwrap().physical, Some((w, h)));
        assert!(center(&marked, native_row(506.)));
        assert!(!center(&marked, 6300));
        assert!(!center(&marked, native_row(495.)));
        let row = frame
            .rgba
            .chunks_exact(frame.width as usize * 4)
            .nth(500)
            .unwrap();
        let preview_width = row.as_chunks::<4>().0.iter().filter(|p| p[3] != 0).count();
        let expected_width = 1.25 * f32::from(anchor.size.height) * w as f32 / h as f32;
        assert!((preview_width as f32 - expected_width).abs() < 1.);

        let to_local = |p| p - session.screen_origin(&output.name);
        let start = to_local(at(-5., 490.25));
        let end = to_local(at(10., 520.));
        session.begin(&output.name, start);
        session.end(&output.name, end);
        let crop = session.export_image_selection(true, true).unwrap();
        let first = native_row(490.25);
        assert_eq!(crop.width, w);
        assert_eq!(crop.height as usize, native_row(520.) - first);
        assert!(center(&crop, native_row(506.) - first));
        assert!(!center(&crop, native_row(495.) - first));
        Ok(())
    }

    #[test]
    fn image_fit_preserves_both_axes_on_tiny_and_fractional_outputs() -> Result<()> {
        let mut output = sample_output();
        for ((w, h), logical, physical) in [
            ((1, 1), (8, 8), (8, 8)),
            ((1, 8000), (1, 1), (1, 1)),
            ((2000, 13), (1200, 800), (1500, 1000)),
            ((133, 91), (1200, 800), (1500, 1000)),
        ] {
            output.logical_size = logical;
            output.physical_size = physical;
            let pixels = [1, 2, 3, 255].repeat((w * h) as usize);
            let (session, _) = ScreenshotSession::for_image(&output, w, h, pixels.clone(), [0; 4])?;
            let anchor = session.image_anchor().unwrap();
            assert!(anchor.right() <= px(logical.0 as f32));
            assert!(anchor.bottom() <= px(logical.1 as f32));
            let sx = w as f32 / f32::from(anchor.size.width);
            let sy = h as f32 / f32::from(anchor.size.height);
            assert!((sx / sy - 1.).abs() < 1e-5);
            let raw = session.export_image_selection(false, true).unwrap();
            assert_eq!((raw.width, raw.height), (w, h));
            assert_eq!(raw.rgba, pixels);
        }
        Ok(())
    }

    #[test]
    fn subcrop_exports_exact_region_and_ctrl_a_restores_image_bounds() -> Result<()> {
        let output = sample_output();
        let (w, h) = (400u32, 200u32);
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                pixels[i] = (x % 256) as u8;
                pixels[i + 1] = (y % 256) as u8;
                pixels[i + 2] = 200;
                pixels[i + 3] = 255;
            }
        }
        let (mut session, _) =
            ScreenshotSession::for_image(&output, w, h, pixels, [18, 18, 22, 255])?;
        let anchor = session.image_anchor().unwrap();

        let sub = Bounds::new(
            anchor.origin + point(px(100.), px(50.)),
            size(px(100.), px(50.)),
        );
        session.begin("HEADLESS-1", sub.origin);
        session.end("HEADLESS-1", sub.bottom_right());
        assert!(session.should_record_copy_history());

        let cropped = session.export_image_selection(false, true).unwrap();
        assert_eq!((cropped.width, cropped.height), (100, 50));
        assert_eq!(&cropped.rgba[0..4], &[100, 50, 200, 255]);

        assert!(session.cycle_select_all("HEADLESS-1"));
        assert_eq!(session.selection().bounds(), Some(anchor));
        Ok(())
    }
}
