//! Score evidence on the four sides, interior and inset ring.
use crate::{IntRect, edges::EdgeField, image::GrayImage};

fn span_support(
    edges: &GrayImage,
    fixed: i32,
    limit: i32,
    start: i32,
    end: i32,
    vertical: bool,
) -> f32 {
    if end <= start {
        return 0.;
    }
    let step = ((end - start) / 160).max(1);
    let mut best = 0f32;
    let across_max = (fixed + 2).min(limit - 1);
    for across in (fixed - 2).max(0)..=across_max {
        let (mut supported, mut samples) = (0i32, 0i32);
        let mut along = start;
        while along < end {
            let hit = if vertical {
                edges.at(across, along) != 0
            } else {
                edges.at(along, across) != 0
            };
            supported += i32::from(hit);
            samples += 1;
            along += step;
        }
        best = best.max(supported as f32 / samples.max(1) as f32);

        // A 1 px border spanning two differently colored panes can shift its
        // NMS peak by 1 px (`across` -> `across + 1`) across the split. Only
        // credit the adjacent scanline when either line forms a locally
        // continuous >= 3 px run so jagged glyph tops cannot union two rows.
        if across < across_max {
            let next = across + 1;
            let (mut pair_supported, mut pair_samples) = (0i32, 0i32);
            let mut along = start;
            while along < end {
                let run_at = |line: i32| {
                    if vertical {
                        edges.at(line, along - 1) != 0
                            && edges.at(line, along) != 0
                            && edges.at(line, along + 1) != 0
                    } else {
                        edges.at(along - 1, line) != 0
                            && edges.at(along, line) != 0
                            && edges.at(along + 1, line) != 0
                    }
                };
                pair_supported += i32::from(run_at(across) || run_at(next));
                pair_samples += 1;
                along += step;
            }
            best = best.max(pair_supported as f32 / pair_samples.max(1) as f32);
        }
    }
    best
}

/// Continuous support of ONE rectangle side: the fraction of sampled
/// positions (10%-trimmed ends, stride to cap at ~160 samples) where a
/// directional edge sits within ±2 px of the side. Sides at the image
/// border are trusted at 0.85 — a panel touching the screenshot edge
/// must not lose points for the edge it cannot show.
///
/// Pill buttons and large-radius dialogs curve inward past the 10% trim
/// (`min(12, len/10)`), so sides ≥ 16 px also evaluate a corner-trimmed
/// central span (`min(24, len/4)`); rounded window header/footer bars
/// curve at only one end of their vertical sides while meeting a sharp
/// T-junction divider at the other, so sides ≥ 20 px also evaluate the
/// two one-end-trimmed spans (`arc_margin = min(24, 2·len/5)`). Only a
/// nearly continuous straight span earns the 0.95-discounted score so
/// short interior dashes still cannot masquerade as full borders.
fn side_support(edges: &GrayImage, fixed: i32, start: i32, end: i32, vertical: bool) -> f32 {
    let limit = if vertical { edges.width } else { edges.height };
    if fixed <= 1 || fixed + 2 >= limit {
        return 0.85;
    }
    let len = end - start;
    let margin = (len / 10).min(12);
    let mut best = span_support(edges, fixed, limit, start + margin, end - margin, vertical);
    if len >= 16 {
        let corner_margin = (len / 4).min(24);
        if corner_margin > margin {
            let central_best = span_support(
                edges,
                fixed,
                limit,
                start + corner_margin,
                end - corner_margin,
                vertical,
            );
            if central_best >= 0.85 {
                best = best.max(central_best * 0.95);
            }
        }
        if len >= 20 {
            let arc_margin = (len * 2 / 5).max(corner_margin + 1).min(24);
            if arc_margin > corner_margin {
                let one_end_best = span_support(
                    edges,
                    fixed,
                    limit,
                    start + arc_margin,
                    end - margin,
                    vertical,
                )
                .max(span_support(
                    edges,
                    fixed,
                    limit,
                    start + margin,
                    end - arc_margin,
                    vertical,
                ));
                if one_end_best >= 0.88 {
                    best = best.max(one_end_best * 0.95);
                }
            }
        }
    }
    best
}

/// Support of all four sides: left, top, right, bottom.
pub(crate) fn border_sides(field: &EdgeField, rect: IntRect) -> [f32; 4] {
    [
        side_support(&field.vertical, rect.left, rect.top, rect.bottom, true),
        side_support(&field.horizontal, rect.top, rect.left, rect.right, false),
        side_support(&field.vertical, rect.right - 1, rect.top, rect.bottom, true),
        side_support(
            &field.horizontal,
            rect.bottom - 1,
            rect.left,
            rect.right,
            false,
        ),
    ]
}

/// Edge density inside the rect (2..3 px inset, ≤32×32 sample grid) — the
/// texture signal: text blocks and icon grids light up even when a 20 px
/// CJK line downscales to 7..11 analysis px on 2K/4K captures.
pub(crate) fn interior_density(edges: &GrayImage, rect: IntRect) -> f32 {
    if rect.width() <= 6 || rect.height() <= 6 {
        return 0.;
    }
    let inset_x = (rect.width() / 4).clamp(2, 3);
    let inset_y = (rect.height() / 4).clamp(2, 3);
    let (mut count, mut samples) = (0i32, 0i32);
    let y_step = (rect.height() / 32).max(1);
    let x_step = (rect.width() / 32).max(1);
    let mut y = rect.top + inset_y;
    while y < rect.bottom - inset_y {
        let mut x = rect.left + inset_x;
        while x < rect.right - inset_x {
            count += i32::from(edges.at(x, y) != 0);
            samples += 1;
            x += x_step;
        }
        y += y_step;
    }
    count as f32 / samples.max(1) as f32
}

/// Border support of the rect inset by 4 px: a solid border (panel)
/// keeps support; a cluster of inner edges (text) collapses.
pub(crate) fn inset_support(field: &EdgeField, rect: IntRect) -> f32 {
    if rect.width() < 12 || rect.height() < 12 {
        return 0.;
    }
    let inner = IntRect::new(rect.left + 4, rect.top + 4, rect.right - 4, rect.bottom - 4);
    let sides = border_sides(field, inner);
    (sides[0] + sides[1] + sides[2] + sides[3]) / 4.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_and_interior_metrics_distinguish_hollow_box_and_handle_tiny_rects() {
        let mut vertical = GrayImage::new(80, 80);
        let mut horizontal = GrayImage::new(80, 80);
        let mut combined = GrayImage::new(80, 80);
        let box_rect = IntRect::new(10, 10, 60, 50);

        for y in box_rect.top..box_rect.bottom {
            vertical.set(box_rect.left, y, 255);
            vertical.set(box_rect.right - 1, y, 255);
            combined.set(box_rect.left, y, 255);
            combined.set(box_rect.right - 1, y, 255);
        }
        for x in box_rect.left..box_rect.right {
            horizontal.set(x, box_rect.top, 255);
            horizontal.set(x, box_rect.bottom - 1, 255);
            combined.set(x, box_rect.top, 255);
            combined.set(x, box_rect.bottom - 1, 255);
        }

        let field = EdgeField {
            vertical,
            horizontal,
            combined,
            threshold: 16,
        };
        let sides = border_sides(&field, box_rect);
        assert!(
            sides.iter().all(|&s| s > 0.95),
            "expected crisp 4-side support: {sides:?}"
        );
        assert_eq!(interior_density(&field.combined, box_rect), 0.0);
        assert_eq!(inset_support(&field, box_rect), 0.0);

        // Tiny rects smaller than inset guards return 0 without panicking.
        let tiny = IntRect::new(10, 10, 15, 15);
        assert_eq!(interior_density(&field.combined, tiny), 0.0);
        assert_eq!(inset_support(&field, tiny), 0.0);
    }
}
