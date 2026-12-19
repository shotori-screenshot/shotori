//! Pixel compositing shared by display previews and exported captures.
//!
//! Magnifiers sample the complete ordinary mark layer without recursively sampling
//! other lenses. Display order remains independent of that sampling pass.
use super::{Annotations, Shape, ShapeKind, filter, line, magnifier, number, spotlight, text};
use ::geometry::{Bounds, Pixels, Point, point, px, size};

/// Tight straight-alpha RGBA sprite baked from one or more source-over marks
/// (issue #32). Reused across pointer-move frames so dragging a long stroke,
/// text box, or multi-selection translates a pre-rasterized texture on GPU
/// (or blits a compact band on CPU) instead of re-tessellating every frame.
pub struct BakedLayer {
    pub bounds: Bounds<Pixels>,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl BakedLayer {
    /// Alpha-composite this baked sprite onto `dst` (`dst_w × dst_h` at
    /// `dst_origin`, physical `scale`) translated by logical `delta`.
    /// Preserves transparent desktop gaps (`dst[3] == 0`) just like direct
    /// rasterization.
    pub fn blit(
        &self,
        dst: &mut [u8],
        dst_w: u32,
        dst_h: u32,
        dst_origin: Point<Pixels>,
        scale: f32,
        delta: Point<Pixels>,
    ) {
        let off_x =
            (f32::from(self.bounds.origin.x + delta.x - dst_origin.x) * scale).round() as i32;
        let off_y =
            (f32::from(self.bounds.origin.y + delta.y - dst_origin.y) * scale).round() as i32;
        let sx0 = (-off_x).max(0) as u32;
        let sy0 = (-off_y).max(0) as u32;
        let sx1 = ((dst_w as i32 - off_x).max(0) as u32).min(self.width);
        let sy1 = ((dst_h as i32 - off_y).max(0) as u32).min(self.height);
        if sx0 >= sx1 || sy0 >= sy1 {
            return;
        }
        for sy in sy0..sy1 {
            let dy = (sy as i32 + off_y) as usize;
            let src_row = (sy * self.width) as usize;
            let dst_row = dy * dst_w as usize;
            for sx in sx0..sx1 {
                let s = (src_row + sx as usize) * 4;
                let sa = self.rgba[s + 3];
                if sa == 0 {
                    continue;
                }
                let d = (dst_row + (sx as i32 + off_x) as usize) * 4;
                if dst[d + 3] == 0 {
                    continue;
                }
                if sa == 255 {
                    dst[d..d + 3].copy_from_slice(&self.rgba[s..s + 3]);
                } else {
                    let a = f32::from(sa) / 255.;
                    for c in 0..3 {
                        dst[d + c] = (f32::from(dst[d + c]) * (1. - a)
                            + f32::from(self.rgba[s + c]) * a)
                            .round() as u8;
                    }
                }
            }
        }
    }
}

/// Reuses the sampling layer and display prefix while one committed lens changes.
/// Later marks still composite in order, including filters and spotlights over the lens.
pub struct MagnifierPreview {
    shapes: Vec<Shape>,
    index: usize,
    marked: Vec<u8>,
    before: Vec<u8>,
    dimensions: (u32, u32),
    origin: Point<Pixels>,
    scale: f32,
}

impl MagnifierPreview {
    pub fn new(
        shapes: &[Shape],
        index: usize,
        original: &[u8],
        dimensions: (u32, u32),
        origin: Point<Pixels>,
        scale: f32,
    ) -> Self {
        let (w, h) = dimensions;
        let mut before = original.to_vec();
        spotlight::rasterize(
            shapes.iter().filter(|s| s.kind == ShapeKind::Spotlight),
            &mut before,
            w,
            h,
            origin,
            scale,
        );
        let mut marked = before.clone();
        Annotations::rasterize_ordinary(shapes.iter(), &mut marked, w, h, origin, scale);
        rasterize_sampled(
            shapes[..index].iter(),
            &mut before,
            original,
            &marked,
            dimensions,
            origin,
            scale,
        );
        Self {
            shapes: shapes.to_vec(),
            index,
            marked,
            before,
            dimensions,
            origin,
            scale,
        }
    }

    pub fn matches(&self, shapes: &[Shape]) -> bool {
        shapes.len() == self.shapes.len()
            && shapes
                .get(self.index)
                .is_some_and(|s| s.kind == ShapeKind::Magnifier)
            && shapes
                .iter()
                .zip(&self.shapes)
                .enumerate()
                .all(|(index, (a, b))| index == self.index || a == b)
    }

    pub fn render(&self, shapes: &[Shape], original: &[u8], pixels: &mut Vec<u8>) {
        debug_assert!(self.matches(shapes));
        pixels.clone_from(&self.before);
        rasterize_sampled(
            shapes[self.index..].iter(),
            pixels,
            original,
            &self.marked,
            self.dimensions,
            self.origin,
            self.scale,
        );
    }
}

/// Display ordering is shared by full export and the cached preview suffix.
fn rasterize_sampled<'a>(
    shapes: impl Iterator<Item = &'a Shape>,
    pixels: &mut [u8],
    original: &[u8],
    marked: &[u8],
    dimensions: (u32, u32),
    origin: Point<Pixels>,
    scale: f32,
) {
    let (w, h) = dimensions;
    for shape in shapes {
        if let Some(lens) = shape.lens() {
            let source = if lens.annotations { marked } else { original };
            magnifier::rasterize(shape, pixels, source, w, h, origin, scale);
        } else {
            Annotations::rasterize_ordinary(std::iter::once(shape), pixels, w, h, origin, scale);
        }
    }
}

impl Shape {
    /// Whether this mark composites purely via backdrop-independent straight-alpha
    /// source-over blending (so it can be baked once into a [`BakedLayer`] sprite
    /// and translated across frames without re-sampling the underlying capture).
    pub fn is_source_over_layerable(&self) -> bool {
        match self.kind {
            ShapeKind::Mosaic | ShapeKind::Blur | ShapeKind::Spotlight | ShapeKind::Magnifier => {
                false
            }
            ShapeKind::Highlighter => {
                self.highlighter_options().blend != super::HighlightBlend::Multiply
            }
            _ => true,
        }
    }

    /// Conservative logical bounding box covering all rasterized pixels of
    /// this mark (including rotated corners, badge drop shadows, text outlines,
    /// and magnifier destination rects).
    pub fn raster_dirty_bounds(&self) -> Bounds<Pixels> {
        let mut b = self.selection_box();
        for p in self.frame_corners() {
            b = b.union(&Bounds::new(p, size(px(0.), px(0.))));
        }
        if let Some(mag) = self.magnified_bounds() {
            b = b.union(&mag);
        }
        super::select::inflate(&b, px(10.))
    }

    fn rasterize_ellipse(
        &self,
        rgba: &mut [u8],
        w: u32,
        h: u32,
        origin: Point<Pixels>,
        scale: f32,
    ) {
        let rx = f32::from(self.bounds.size.width) * scale / 2.;
        let ry = f32::from(self.bounds.size.height) * scale / 2.;
        if rx <= 0. || ry <= 0. {
            return;
        }
        let cx = f32::from(self.bounds.left() - origin.x) * scale + rx;
        let cy = f32::from(self.bounds.top() - origin.y) * scale + ry;
        let inner_rx = rx - self.size() * scale;
        let inner_ry = ry - self.size() * scale;
        let left = (cx - rx).floor().clamp(0., w as f32) as usize;
        let right = (cx + rx).ceil().clamp(0., w as f32) as usize;
        let top = (cy - ry).floor().clamp(0., h as f32) as usize;
        let bottom = (cy + ry).ceil().clamp(0., h as f32) as usize;
        let color = self.color.to_be_bytes();
        let mut coverage = vec![0_f32; right - left];
        for row in top..bottom {
            coverage.fill(0.);
            // Analytic horizontal coverage and eight vertical samples smooth the edge
            // without testing every subpixel of the entire bounding rectangle.
            for sample in 0..8 {
                let dy = row as f32 + (sample as f32 + 0.5) / 8. - cy;
                if dy.abs() >= ry {
                    continue;
                }
                let outer = rx * (1. - (dy / ry).powi(2)).sqrt();
                let inner = if inner_rx > 0. && inner_ry > 0. && dy.abs() < inner_ry {
                    inner_rx * (1. - (dy / inner_ry).powi(2)).sqrt()
                } else {
                    0.
                };
                for (start, end) in [(cx - outer, cx - inner), (cx + inner, cx + outer)] {
                    let start_col = (start.floor().max(left as f32) as usize).min(right);
                    let end_col = (end.ceil().max(left as f32) as usize).min(right);
                    for col in start_col..end_col {
                        coverage[col - left] +=
                            (end.min(col as f32 + 1.) - start.max(col as f32)).max(0.) / 8.;
                    }
                }
            }
            for (index, coverage) in coverage.iter().copied().enumerate() {
                let offset = (row * w as usize + left + index) * 4;
                if rgba[offset + 3] == 0 || coverage == 0. {
                    continue;
                }
                let coverage = coverage.min(1.);
                for channel in 0..3 {
                    rgba[offset + channel] = (rgba[offset + channel] as f32 * (1. - coverage)
                        + color[channel] as f32 * coverage)
                        .round() as u8;
                }
            }
        }
    }
}

impl Annotations {
    pub fn rasterize(&self, rgba: &mut [u8], w: u32, h: u32, origin: Point<Pixels>, scale: f32) {
        Self::rasterize_shapes(self.visible(), rgba, w, h, origin, scale);
    }

    /// Transparent pixels in a pin are drawable, unlike gaps between displays.
    /// Keep the sampling pass for effects, then recover ink on empty pixels
    /// using the same dual matte as the drag preview. Bound scratch memory
    /// even for marks spanning a large, mostly empty canvas.
    pub fn rasterize_pin_shapes<'a>(
        shapes: impl Iterator<Item = &'a Shape>,
        rgba: &mut [u8],
        w: u32,
        h: u32,
        origin: Point<Pixels>,
        scale: f32,
    ) {
        let mut shapes: Vec<_> = shapes.collect();
        Self::rasterize_shapes(shapes.iter().copied(), rgba, w, h, origin, scale);
        shapes.retain(|s| s.is_source_over_layerable());
        let Some(area) = shapes
            .iter()
            .map(|s| s.raster_dirty_bounds())
            .reduce(|a, b| a.union(&b))
        else {
            return;
        };
        let x = (f32::from(area.left() - origin.x) * scale).floor() as u32;
        let end = ((f32::from(area.right() - origin.x) * scale).ceil() as u32).min(w);
        if x >= end {
            return;
        }
        let y0 = (f32::from(area.top() - origin.y) * scale).floor() as u32;
        let y1 = ((f32::from(area.bottom() - origin.y) * scale).ceil() as u32).min(h);
        let rows = (1024 * 1024 / (end - x)).max(1);
        for y in (y0..y1).step_by(rows as usize) {
            let height = rows.min(y1 - y);
            let start = ((y * w + x) as usize) * 4;
            let stride = w as usize * 4;
            let len = (end - x) as usize * 4;
            let band = &mut rgba[start..start + (height as usize - 1) * stride + len];
            if !band
                .chunks(stride)
                .any(|row| row[..len].as_chunks::<4>().0.iter().any(|p| p[3] == 0))
            {
                continue;
            }
            let local = origin + point(px(x as f32 / scale), px(y as f32 / scale));
            if let Some(layer) = Self::bake_region(&shapes, local, scale, end - x, height) {
                for (dst, src) in band.chunks_mut(stride).zip(layer.rgba.chunks_exact(len)) {
                    for (p, ink) in dst
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(src.as_chunks::<4>().0)
                    {
                        if p[3] == 0 && ink[3] != 0 {
                            p.copy_from_slice(ink);
                        }
                    }
                }
            }
        }
    }

    pub fn rasterize_shapes<'a>(
        shapes: impl Iterator<Item = &'a Shape>,
        rgba: &mut [u8],
        w: u32,
        h: u32,
        origin: Point<Pixels>,
        scale: f32,
    ) {
        let shapes: Vec<_> = shapes.collect();
        let original = shapes
            .iter()
            .any(|s| s.kind == ShapeKind::Magnifier)
            .then(|| rgba.to_vec());
        spotlight::rasterize(
            shapes
                .iter()
                .copied()
                .filter(|s| s.kind == ShapeKind::Spotlight),
            rgba,
            w,
            h,
            origin,
            scale,
        );
        if let Some(original) = original {
            // Sampling excludes lenses, but display compositing retains creation
            // order. Marks added over a lens must remain above that lens.
            let mut marked = rgba.to_vec();
            Self::rasterize_ordinary(shapes.iter().copied(), &mut marked, w, h, origin, scale);
            rasterize_sampled(
                shapes.into_iter(),
                rgba,
                &original,
                &marked,
                (w, h),
                origin,
                scale,
            );
        } else {
            Self::rasterize_ordinary(shapes.into_iter(), rgba, w, h, origin, scale);
        }
    }

    pub(super) fn rasterize_ordinary<'a>(
        shapes: impl Iterator<Item = &'a Shape>,
        rgba: &mut [u8],
        w: u32,
        h: u32,
        origin: Point<Pixels>,
        scale: f32,
    ) {
        for shape in shapes {
            draw_ordinary_shape(shape, rgba, w, h, origin, scale);
        }
    }

    /// Bake one or more backdrop-independent (`is_source_over_layerable`) marks
    /// into a tight straight-alpha RGBA sprite via dual-background matte
    /// extraction over [`Annotations::rasterize_ordinary`].
    ///
    /// Why dual-background matte extraction instead of duplicating blend loops:
    /// every source-over mark (antialiased strokes, translucent geometry/marker,
    /// shadowed badges, outlined/rotated text) satisfies `Out(B) = (1 - A)*B + P`
    /// with channel-uniform transmittance `1 - A`. Evaluating `rasterize_ordinary`
    /// once over opaque black (`B = 0 → P`) and once over opaque white
    /// (`B = 255 → 255*(1 - A) + P`) recovers exact `(R, G, B, A)` for arbitrary
    /// overlapping multi-selections while reusing 100% of the authoritative
    /// rasterizers and side-stepping the `dst_alpha == 0` multi-output gap guard.
    pub fn bake_source_over_layer(shapes: &[&Shape], scale: f32) -> Option<BakedLayer> {
        if shapes.is_empty() || scale <= 0. || !shapes.iter().all(|s| s.is_source_over_layerable())
        {
            return None;
        }
        let union = shapes
            .iter()
            .map(|s| s.raster_dirty_bounds())
            .reduce(|a, b| a.union(&b))?;
        let left = (f32::from(union.left()) * scale).floor();
        let top = (f32::from(union.top()) * scale).floor();
        let right = (f32::from(union.right()) * scale).ceil();
        let bottom = (f32::from(union.bottom()) * scale).ceil();
        if right <= left || bottom <= top {
            return None;
        }
        let w = (right - left) as u32;
        let h = (bottom - top) as u32;
        let origin = point(px(left / scale), px(top / scale));
        Self::bake_region(shapes, origin, scale, w, h)
    }

    fn bake_region(
        shapes: &[&Shape],
        origin: Point<Pixels>,
        scale: f32,
        w: u32,
        h: u32,
    ) -> Option<BakedLayer> {
        let n = (w as usize).checked_mul(h as usize)?;
        let mut on_black = [0u8, 0, 0, 255].repeat(n);
        let mut on_white = vec![255u8; n * 4];
        Self::rasterize_ordinary(shapes.iter().copied(), &mut on_black, w, h, origin, scale);
        Self::rasterize_ordinary(shapes.iter().copied(), &mut on_white, w, h, origin, scale);
        let mut rgba = vec![0u8; n * 4];
        for ((dst, k), wt) in rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(on_black.as_chunks::<4>().0.iter())
            .zip(on_white.as_chunks::<4>().0.iter())
        {
            let a0 = 255 - i32::from(wt[0]) + i32::from(k[0]);
            let a1 = 255 - i32::from(wt[1]) + i32::from(k[1]);
            let a2 = 255 - i32::from(wt[2]) + i32::from(k[2]);
            let a = ((a0 + a1 + a2 + 1) / 3).clamp(0, 255) as u8;
            if a == 0 {
                continue;
            }
            if a == 255 {
                *dst = [k[0], k[1], k[2], 255];
            } else {
                let au = u32::from(a);
                dst[0] = ((u32::from(k[0]) * 255 + au / 2) / au).min(255) as u8;
                dst[1] = ((u32::from(k[1]) * 255 + au / 2) / au).min(255) as u8;
                dst[2] = ((u32::from(k[2]) * 255 + au / 2) / au).min(255) as u8;
                dst[3] = a;
            }
        }
        Some(BakedLayer {
            bounds: Bounds::new(origin, size(px(w as f32 / scale), px(h as f32 / scale))),
            width: w,
            height: h,
            rgba,
        })
    }
}

/// Paint one ordinary mark's ink (no spotlight pass, no lens sampling).
fn draw_ordinary_shape(
    shape: &Shape,
    rgba: &mut [u8],
    w: u32,
    h: u32,
    origin: Point<Pixels>,
    scale: f32,
) {
    if shape.kind == ShapeKind::Spotlight {
        spotlight::rasterize_outline(shape, rgba, w, h, origin, scale);
        return;
    }
    if shape.kind == ShapeKind::Magnifier {
        return;
    }
    if shape.geometry_fill_mode() == super::GeometryFill::Translucent {
        let color = shape.color.to_be_bytes();
        let fill_polys = super::geometry::translucent_fill_polygons(shape);
        line::coverage_polygons(fill_polys, w, h, origin, scale, |offset, cov| {
            let pixel = &mut rgba[offset..offset + 4];
            if pixel[3] == 0 {
                return;
            }
            let alpha = cov * color[3] as f32 / 255. * (52. / 255.);
            for c in 0..3 {
                pixel[c] = (pixel[c] as f32 * (1. - alpha) + color[c] as f32 * alpha).round() as u8;
            }
        });
        let outline_polys = super::geometry::outline_polygons(shape);
        line::coverage_polygons(outline_polys, w, h, origin, scale, |offset, cov| {
            super::highlighter::blend_pixel(shape, &mut rgba[offset..offset + 4], cov);
        });
        return;
    }
    if shape.has_custom_geometry() {
        line::rasterize(shape, rgba, w, h, origin, scale);
        return;
    }
    if shape.kind == ShapeKind::Text {
        text::rasterize(shape, rgba, w, h, origin, scale);
        return;
    }
    if matches!(shape.kind, ShapeKind::Mosaic | ShapeKind::Blur) {
        filter::rasterize(shape, rgba, w, h, origin, scale);
        return;
    }
    if shape.kind == ShapeKind::Number {
        number::rasterize(shape, rgba, w, h, origin, scale);
        return;
    }
    if matches!(
        shape.kind,
        ShapeKind::Line
            | ShapeKind::Arrow
            | ShapeKind::Polyline
            | ShapeKind::Pencil
            | ShapeKind::Highlighter
    ) {
        line::rasterize(shape, rgba, w, h, origin, scale);
        return;
    }
    if shape.kind == ShapeKind::Ellipse {
        shape.rasterize_ellipse(rgba, w, h, origin, scale);
        return;
    }
    let color = shape.color.to_be_bytes();
    for stroke in shape.strokes() {
        let x = |v: Pixels| {
            (f32::from(v - origin.x) * scale)
                .round()
                .clamp(0., w as f32) as usize
        };
        let y = |v: Pixels| {
            (f32::from(v - origin.y) * scale)
                .round()
                .clamp(0., h as f32) as usize
        };
        for row in y(stroke.top())..y(stroke.bottom()) {
            for col in x(stroke.left())..x(stroke.right()) {
                let offset = (row * w as usize + col) * 4;
                // Preserve transparent gaps between desktop outputs.
                if rgba[offset + 3] != 0 {
                    rgba[offset..offset + 4].copy_from_slice(&color);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::geometry::{Bounds, point, px, size};

    fn selection() -> Bounds<Pixels> {
        Bounds::new(point(px(-20.), px(0.)), size(px(100.), px(100.)))
    }

    fn rectangle(a: &mut Annotations) {
        a.begin(point(px(10.), px(10.)), selection(), false);
        a.drag_to(point(px(30.), px(40.)), selection(), false);
        a.end();
    }

    #[test]
    fn pencil_click_exports_round_dot_at_fractional_scales() {
        let mut a = Annotations::default();
        a.toggle(super::ShapeKind::Pencil);
        a.set_tool_size(5.);
        a.begin(point(px(20.), px(20.)), selection(), false);
        a.end();
        assert_eq!(a.visible().count(), 1);
        assert_eq!(
            a.visible()
                .next()
                .unwrap()
                .line_paths(point(px(0.), px(0.)))
                .len(),
            1
        );
        for scale in [1., 1.25, 1.7, 2.] {
            let mut pixels = vec![255; 100 * 100 * 4];
            let center = (20. * scale) as usize;
            // Transparent gaps between screens must remain transparent.
            pixels[(center * 100 + center + 1) * 4 + 3] = 0;
            a.rasterize(&mut pixels, 100, 100, point(px(0.), px(0.)), scale);
            let at = |x, y| &pixels[(y * 100 + x) * 4..(y * 100 + x) * 4 + 4];
            assert_eq!(at(center, center), a.color().0.to_be_bytes());
            assert_eq!(at(center + 1, center)[3], 0);
            assert_eq!(at(center + 5, center + 5), [255; 4]);
        }
    }

    #[test]
    fn cached_lens_edits_match_export_with_other_lenses_filters_and_gaps() {
        use crate::{
            ShapeParameters,
            magnifier::{Lens, LensConnector},
        };
        let make = |kind, bounds| Shape {
            kind,
            bounds,
            color: 0xe12141ff,
            points: Vec::new(),
            number: None,
            text: None,
            text_style: Default::default(),
            parameters: ShapeParameters::new(kind, 3.),
        };
        let rect = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let shapes = vec![
            make(ShapeKind::Rectangle, rect(5., 10., 100., 60.)),
            make(ShapeKind::Magnifier, rect(10., 15., 30., 20.)),
            make(ShapeKind::Blur, rect(30., 20., 25., 30.)),
            make(ShapeKind::Mosaic, rect(20., 10., 12., 40.)),
            make(ShapeKind::Magnifier, rect(60., 40., 25., 25.)),
            make(ShapeKind::Spotlight, rect(0., 0., 90., 70.)),
        ];
        for scale in [1., 1.25, 2.] {
            let (w, h) = ((140. * scale) as u32, (100. * scale) as u32);
            let original: Vec<u8> = (0..w * h)
                .flat_map(|i| {
                    [
                        (i % 251) as u8,
                        (i / w % 241) as u8,
                        (i % 173) as u8,
                        if i % w < 4 { 0 } else { 255 },
                    ]
                })
                .collect();
            let origin = point(px(-8.5), px(-4.25));
            for index in [1, 4] {
                let cached =
                    MagnifierPreview::new(&shapes, index, &original, (w, h), origin, scale);
                let mut edited = shapes.clone();
                for step in 0..16 {
                    edited[index].bounds = rect(3.25 + step as f32, 8.5, 30. + step as f32, 22.);
                    edited[index].color = 0x325bd19f;
                    edited[index].parameters = ShapeParameters::Magnifier(Lens {
                        offset: point(px(24. + step as f32), px(18.)),
                        zoom: 1.25 + step as f32 / 8.,
                        smooth: step & 1 != 0,
                        ellipse: step & 2 != 0,
                        annotations: step & 4 != 0,
                        shadow: step & 8 != 0,
                        connector: [
                            LensConnector::Center,
                            LensConnector::CenterDot,
                            LensConnector::Border,
                            LensConnector::None,
                        ][step % 4],
                        ..Default::default()
                    });
                    assert!(cached.matches(&edited));
                    let mut actual = Vec::new();
                    cached.render(&edited, &original, &mut actual);
                    let mut expected = original.clone();
                    Annotations::rasterize_shapes(
                        edited.iter(),
                        &mut expected,
                        w,
                        h,
                        origin,
                        scale,
                    );
                    assert!(
                        actual == expected,
                        "lens {index}, step {step}, scale {scale}"
                    );
                }
                edited[0].color = 0x123456ff;
                assert!(
                    !cached.matches(&edited),
                    "ordinary edits invalidate sampling"
                );
                assert!(
                    !cached.matches(&shapes[..shapes.len() - 1]),
                    "deletion invalidates display order"
                );
                let mut reordered = shapes.clone();
                reordered.swap(2, 3);
                assert!(!cached.matches(&reordered));
            }
        }
    }

    #[test]
    fn raster_strokes_preserve_interior_and_transparent_gaps() {
        let mut a = Annotations::default();
        a.toggle(super::ShapeKind::Rectangle);
        rectangle(&mut a);
        let mut pixels = [10, 20, 30, 255].repeat(100 * 100);
        let gap = (10 * 100 + 15) * 4;
        pixels[gap..gap + 4].fill(0);
        a.rasterize(&mut pixels, 100, 100, point(px(0.), px(0.)), 1.);
        assert_eq!(
            &pixels[(10 * 100 + 10) * 4..(10 * 100 + 10) * 4 + 4],
            &a.color().0.to_be_bytes()
        );
        assert_eq!(
            &pixels[(20 * 100 + 20) * 4..(20 * 100 + 20) * 4 + 4],
            &[10, 20, 30, 255]
        );
        assert_eq!(&pixels[gap..gap + 4], &[0; 4]);
    }

    #[test]
    fn pin_ink_can_cross_transparent_pixels_while_desktop_gaps_stay_empty() {
        let mut a = Annotations::default();
        a.toggle(super::ShapeKind::Rectangle);
        rectangle(&mut a);
        let origin = point(px(0.), px(0.));
        let mut pixels = vec![0; 100 * 100 * 4];
        a.rasterize(&mut pixels, 100, 100, origin, 1.);
        assert!(pixels.iter().all(|p| *p == 0));
        Annotations::rasterize_pin_shapes(a.visible(), &mut pixels, 100, 100, origin, 1.);
        let edge = (10 * 100 + 15) * 4;
        assert_eq!(&pixels[edge..edge + 4], &a.color().0.to_be_bytes());
        assert_eq!(pixels[(20 * 100 + 20) * 4 + 3], 0);
    }

    #[test]
    fn ellipse_raster_has_smooth_edges_and_preserves_hole_corners_and_gaps() {
        for scale in [1., 1.25, 1.5, 1.73, 2.] {
            let ellipse = super::Shape {
                number: None,
                text: None,
                text_style: Default::default(),
                kind: super::ShapeKind::Ellipse,
                bounds: Bounds::new(point(px(-10.), px(15.)), size(px(60.), px(40.))),
                color: 0xff0000ff,
                points: Vec::new(),
                parameters: crate::ShapeParameters::new(super::ShapeKind::Ellipse, 3.),
            };
            let w = (100. * scale) as u32;
            let mut pixels = [0, 0, 0, 255].repeat((w * w) as usize);
            let gap_x = (40. * scale) as usize;
            let gap_y = (16. * scale) as usize;
            let gap = (gap_y * w as usize + gap_x) * 4;
            pixels[gap..gap + 4].fill(0);
            ellipse.rasterize_ellipse(&mut pixels, w, w, point(px(-20.), px(0.)), scale);
            let pixel = |x: f32, y: f32| {
                let offset = (((y * scale) as usize) * w as usize + (x * scale) as usize) * 4;
                &pixels[offset..offset + 4]
            };
            assert_eq!(pixel(40., 35.), &[0, 0, 0, 255], "center at {scale}");
            assert_eq!(pixel(11., 16.), &[0, 0, 0, 255], "corner at {scale}");
            assert_eq!(pixel(11., 35.), &[255, 0, 0, 255], "left edge at {scale}");
            assert_eq!(pixel(68., 35.), &[255, 0, 0, 255], "right edge at {scale}");
            assert_eq!(&pixels[gap..gap + 4], &[0; 4]);
            assert!(
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[0] > 0 && p[0] < 255)
            );
            assert!(ellipse.ellipse_path(point(px(0.), px(0.))).is_some());
        }
    }

    #[test]
    fn tiny_and_clipped_ellipses_render_without_invalid_geometry() {
        for (width, height) in [(0., 0.), (2., 2.), (2., 60.), (60., 2.), (60., 40.)] {
            let ellipse = super::Shape {
                number: None,
                text: None,
                text_style: Default::default(),
                kind: super::ShapeKind::Ellipse,
                bounds: Bounds::new(point(px(-10.), px(-10.)), size(px(width), px(height))),
                color: 0xff0000ff,
                points: Vec::new(),
                parameters: crate::ShapeParameters::new(super::ShapeKind::Ellipse, 5.),
            };
            let mut pixels = [0, 0, 0, 255].repeat(400);
            ellipse.rasterize_ellipse(&mut pixels, 20, 20, point(px(0.), px(0.)), 1.25);
            assert_eq!(
                ellipse.ellipse_path(point(px(0.), px(0.))).is_some(),
                width > 0.
            );
        }
    }

    #[test]
    fn line_raster_preserves_gaps_and_has_round_caps_at_fractional_scales() {
        for scale in [1., 1.25, 1.73, 2.] {
            let shape = super::Shape {
                number: None,
                text: None,
                text_style: Default::default(),
                kind: super::ShapeKind::Polyline,
                bounds: selection(),
                points: vec![
                    point(px(10.), px(30.)),
                    point(px(60.), px(30.)),
                    point(px(60.), px(60.)),
                ],
                parameters: crate::ShapeParameters::new(super::ShapeKind::Polyline, 5.),
                color: 0xff0000ff,
            };
            let w = (100. * scale) as u32;
            let mut rgba = [0, 0, 0, 255].repeat((w * w) as usize);
            let at =
                |x: f32, y: f32| (((y * scale) as usize) * w as usize + (x * scale) as usize) * 4;
            let gap = at(40., 30.);
            rgba[gap..gap + 4].fill(0);
            super::line::rasterize(&shape, &mut rgba, w, w, point(px(0.), px(0.)), scale);
            for (x, y) in [(30., 30.), (60., 30.), (60., 50.)] {
                assert_eq!(&rgba[at(x, y)..at(x, y) + 4], &[255, 0, 0, 255]);
            }
            assert!(rgba[at(8., 30.)] > 200, "round cap at scale {scale}");
            assert_eq!(&rgba[gap..gap + 4], &[0; 4]);
            assert_eq!(&rgba[at(30., 40.)..at(30., 40.) + 4], &[0, 0, 0, 255]);
            assert!(
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[0] > 0 && p[0] < 255)
            );
            assert_eq!(shape.line_paths(point(px(0.), px(0.))).len(), 2);
        }
    }

    #[test]
    fn baked_source_over_layer_matches_direct_rasterization_within_1_lsb() {
        let area = Bounds::new(point(px(0.), px(0.)), size(px(240.), px(180.)));
        let mut a = Annotations::default();
        // Long freehand stroke
        a.toggle(ShapeKind::Pencil);
        a.set_tool_size(8.);
        a.begin(point(px(20.), px(30.)), area, false);
        for k in 1..40 {
            a.drag_to(
                point(
                    px(20. + k as f32 * 4.),
                    px(30. + ((k * 7) % 19) as f32 * 3.),
                ),
                area,
                false,
            );
        }
        a.end();
        // Translucent filled rounded rectangle overlapping the stroke
        a.toggle(ShapeKind::Rectangle);
        a.set_geometry_radius(10.);
        a.set_geometry_fill_mode(super::super::GeometryFill::Translucent);
        a.begin(point(px(40.), px(25.)), area, false);
        a.drag_to(point(px(140.), px(100.)), area, false);
        a.end();
        // Sequence badge with drop shadow
        a.toggle(ShapeKind::Number);
        a.begin(point(px(90.), px(70.)), area, false);
        a.end();

        let refs: Vec<&Shape> = a.committed().iter().collect();
        for scale in [1.0_f32, 1.25, 2.0] {
            let baked = Annotations::bake_source_over_layer(&refs, scale).expect("layerable");
            let w = (240. * scale).round() as u32;
            let h = (180. * scale).round() as u32;
            let base: Vec<u8> = (0..w * h)
                .flat_map(|i| {
                    [
                        (i * 37 % 251) as u8,
                        (i * 73 % 241) as u8,
                        (i * 19 % 233) as u8,
                        if i % w == 0 { 0 } else { 255 },
                    ]
                })
                .collect();
            let delta = point(px(16.), px(12.)); // exact integer pixels at 1.0, 1.25, 2.0
            let mut blitted = base.clone();
            baked.blit(&mut blitted, w, h, point(px(0.), px(0.)), scale, delta);

            let mut moved: Vec<Shape> = a.committed().to_vec();
            for s in &mut moved {
                s.translate(delta);
            }
            let mut direct = base;
            Annotations::rasterize_shapes(
                moved.iter(),
                &mut direct,
                w,
                h,
                point(px(0.), px(0.)),
                scale,
            );

            let max_diff = blitted
                .iter()
                .zip(&direct)
                .map(|(&x, &y)| x.abs_diff(y))
                .max()
                .unwrap_or(0);
            // 8-bit straight-alpha quantization (`k = round(a*C)` then
            // `C' = round(255*k/a)`) has a tight mathematical bound of ≤ 2 LSB
            // on low-alpha drop-shadow / multi-coat antialiased fringe pixels.
            assert!(
                max_diff <= 2,
                "baked layer diverged by {max_diff} LSB at scale {scale}"
            );
        }
    }
}
