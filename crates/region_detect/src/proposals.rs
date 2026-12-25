//! Candidate generation and scoring: proposal sources (closed contours,
//! connected components, edge-bounded background, paired long lines,
//! orthogonal rounded-box completion, and divider/boundary split-pane
//! cells), four-side border-support scoring with texture penalties, and
//! original-resolution side refinement that undoes downscale blur
//! without snapping to shadows.

use super::edges::{EdgeField, connected_components, contour_rects};
use super::image::{GrayImage, RgbaView, color_difference};
use super::{IntRect, RegionCandidate, Sources};
// ── Proposals ────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
pub(super) struct Proposal {
    pub(super) rect: IntRect,
    pub(super) source: Sources,
}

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

/// Proposals from closed contour bounding boxes.
pub(super) fn contour_proposals(edges: &GrayImage) -> Vec<Proposal> {
    contour_rects(edges)
        .into_iter()
        .map(|rect| Proposal {
            rect,
            source: Sources::CONTOUR,
        })
        .collect()
}

/// Proposals from connected components — foreground blobs (controls
/// with solid fills) and, in background mode, the panels delimited by
/// edges: the edge-bounded background regions reveal panel/splitter
/// layouts that no single contour covers.
pub(super) fn component_proposals(image: &GrayImage, background: bool) -> Vec<Proposal> {
    connected_components(image, !background)
        .into_iter()
        .skip(1)
        .filter(|item| item.pixels >= 24)
        .filter_map(|item| {
            let rect = IntRect::new(item.left, item.top, item.right, item.bottom);
            // A background region only counts when it is nearly filled:
            // an L-shaped leftover around overlapping windows is not a
            // selectable panel.
            if background && f64::from(item.pixels) / (rect.area().max(1) as f64) < 0.72 {
                return None;
            }
            Some(Proposal {
                rect,
                source: if background {
                    Sources::BACKGROUND
                } else {
                    Sources::COMPONENT
                },
            })
        })
        .collect()
}

/// Pair two long parallel segments of similar extent into a rect.
/// Windows and panels whose border is only partially detected (rounded
/// corners, shadows) still produce two solid long sides.
pub(super) fn line_proposals(field: &EdgeField) -> Vec<Proposal> {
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
pub(super) fn quad_proposals(field: &EdgeField) -> Vec<Proposal> {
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

/// A divider or capture-boundary rail along one axis. Merging collinear
/// segments within a 3 px normal band bridges T-junction crossings and
/// 1 px NMS polarity shifts (e.g. a top bar whose bottom edge borders a
/// dark pane on the left and a light pane on the right) without drifting
/// across rows.
#[derive(Clone, Copy)]
struct Rail {
    fixed: i32,
    min_fixed: i32,
    max_fixed: i32,
    start: i32,
    end: i32,
    active: i32,
    weight: i64,
    weighted_fixed: i64,
}

fn extract_rails(edges: &GrayImage, vertical: bool) -> Vec<Rail> {
    const MIN_SEG_LEN: i32 = 20;
    const MAX_RUN_GAP: i32 = 1;
    const MIN_RUN_FILL_PCT: i32 = 88;
    const MIN_MERGED_FILL_PCT: i32 = 90;
    const MAX_INTERIOR_RAILS: usize = 80;
    const MAX_BAND_SPAN: i32 = 2;
    const MERGE_GAP: i32 = 4;

    let across = if vertical { edges.width } else { edges.height };
    let along = if vertical { edges.height } else { edges.width };

    // Extract solid directional runs (`gap <= 1`, fill >= 88%) rather than
    // reusing `extract_segments`'s 3 px gap tolerance: in monospace code and
    // terminal panes, 2..3 px inter-glyph and inter-line spacing would
    // otherwise chain thousands of text rows/columns into fake rails and
    // crowd real splitters out of the rail budget.
    let mut rails: Vec<Rail> = Vec::new();
    for fixed in 4..(across - 3) {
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
            } else if start >= 0 && (position == along || position - last > MAX_RUN_GAP) {
                let len = last + 1 - start;
                if len >= MIN_SEG_LEN && active * 100 >= len * MIN_RUN_FILL_PCT {
                    let weight = i64::from(len);
                    rails.push(Rail {
                        fixed,
                        min_fixed: fixed,
                        max_fixed: fixed,
                        start,
                        end: last + 1,
                        active,
                        weight,
                        weighted_fixed: weight * i64::from(fixed),
                    });
                }
                start = -1;
            }
        }
    }

    loop {
        let mut merged_any = false;
        let mut i = 0;
        while i < rails.len() {
            let mut j = i + 1;
            while j < rails.len() {
                let (a, b) = (rails[i], rails[j]);
                let band = a.max_fixed.max(b.max_fixed) - a.min_fixed.min(b.min_fixed);
                let touches = a.start <= b.end + MERGE_GAP && b.start <= a.end + MERGE_GAP;
                if band <= MAX_BAND_SPAN && touches {
                    let start = a.start.min(b.start);
                    let end = a.end.max(b.end);
                    // Overlap double-counts at most `MERGE_GAP` pixels; clamp
                    // to the merged span so density stays meaningful.
                    let active = (a.active + b.active).min(end - start);
                    if active * 100 >= (end - start).max(1) * MIN_MERGED_FILL_PCT {
                        let weight = a.weight + b.weight;
                        let weighted_fixed = a.weighted_fixed + b.weighted_fixed;
                        rails[i] = Rail {
                            fixed: ((weighted_fixed + weight / 2) / weight.max(1)) as i32,
                            min_fixed: a.min_fixed.min(b.min_fixed),
                            max_fixed: a.max_fixed.max(b.max_fixed),
                            start,
                            end,
                            active,
                            weight,
                            weighted_fixed,
                        };
                        rails.swap_remove(j);
                        merged_any = true;
                        continue;
                    }
                }
                j += 1;
            }
            i += 1;
        }
        if !merged_any {
            break;
        }
    }

    rails.sort_by_key(|r| std::cmp::Reverse(r.end - r.start));
    let mut kept: Vec<Rail> = Vec::with_capacity(rails.len().min(MAX_INTERIOR_RAILS) + 2);
    for rail in rails {
        let duplicate = kept.iter().any(|other| {
            (rail.fixed - other.fixed).abs() <= 2
                && (rail.start - other.start).abs() <= 6
                && (rail.end - other.end).abs() <= 6
        });
        if !duplicate {
            kept.push(rail);
            if kept.len() >= MAX_INTERIOR_RAILS {
                break;
            }
        }
    }

    // Model the capture edges as full-span rails so screen-flush bars,
    // sidebars, and tiled panes complete 4-rail cells alongside interior
    // splitters.
    for boundary in [0, across] {
        kept.push(Rail {
            fixed: boundary,
            min_fixed: boundary,
            max_fixed: boundary,
            start: 0,
            end: along,
            active: along,
            weight: i64::from(along),
            weighted_fixed: i64::from(along) * i64::from(boundary),
        });
    }
    kept.sort_by_key(|r| r.fixed);
    kept
}

/// Nominate screen-flush bars, sidebars, and T-junction split panes by
/// pairing capture-boundary rails (`x = 0`, `x = width`, `y = 0`,
/// `y = height`) and outer window border rails with continuous interior
/// divider rails.
///
/// Unlike [`quad_proposals`] (which rejects T-junctions where a shared
/// toolbar or sidebar rail overshoots a corner) and [`component_proposals`]
/// on `background` (which drops panes once text/code pushes empty fill
/// below 72%), a split cell permits rails to overshoot its corners while
/// requiring each corner to be either a tight T/L-junction (`<= JUNCTION_SLACK`
/// px) or a balanced outer rounded L-corner (neither rail is a synthetic
/// capture boundary, neither overshoots, and both endpoints stop within
/// `r_max` px with `|gx - gy| <= 8`) — so rounded-window header bars,
/// sidebars, split editors, and footers are nominated while isolated
/// floating lines in open space cannot pair with distant screen edges.
pub(super) fn split_pane_proposals(field: &EdgeField) -> Vec<Proposal> {
    const MIN_CELL_DIM: i32 = 8;
    const MAX_JUNCTION_SLACK: i32 = 4;
    const MAX_SPLIT_PROPOSALS: usize = 256;

    let width = field.vertical.width;
    let height = field.vertical.height;
    if width < MIN_CELL_DIM * 2 || height < MIN_CELL_DIM * 2 {
        return Vec::new();
    }

    let h_rails = extract_rails(&field.horizontal, false);
    let v_rails = extract_rails(&field.vertical, true);

    let mut scored: Vec<((i32, i32), Proposal)> = Vec::new();
    let mut valid_v: Vec<Rail> = Vec::new();

    for i in 0..h_rails.len() {
        let h_top = h_rails[i];
        for (j, &h_bot) in h_rails.iter().enumerate().skip(i + 1) {
            let top = h_top.fixed;
            let bottom = h_bot.fixed;
            let cell_h = bottom - top;
            if cell_h < MIN_CELL_DIM {
                continue;
            }
            // Scale junction slack with the cell's span (`<= 4 px`, `<= 3 px`
            // on a 30 px bar) so 1..2 px T-junction NMS gaps connect while
            // inset decorative bar ticks (`5 px` padding) do not slice a bar.
            let v_slack = (cell_h / 10).clamp(2, MAX_JUNCTION_SLACK);
            let r_bound = (cell_h / 2 + 1).clamp(v_slack, 24);
            let top_bound = top == 0 || top == height;
            let bot_bound = bottom == 0 || bottom == height;
            let ov_start = h_top.start.max(h_bot.start);
            let ov_end = h_top.end.min(h_bot.end);
            if ov_end - ov_start < MIN_CELL_DIM {
                continue;
            }

            valid_v.clear();
            for &v in &v_rails {
                let v_bound = v.fixed == 0 || v.fixed == width;
                let top_outer = !top_bound
                    && !v_bound
                    && (h_top.start - v.fixed >= -3 || v.fixed - h_top.end >= -3);
                let bot_outer = !bot_bound
                    && !v_bound
                    && (h_bot.start - v.fixed >= -3 || v.fixed - h_bot.end >= -3);
                let top_v_slack = if top_outer { r_bound } else { v_slack };
                let bot_v_slack = if bot_outer { r_bound } else { v_slack };
                let top_h_slack = if top_outer {
                    r_bound
                } else {
                    MAX_JUNCTION_SLACK
                };
                let bot_h_slack = if bot_outer {
                    r_bound
                } else {
                    MAX_JUNCTION_SLACK
                };
                if v.start <= top + top_v_slack
                    && v.end >= bottom - bot_v_slack
                    && v.fixed >= (h_top.start - top_h_slack).max(h_bot.start - bot_h_slack)
                    && v.fixed <= (h_top.end + top_h_slack).min(h_bot.end + bot_h_slack)
                {
                    valid_v.push(v);
                }
            }
            if valid_v.len() < 2 {
                continue;
            }

            let last_idx = valid_v.len() - 1;
            for k in 0..last_idx {
                let v_left = valid_v[k];
                let mut partners = [k + 1, (k + 2).min(last_idx), last_idx];
                partners.sort_unstable();
                let mut prev_m = k;
                for m in partners {
                    if m <= prev_m {
                        continue;
                    }
                    prev_m = m;
                    let v_right = valid_v[m];
                    let left = v_left.fixed;
                    let right = v_right.fixed;
                    let cell_w = right - left;
                    if cell_w < MIN_CELL_DIM {
                        continue;
                    }
                    if left == 0 && top == 0 && right == width && bottom == height {
                        continue;
                    }
                    let h_slack = (cell_w / 10).clamp(2, MAX_JUNCTION_SLACK);
                    let r_max = (cell_w.min(cell_h) / 2 + 1).clamp(4, 24);
                    let left_bound = left == 0 || left == width;
                    let right_bound = right == 0 || right == width;
                    let corner_slack = |gx: i32, gy: i32, h_bound: bool, v_bound: bool| {
                        if gx <= h_slack && gy <= v_slack {
                            Some(gx.max(0) + gy.max(0))
                        } else if !h_bound
                            && !v_bound
                            && gx >= -3
                            && gy >= -3
                            && gx <= r_max
                            && gy <= r_max
                            && (gx.max(0) - gy.max(0)).abs() <= 8
                        {
                            Some(gx.max(0) + gy.max(0) + (gx.max(0) - gy.max(0)).abs())
                        } else {
                            None
                        }
                    };
                    let Some(tl) = corner_slack(
                        h_top.start - left,
                        v_left.start - top,
                        top_bound,
                        left_bound,
                    ) else {
                        continue;
                    };
                    let Some(tr) = corner_slack(
                        right - h_top.end,
                        v_right.start - top,
                        top_bound,
                        right_bound,
                    ) else {
                        continue;
                    };
                    let Some(bl) = corner_slack(
                        h_bot.start - left,
                        bottom - v_left.end,
                        bot_bound,
                        left_bound,
                    ) else {
                        continue;
                    };
                    let Some(br) = corner_slack(
                        right - h_bot.end,
                        bottom - v_right.end,
                        bot_bound,
                        right_bound,
                    ) else {
                        continue;
                    };

                    let v_splits = (m - k - 1) as i32;
                    let h_splits = h_rails[i + 1..j]
                        .iter()
                        .filter(|h_mid| {
                            h_mid.fixed - top >= MIN_CELL_DIM
                                && bottom - h_mid.fixed >= MIN_CELL_DIM
                                && h_mid.start <= left + h_slack
                                && h_mid.end >= right - h_slack
                        })
                        .count() as i32;
                    let slack_err = tl + tr + bl + br;

                    scored.push((
                        ((v_splits + h_splits).min(3), slack_err),
                        Proposal {
                            rect: IntRect::new(left, top, right, bottom),
                            source: Sources::SPLIT,
                        },
                    ));
                }
            }
        }
    }

    scored.sort_by_key(|(rank_key, _)| *rank_key);
    let mut proposals: Vec<Proposal> = Vec::with_capacity(scored.len().min(MAX_SPLIT_PROPOSALS));
    for (_, proposal) in scored {
        let duplicate = proposals.iter().any(|existing| {
            (existing.rect.left - proposal.rect.left).abs() <= 2
                && (existing.rect.top - proposal.rect.top).abs() <= 2
                && (existing.rect.right - proposal.rect.right).abs() <= 2
                && (existing.rect.bottom - proposal.rect.bottom).abs() <= 2
        });
        if !duplicate {
            proposals.push(proposal);
            if proposals.len() >= MAX_SPLIT_PROPOSALS {
                break;
            }
        }
    }
    proposals
}

/// Alignment tolerance for a pair, proportional to the shorter segment
/// (12%), clamped to [4, 16] px.
fn pair_tolerance(a: Segment, b: Segment) -> i32 {
    ((a.end - a.start).min(b.end - b.start) / 12).clamp(4, 16)
}

// ── Scoring ──────────────────────────────────────────────────────────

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
pub(super) fn border_sides(field: &EdgeField, rect: IntRect) -> [f32; 4] {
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
pub(super) fn interior_density(edges: &GrayImage, rect: IntRect) -> f32 {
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
pub(super) fn inset_support(field: &EdgeField, rect: IntRect) -> f32 {
    if rect.width() < 12 || rect.height() < 12 {
        return 0.;
    }
    let inner = IntRect::new(rect.left + 4, rect.top + 4, rect.right - 4, rect.bottom - 4);
    let sides = border_sides(field, inner);
    (sides[0] + sides[1] + sides[2] + sides[3]) / 4.
}

/// Analysis-px rect → original-resolution px. Rounding is `(v·to +
/// from/2)/from` so edges land on the pixel they came from.
pub(super) fn scale_rect(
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

#[allow(clippy::too_many_arguments)]
fn refine_side_span(
    view: &RgbaView<'_>,
    original: i32,
    min_pos: i32,
    max_pos: i32,
    start: i32,
    end: i32,
    vertical: bool,
    threshold: u8,
    min_coverage: f32,
) -> Option<(i32, f32)> {
    let limit = if vertical { view.width } else { view.height };
    let along_limit = if vertical { view.height } else { view.width };
    let start = start.max(0);
    let end = end.min(along_limit);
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
    for position in min_pos.max(1)..=max_pos.min(limit - 1) {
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

/// Refine ONE side on the original image: search `[min_pos, max_pos]` around
/// the downscaled estimate for the position with the best coverage of
/// color-difference boundaries, contrast headroom, and normal sharpness,
/// comparing a corner-trimmed span (`min(24, len/4)`) so rounded-corner
/// borders do not lose to a straighter outer shadow blur.
#[allow(clippy::too_many_arguments)]
fn refine_side(
    view: &RgbaView<'_>,
    original: i32,
    min_pos: i32,
    max_pos: i32,
    start: i32,
    end: i32,
    vertical: bool,
    threshold: u8,
) -> i32 {
    let limit = if vertical { view.width } else { view.height };
    if original <= 1 || original >= limit - 1 {
        return original;
    }
    let len = end - start;
    let margin = (len / 10).clamp(1, 24);
    let standard = refine_side_span(
        view,
        original,
        min_pos,
        max_pos,
        start + margin,
        end - margin,
        vertical,
        threshold,
        0.55,
    );
    if len >= 16 {
        let corner_margin = (len / 4).min(24);
        if corner_margin > margin
            && let Some((central_pos, central_score)) = refine_side_span(
                view,
                original,
                min_pos,
                max_pos,
                start + corner_margin,
                end - corner_margin,
                vertical,
                threshold,
                0.80,
            )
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
pub(super) fn refine_rect(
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
        rect.left - radius,
        rect.left + inward_x,
        rect.top,
        rect.bottom,
        true,
        threshold,
    );
    let right = refine_side(
        view,
        rect.right,
        rect.right - inward_x,
        rect.right + radius,
        rect.top,
        rect.bottom,
        true,
        threshold,
    );
    let top = refine_side(
        view,
        rect.top,
        rect.top - radius,
        rect.top + inward_y,
        left,
        right,
        false,
        threshold,
    );
    let bottom = refine_side(
        view,
        rect.bottom,
        rect.bottom - inward_y,
        rect.bottom + radius,
        left,
        right,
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
pub(super) fn is_valid_compact_control(view: &RgbaView<'_>, rect: IntRect, threshold: u8) -> bool {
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

/// Two rects are the same candidate when all four edges sit within
/// `tolerance` AND areas are within 20% of each other — equal edges
/// with wildly different areas are a nested rect, not a duplicate.
pub(super) fn nearly_same_rect(a: IntRect, b: IntRect, tolerance: i32) -> bool {
    let (area_a, area_b) = (a.area(), b.area());
    (a.left - b.left).abs() <= tolerance
        && (a.top - b.top).abs() <= tolerance
        && (a.right - b.right).abs() <= tolerance
        && (a.bottom - b.bottom).abs() <= tolerance
        && f64::from(area_a.min(area_b) as u32) / f64::from(area_a.max(area_b).max(1) as u32) > 0.8
}

/// Merge `candidate` into the list: on a near-duplicate keep the
/// higher-quality RECT but union the sources (multi-source = more
/// trustworthy).
pub(super) fn merge_candidate(
    candidates: &mut Vec<RegionCandidate>,
    candidate: RegionCandidate,
    tolerance: i32,
) {
    for existing in candidates.iter_mut() {
        if !nearly_same_rect(existing.rect, candidate.rect, tolerance) {
            continue;
        }
        let sources = existing.sources.union(candidate.sources);
        let z_rank = existing.z_rank.max(candidate.z_rank);
        if candidate.quality > existing.quality {
            *existing = candidate;
        }
        existing.sources = sources;
        existing.z_rank = z_rank;
        return;
    }
    candidates.push(candidate);
}

#[cfg(test)]
mod tests {
    use super::super::edges::EdgeField;
    use super::super::image::{GrayImage, RgbaView};
    use super::super::{IntRect, RegionCandidate, Sources};
    use super::{
        Segment, border_sides, extract_segments, inset_support, interior_density, merge_candidate,
        nearly_same_rect, refine_rect, scale_rect,
    };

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
    fn merge_candidate_unions_sources_for_near_duplicates_but_keeps_nested_rects() {
        let outer = IntRect::new(10, 10, 110, 110);
        let shifted = IntRect::new(12, 11, 111, 109);
        let nested = IntRect::new(10, 10, 60, 110); // 50% area -> NOT a duplicate

        assert!(nearly_same_rect(outer, shifted, 3));
        assert!(!nearly_same_rect(outer, nested, 3));

        let mut list = vec![RegionCandidate {
            rect: outer,
            quality: 0.6,
            sources: Sources::CONTOUR,
            z_rank: (false, 0),
        }];
        merge_candidate(
            &mut list,
            RegionCandidate {
                rect: shifted,
                quality: 0.9,
                sources: Sources::LINES,
                z_rank: (false, 0),
            },
            3,
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].rect, shifted);
        assert_eq!(list[0].quality, 0.9);
        assert!(list[0].sources.has(Sources::CONTOUR));
        assert!(list[0].sources.has(Sources::LINES));

        merge_candidate(
            &mut list,
            RegionCandidate {
                rect: nested,
                quality: 0.8,
                sources: Sources::SPLIT,
                z_rank: (false, 0),
            },
            3,
        );
        assert_eq!(list.len(), 2);
    }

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
