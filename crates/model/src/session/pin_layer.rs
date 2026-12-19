//! A pin is a source image on a transparent output, never a desktop capture.
use super::*;
use anyhow::{Context, Result, ensure};

fn transparent(width: u32, height: u32) -> Result<Vec<u8>> {
    // At 5% zoom an output-sized export at source density can exceed 8 GiB.
    let bytes = u64::from(width) * u64::from(height);
    ensure!(
        width > 0 && height > 0 && bytes <= 64 * 1024 * 1024,
        "pin canvas exceeds 64 megapixels"
    );
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes as usize * 4)?;
    rgba.resize(bytes as usize * 4, 0);
    Ok(rgba)
}

impl ScreenshotSession {
    pub fn pin_layer(
        source: &Capture,
        anchor: Bounds<Pixels>,
        screen: Size<Pixels>,
        density: f32,
    ) -> Result<(Self, Arc<Capture>)> {
        let (w, h) = (f32::from(screen.width), f32::from(screen.height));
        let (iw, ih) = (f32::from(anchor.size.width), f32::from(anchor.size.height));
        ensure!(
            w > 0. && h > 0. && iw > 0. && ih > 0. && density > 0. && density.is_finite(),
            "invalid pin geometry"
        );
        ensure!(
            source.width > 0
                && source.height > 0
                && source.rgba.len().is_multiple_of(4)
                && source.rgba.len() as u64 / 4
                    == u64::from(source.width) * u64::from(source.height),
            "invalid pin image"
        );
        let width = (w * density).round() as u32;
        let height = (h * density).round() as u32;
        let mut rgba = transparent(width, height)?;
        // Only sample visible pixels. A zoomed pin may be much larger than the output.
        let x = f32::from(anchor.left());
        let y = f32::from(anchor.top());
        let l = (x * density).round() as u32;
        let r = (((x + iw) * density).round() as u32).min(width);
        let start = (y * density).round() as u32;
        let end = (((y + ih) * density).round() as u32).min(height);
        let sample = |p: u32, offset: f32, span: f32, count: u32| {
            (((((p as f32 + 0.5) / density - offset) / span) * count as f32) as u32).min(count - 1)
                as usize
        };
        let xs = (l..r)
            .map(|col| sample(col, x, iw, source.width) * 4)
            .collect::<Vec<_>>();
        for row in start..end {
            let src = sample(row, y, ih, source.height) * source.width as usize * 4;
            for (i, col) in xs.iter().enumerate() {
                let dest = (row as usize * width as usize + l as usize + i) * 4;
                rgba[dest..dest + 4].copy_from_slice(&source.rgba[src + col..src + col + 4]);
            }
        }
        let mut session = Self::for_pin(
            width,
            height,
            rgba,
            screen,
            crate::settings::current().new_annotations(),
        );
        session.pin_anchor = Some(anchor);
        let frame = session
            .screens
            .first()
            .context("missing pin display")?
            .capture
            .clone();
        Ok((session, frame))
    }

    pub fn pin_anchor(&self) -> Option<Bounds<Pixels>> {
        self.pin_anchor
    }

    /// Rasterize at the original image density. The preview may have been
    /// downsampled, clipped by the display edge or zoomed far past 100%.
    pub fn render_pin(&self, source: &Capture) -> Result<RasterSelection> {
        let anchor = self.pin_anchor.context("not a pin layer")?;
        ensure!(source.width > 0 && source.height > 0, "empty pin image");
        let scale = source.width as f32 / f32::from(anchor.size.width);
        let mut area = anchor;
        for shape in self.annotations.committed() {
            area = area.union(&shape.ink_bounds());
        }
        let pad = |v: Pixels| (f32::from(v) * scale).ceil() as u32;
        let left = pad(anchor.left() - area.left());
        let top = pad(anchor.top() - area.top());
        let extent = |n: u32, a: u32, b: u32| {
            n.checked_add(a)
                .and_then(|v| v.checked_add(b))
                .context("pin extent overflow")
        };
        let width = extent(source.width, left, pad(area.right() - anchor.right()))?;
        let height = extent(source.height, top, pad(area.bottom() - anchor.bottom()))?;
        let mut rgba = transparent(width, height)?;
        let stride = source.width as usize * 4;
        ensure!(
            source.rgba.len() == stride * source.height as usize,
            "invalid source pixels"
        );
        for (row, src) in source.rgba.chunks_exact(stride).enumerate() {
            let i = ((row + top as usize) * width as usize + left as usize) * 4;
            rgba[i..i + stride].copy_from_slice(src);
        }
        let origin = anchor.origin - point(px(left as f32 / scale), px(top as f32 / scale));
        annotation::Annotations::rasterize_pin_shapes(
            self.annotations.visible(),
            &mut rgba,
            width,
            height,
            origin,
            scale,
        );
        let bounds = Bounds::new(
            origin,
            size(
                anchor.size.width + px((width - source.width) as f32 / scale),
                anchor.size.height + px((height - source.height) as f32 / scale),
            ),
        );
        Ok(RasterSelection {
            width,
            height,
            rgba,
            bounds,
            scale,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pin_layer_keeps_clipped_source_pixels_and_rejects_invalid_sizes() -> Result<()> {
        let frame = ScreenshotSession::for_pin(
            8,
            4,
            [4, 5, 6, 255].repeat(32),
            size(px(4.), px(2.)),
            Default::default(),
        )
        .screens[0]
            .capture
            .clone();
        let anchor = Bounds::new(point(px(-1.), px(2.)), size(px(4.), px(2.)));
        let screen = size(px(15.), px(12.));
        let (s, preview) = ScreenshotSession::pin_layer(&frame, anchor, screen, 1.5)?;
        assert_eq!((preview.width, preview.height), (23, 18));
        assert_eq!(preview.rgba[3], 0);
        assert_eq!(preview.rgba[23 * 3 * 4 + 3], 255);
        assert_eq!(s.render_pin(&frame)?.rgba, frame.rgba);
        assert!(ScreenshotSession::pin_layer(&frame, anchor, screen, 0.).is_err());
        assert!(transparent(u32::MAX, u32::MAX).is_err());
        Ok(())
    }
}
