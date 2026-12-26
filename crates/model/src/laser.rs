//! The laser lives in logical output coordinates. Its age follows the
//! monotonic clock independently of capture FPS and export format.

use geometry::Point;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const FADE: Duration = Duration::from_millis(850);
// Preserve the full fade even at high pointer polling rates. Coalesce
// only the newest segment, without delaying the displayed endpoint.
const SAMPLE_INTERVAL: Duration = Duration::from_millis(4);
const MAX_SEGMENTS: usize = 256;

struct Segment {
    from: Point<f64>,
    to: Point<f64>,
    at: Instant,
}

struct Head {
    position: Point<f64>,
    moved: bool,
    released: Option<Instant>,
}

#[derive(Default)]
pub struct Laser {
    enabled: bool,
    head: Option<Head>,
    trail: VecDeque<Segment>,
}

fn opacity(now: Instant, at: Instant) -> f64 {
    (1. - now.saturating_duration_since(at).as_secs_f64() / FADE.as_secs_f64()).max(0.)
}

impl Laser {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn toggle(&mut self) {
        self.enabled = !self.enabled;
        self.head = None;
        self.trail.clear();
    }

    pub fn begin(&mut self, position: Point<f64>) {
        if self.enabled {
            self.head = Some(Head {
                position,
                moved: false,
                released: None,
            });
        }
    }

    pub fn move_to(&mut self, position: Point<f64>, now: Instant) {
        let Some(head) = &mut self.head else { return };
        if head.released.is_some() || position == head.position {
            return;
        }
        // A new press can arrive while the previous stroke is fading.
        // Never extend a segment across that boundary.
        if head.moved
            && let Some(last) = self.trail.back_mut()
            && now.saturating_duration_since(last.at) < SAMPLE_INTERVAL
        {
            last.to = position;
        } else {
            if self.trail.len() == MAX_SEGMENTS {
                self.trail.pop_front();
            }
            self.trail.push_back(Segment {
                from: head.position,
                to: position,
                at: now,
            });
            head.moved = true;
        }
        head.position = position;
    }

    pub fn release(&mut self, now: Instant) {
        if let Some(head) = &mut self.head {
            head.released.get_or_insert(now);
        }
    }

    pub fn dot(&self, now: Instant) -> Option<(Point<f64>, f64)> {
        let head = self.head.as_ref()?;
        let alpha = head.released.map_or(1., |at| opacity(now, at));
        (alpha > 0.).then_some((head.position, alpha))
    }

    /// Oldest first so a fresh stroke can cross a fading one.
    pub fn segments(&self, now: Instant) -> impl Iterator<Item = (Point<f64>, Point<f64>, f64)> {
        self.trail.iter().filter_map(move |segment| {
            let alpha = opacity(now, segment.at);
            (alpha > 0.).then_some((segment.from, segment.to, alpha))
        })
    }

    /// Include the final clearing repaint. A stationary, held dot then
    /// requires no redraws until the next pointer event.
    pub fn fade(&mut self, now: Instant) -> bool {
        let released = self.head.as_ref().and_then(|head| head.released);
        let redraw = !self.trail.is_empty() || released.is_some();
        while self
            .trail
            .front()
            .is_some_and(|s| now.saturating_duration_since(s.at) >= FADE)
        {
            self.trail.pop_front();
        }
        if released.is_some_and(|at| now.saturating_duration_since(at) >= FADE) {
            self.head = None;
        }
        redraw
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::point;

    fn active() -> Laser {
        let mut laser = Laser::default();
        laser.toggle();
        laser.begin(point(0., 0.));
        laser
    }

    #[test]
    fn laser_trail_ages_during_drag_and_leaves_a_steady_head() {
        let mut laser = active();
        let start = Instant::now();
        let next = start + FADE / 2;
        let end = point(60., 30.);
        laser.move_to(point(30., 0.), start);
        laser.move_to(end, next);
        assert!(laser.fade(next));
        let alphas: Vec<_> = laser.segments(next).map(|(_, _, alpha)| alpha).collect();
        assert_eq!(alphas, [0.5, 1.]);
        laser.move_to(end, start + FADE);
        assert!(laser.fade(start + FADE));
        assert_eq!(laser.segments(start + FADE).count(), 1);
        assert!(laser.fade(next + FADE));
        assert!(!laser.fade(next + FADE));
        assert_eq!(laser.dot(next + FADE), Some((end, 1.)));
    }

    #[test]
    fn laser_release_keeps_last_position_and_clears_after_a_delayed_tick() {
        let mut laser = active();
        let now = Instant::now();
        let end = point(55., 90.);
        laser.move_to(end, now);
        laser.release(now);
        // Cancellation can be followed by a redundant drag-end event.
        let later = now + FADE / 2;
        laser.move_to(point(0., 0.), later);
        laser.release(later);
        assert_eq!(laser.dot(later), Some((end, 0.5)));
        assert_eq!(laser.segments(later).count(), 1);
        assert!(laser.fade(now + FADE * 2));
        assert_eq!(laser.dot(now + FADE * 2), None);
        assert!(!laser.fade(now + FADE * 2));
        assert!(laser.enabled());
    }

    #[test]
    fn laser_keeps_dense_samples_bounded_and_separate_strokes_disjoint() {
        let mut laser = active();
        let start = Instant::now();
        for i in 1..=850 {
            laser.move_to(point(i as f64, 0.), start + Duration::from_millis(i));
        }
        let now = start + FADE;
        assert!(laser.trail.len() < MAX_SEGMENTS);
        assert_eq!(laser.segments(now).next().unwrap().0, point(0., 0.));
        assert_eq!(laser.dot(now), Some((point(850., 0.), 1.)));
        laser.release(now);
        let new = point(5., 10.);
        laser.begin(new);
        laser.move_to(point(12., 10.), now);
        let mut segments = laser.segments(now).collect::<Vec<_>>();
        assert_eq!(segments.pop().unwrap().0, new);
        assert_eq!(segments.pop().unwrap().1, point(850., 0.));
        for _ in 0..MAX_SEGMENTS {
            laser.begin(new);
            laser.move_to(point(6., 10.), now);
            laser.release(now);
        }
        assert_eq!(laser.trail.len(), MAX_SEGMENTS);
    }

    #[test]
    fn laser_click_has_no_trail_and_switching_off_clears_all_ink() {
        let mut laser = active();
        let now = Instant::now();
        assert!(!laser.fade(now));
        laser.release(now);
        assert_eq!(laser.segments(now).count(), 0);
        assert!(laser.fade(now));
        laser.begin(point(3., 3.));
        laser.move_to(point(5., 6.), now);
        laser.release(now);
        laser.toggle();
        assert!(!laser.enabled());
        laser.begin(point(12., 12.));
        laser.move_to(point(13., 13.), now);
        assert_eq!(laser.dot(now), None);
        assert_eq!(laser.segments(now).count(), 0);
        assert!(!laser.fade(now));
        laser.toggle();
        assert!(!laser.fade(now));
    }
}
