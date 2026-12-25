//! Infer borderless components from foreground runs. A run alone is
//! ambiguous (often just prose), so expose it only inside a recognized
//! group and only to wheel traversal.

use super::{IntRect, RegionCandidate, Sources};

impl IntRect {
    fn union(self, other: Self) -> Self {
        Self::new(
            self.left.min(other.left),
            self.top.min(other.top),
            self.right.max(other.right),
            self.bottom.max(other.bottom),
        )
    }

    fn padded(self, by: i32, bounds: Self) -> Self {
        Self::new(
            (self.left - by).max(0),
            (self.top - by).max(0),
            (self.right + by).min(bounds.right),
            (self.bottom + by).min(bounds.bottom),
        )
    }

    fn center_y(self) -> i32 {
        (self.top + self.bottom) / 2
    }

    fn same_row(self, other: Self) -> bool {
        (self.center_y() - other.center_y()).abs() <= 4.max(self.height().min(other.height()) / 3)
    }

    fn square(self) -> bool {
        (self.width() - self.height()).abs() * 4 <= self.height()
    }
}

/// Sort once so comparisons stay local even on a page of text.
fn nearby(runs: &[IntRect], top: i32, bottom: i32) -> impl Iterator<Item = IntRect> + '_ {
    let start = runs.partition_point(|r| r.top < top);
    runs[start..]
        .iter()
        .copied()
        .take_while(move |r| r.top <= bottom)
}

pub(super) fn add_groups(bounds: IntRect, mut runs: Vec<IntRect>, out: &mut Vec<RegionCandidate>) {
    runs.sort_unstable_by_key(|r| (r.top, r.left));
    let mut push = |parts: &[IntRect], padding| {
        let Some(content) = parts.iter().copied().reduce(IntRect::union) else {
            return;
        };
        let rect = content.padded(padding, bounds);
        out.push(RegionCandidate::new(rect, 0.89, Sources::GROUP));
        for &part in parts {
            out.push(RegionCandidate::new(part, 0.8, Sources::PART));
        }
    };
    for &icon in &runs {
        let h = icon.height();
        let w = icon.width();
        // Use the icon as the local scale. A centered caption below it
        // must be shorter than the image to avoid joining stacked peers.
        if h < 9 || !icon.square() {
            continue;
        }
        if let Some(title) = nearby(&runs, icon.bottom + 1, icon.bottom + h / 2).find(|t| {
            t.height() * 2 <= h && (t.left + t.right - icon.left - icon.right).abs() <= w / 2
        }) {
            push(&[icon, title], 3);
            continue;
        }
        let repeated = nearby(&runs, icon.top - 4 * h, icon.top + 4 * h).any(|b| {
            b.square()
                && (b.left - icon.left).abs() <= h / 8
                && (b.height() - h).abs() <= h / 8
                && (b.center_y() - icon.center_y()).abs() >= h
        });
        let neighbors = || {
            nearby(&runs, icon.top - h / 2, icon.bottom)
                .filter(|b| b.left >= icon.right && b.height() * 2 <= 3 * h)
        };
        // A repeated avatar column with two lines to its right. Restrict
        // the row's reach so the adjacent conversation pane stays separate.
        if repeated {
            let mut row = vec![icon];
            row.extend(neighbors().filter(|b| {
                b.left - icon.left < h * 6 && (b.center_y() - icon.center_y()).abs() * 2 <= h
            }));
            if row[1..].iter().filter(|b| b.left - icon.right < h).count() >= 2 {
                push(&row, 5);
                continue;
            }
        }
        // Flat toolbar buttons and sidebar entries, including a repeated
        // column of larger file icons next to single-line filenames.
        if let Some(label) = neighbors()
            .filter(|b| {
                b.left - icon.right < h
                    && b.height() * 2 >= h
                    && icon.same_row(*b)
                    && b.width() * 4 >= b.height() * 5
            })
            .min_by_key(|b| b.left)
        {
            push(&[icon, label], 3);
        }
    }
}

/// A frame that encloses a single group is its visible boundary. When
/// independent groups share a frame, each is a selectable unit. Resolve
/// this once, across the entire frame, so moving from a label onto its
/// outlined icon keeps the same hover target.
pub(super) fn resolve_groups(candidates: &mut [RegionCandidate]) {
    let groups: Vec<_> = candidates
        .iter()
        .filter(|c| c.sources == Sources::GROUP)
        .map(|c| c.rect)
        .collect();
    for group in &groups {
        let owner = candidates
            .iter()
            .filter(|c| c.sources.has(Sources::CONTOUR) && c.rect.contains_rect(*group))
            .min_by_key(|c| c.rect.area());
        let framed = owner.is_some_and(|frame| {
            !groups.iter().any(|other| {
                frame.rect.contains_rect(*other)
                    && !other.contains_rect(*group)
                    && !group.contains_rect(*other)
            })
        });
        for c in &mut *candidates {
            if group.contains_rect(c.rect)
                && (c.rect != *group || (framed && c.sources == Sources::GROUP))
            {
                c.sources = c.sources.union(Sources::PART);
            }
        }
    }
}
