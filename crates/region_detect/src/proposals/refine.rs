//! Map proposals back to source pixels and refine against the original colors.
use crate::{
    IntRect,
    image::{RgbaView, color_difference},
};
use std::ops::{Range, RangeInclusive};

/// Analysis-px rect → original-resolution px. Rounding is `(v·to +
/// from/2)/from` so edges land on the pixel they came from.
pub(crate) fn scale_rect(
    rect: IntRect,
    analysis_w: i32,
    analysis_h: i32,
    width: i32,
    height: i32,
) -> IntRect {
    let convert = |value: i32, from: i32, to: i32| {
        ((i64::from(value) * i64::from(to) + i64::from(from) / 2) / i64::from(from)) as i32
    };
    IntRect::new(
        convert(rect.left, analysis_w, width),
        convert(rect.top, analysis_h, height),
        convert(rect.right, analysis_w, width),
        convert(rect.bottom, analysis_h, height),
    )
}

fn refine_side_span(
    view: &RgbaView<'_>,
    original: i32,
    positions: RangeInclusive<i32>,
    span: Range<i32>,
    vertical: bool,
    threshold: u8,
    min_coverage: f32,
) -> Option<(i32, f32)> {
    let limit = if vertical { view.width } else { view.height };
    let along_limit = if vertical { view.height } else { view.width };
    let start = span.start.max(0);
    let end = span.end.min(along_limit);
    if end <= start {
        return None;
    }
    let step = ((end - start) / 128).max(1);
    let sample_px = |normal: i32, along: i32| {
        if vertical {
            view.px(normal, along)
        } else {
            view.px(along, normal)
        }
    };
    let min_diff = threshold.min(8);
    let mut best = None;
    let mut best_score = 0f32;
    for position in (*positions.start()).max(1)..=(*positions.end()).min(limit - 1) {
        let (mut count, mut strength, mut samples) = (0i32, 0f32, 0i32);
        let mut along = start;
        while along < end {
            let p_m1 = sample_px(position - 1, along);
            let p_0 = sample_px(position, along);
            let diff = color_difference(p_m1, p_0);
            let diff_prev = if position >= 2 {
                color_difference(sample_px(position - 2, along), p_m1)
            } else {
                0
            };
            let diff_next = if position + 1 < limit {
                color_difference(p_0, sample_px(position + 1, along))
            } else {
                0
            };
            count += i32::from(diff >= min_diff);
            // Saturating contrast at 48 made a diff≈50 drop-shadow band tie a
            // crisp diff=180 panel edge, leaving downscaled estimates stuck on
            // the outer shadow halo. Keep headroom up to 192 and reward local
            // normal sharpness (at least one flat flank + dominance over
            // adjacent steps) so crisp step/1px borders beat diffuse ramps.
            let diff_f = f32::from(diff);
            let contrast = 0.35 * (diff_f / 48.).min(1.) + 0.65 * (diff_f / 192.).min(1.);
            let sharpness = if diff > 0 {
                let flank_min = f32::from(diff_prev.min(diff_next));
                let flank_max = f32::from(diff_prev.max(diff_next));
                let step_isolation = (1. - flank_min / diff_f).clamp(0., 1.);
                let peak_dominance = ((diff_f - flank_max * 0.5) / diff_f).clamp(0., 1.);
                0.6 * step_isolation + 0.4 * peak_dominance
            } else {
                0.
            };
            strength += contrast * (0.4 + 0.6 * sharpness);
            samples += 1;
            along += step;
        }
        let coverage = count as f32 / samples.max(1) as f32;
        let avg_strength = strength / samples.max(1) as f32;
        let score =
            coverage * 0.72 + avg_strength * 0.28 - (position - original).abs() as f32 * 0.010;
        if coverage >= min_coverage && score > best_score {
            best_score = score;
            best = Some((position, score));
        }
    }
    best
}

/// Refine one side on the original image. Search candidate positions around
/// the downscaled estimate for the position with the best coverage of
/// color-difference boundaries, contrast headroom, and normal sharpness,
/// comparing a corner-trimmed span (`min(24, len/4)`) so rounded-corner
/// borders do not lose to a straighter outer shadow blur.
fn refine_side(
    view: &RgbaView<'_>,
    original: i32,
    positions: RangeInclusive<i32>,
    span: Range<i32>,
    vertical: bool,
    threshold: u8,
) -> i32 {
    let limit = if vertical { view.width } else { view.height };
    if original <= 1 || original >= limit - 1 {
        return original;
    }
    let len = span.end - span.start;
    let evaluate = |margin, min_coverage| {
        refine_side_span(
            view,
            original,
            positions.clone(),
            span.start + margin..span.end - margin,
            vertical,
            threshold,
            min_coverage,
        )
    };
    let margin = (len / 10).clamp(1, 24);
    let standard = evaluate(margin, 0.55);
    if len >= 16 {
        let corner_margin = (len / 4).min(24);
        if corner_margin > margin
            && let Some((central_pos, central_score)) = evaluate(corner_margin, 0.80)
            && standard.is_none_or(|(_, std_score)| central_score * 0.95 > std_score)
        {
            return central_pos;
        }
    }
    standard.map_or(original, |(pos, _)| pos)
}

/// Refine all four sides. Left/right refine first (over the full
/// height), then top/bottom over the REFINED width — a vertical side
/// needs the widest possible evidence span.
///
/// Inward travel on each side is capped to `dim / 5` (at least 2 px) and
/// compact dimensions (`< 48 px`) refuse >25% shrinkage so an unbordered
/// CJK text line cannot slide its top and bottom edges onto internal
/// horizontal strokes and collapse a 22 px line into a 10 px waist band.
pub(crate) fn refine_rect(
    view: &RgbaView<'_>,
    rect: IntRect,
    radius: i32,
    threshold: u8,
) -> IntRect {
    let inward_x = radius.min((rect.width() / 5).max(2));
    let inward_y = radius.min((rect.height() / 5).max(2));
    let left = refine_side(
        view,
        rect.left,
        rect.left - radius..=rect.left + inward_x,
        rect.top..rect.bottom,
        true,
        threshold,
    );
    let right = refine_side(
        view,
        rect.right,
        rect.right - inward_x..=rect.right + radius,
        rect.top..rect.bottom,
        true,
        threshold,
    );
    let top = refine_side(
        view,
        rect.top,
        rect.top - radius..=rect.top + inward_y,
        left..right,
        false,
        threshold,
    );
    let bottom = refine_side(
        view,
        rect.bottom,
        rect.bottom - inward_y..=rect.bottom + radius,
        left..right,
        false,
        threshold,
    );
    let min_w = if rect.width() < 48 {
        (rect.width() * 3 / 4).max(8)
    } else {
        8
    };
    let min_h = if rect.height() < 48 {
        (rect.height() * 3 / 4).max(8)
    } else {
        8
    };
    if right - left < min_w || bottom - top < min_h {
        return rect; // refinement collapsed: keep the estimate
    }
    IntRect::new(
        left.max(0),
        top.max(0),
        right.min(view.width),
        bottom.min(view.height),
    )
}

fn fullres_side_support(
    view: &RgbaView<'_>,
    fixed: i32,
    start: i32,
    end: i32,
    vertical: bool,
    min_diff: u8,
    trim_ratio_num: i32,
) -> f32 {
    let limit = if vertical { view.width } else { view.height };
    let along_limit = if vertical { view.height } else { view.width };
    if fixed <= 1 || fixed >= limit - 1 {
        return 0.85;
    }
    let len = end - start;
    if len <= 2 {
        return 0.;
    }
    let margin = (len * trim_ratio_num / 10).clamp(1, 24);
    let s0 = (start + margin).max(0);
    let s1 = (end - margin).min(along_limit);
    if s1 <= s0 {
        return 0.;
    }
    let step = ((s1 - s0) / 96).max(1);
    let sample_px = |normal: i32, along: i32| {
        if vertical {
            view.px(normal, along)
        } else {
            view.px(along, normal)
        }
    };
    let mut best = 0f32;
    for pos in (fixed - 1).max(1)..=(fixed + 1).min(limit - 1) {
        let (mut hits, mut samples) = (0i32, 0i32);
        let mut along = s0;
        while along < s1 {
            let step_in = color_difference(sample_px(pos - 1, along), sample_px(pos, along));
            let step_out = if pos + 1 < limit {
                color_difference(sample_px(pos, along), sample_px(pos + 1, along))
            } else {
                0
            };
            hits += i32::from(step_in.max(step_out) >= min_diff);
            samples += 1;
            along += step;
        }
        best = best.max(hits as f32 / samples.max(1) as f32);
    }
    best
}

/// Re-check a compact non-bar candidate (`min(w, h) < 36` physical px) on
/// original 1:1 pixels.
///
/// Downscaling a 2K/4K capture to 1280 px compresses a 20..24 px CJK phrase
/// (e.g. `"回复 干极"`) to 7..11 analysis px: `close_linf1` fuses adjacent
/// characters, `span_support`'s ±2 analysis-px band (±4..6 physical px)
/// reaches internal horizontal strokes, and `inset_support` short-circuits
/// to `0.0` below 12 analysis px. At native resolution the word is >= 12 px
/// tall, its outer perimeter breaks across inter-glyph gaps within ±1 px,
/// and its 5-px inset ring + interior remain packed with high-contrast ink.
pub(crate) fn is_valid_compact_control(view: &RgbaView<'_>, rect: IntRect, threshold: u8) -> bool {
    let (w, h) = (rect.width(), rect.height());
    let min_dim = w.min(h);
    if min_dim < 12 {
        return false;
    }
    let min_diff = threshold.min(8);
    // Trim 30% (up to 24 px) from each corner so capsule pills (`r <= h/2`)
    // evaluate their straight central roof/floor and mid-wall arcs.
    let sides = [
        fullres_side_support(view, rect.left, rect.top, rect.bottom, true, min_diff, 3),
        fullres_side_support(view, rect.top, rect.left, rect.right, false, min_diff, 3),
        fullres_side_support(view, rect.right, rect.top, rect.bottom, true, min_diff, 3),
        fullres_side_support(view, rect.bottom, rect.left, rect.right, false, min_diff, 3),
    ];
    let mut sorted = sides;
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let support = (sides[0] + sides[1] + sides[2] + sides[3]) / 4.;
    if sorted[0] < 0.45 || sorted[1] < 0.65 || support < 0.70 {
        return false;
    }

    let edge_cut = threshold.max(12);
    let pad_x = (w / 4).clamp(3, 4);
    let pad_y = (h / 4).clamp(3, 4);
    let density = if w > pad_x * 2 && h > pad_y * 2 {
        let x_step = (w / 48).max(1);
        let y_step = (h / 32).max(1);
        let (mut count, mut samples) = (0i32, 0i32);
        let mut y = rect.top + pad_y;
        while y + 1 < rect.bottom - pad_y {
            let mut x = rect.left + pad_x;
            while x + 1 < rect.right - pad_x {
                let gx = color_difference(view.px(x, y), view.px(x + 1, y));
                let gy = color_difference(view.px(x, y), view.px(x, y + 1));
                count += i32::from(gx.max(gy) >= edge_cut);
                samples += 1;
                x += x_step;
            }
            y += y_step;
        }
        if samples > 0 {
            count as f32 / samples as f32
        } else {
            0.
        }
    } else {
        0.
    };

    // Inset 5 physical px so even a 3-physical-px HiDPI border clears the
    // ±1 px probe window of `fullres_side_support`.
    let inset = if w >= 16 && h >= 16 {
        let inner = IntRect::new(rect.left + 5, rect.top + 5, rect.right - 5, rect.bottom - 5);
        let inner_sides = [
            fullres_side_support(view, inner.left, inner.top, inner.bottom, true, edge_cut, 1),
            fullres_side_support(view, inner.top, inner.left, inner.right, false, edge_cut, 1),
            fullres_side_support(
                view,
                inner.right,
                inner.top,
                inner.bottom,
                true,
                edge_cut,
                1,
            ),
            fullres_side_support(
                view,
                inner.bottom,
                inner.left,
                inner.right,
                false,
                edge_cut,
                1,
            ),
        ];
        (inner_sides[0] + inner_sides[1] + inner_sides[2] + inner_sides[3]) / 4.
    } else {
        0.
    };

    let crisp_control = min_dim >= 20
        && ((support >= 0.80 && sorted[0] >= 0.65 && inset < 0.55)
            || (support >= 0.92 && sorted[0] >= 0.85));
    let text_blob = if crisp_control {
        density > 0.55
    } else {
        density > 0.30 || (density > 0.12 && inset > 0.55)
    };
    !text_blob
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw_box_rgba(width: i32, height: i32, rect: IntRect, bg: [u8; 4], fg: [u8; 4]) -> Vec<u8> {
        let mut data = vec![0u8; (width as usize) * (height as usize) * 4];
        for y in 0..height {
            for x in 0..width {
                let pixel = if rect.contains_point(x, y) { fg } else { bg };
                let idx = (y as usize * width as usize + x as usize) * 4;
                data[idx..idx + 4].copy_from_slice(&pixel);
            }
        }
        data
    }

    #[test]
    fn scale_rect_rounds_each_edge_to_nearest_pixel() {
        let r = IntRect::new(10, 15, 110, 95);
        assert_eq!(scale_rect(r, 640, 360, 640, 360), r);
        // 1.5x scaling: 10*1.5=15, 15*1.5=22.5->23, 110*1.5=165, 95*1.5=142.5->143
        assert_eq!(
            scale_rect(r, 200, 200, 300, 300),
            IntRect::new(15, 23, 165, 143)
        );
    }

    #[test]
    fn refine_rect_snaps_to_crisp_boundary_and_refuses_collapse() {
        let target = IntRect::new(24, 20, 96, 84);
        let data = draw_box_rgba(120, 110, target, [20, 20, 20, 255], [235, 235, 235, 255]);
        let view = RgbaView::new(&data, 120, 110).unwrap();

        // Off by 2..3 px on every side -> refine_rect recovers exact pixel edges.
        let estimate = IntRect::new(21, 23, 98, 81);
        assert_eq!(refine_rect(&view, estimate, 4, 16), target);

        // A collapsed (<8px) rect falls back to the input estimate safely.
        let small = IntRect::new(30, 30, 35, 35);
        assert_eq!(refine_rect(&view, small, 4, 16), small);
    }
}
