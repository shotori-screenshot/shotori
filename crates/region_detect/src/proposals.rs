//! Candidate generation and scoring: proposal sources (closed contours,
//! connected components, edge-bounded background, paired long lines,
//! orthogonal rounded-box completion, and divider/boundary split-pane
//! cells), four-side border-support scoring with texture penalties, and
//! original-resolution side refinement that undoes downscale blur
//! without snapping to shadows.

mod lines;
mod panes;
mod refine;
mod support;

pub(super) use lines::{line_proposals, quad_proposals};
pub(super) use panes::split_pane_proposals;
pub(super) use refine::{is_valid_compact_control, refine_rect, scale_rect};
pub(super) use support::{border_sides, inset_support, interior_density};

use super::edges::{connected_components, contour_rects};
use super::image::GrayImage;
use super::{IntRect, RegionCandidate, Sources};
// ── Proposals ────────────────────────────────────────────────────────

#[derive(Clone, Copy)]
pub(super) struct Proposal {
    pub(super) rect: IntRect,
    pub(super) source: Sources,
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
    use super::*;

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
}
