//! Project compositor snapshots into editor coordinates.
use ::geometry::{Bounds, Pixels, Point, point, px, size};
use ::platform::windowsnap::SnapRect;

pub fn bounds(r: &SnapRect) -> Bounds<Pixels> {
    Bounds::new(point(px(r.x), px(r.y)), size(px(r.width), px(r.height)))
}

pub fn hit_test(rects: &[SnapRect], p: Point<Pixels>) -> Option<usize> {
    ::platform::windowsnap::hit_test(rects, (p.x.into(), p.y.into()))
}

#[cfg(test)]
mod tests {
    use super::bounds;
    use super::{SnapRect, hit_test};
    use ::geometry::{Bounds, Pixels, Point, point, px, size};
    use ::platform::windowsnap::CompositorSnapshot;

    fn rect(x: f32, y: f32, w: f32, h: f32, focused: bool, recency: u64) -> SnapRect {
        SnapRect::from_xywh(x, y, w, h, String::new(), focused, recency)
    }

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn point_inside_and_outside() {
        let rects = [rect(100., 100., 200., 100., false, 0)];
        assert_eq!(hit_test(&rects, at(150., 150.)), Some(0));
        assert_eq!(hit_test(&rects, at(50., 150.)), None);
        // edges are inclusive
        assert_eq!(hit_test(&rects, at(100., 100.)), Some(0));
        assert_eq!(hit_test(&rects, at(300., 200.)), Some(0));
        assert_eq!(hit_test(&rects, at(300.1, 200.)), None);
    }

    #[test]
    fn focused_beats_recency_beats_area() {
        let rects = [
            rect(0., 0., 400., 400., false, 999), // old, big
            rect(0., 0., 400., 400., true, 1),    // focused wins
        ];
        assert_eq!(hit_test(&rects, at(200., 200.)), Some(1));

        let rects = [
            rect(0., 0., 400., 400., false, 10), // older
            rect(0., 0., 400., 400., false, 20), // more recent
        ];
        assert_eq!(hit_test(&rects, at(200., 200.)), Some(1));
    }

    #[test]
    fn nested_windows_pick_the_innermost() {
        // floating dialog (small) over a big terminal, no focus info
        let rects = [
            rect(0., 0., 1000., 800., false, 0),
            rect(400., 300., 200., 150., false, 0),
        ];
        assert_eq!(hit_test(&rects, at(500., 370.)), Some(1));
        // outside the dialog the terminal still matches
        assert_eq!(hit_test(&rects, at(50., 50.)), Some(0));
    }

    #[test]
    fn higher_recency_beats_smaller_buried_window() {
        // Larger unfocused floating window stacked above a smaller buried one:
        // explicit Z-order recency must win over the smallest-area fallback.
        let rects = [
            rect(200., 200., 200., 150., false, (1 << 32) | 10), // smaller, buried
            rect(100., 100., 600., 500., false, (1 << 32) | 20), // larger, on top
        ];
        assert_eq!(hit_test(&rects, at(250., 250.)), Some(1));
    }

    #[test]
    fn zero_rects_or_miss_returns_none() {
        assert_eq!(hit_test(&[], at(1., 1.)), None);
    }

    #[test]
    fn focused_window_picks_focused_entry() {
        let snap = CompositorSnapshot {
            rects: vec![
                rect(0., 0., 1920., 1080., false, 900),
                rect(100., 200., 600., 400., true, 10),
            ],
            focused_output: Some("DP-1".into()),
        };
        assert_eq!(
            snap.focused_window().map(bounds),
            Some(Bounds::new(
                point(px(100.), px(200.)),
                size(px(600.), px(400.))
            ))
        );
    }
}
