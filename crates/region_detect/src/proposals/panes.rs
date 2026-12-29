//! Complete split panes between dividers and capture boundaries.
use super::Proposal;
use crate::{IntRect, Sources, edges::EdgeField, image::GrayImage};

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
/// Unlike [`super::quad_proposals`] (which rejects T-junctions where a shared
/// toolbar or sidebar rail overshoots a corner) and [`super::component_proposals`]
/// on `background` (which drops panes once text/code pushes empty fill
/// below 72%), a split cell permits rails to overshoot its corners while
/// requiring each corner to be either a tight T/L-junction (`<= JUNCTION_SLACK`
/// px) or a balanced outer rounded L-corner (neither rail is a synthetic
/// capture boundary, neither overshoots, and both endpoints stop within
/// `r_max` px with `|gx - gy| <= 8`) — so rounded-window header bars,
/// sidebars, split editors, and footers are nominated while isolated
/// floating lines in open space cannot pair with distant screen edges.
pub(crate) fn split_pane_proposals(field: &EdgeField) -> Vec<Proposal> {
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
