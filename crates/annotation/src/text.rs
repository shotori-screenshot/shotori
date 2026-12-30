//! System-font shaping, fallback and rasterization for multilingual annotations.
use super::Shape;
use ::geometry::{Pixels, Point};
use cosmic_text::{Attrs, Buffer, Color, Family, FontSystem, Metrics, Shaping, SwashCache};
use std::cell::RefCell;

mod editor;
pub use editor::InlineEditor;

thread_local! {
    static FONTS: RefCell<(FontSystem, SwashCache)> = RefCell::new((FontSystem::new(), SwashCache::new()));
}

pub fn with_fonts<T>(f: impl FnOnce(&mut FontSystem) -> T) -> T {
    FONTS.with_borrow_mut(|(fonts, _)| f(fonts))
}

/// Isolate layout tests from installed fonts and platform fallback differences.
#[cfg(any(test, feature = "test-support"))]
pub fn with_test_font<T>(f: impl FnOnce() -> T) -> T {
    struct RestoreFonts(Option<(FontSystem, SwashCache)>);
    impl Drop for RestoreFonts {
        fn drop(&mut self) {
            FONTS.with(|fonts| fonts.replace(self.0.take().unwrap()));
        }
    }
    let mut db = cosmic_text::fontdb::Database::new();
    db.load_font_data(include_bytes!("../../../assets/DejaVuSans-Bold.ttf").to_vec());
    db.set_sans_serif_family("DejaVu Sans");
    let fonts = FontSystem::new_with_locale_and_db("en-US".into(), db);
    let _restore = RestoreFonts(Some(
        FONTS.with(|cell| cell.replace((fonts, SwashCache::new()))),
    ));
    f()
}
pub fn buffer(text: &str, width: f32, limit: f32, font_size: f32) -> Buffer {
    styled_buffer(text, width, limit, font_size, &TextStyle::default())
}

/// All text paths use the same font attributes, wrapping and decoration metrics.
#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub font: Option<String>,
    pub bold: bool,
    pub italic: bool,
    pub outline: Option<u32>,
    pub background: Option<u32>,
    pub padding: f32,
    pub radius: f32,
    pub rotation: f32,
    pub wrap: TextWrap,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextWrap {
    #[default]
    Word,
    Character,
    None,
}

impl TextWrap {
    pub const ALL: [Self; 3] = [Self::Word, Self::Character, Self::None];

    pub fn id(self) -> &'static str {
        match self {
            Self::Word => "word",
            Self::Character => "character",
            Self::None => "none",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            font: None,
            bold: false,
            italic: false,
            outline: None,
            background: None,
            padding: 6.,
            radius: 4.,
            rotation: 0.,
            wrap: TextWrap::Word,
        }
    }
}

impl TextStyle {
    pub fn inset(&self) -> f32 {
        (if self.background.is_some() {
            self.padding
        } else {
            0.
        }) + if self.outline.is_some() { 2. } else { 0. }
    }

    pub fn attrs(&self) -> Attrs<'_> {
        Attrs::new()
            .family(self.font.as_deref().map_or(Family::SansSerif, Family::Name))
            .weight(if self.bold {
                cosmic_text::Weight::BOLD
            } else {
                cosmic_text::Weight::NORMAL
            })
            .style(if self.italic {
                cosmic_text::Style::Italic
            } else {
                cosmic_text::Style::Normal
            })
    }

    pub fn wrapping(&self) -> cosmic_text::Wrap {
        match self.wrap {
            TextWrap::Word => cosmic_text::Wrap::WordOrGlyph,
            TextWrap::Character => cosmic_text::Wrap::Glyph,
            TextWrap::None => cosmic_text::Wrap::None,
        }
    }
}

impl super::Annotations {
    pub fn text_style(&self) -> &TextStyle {
        self.editing_text()
            .or_else(|| self.selected().filter(|s| s.kind == super::ShapeKind::Text))
            .map(|s| &s.text_style)
            .unwrap_or(&self.text_style)
    }

    /// Apply one reversible style edit, rejecting layouts that cannot fit the crop.
    pub fn set_text_style(&mut self, value: TextStyle) {
        self.end_size_drag();
        self.drag_text_style(value);
        self.end_size_drag();
    }

    /// Merge continuous decoration changes into one reversible edit.
    pub fn drag_text_style(&mut self, value: TextStyle) {
        if self.text_style() == &value {
            return;
        }
        if self.editing_text().is_some() {
            let mut preset = value.clone();
            preset.rotation = 0.;
            self.text_style = preset;
            if let Some(shape) = self.editing_text_mut() {
                let saved_rotation = shape.text_style.rotation;
                shape.text_style = value;
                shape.text_style.rotation = saved_rotation;
            }
            return;
        }
        let resize_bounds = self.resize_bounds;
        self.edit_selected_drag(|before| {
            if before.kind != super::ShapeKind::Text {
                return before.clone();
            }
            let mut style = value.clone();
            style.rotation = before.text_style.rotation;
            let mut after = before.clone();
            after.text_style = style.clone();
            let limit = resize_bounds.map_or(before.bounds.size.width, |area| {
                area.right() - before.bounds.left()
            });
            let buffer = styled_buffer(
                after.text.as_deref().unwrap_or(""),
                (f32::from(limit) - style.inset() * 2.).max(1.),
                f32::MAX,
                after.size(),
                &style,
            );
            let width = buffer.layout_runs().map(|r| r.line_w).fold(1., f32::max) + 1.;
            let height = buffer
                .layout_runs()
                .map(|r| r.line_top + r.line_height)
                .fold(after.size() * 1.35, f32::max);
            after.bounds.size = ::geometry::size(
                ::geometry::px(width + style.inset() * 2.),
                ::geometry::px(height + style.inset() * 2.),
            );
            if resize_bounds.is_some_and(|area| {
                let limit_area = area.union(&before.ink_bounds());
                let b = after.ink_bounds();
                b.left() < limit_area.left()
                    || b.top() < limit_area.top()
                    || b.right() > limit_area.right()
                    || b.bottom() > limit_area.bottom()
            }) {
                return before.clone();
            }
            after
        });
        let mut preset = value;
        preset.rotation = 0.;
        self.text_style = preset;
    }
}

/// Enumerate installed families once; font discovery is not repeated per frame.
pub fn families() -> &'static [String] {
    static FAMILIES: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    FAMILIES.get_or_init(|| {
        with_fonts(|fonts| {
            let mut names: Vec<_> = fonts
                .db()
                .faces()
                .flat_map(|face| face.families.iter().map(|(name, _)| name.clone()))
                .collect();
            names.sort_unstable();
            names.dedup();
            names
        })
    })
}

pub fn styled_buffer(
    text: &str,
    width: f32,
    limit: f32,
    font_size: f32,
    style: &TextStyle,
) -> Buffer {
    let mut buffer = text_buffer(text, font_size, style);
    resize_buffer(&mut buffer, width, limit);
    buffer
}

fn text_buffer(text: &str, font_size: f32, style: &TextStyle) -> Buffer {
    let mut buffer = Buffer::new_empty(Metrics::new(font_size, font_size * 1.35));
    buffer.set_wrap(style.wrapping());
    buffer.set_text(text, &style.attrs(), Shaping::Advanced, None);
    buffer
}

fn resize_buffer(buffer: &mut Buffer, width: f32, limit: f32) {
    with_fonts(|fonts| {
        buffer.set_size(Some(width), Some(limit));
        buffer.shape_until_scroll(fonts, false);
    });
}

// Round the outside edges and decoration inset in physical pixels before
// wrapping. A fractional difference here can move a whole word to another row.
fn content_width(width: f32, inset: f32) -> f32 {
    (width.round() - 2. * inset).max(1.)
}

pub(super) fn rasterize(
    shape: &Shape,
    rgba: &mut [u8],
    w: u32,
    h: u32,
    origin: Point<Pixels>,
    scale: f32,
) {
    let Some(text) = &shape.text else {
        return;
    };
    let width = (f32::from(shape.bounds.size.width) * scale).round().max(0.) as usize;
    let height = (f32::from(shape.bounds.size.height) * scale)
        .round()
        .max(0.) as usize;
    if width == 0 || height == 0 {
        return;
    }
    let style = &shape.text_style;
    let inset = (style.inset() * scale).round() as i32;
    let mut buffer = styled_buffer(
        text,
        content_width(width as f32, inset as f32),
        height as f32,
        shape.size() * scale,
        style,
    );
    let mut glyphs = vec![0u8; width * height * 4];
    let mut gx_min = width as i32;
    let mut gy_min = height as i32;
    let mut gx_max = -1_i32;
    let mut gy_max = -1_i32;
    FONTS.with_borrow_mut(|(fonts, cache)| {
        let [r, g, b, a] = shape.color.to_be_bytes();
        buffer.draw(
            fonts,
            cache,
            Color::rgba(r, g, b, a),
            |x, y, pw, ph, color| {
                if color.a() == 0 {
                    return;
                }
                let r0 = (y + inset).max(0);
                let r1 = (y + inset + ph as i32).min(height as i32);
                let c0 = (x + inset).max(0);
                let c1 = (x + inset + pw as i32).min(width as i32);
                if r0 < r1 && c0 < c1 {
                    gx_min = gx_min.min(c0);
                    gy_min = gy_min.min(r0);
                    gx_max = gx_max.max(c1 - 1);
                    gy_max = gy_max.max(r1 - 1);
                }
                for row in r0..r1 {
                    for col in c0..c1 {
                        let offset = (row as usize * width + col as usize) * 4;
                        over(
                            &mut glyphs[offset..offset + 4],
                            [color.r(), color.g(), color.b(), color.a()],
                        );
                    }
                }
            },
        );
    });
    let mut tile = vec![0u8; glyphs.len()];
    if let Some(color) = style.background {
        let radius = (style.radius * scale).min(width.min(height) as f32 / 2.);
        for y in 0..height {
            for x in 0..width {
                let dx = (radius - (x as f32 + 0.5).min(width as f32 - x as f32 - 0.5)).max(0.);
                let dy = (radius - (y as f32 + 0.5).min(height as f32 - y as f32 - 0.5)).max(0.);
                let coverage = (radius + 0.5 - dx.hypot(dy)).clamp(0., 1.);
                let mut color = color.to_be_bytes();
                color[3] = (color[3] as f32 * coverage).round() as u8;
                tile[(y * width + x) * 4..][..4].copy_from_slice(&color);
            }
        }
    }
    if let Some(color) = style.outline
        && gx_min <= gx_max
        && gy_min <= gy_max
    {
        let radius = (1.5 * scale).ceil() as i32;
        let ox0 = (gx_min - radius).max(0) as usize;
        let ox1 = (gx_max + radius).min(width as i32 - 1) as usize;
        let oy0 = (gy_min - radius).max(0) as usize;
        let oy1 = (gy_max + radius).min(height as i32 - 1) as usize;
        for y in oy0..=oy1 {
            for x in ox0..=ox1 {
                let mut coverage = 0u8;
                for dy in -radius..=radius {
                    for dx in -radius..=radius {
                        if dx * dx + dy * dy > radius * radius {
                            continue;
                        }
                        let (sx, sy) = (x as i32 + dx, y as i32 + dy);
                        if sx >= gx_min && sy >= gy_min && sx <= gx_max && sy <= gy_max {
                            coverage =
                                coverage.max(glyphs[(sy as usize * width + sx as usize) * 4 + 3]);
                        }
                    }
                }
                if coverage == 0 {
                    continue;
                }
                let mut color = color.to_be_bytes();
                color[3] = (color[3] as u16 * coverage as u16 / 255) as u8;
                over(&mut tile[(y * width + x) * 4..][..4], color);
            }
        }
    }
    for (dst, src) in tile
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(glyphs.as_chunks::<4>().0.iter())
    {
        if src[3] != 0 {
            over(dst, [src[0], src[1], src[2], src[3]]);
        }
    }
    let left = (f32::from(shape.bounds.left() - origin.x) * scale).round();
    let top = (f32::from(shape.bounds.top() - origin.y) * scale).round();
    let b = shape.ink_bounds();
    let x0 = ((f32::from(b.left() - origin.x) * scale).floor() as i32).max(0);
    let y0 = ((f32::from(b.top() - origin.y) * scale).floor() as i32).max(0);
    let x1 = ((f32::from(b.right() - origin.x) * scale).ceil() as i32).min(w as i32);
    let y1 = ((f32::from(b.bottom() - origin.y) * scale).ceil() as i32).min(h as i32);
    if style.rotation == 0. {
        let left_i = left as i32;
        let top_i = top as i32;
        for y in y0..y1 {
            let sy = y - top_i;
            if sy < 0 || sy >= height as i32 {
                continue;
            }
            for x in x0..x1 {
                let sx = x - left_i;
                if sx < 0 || sx >= width as i32 {
                    continue;
                }
                let src = (sy as usize * width + sx as usize) * 4;
                if tile[src + 3] == 0 {
                    continue;
                }
                let dst = (y as usize * w as usize + x as usize) * 4;
                if rgba[dst + 3] == 0 {
                    continue;
                }
                let alpha = tile[src + 3] as f32 / 255.;
                for c in 0..3 {
                    rgba[dst + c] = (rgba[dst + c] as f32 * (1. - alpha)
                        + tile[src + c] as f32 * alpha)
                        .round() as u8;
                }
            }
        }
        return;
    }
    let (sin, cos) = style.rotation.sin_cos();
    let half_w = width as f32 / 2.;
    let half_h = height as f32 / 2.;
    for y in y0..y1 {
        for x in x0..x1 {
            let dst = (y as usize * w as usize + x as usize) * 4;
            if rgba[dst + 3] == 0 {
                continue;
            }
            let dx = x as f32 + 0.5 - left - half_w;
            let dy = y as f32 + 0.5 - top - half_h;
            let fx = dx * cos + dy * sin + half_w - 0.5;
            let fy = -dx * sin + dy * cos + half_h - 0.5;
            if fx < -0.5 || fy < -0.5 || fx > width as f32 - 0.5 || fy > height as f32 - 0.5 {
                continue;
            }
            let (sr, sg, sb, sa) = sample_tile_bilinear(&tile, width, height, fx, fy);
            if sa <= 0. {
                continue;
            }
            for (c, sc) in [sr, sg, sb].into_iter().enumerate() {
                rgba[dst + c] = (rgba[dst + c] as f32 * (1. - sa) + sc * sa).round() as u8;
            }
        }
    }
}

fn sample_tile_bilinear(
    tile: &[u8],
    width: usize,
    height: usize,
    fx: f32,
    fy: f32,
) -> (f32, f32, f32, f32) {
    let x0 = fx.floor() as i32;
    let y0 = fy.floor() as i32;
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let mut accum = [0_f32; 4];
    for (ox, wx) in [(0, 1. - tx), (1, tx)] {
        for (oy, wy) in [(0, 1. - ty), (1, ty)] {
            let sx = x0 + ox;
            let sy = y0 + oy;
            if sx < 0 || sy < 0 || sx >= width as i32 || sy >= height as i32 {
                continue;
            }
            let w = wx * wy;
            let p = &tile[(sy as usize * width + sx as usize) * 4..][..4];
            let a = p[3] as f32 / 255. * w;
            accum[0] += p[0] as f32 * a;
            accum[1] += p[1] as f32 * a;
            accum[2] += p[2] as f32 * a;
            accum[3] += a;
        }
    }
    if accum[3] <= 1e-5 {
        (0., 0., 0., 0.)
    } else {
        (
            accum[0] / accum[3],
            accum[1] / accum[3],
            accum[2] / accum[3],
            accum[3].clamp(0., 1.),
        )
    }
}

fn over(dst: &mut [u8], color: [u8; 4]) {
    let a = color[3] as f32 / 255.;
    let b = dst[3] as f32 / 255.;
    let alpha = a + b * (1. - a);
    if alpha == 0. {
        return;
    }
    for c in 0..3 {
        dst[c] = ((color[c] as f32 * a + dst[c] as f32 * b * (1. - a)) / alpha).round() as u8;
    }
    dst[3] = (alpha * 255.).round() as u8;
}

/// Render clipboard plain text into a crisp, HiDPI-aware RGBA8 card for
/// floating pins (`shotori pin --clipboard` / `Ctrl+V`).
///
/// Wraps lines up to `560` logical px, caps vertical height at `900` logical
/// px so huge log dumps never allocate unbounded textures, and draws onto an
/// opaque themed surface (`bg`) so text pins export cleanly to PNG/JPEG.
pub fn render_text_card(
    raw_text: &str,
    scale: f32,
    bg: u32,
    fg: u32,
) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let trimmed = raw_text.trim_end_matches(['\r', '\n']);
    anyhow::ensure!(
        !trimmed.trim().is_empty(),
        "clipboard text is empty or whitespace-only"
    );
    // Cap input length so multi-megabyte clipboard buffers never stall shaping.
    let capped: String = trimmed.chars().take(4096).collect();
    let scale = scale.clamp(1.0, 4.0);
    let pad = (16.0 * scale).round();
    let font_px = (15.0 * scale).round().max(12.0);
    let line_h = (font_px * 1.45).round();
    let max_content_w = (560.0 * scale).round();
    let max_content_h = (900.0 * scale).round();

    Ok(FONTS.with_borrow_mut(|(fonts, cache)| {
        let mut buffer = Buffer::new(fonts, Metrics::new(font_px, line_h));
        buffer.set_size(Some(max_content_w), Some(max_content_h));
        buffer.set_wrap(cosmic_text::Wrap::WordOrGlyph);
        let attrs = Attrs::new().family(Family::SansSerif);
        buffer.set_text(&capped, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(fonts, false);

        let mut max_line_w = 0.0_f32;
        let mut total_h = 0.0_f32;
        for run in buffer.layout_runs() {
            max_line_w = max_line_w.max(run.line_w);
            total_h = total_h.max(run.line_top + run.line_height);
        }
        let content_w = max_line_w.ceil().clamp(64.0 * scale, max_content_w);
        let content_h = total_h.ceil().clamp(line_h, max_content_h);
        let card_w = ((content_w + pad * 2.0).round() as usize).max(1);
        let card_h = ((content_h + pad * 2.0).round() as usize).max(1);

        let bg_bytes = [
            ((bg >> 24) & 0xFF) as u8,
            ((bg >> 16) & 0xFF) as u8,
            ((bg >> 8) & 0xFF) as u8,
            255,
        ];
        let mut out = vec![0u8; card_w * card_h * 4];
        for px_dst in out.as_chunks_mut::<4>().0 {
            px_dst.copy_from_slice(&bg_bytes);
        }

        let [fr, fg_c, fb, fa] = fg.to_be_bytes();
        let ox = pad as i32;
        let oy = pad as i32;
        buffer.draw(
            fonts,
            cache,
            Color::rgba(fr, fg_c, fb, fa.max(240)),
            |x, y, pw, ph, color| {
                if color.a() == 0 {
                    return;
                }
                let r0 = (y + oy).max(0);
                let r1 = (y + oy + ph as i32).min(card_h as i32);
                let c0 = (x + ox).max(0);
                let c1 = (x + ox + pw as i32).min(card_w as i32);
                for row in r0..r1 {
                    for col in c0..c1 {
                        let offset = (row as usize * card_w + col as usize) * 4;
                        over(
                            &mut out[offset..offset + 4],
                            [color.r(), color.g(), color.b(), color.a()],
                        );
                    }
                }
            },
        );
        (card_w as u32, card_h as u32, out)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ShapeKind;
    use ::geometry::{Bounds, point, px, size};

    #[test]
    fn editing_text_commits_complete_style_and_undo_restores_it() {
        with_test_font(|| {
            let mut a = crate::Annotations::default();
            a.add_text(
                Bounds::new(point(px(50.), px(50.)), size(px(160.), px(80.))),
                "Alpha".into(),
            );
            let before = a.shape(0).unwrap().clone();
            assert!(a.begin_text_edit(0));
            let mut style = a.text_style().clone();
            style.bold = true;
            style.italic = true;
            style.font = Some("DejaVu Sans".into());
            style.background = Some(0x40808080);
            style.outline = Some(0xffffffff);
            style.padding = 10.;
            a.set_text_style(style.clone());
            a.preview_text(before.bounds, "Alpha beta".into());
            let expected = a.shape(0).unwrap().clone();
            a.finish_text_edit(true);
            assert_eq!(a.shape(0), Some(&expected));
            assert_eq!(a.shape(0).unwrap().text_style, style);
            a.undo();
            assert_eq!(a.shape(0), Some(&before));
            a.redo();
            assert_eq!(a.shape(0), Some(&expected));
            assert!(a.begin_text_edit(0));
            a.set_text_style(TextStyle::default());
            a.finish_text_edit(false);
            assert_eq!(a.shape(0), Some(&expected));
        });
    }

    #[test]
    fn background_style_edit_and_size_changes_preserve_content_and_history() {
        with_test_font(|| {
            let mut a = crate::Annotations::default();
            a.add_text(
                Bounds::new(point(px(50.), px(50.)), size(px(160.), px(80.))),
                "Alpha".into(),
            );
            a.select_index(0);
            let before = a.shape(0).unwrap().clone();
            let area = Bounds::new(point(px(0.), px(0.)), size(px(500.), px(400.)));
            let style = TextStyle {
                background: Some(0x40808080),
                padding: 10.,
                ..Default::default()
            };
            a.edit_within(area, |a| a.set_text_style(style.clone()));
            let styled = a.shape(0).unwrap().clone();
            assert_eq!(styled.text_style, style);
            let inset = px(20.);
            a.apply_size(styled.size());
            a.apply_size(styled.size() * 1.5);
            let scaled = a.shape(0).unwrap().clone();
            assert_eq!(scaled.text_style.padding, 10.);
            assert_eq!(
                scaled.bounds.size.width,
                (styled.bounds.size.width - inset) * 1.5 + inset
            );
            a.end_size_drag();
            a.undo();
            assert_eq!(a.shape(0), Some(&styled));
            a.undo();
            assert_eq!(a.shape(0), Some(&before));
        });
    }

    #[test]
    fn fractional_scale_clips_text_and_preserves_transparent_gaps() {
        for scale in [1_f32, 1.25, 1.73, 2.] {
            let shape = Shape {
                kind: ShapeKind::Text,
                number: None,
                text: Some("Hello 中文\nSecond line".into()),
                text_style: Default::default(),
                bounds: Bounds::new(point(px(10.), px(10.)), size(px(140.), px(90.))),
                color: 0x000000ff,
                parameters: crate::ShapeParameters::new(ShapeKind::Text, 24.),
                points: Vec::new(),
            };
            let side = (180. * scale).round() as u32;
            let gap = (65. * scale).round() as u32;
            let mut pixels = vec![255; (side * side * 4) as usize];
            for y in 0..side {
                pixels[((y * side + gap) * 4 + 3) as usize] = 0;
            }
            rasterize(
                &shape,
                &mut pixels,
                side,
                side,
                point(px(0.), px(0.)),
                scale,
            );
            let mut rows = [false; 2];
            for (i, p) in pixels.as_chunks::<4>().0.iter().enumerate() {
                let (x, y) = (i as u32 % side, i as u32 / side);
                if x == gap {
                    assert_eq!(p[3], 0);
                }
                if p[0] != 255 {
                    assert!(x >= (10. * scale).round() as u32 && x < (150. * scale).round() as u32);
                    assert!(y >= (10. * scale).round() as u32 && y < (100. * scale).round() as u32);
                    rows[usize::from(y as f32 >= 42. * scale)] = true;
                }
            }
            assert_eq!(rows, [true, true]);
        }
    }

    #[test]
    fn render_text_card_produces_non_empty_opaque_card_and_rejects_blank() {
        with_test_font(|| {
            assert!(render_text_card("   \n\t ", 1.0, 0x1E1E2EFF, 0xFFFFFFFF).is_err());
            let (w, h, rgba) =
                render_text_card("Pinned note\nLine 2", 1.25, 0x1E1E2EFF, 0xFFFFFFFF).unwrap();
            assert!(w >= 80 && h >= 40);
            assert_eq!(rgba.len(), (w * h * 4) as usize);
            assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
            assert!(
                rgba.as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[0] != 0x1E || p[1] != 0x1E || p[2] != 0x2E),
                "glyphs must paint foreground pixels onto the card"
            );
        });
    }
}
