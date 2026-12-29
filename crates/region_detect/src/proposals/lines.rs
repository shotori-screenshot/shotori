//! Pair straight runs and complete rounded corners across small gaps.
use super::Proposal;
use crate::{IntRect, Sources, edges::EdgeField, image::GrayImage};

/// A run of edge pixels along one scanline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Segment {
    fixed: i32,
    start: i32,
    end: i32,
}

/// Extract directional segments (gaps ≤ 3 px allowed, minimum span
/// `min_len` px), deduplicated and capped at `max_keep` per direction.
fn extract_segments(
    edges: &GrayImage,
    vertical: bool,
    min_len: i32,
    max_keep: usize,
) -> Vec<Segment> {
    let across = if vertical { edges.width } else { edges.height };
    let along = if vertical { edges.height } else { edges.width };
    let mut segments: Vec<Segment> = Vec::new();
    for fixed in 0..across {
        let mut start: i32 = -1;
        let mut last = 0;
        let mut active = 0i32;
        for position in 0..=along {
            let hit = position < along
                && (if vertical {
                    edges.at(fixed, position)
                } else {
                    edges.at(position, fixed)
                }) != 0;
            if hit {
                if start < 0 {
                    start = position;
                    active = 0;
                }
                last = position;
                active += 1;
            } else if start >= 0 && (position == along || position - last > 3) {
                let len = last + 1 - start;
                // Reject periodic dashed chains (e.g. downscaled monospace
                // glyph columns separated by 2..3 px line gaps, ~70% fill)
                // while still bridging isolated 1..3 px junction breaks.
                if len >= min_len && active * 100 >= len * 85 {
                    segments.push(Segment {
                        fixed,
                        start,
                        end: last + 1,
                    });
                }
                start = -1;
            }
        }
    }

    // Longest first; near-duplicates (parallel double edges of one
    // border) collapse to a single segment.
    segments.sort_by_key(|s| std::cmp::Reverse(s.end - s.start));
    let mut unique: Vec<Segment> = Vec::new();
    for line in segments {
        let duplicate = unique.iter().any(|other| {
            (line.fixed - other.fixed).abs() <= 2
                && (line.start - other.start).abs() <= 5
                && (line.end - other.end).abs() <= 5
        });
        if !duplicate {
            unique.push(line);
            if unique.len() >= max_keep {
                break;
            }
        }
    }
    unique
}

fn long_segments(edges: &GrayImage, vertical: bool) -> Vec<Segment> {
    extract_segments(edges, vertical, 25, 192)
}

/// Alignment tolerance for a pair, proportional to the shorter segment
/// (12%), clamped to [4, 16] px.
fn pair_tolerance(a: Segment, b: Segment) -> i32 {
    ((a.end - a.start).min(b.end - b.start) / 12).clamp(4, 16)
}

/// Pair two long parallel segments of similar extent into a rect.
/// Windows and panels whose border is only partially detected (rounded
/// corners, shadows) still produce two solid long sides.
pub(crate) fn line_proposals(field: &EdgeField) -> Vec<Proposal> {
    let mut proposals = Vec::new();
    for vertical in [true, false] {
        let edges = if vertical {
            &field.vertical
        } else {
            &field.horizontal
        };
        let mut segments = long_segments(edges, vertical);
        segments.sort_by_key(|s| s.fixed);
        for index in 0..segments.len() {
            let first = segments[index];
            let aligned: Vec<Segment> = segments[index + 1..]
                .iter()
                .copied()
                .filter(|second| {
                    let tolerance = pair_tolerance(first, *second);
                    (first.fixed - second.fixed).abs() >= 8
                        && (first.start - second.start).abs() <= tolerance
                        && (first.end - second.end).abs() <= tolerance
                })
                .collect();
            if aligned.is_empty() {
                continue;
            }
            // A few pairs only: the nearest partners plus the farthest —
            // exhaustive pairing was measured as noise, not coverage.
            let mut pairs: Vec<Segment> = aligned.iter().copied().take(2).collect();
            if let Some(&last) = aligned.last()
                && !pairs.contains(&last)
            {
                pairs.push(last);
            }
            for second in pairs {
                let tolerance = pair_tolerance(first, second);
                if (first.fixed - second.fixed).abs() < 8
                    || (first.start - second.start).abs() > tolerance
                    || (first.end - second.end).abs() > tolerance
                {
                    continue;
                }
                let lo = first.fixed.min(second.fixed);
                let hi = first.fixed.max(second.fixed) + 1;
                let start = first.start.min(second.start);
                let end = first.end.max(second.end);
                proposals.push(Proposal {
                    rect: if vertical {
                        IntRect::new(lo, start, hi, end)
                    } else {
                        IntRect::new(start, lo, end, hi)
                    },
                    source: Sources::LINES,
                });
            }
        }
    }
    proposals
}

/// Complete four-sided rounded boxes from orthogonal segment pairs.
///
/// Hollow rounded-corner cards, inputs, and dialogs on same-color
/// backgrounds leave ~6..28 px open corner gaps where antialiased
/// quarter-circle arcs fall below directional thresholds: 1 px closing
/// cannot bridge them, background components leak through the open
/// corners, and 2-line pairing (`line_proposals`) clips `r` pixels off
/// the perpendicular ends so `border_sides` misses the horizontal or
/// vertical borders completely. Witnessing all four straight sides
/// within a plausible corner-radius gap recovers the full bounding rect
/// and qualifies as a `CONTOUR` candidate rather than a 2-line guess.
pub(crate) fn quad_proposals(field: &EdgeField) -> Vec<Proposal> {
    const MIN_SEG_LEN: i32 = 12;
    const MAX_SEGS_PER_AXIS: usize = 256;
    const MAX_CORNER_GAP: i32 = 30;
    const CORNER_OVERSHOOT: i32 = 3;
    const MAX_PER_LEFT_SEG: usize = 8;
    const MAX_QUADS: usize = 512;

    let mut v_segs = extract_segments(&field.vertical, true, MIN_SEG_LEN, MAX_SEGS_PER_AXIS);
    let mut h_segs = extract_segments(&field.horizontal, false, MIN_SEG_LEN, MAX_SEGS_PER_AXIS);
    v_segs.sort_by_key(|s| s.fixed);
    h_segs.sort_by_key(|s| s.fixed);

    let mut scored: Vec<(i32, Proposal)> = Vec::new();
    let mut per_left: Vec<(i32, Proposal)> = Vec::new();
    let mut top_matches: Vec<(i32, Segment)> = Vec::new();
    let mut bot_matches: Vec<(i32, Segment)> = Vec::new();

    for i in 0..v_segs.len() {
        let left_seg = v_segs[i];
        per_left.clear();
        for right_seg in v_segs[i + 1..].iter().copied() {
            let left = left_seg.fixed;
            let right = right_seg.fixed + 1;
            let width = right - left;
            if width < 12 {
                continue;
            }

            let top_min = (left_seg.start - MAX_CORNER_GAP).max(right_seg.start - MAX_CORNER_GAP);
            let top_max =
                (left_seg.start + CORNER_OVERSHOOT).min(right_seg.start + CORNER_OVERSHOOT);
            if top_min > top_max {
                continue;
            }
            let bot_min =
                (left_seg.end - CORNER_OVERSHOOT - 1).max(right_seg.end - CORNER_OVERSHOOT - 1);
            let bot_max =
                (left_seg.end + MAX_CORNER_GAP - 1).min(right_seg.end + MAX_CORNER_GAP - 1);
            if bot_min > bot_max {
                continue;
            }

            let top_lo = h_segs.partition_point(|s| s.fixed < top_min);
            let top_hi = h_segs.partition_point(|s| s.fixed <= top_max);
            top_matches.clear();
            for &seg in &h_segs[top_lo..top_hi] {
                let tl_x = seg.start - left;
                let tr_x = right - seg.end;
                if (-CORNER_OVERSHOOT..=MAX_CORNER_GAP).contains(&tl_x)
                    && (-CORNER_OVERSHOOT..=MAX_CORNER_GAP).contains(&tr_x)
                {
                    let tl_y = left_seg.start - seg.fixed;
                    let tr_y = right_seg.start - seg.fixed;
                    let err = (tl_x - tl_y).abs() + (tr_x - tr_y).abs();
                    top_matches.push((err, seg));
                }
            }
            if top_matches.is_empty() {
                continue;
            }
            top_matches.sort_by_key(|(err, _)| *err);
            top_matches.truncate(2);

            let bot_lo = h_segs.partition_point(|s| s.fixed < bot_min);
            let bot_hi = h_segs.partition_point(|s| s.fixed <= bot_max);
            bot_matches.clear();
            for &seg in &h_segs[bot_lo..bot_hi] {
                let bl_x = seg.start - left;
                let br_x = right - seg.end;
                if (-CORNER_OVERSHOOT..=MAX_CORNER_GAP).contains(&bl_x)
                    && (-CORNER_OVERSHOOT..=MAX_CORNER_GAP).contains(&br_x)
                {
                    let bottom = seg.fixed + 1;
                    let bl_y = bottom - left_seg.end;
                    let br_y = bottom - right_seg.end;
                    let err = (bl_x - bl_y).abs() + (br_x - br_y).abs();
                    bot_matches.push((err, seg));
                }
            }
            if bot_matches.is_empty() {
                continue;
            }
            bot_matches.sort_by_key(|(err, _)| *err);
            bot_matches.truncate(2);

            for &(_, top_seg) in &top_matches {
                let top = top_seg.fixed;
                for &(_, bot_seg) in &bot_matches {
                    let bottom = bot_seg.fixed + 1;
                    let height = bottom - top;
                    if height < 12 {
                        continue;
                    }
                    let r_max = (width.min(height) / 2 + 1).clamp(4, MAX_CORNER_GAP);
                    let in_gap = |gap: i32| (-CORNER_OVERSHOOT..=r_max).contains(&gap);
                    let tl_x = top_seg.start - left;
                    let tr_x = right - top_seg.end;
                    let bl_x = bot_seg.start - left;
                    let br_x = right - bot_seg.end;
                    let tl_y = left_seg.start - top;
                    let bl_y = bottom - left_seg.end;
                    let tr_y = right_seg.start - top;
                    let br_y = bottom - right_seg.end;
                    if !(in_gap(tl_x)
                        && in_gap(tr_x)
                        && in_gap(bl_x)
                        && in_gap(br_x)
                        && in_gap(tl_y)
                        && in_gap(bl_y)
                        && in_gap(tr_y)
                        && in_gap(br_y))
                    {
                        continue;
                    }
                    // Each corner's horizontal and vertical gaps come from the
                    // same arc, so reject asymmetric accidental crossings where
                    // one segment touches the wall and the other stops far away.
                    let corner_balanced = |gx: i32, gy: i32| (gx.max(0) - gy.max(0)).abs() <= 14;
                    if !(corner_balanced(tl_x, tl_y)
                        && corner_balanced(tr_x, tr_y)
                        && corner_balanced(bl_x, bl_y)
                        && corner_balanced(br_x, br_y))
                    {
                        continue;
                    }
                    // Rank by corner symmetry (not raw gap size, which would
                    // starve r=16..24 rounded dialogs behind sharp grid cells
                    // that contours already cover).
                    let asymmetry = (tl_x - tl_y).abs()
                        + (tr_x - tr_y).abs()
                        + (bl_x - bl_y).abs()
                        + (br_x - br_y).abs()
                        + (tl_x - tr_x).abs()
                        + (bl_x - br_x).abs();
                    per_left.push((
                        asymmetry,
                        Proposal {
                            rect: IntRect::new(left, top, right, bottom),
                            source: Sources::CONTOUR,
                        },
                    ));
                }
            }
        }
        per_left.sort_by_key(|(asymmetry, _)| *asymmetry);
        per_left.truncate(MAX_PER_LEFT_SEG);
        scored.extend_from_slice(&per_left);
    }

    scored.sort_by_key(|(asymmetry, _)| *asymmetry);
    let mut proposals: Vec<Proposal> = Vec::with_capacity(scored.len().min(MAX_QUADS));
    for (_, proposal) in scored {
        let duplicate = proposals.iter().any(|existing| {
            (existing.rect.left - proposal.rect.left).abs() <= 2
                && (existing.rect.top - proposal.rect.top).abs() <= 2
                && (existing.rect.right - proposal.rect.right).abs() <= 2
                && (existing.rect.bottom - proposal.rect.bottom).abs() <= 2
        });
        if !duplicate {
            proposals.push(proposal);
            if proposals.len() >= MAX_QUADS {
                break;
            }
        }
    }
    proposals
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_segments_bridges_small_gaps_rejects_dashes_and_deduplicates() {
        let mut edges = GrayImage::new(80, 40);

        // Row y=10: solid 30px segment with one 2px gap (28/30 = 93% active -> kept).
        for x in 10..40 {
            if x != 24 && x != 25 {
                edges.set(x, 10, 255);
            }
        }
        // Row y=11: slightly shorter parallel duplicate within fixed±2, start/end±5 -> collapsed.
        for x in 12..38 {
            edges.set(x, 11, 255);
        }
        // Row y=25: periodic dashed chain (2px on, 2px off -> 50% active < 85% -> rejected).
        for x in 10..50 {
            if (x - 10) % 4 < 2 {
                edges.set(x, 25, 255);
            }
        }
        // Row y=32: shorter than min_len=20 -> rejected.
        for x in 10..22 {
            edges.set(x, 32, 255);
        }

        let segs = extract_segments(&edges, false, 20, 16);
        assert_eq!(
            segs,
            vec![Segment {
                fixed: 10,
                start: 10,
                end: 40,
            }]
        );
    }

    #[test]
    fn extract_segments_respects_max_keep_and_vertical_axis() {
        let mut edges = GrayImage::new(40, 60);
        for (x, len) in [(5, 30), (15, 45), (25, 20)] {
            for y in 5..(5 + len) {
                edges.set(x, y, 255);
            }
        }
        // Sorted longest first and capped at max_keep=2.
        let segs = extract_segments(&edges, true, 15, 2);
        assert_eq!(
            segs,
            vec![
                Segment {
                    fixed: 15,
                    start: 5,
                    end: 50,
                },
                Segment {
                    fixed: 5,
                    start: 5,
                    end: 35,
                },
            ]
        );
    }
}
