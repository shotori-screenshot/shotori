//! Offline replay of private headless captures. Compare both proposal recall
//! and the actual default hit: a perfectly detected button can still lose to
//! its icon. Rectangles are half-open in physical screenshot pixels.
use super::{IntRect, RegionDetector};

fn iou(a: IntRect, b: IntRect) -> f64 {
    let w = (a.right.min(b.right) - a.left.max(b.left)).max(0);
    let h = (a.bottom.min(b.bottom) - a.top.max(b.top)).max(0);
    let intersection = i64::from(w) * i64::from(h);
    intersection as f64 / (a.area() + b.area() - intersection).max(1) as f64
}

#[test]
fn replay_headless_controls() {
    let cases = [
        ("gtk-dialog", [726, 497, 846, 541]),
        ("firefox-icon", [120, 150, 300, 210]),
        ("firefox-label-150", [180, 225, 450, 315]),
    ];
    for (name, [l, t, r, b]) in cases {
        let path = format!("{}/tests/regions/{name}.png", env!("CARGO_MANIFEST_DIR"));
        let image = ::image::open(path).unwrap().into_rgba8();
        let detector = RegionDetector::analyze(&image, image.width(), image.height());
        let expected = IntRect::new(l, t, r, b);
        let recall = detector
            .candidates()
            .iter()
            .map(|c| iou(c.rect, expected))
            .fold(0.0, f64::max);
        let hit = detector.region_at((l + r) / 2, (t + b) / 2);
        let score = iou(hit, expected);
        eprintln!("{name}: best IoU {recall:.3}, hover IoU {score:.3}");
        assert!(
            score >= 0.9,
            "{name}: {hit:?} vs {expected:?}, candidates: {:?}",
            detector.candidates()
        );
    }
}
