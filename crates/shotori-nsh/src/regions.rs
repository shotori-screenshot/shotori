//! Discover controls concurrently with pixel analysis. Neither D-Bus nor
//! candidate merging belongs on the native event loop.
use desktop::a11y::{self, A11yRegion, A11yRole};
use geometry::{Pixels, Point};
use model::regiondetect::{IntRect, RegionDetector};
use platform::{capture::Capture, windowsnap::SnapRect};
use std::sync::{Arc, OnceLock, mpsc};

pub(super) fn discover(
    anchors: Vec<SnapRect>,
    pointer: Arc<OnceLock<Point<Pixels>>>,
) -> Option<mpsc::Receiver<Vec<A11yRegion>>> {
    let (tx, rx) = mpsc::channel();
    if let Err(err) = std::thread::Builder::new()
        .name("shotori-atspi".into())
        .spawn(move || {
            let items = a11y::query_near_pointer(&anchors, &pointer);
            // The user can close the overlay before discovery finishes.
            drop(tx.send(items.regions));
        })
    {
        eprintln!("[shotori] AT-SPI discovery unavailable: {err}");
        return None;
    }
    Some(rx)
}

pub(super) fn merge(frame: &Capture, detector: &mut RegionDetector, items: &[A11yRegion]) -> bool {
    let (w, h) = frame.logical_size_f32();
    let x = |v: Pixels| {
        ((f32::from(v) - frame.logical_pos.0 as f32) * frame.width as f32 / w.max(1.)).round()
            as i32
    };
    let y = |v: Pixels| {
        ((f32::from(v) - frame.logical_pos.1 as f32) * frame.height as f32 / h.max(1.)).round()
            as i32
    };
    let candidates: Vec<_> = items
        .iter()
        .filter_map(|item| {
            let b = item.bounds;
            let rect = IntRect::new(
                x(b.left()).max(0),
                y(b.top()).max(0),
                x(b.right()).min(frame.width as i32),
                y(b.bottom()).min(frame.height as i32),
            );
            let quality = match item.role {
                A11yRole::Control | A11yRole::Image | A11yRole::TextBlock => 0.97,
                A11yRole::Container | A11yRole::Other => 0.95,
                A11yRole::Document => 0.93,
            };
            (rect.right - rect.left >= 8 && rect.bottom - rect.top >= 8).then_some((
                rect,
                quality,
                item.z_rank,
            ))
        })
        .collect();
    if candidates.is_empty() {
        return false;
    }
    detector.add_a11y_candidates(&candidates);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::{Bounds, point, px, size};
    use model::regiondetect::SelectionCursor;
    use platform::capture::{OutputIdentity, Transform};

    #[test]
    fn semantic_only_clips_each_edge_on_fractional_output() {
        let frame = Capture {
            output_name: "left".into(),
            identity: OutputIdentity::Native,
            logical_pos: (-800, -30),
            logical_size: Some((800, 600)),
            scale: 2.,
            transform: Transform::Normal,
            width: 1200,
            height: 900,
            rgba: vec![],
        };
        let button = |x: f32| A11yRegion {
            bounds: Bounds::new(point(px(x), px(1.)), size(px(90.), px(41.))),
            role: A11yRole::Control,
            depth: 2,
            z_rank: (true, 1),
        };
        let mut detector = RegionDetector::empty(1200, 900);
        assert!(!merge(&frame, &mut detector, &[button(20.), button(-1.)]));
        assert!(merge(&frame, &mut detector, &[button(-51.)]));
        assert_eq!(
            SelectionCursor::default().hover(&detector, 1180, 60),
            IntRect::new(1124, 47, 1200, 108)
        );
    }
}
