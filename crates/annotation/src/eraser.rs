//! Ordinary sweeps remove touched objects. Alt sweeps cut solid pencil
//! centerlines into independently editable strokes, in original z-order.

use super::{Annotations, LineStyle, Shape, ShapeKind, history::HistoryEntry};
use ::geometry::{Bounds, Pixels, Point, px};

type Pt = Point<Pixels>;
pub(super) struct EraserGesture {
    pub(super) last: Pt,
    pub(super) cut: bool,
    pub(super) bounds: Vec<Option<Bounds<Pixels>>>,
}

impl EraserGesture {
    pub(super) fn new(last: Pt, cut: bool) -> Self {
        Self {
            last,
            cut,
            bounds: Vec::new(),
        }
    }
}

// Only solid pencil capsules have this simple conservative envelope.
// Other shapes retain their exact marker, filter or lens hit tests.
fn envelope(s: &Shape) -> Option<Bounds<Pixels>> {
    if s.kind != ShapeKind::Pencil || s.line_style() != LineStyle::Solid {
        return None;
    }
    let mut b = Bounds::new(*s.points.first()?, Default::default());
    for &p in &s.points {
        b = b.union(&Bounds::new(p, Default::default()));
    }
    Some(b.dilate(px(s.size() / 2. + 0.01)))
}

// Intersect every segment with the circle expanded by the new round
// caps. Sparse strokes may cross twice with both vertices outside.
fn cut(s: &Shape, center: Pt, radius: f32) -> Option<Vec<Shape>> {
    let r = radius + s.size() / 2.;
    let dot = |u: Pt, v: Pt| f32::from(u.x) * f32::from(v.x) + f32::from(u.y) * f32::from(v.y);
    let first = *s.points.first()?;
    let outside = |p: Pt| dot(p - center, p - center) >= r * r;
    let mut changed = !outside(first);
    let mut parts = Vec::new();
    let mut run = Vec::new();
    if !changed {
        run.push(first);
    }
    let flush = |run: &mut Vec<Pt>, parts: &mut Vec<Shape>| {
        if let Some(&start) = run.first() {
            let mut part = s.clone();
            part.points = std::mem::take(run);
            part.bounds.origin = start;
            parts.push(part);
        }
    };
    for pair in s.points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let d = b - a;
        let len2 = dot(d, d);
        if len2 == 0. {
            continue;
        }
        let t = dot(center - a, d) / len2;
        let delta = a + d * t - center;
        let depth = r * r - dot(delta, delta);
        if depth > 0. {
            let dt = (depth / len2).sqrt();
            let (lo, hi) = (t - dt, t + dt);
            if lo < 1. && hi > 0. {
                changed = true;
                if lo > 0. {
                    run.push(a + d * lo);
                }
                flush(&mut run, &mut parts);
                if hi < 1. {
                    run.push(a + d * hi);
                }
            }
        }
        if outside(b) {
            run.push(b);
        }
    }
    if !changed {
        return None;
    }
    flush(&mut run, &mut parts);
    Some(parts)
}

impl Annotations {
    /// The stroke eraser's brush radius — half the eraser tool's
    /// remembered size; the overlay's ring chrome renders the same
    /// circle, so what you see is what erases.
    pub fn erase_radius(&self) -> f32 {
        self.size_of(ShapeKind::Eraser) / 2.
    }

    pub(super) fn erase_sample(&mut self, p: Pt) -> bool {
        let radius = self.erase_radius();
        let Some(gesture) = &mut self.eraser else {
            return false;
        };
        if gesture.bounds.len() != self.shapes.len() {
            gesture.bounds = self.shapes.iter().map(envelope).collect();
        }
        let mut indices = Vec::new();
        let mut cuts = Vec::new();
        for (i, (shape, bounds)) in self.shapes.iter().zip(&gesture.bounds).enumerate() {
            if bounds.is_some_and(|b| !b.dilate(px(radius)).contains(&p)) {
                continue;
            }
            if gesture.cut {
                if bounds.is_some()
                    && let Some(parts) = cut(shape, p, radius)
                {
                    cuts.push((i, parts));
                }
            } else if super::select::shape_erased(shape, p, radius) {
                indices.push(i);
            }
        }
        if cuts.is_empty() {
            return self.remove_shapes(indices, true);
        }
        gesture.bounds.clear();
        if !self.eraser_entry_open || !matches!(self.history.last(), Some(HistoryEntry::Cut { .. }))
        {
            self.history.push(HistoryEntry::Cut {
                before: self.shapes.clone(),
                after: Vec::new(),
            });
            self.redo.clear();
            self.eraser_entry_open = true;
        }
        for (i, parts) in cuts.into_iter().rev() {
            self.shapes.splice(i..=i, parts);
        }
        if let Some(HistoryEntry::Cut { after, .. }) = self.history.last_mut() {
            after.clone_from(&self.shapes);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LensOption;
    use ::geometry::{Bounds, point, px, size};

    fn selection() -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(0.)), size(px(240.), px(180.)))
    }

    fn draw_rectangle(a: &mut Annotations, x0: f32, y0: f32, x1: f32, y1: f32) {
        a.toggle(ShapeKind::Rectangle);
        a.begin(point(px(x0), px(y0)), selection(), false);
        a.drag_to(point(px(x1), px(y1)), selection(), false);
        a.end();
        a.toggle(ShapeKind::Rectangle);
    }

    #[test]
    fn alt_cut_splits_sparse_strokes_and_undo_restores_the_entire_sweep() {
        let mut a = Annotations::default();
        let p = |x| point(px(x), px(60.));
        draw_rectangle(&mut a, 10., 20., 210., 60.);
        a.toggle(ShapeKind::Pencil);
        a.begin(p(10.), selection(), false);
        a.drag_to(p(210.), selection(), false);
        a.end();
        let original = a.committed().to_vec();
        a.toggle(ShapeKind::Eraser);
        a.set_tool_size(16.);
        a.begin(p(80.), selection(), true);
        a.drag_to(p(120.), selection(), false);
        a.end();
        let parts = a.committed().to_vec();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], original[0]);
        assert!(parts[1].points.last().unwrap().x <= px(72.01));
        assert!(parts[2].points[0].x >= px(127.99));
        assert_eq!(a.hit_test(p(20.)), Some(1));
        assert_eq!(a.hit_test(p(180.)), Some(2));
        a.undo();
        assert_eq!(a.committed(), original);
        a.redo();
        assert_eq!(a.committed(), parts);
        a.delete_shape(1);
        assert_eq!(a.committed()[1], parts[2]);
    }

    #[test]
    fn alt_cut_misses_preserve_history_and_dots_can_be_removed() {
        let mut a = Annotations::default();
        let dot = point(px(60.), px(60.));
        a.toggle(ShapeKind::Pencil);
        a.begin(dot, selection(), false);
        a.end();
        a.toggle(ShapeKind::Eraser);
        let n = a.history.len();
        a.begin(point(px(10.), px(10.)), selection(), true);
        a.end();
        assert_eq!(a.history.len(), n);
        a.begin(dot, selection(), true);
        a.end();
        assert!(a.committed().is_empty());
        a.undo();
        assert_eq!(a.committed().len(), 1);
    }

    #[test]
    fn brush_eraser_deletes_whole_shapes_live_as_one_history_entry() {
        let mut a = Annotations::default();
        draw_rectangle(&mut a, 10., 10., 30., 40.);
        a.toggle(ShapeKind::Pencil);
        a.begin(point(px(40.), px(10.)), selection(), false);
        a.drag_to(point(px(60.), px(40.)), selection(), false);
        a.end();
        a.toggle(ShapeKind::Line);
        a.begin(point(px(120.), px(120.)), selection(), false);
        a.drag_to(point(px(200.), px(120.)), selection(), false);
        a.end();
        let before = a.committed().to_vec();
        assert_eq!(before.len(), 3);

        a.toggle(ShapeKind::Eraser);
        a.set_tool_size(24.);
        let history_len = a.history.len();
        assert!(!a.parks_click_select());
        // Press lands on the rectangle's right stroke band: deleted immediately.
        a.begin(point(px(28.), px(25.)), selection(), false);
        assert_eq!(
            a.committed().len(),
            2,
            "press itself deletes the touched mark"
        );
        // Drag crosses the diagonal pencil stroke; far line stays untouched.
        a.drag_to(point(px(50.), px(25.)), selection(), false);
        a.end();
        assert_eq!(a.committed(), &before[2..]);
        assert_eq!(
            a.history.len(),
            history_len + 1,
            "one history step per sweep"
        );

        a.undo();
        assert_eq!(a.committed(), before.as_slice());
        a.redo();
        assert_eq!(a.committed(), &before[2..]);
    }

    #[test]
    fn brush_radius_decides_touching_and_interpolation_covers_gaps() {
        let mut a = Annotations::default();
        a.toggle(ShapeKind::Line);
        a.set_tool_size(2.); // 1 px half-width
        a.begin(point(px(10.), px(50.)), selection(), false);
        a.drag_to(point(px(70.), px(50.)), selection(), false);
        a.end();
        let history_len = a.history.len();

        a.toggle(ShapeKind::Eraser);
        a.set_tool_size(16.); // radius 8 -> reaches 9 px from line center
        // Near-miss: beyond radius + half-width, leaves history untouched.
        a.begin(point(px(40.), px(60.5)), selection(), false);
        a.end();
        assert_eq!(a.committed().len(), 1);
        assert_eq!(a.history.len(), history_len);

        // Fast flick whose endpoints both miss, but whose segment crosses the line.
        a.begin(point(px(40.), px(30.)), selection(), false);
        a.drag_to(point(px(40.), px(70.)), selection(), false);
        a.end();
        assert!(a.committed().is_empty());
        assert_eq!(a.history.len(), history_len + 1);
    }

    #[test]
    fn closed_polygon_interior_is_not_erasable_without_touching_ink() {
        let mut a = Annotations::default();
        a.toggle(ShapeKind::Polyline);
        for (x, y) in [(10., 10.), (70., 10.), (70., 60.), (10., 60.), (10., 10.)] {
            let p = point(px(x), px(y));
            a.begin(p, selection(), false);
            a.drag_to(p, selection(), false);
            a.end();
        }
        a.finish_polyline();
        a.toggle(ShapeKind::Eraser);
        a.set_tool_size(16.);

        // Sweeping inside the hollow ring must not delete it.
        a.begin(point(px(40.), px(35.)), selection(), false);
        a.drag_to(point(px(30.), px(35.)), selection(), false);
        a.end();
        assert_eq!(a.committed().len(), 1);

        // Touching the outline deletes the whole polygon.
        a.begin(point(px(40.), px(10.)), selection(), false);
        a.end();
        assert!(a.committed().is_empty());
    }

    #[test]
    fn mid_gesture_undo_reverts_sweep_without_merging_into_earlier_remove() {
        let mut a = Annotations::default();
        draw_rectangle(&mut a, 10., 10., 30., 40.);
        draw_rectangle(&mut a, 50., 10., 70., 40.);
        draw_rectangle(&mut a, 90., 10., 110., 40.);
        // Earlier standalone Delete creates a trailing HistoryEntry::Remove.
        a.delete_shape(0);
        let after_first_delete = a.committed().to_vec();
        assert_eq!(after_first_delete.len(), 2);
        let base_history = a.history.len();

        a.toggle(ShapeKind::Eraser);
        a.set_tool_size(16.);
        // Press deletes the middle rectangle (now index 0).
        a.begin(point(px(50.), px(25.)), selection(), false);
        assert_eq!(a.committed().len(), 1);
        assert_eq!(a.history.len(), base_history + 1);

        // Mid-sweep Undo reverts only the live sweep's removal, not the earlier Delete.
        a.undo();
        assert_eq!(a.committed(), after_first_delete.as_slice());
        assert_eq!(a.history.len(), base_history);

        // Continuing the sweep from x=50 to x=90 crosses both remaining rectangles
        // and opens a fresh Remove entry rather than merging into the old Delete.
        a.drag_to(point(px(90.), px(25.)), selection(), false);
        a.end();
        assert!(a.committed().is_empty());
        assert_eq!(a.history.len(), base_history + 1);
        a.undo();
        assert_eq!(a.committed(), after_first_delete.as_slice());
    }

    #[test]
    fn brush_sweep_renumbers_sequence_badges_and_restores_in_one_undo() {
        let mut a = Annotations {
            renumber_on_delete: true,
            ..Annotations::default()
        };
        a.toggle(ShapeKind::Number);
        for x in [30., 80., 130.] {
            a.begin(point(px(x), px(50.)), selection(), false);
            a.end();
        }
        let numbers = |a: &Annotations| -> Vec<u32> {
            a.committed().iter().filter_map(|s| s.number).collect()
        };
        assert_eq!(numbers(&a), vec![1, 2, 3]);

        a.toggle(ShapeKind::Eraser);
        a.set_tool_size(20.);
        a.begin(point(px(30.), px(50.)), selection(), false);
        a.drag_to(point(px(80.), px(50.)), selection(), false);
        a.end();
        assert_eq!(numbers(&a), vec![1]);
        assert_eq!(a.next_number(), 2);

        a.undo();
        assert_eq!(numbers(&a), vec![1, 2, 3]);
        assert_eq!(a.next_number(), 4);
        a.redo();
        assert_eq!(numbers(&a), vec![1]);
    }

    #[test]
    fn brush_radius_touches_magnifier_and_spotlight_regions() {
        for ellipse in [false, true] {
            let mut a = Annotations::default();
            a.toggle(ShapeKind::Spotlight);
            if ellipse {
                a.set_spotlight_ellipse(true);
            }
            a.begin(point(px(60.), px(60.)), selection(), false);
            a.drag_to(point(px(120.), px(120.)), selection(), false);
            a.end();

            a.toggle(ShapeKind::Eraser);
            a.set_tool_size(24.); // radius 12
            // Brush center sits 8 px left of the spotlight edge (within radius 12).
            a.begin(point(px(52.), px(90.)), selection(), false);
            a.end();
            assert!(a.committed().is_empty(), "spotlight ellipse={ellipse}");

            a.toggle(ShapeKind::Magnifier);
            a.set_lens_option(LensOption::Ellipse, ellipse);
            a.begin(point(px(40.), px(40.)), selection(), false);
            a.drag_to(point(px(80.), px(80.)), selection(), false);
            a.end();
            assert_eq!(a.committed().len(), 1);

            a.toggle(ShapeKind::Eraser);
            a.set_tool_size(24.);
            a.begin(point(px(32.), px(60.)), selection(), false);
            a.end();
            assert!(a.committed().is_empty(), "magnifier ellipse={ellipse}");
        }
    }
}
