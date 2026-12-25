//! Native-pixel outlines and foreground runs. Two contrast levels separate
//! faint frames from stronger ones that would otherwise fuse with shadows.
//! The third mask joins glyphs into runs for the layout pass.

use super::{IntRect, RegionCandidate, Sources, image::RgbaView, proposals::refine_rect};

const FAINT: u8 = 1;
const STRONG: u8 = 2;
const INK: u8 = 4;

// Bound scratch space and contour work independently of output size. Beyond
// this budget the caller uses the resolution-limited directional detector.
const MAX_PIXELS: usize = 4096 * 4096;
const MAX_OUTLINES: usize = 16384;

/// One zero sentinel on each side lets a boundary walk inspect diagonals
/// even at a capture edge. The outermost real pixels close clipped panels.
struct Masks {
    stride: usize,
    data: Vec<u8>,
}

impl Masks {
    fn build(view: RgbaView<'_>) -> Self {
        let (w, h) = (view.width as usize, view.height as usize);
        let stride = w + 2;
        let mut data = vec![0; stride * (h + 2)];
        // Keep hue boundaries even if the two fills have the same luma.
        // Reduce the 3x3 range along each axis separately to keep the
        // innermost loop contiguous. Ignore alpha throughout.
        let stride_rgba = 4 * w;
        let mut changes = vec![0u8; stride_rgba];
        let rows = view.data;
        for y in 1..h - 1 {
            let (top, rest) = rows[(y - 1) * stride_rgba..].split_at(stride_rgba);
            let (mid, rest) = rest.split_at(stride_rgba);
            let bot = &rest[..stride_rgba];
            let dst = &mut data[(y + 1) * stride + 1..][..w];
            for (x, v) in changes.iter_mut().enumerate().take(stride_rgba - 4).skip(4) {
                let lo = |x: usize| top[x].min(mid[x]).min(bot[x]);
                let hi = |x: usize| top[x].max(mid[x]).max(bot[x]);
                *v = hi(x - 4).max(hi(x)).max(hi(x + 4)) - lo(x - 4).min(lo(x)).min(lo(x + 4));
            }
            for (v, px) in dst.iter_mut().zip(changes.as_chunks::<4>().0) {
                let range = px[0].max(px[1]).max(px[2]);
                *v =
                    u8::from(range > 4) | (u8::from(range > 22) << 1) | (u8::from(range > 38) << 2);
            }
            dst[0] = FAINT | STRONG;
            dst[w - 1] = FAINT | STRONG;
        }
        for y in [1, h] {
            data[y * stride + 1..][..w].fill(FAINT | STRONG);
        }
        Self { stride, data }
    }

    /// Dilate only the ink bit. Joining up to six horizontal pixels bridges
    /// character gaps while a one-pixel vertical radius keeps rows apart.
    fn join_ink(&mut self) {
        let w = self.stride;
        let mut row = vec![0; w + 6];
        let mut prev = vec![0; w];
        for y in 1..self.data.len() / w - 1 {
            let i = y * w;
            let (curr, after) = self.data[i..].split_at_mut(w);
            for x in 0..w {
                // Save the original row before writing the dilated mask.
                row[x + 3] = (prev[x] | curr[x] | after[x]) & INK;
                prev[x] = curr[x] & INK;
            }
            for x in 1..w - 1 {
                curr[x] = row[x]
                    | row[x + 1]
                    | row[x + 2]
                    | row[x + 3]
                    | row[x + 4]
                    | row[x + 5]
                    | row[x + 6];
            }
        }
    }

    /// Follow the boundary with foreground on the right. Turning left at a
    /// diagonal contact implements 8-connected foreground and 4-connected
    /// holes. Every loop has an upward edge, so only those need marking.
    /// Accumulate the signed area between pixel centers without storing a
    /// contour or allocating a label per pixel.
    fn trace(&mut self, start: usize, bit: u8, budget: &mut usize) -> Option<(IntRect, i64)> {
        let w = self.stride;
        let delta = [-(w as isize), 1, w as isize, -1];
        let mut pos = start;
        let mut dir = 0;
        let mut x = (pos % w) as i32 - 1;
        let mut y = (pos / w) as i32 - 1;
        let mut rect = IntRect::new(x, y, x + 1, y + 1);
        let mut twice_area = 0i64;
        loop {
            *budget = budget.checked_sub(1)?;
            if dir == 0 {
                self.data[pos] |= bit << 4;
            }
            let next = pos.wrapping_add_signed(delta[dir]);
            let left = (dir + 3) % 4;
            let diagonal = next.wrapping_add_signed(delta[left]);
            const STEP: [(i32, i32); 4] = [(0, -1), (1, 0), (0, 1), (-1, 0)];
            let (dx, dy) = if self.data[diagonal] & bit != 0 {
                pos = diagonal;
                let (a, b) = STEP[dir];
                dir = left;
                (a + STEP[left].0, b + STEP[left].1)
            } else if self.data[next] & bit != 0 {
                pos = next;
                STEP[dir]
            } else {
                dir = (dir + 1) % 4;
                (0, 0)
            };
            twice_area += i64::from(2 * x + dx) * i64::from(dy);
            x += dx;
            y += dy;
            rect.left = rect.left.min(x);
            rect.top = rect.top.min(y);
            rect.right = rect.right.max(x + 1);
            rect.bottom = rect.bottom.max(y + 1);
            if pos == start && dir == 0 {
                return Some((rect, twice_area));
            }
        }
    }

    fn outlines(&mut self, bits: u8, mut emit: impl FnMut(IntRect, i64)) -> Option<()> {
        let mut budget = self.data.len() * 2;
        for i in self.stride..self.data.len() - self.stride {
            let left = self.data[i] & bits & !self.data[i - 1] & !(self.data[i] >> 4);
            if left == 0 {
                continue;
            }
            for bit in [FAINT, STRONG, INK] {
                if left & bit != 0 {
                    let (rect, area) = self.trace(i, bit, &mut budget)?;
                    emit(rect, area);
                }
            }
        }
        Some(())
    }
}

pub(super) fn detect(view: RgbaView<'_>) -> Option<Vec<RegionCandidate>> {
    let (w, h) = (view.width, view.height);
    if w < 15 || h < 13 {
        return Some(Vec::new());
    }
    let bounds = IntRect::new(0, 0, w, h);
    if bounds.area() > MAX_PIXELS as i64 {
        return None;
    }
    let mut masks = Masks::build(view);
    let mut frames = Vec::new();
    masks.outlines(FAINT | STRONG, |r, area| {
        let (a, b) = (r.width(), r.height());
        if a < 15 || b < 13 || b > 8 * a || r.area() * 1000 > bounds.area() * 985 {
            return;
        }
        let fill = area.abs() as f32 / (2 * (a - 1) * (b - 1)) as f32;
        let min_fill = if a.min(b) < 20 { 0.93 } else { 0.89 };
        if fill < min_fill {
            return;
        }
        // The outer walk runs one pixel outside the visual edge. A hole
        // already follows the inner face of that edge.
        let rect = if area < 0 {
            r
        } else {
            IntRect::new(
                r.left + i32::from(r.left != 0),
                r.top + i32::from(r.top != 0),
                r.right - i32::from(r.right != w),
                r.bottom - i32::from(r.bottom != h),
            )
        };
        if frames.len() < MAX_OUTLINES {
            frames.push(RegionCandidate::new(rect, fill, Sources::CONTOUR));
        }
    })?;
    let mut candidates = coalesce(view, frames);
    candidates
        .retain(|c| c.rect.width().min(c.rect.height()) >= 36 || continuous_border(view, c.rect));
    masks.join_ink();
    let mut runs = Vec::new();
    masks.outlines(INK, |r, area| {
        // Ignore holes. Undo the joining radius on each side of the run.
        if area >= 84
            && (9..321).contains(&r.width())
            && (7..126).contains(&r.height())
            && runs.len() < super::MAX_PROPOSALS
        {
            runs.push(IntRect::new(
                r.left + 3,
                r.top + 1,
                r.right - 3,
                r.bottom - 1,
            ));
        }
    })?;
    super::layout::add_groups(bounds, runs, &mut candidates);
    Some(candidates)
}

/// Inner and outer contours of a stroke should occupy one wheel step.
/// Compare only neighbors of its top-left corner, even on dense grids.
fn coalesce(view: RgbaView, mut frames: Vec<RegionCandidate>) -> Vec<RegionCandidate> {
    use std::collections::HashMap;
    let mut cells: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    let mut out: Vec<RegionCandidate> = Vec::new();
    frames.sort_by_key(|c| std::cmp::Reverse(c.rect.area()));
    for frame in frames {
        let r = frame.rect;
        let (x, y) = (r.left / 16, r.top / 16);
        let duplicate = (x - 1..=x + 1)
            .flat_map(|i| (y - 1..=y + 1).map(move |j| (i, j)))
            .filter_map(|key| cells.get(&key))
            .flatten()
            .copied()
            .find(|&i| {
                let q = out[i].rect;
                r.area() * 17 > q.area() * 10
                    && (q.left - r.left).abs() <= 8
                    && (q.right - r.right).abs() <= 8
                    && (q.top - r.top).abs() <= 8
                    && (q.bottom - r.bottom).abs() <= 8
            });
        if let Some(i) = duplicate {
            let prev = out[i].rect;
            if prev.width() - r.width() > 10 && prev.height() - r.height() > 10 {
                // A wide soft shadow can enclose several concentric outlines.
                // Settle them on the strongest step across the band.
                out[i].rect = refine_rect(&view, r, 8, 5);
            }
        } else {
            cells.entry((x, y)).or_default().push(out.len());
            out.push(frame);
        }
    }
    out
}

/// Nearby glyphs can close a rectangular contour through their horizontal
/// strokes. Check the middle of each side directly across the edge, leaving
/// room for round corners. Capture edges close screen-flush panels.
fn continuous_border(view: RgbaView<'_>, r: IntRect) -> bool {
    use super::image::color_difference;
    let side = |pos: i32, start, len: i32, vertical| {
        let limit = if vertical { view.width } else { view.height };
        if pos == 0 || pos == limit {
            return true;
        }
        let n = len.min(32);
        let pixel = |p, t| {
            if vertical {
                view.px(p, t)
            } else {
                view.px(t, p)
            }
        };
        // Fractional scaling can distribute a stroke over adjacent pixels.
        ((pos - 1).max(1)..=(pos + 1).min(limit - 1)).any(|pos| {
            let hits = (0..n)
                .filter(|i| {
                    let t = start + len / 4 + i * len / (2 * n);
                    color_difference(pixel(pos - 1, t), pixel(pos, t)) >= 5
                })
                .count();
            hits * 4 >= n as usize * 3
        })
    };
    side(r.left, r.top, r.height(), true)
        && side(r.right, r.top, r.height(), true)
        && side(r.top, r.left, r.width(), false)
        && side(r.bottom, r.left, r.width(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_counts_inner_and_outer_edges_once_even_at_a_diagonal() {
        let mut mask = Masks {
            stride: 10,
            data: vec![0; 100],
        };
        for y in 1..=6 {
            for x in 1..=6 {
                if x == 1 || y == 1 || x == 6 || y == 6 {
                    mask.data[y * 10 + x] = FAINT;
                }
            }
        }
        mask.data[77] = FAINT;
        let mut loops = Vec::new();
        assert!(mask.outlines(FAINT, |r, a| loops.push((r, a))).is_some());
        assert_eq!(loops.len(), 2);
        assert_eq!(loops[0], (IntRect::new(0, 0, 7, 7), 50));
        assert!(loops[1].1 < 0);
        assert!(mask.trace(11, FAINT, &mut 2).is_none());
    }

    #[test]
    fn empty_or_transparent_noise_has_no_regions() {
        for (w, h) in [(0, 0), (1, 1), (64, 48)] {
            let mut rgba = vec![0; w * h * 4];
            for (i, a) in rgba.iter_mut().skip(3).step_by(4).enumerate() {
                *a = if (20..40).contains(&(i % w)) { 255 } else { 0 };
            }
            let view = RgbaView::new(&rgba, w as i32, h as i32).unwrap();
            assert!(detect(view).unwrap().is_empty());
        }
    }
}
