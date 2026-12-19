//! Only the visible hole moves. Snap and export always use session geometry.
use nsh_core::prelude::*;
use std::time::Duration;

type Edges = [f32; 4];
const SLIDE_MS: f32 = 165.;
const GAP: Duration = Duration::from_millis(80);

#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) enum Mode {
    #[default]
    Immediate,
    Hover,
    Gap,
}

#[derive(Default)]
pub(super) struct Motion {
    last: (Mode, Edges),
    task: Option<Spawned<()>>,
}

impl Motion {
    pub fn update(
        &mut self,
        mode: Mode,
        target: Edges,
        visible: Signal<bool>,
        rect: Signal<Edges>,
    ) {
        // Repeated pointer samples must neither restart a slide nor extend a gap.
        if self.last == (mode, target) {
            return;
        }
        self.last = (mode, target);
        if let Some(task) = self.task.take() {
            task.cancel();
        }
        if mode != Mode::Immediate
            && visible.get_untracked()
            && !reduce_motion()
            && !model::settings::current().capture().reduce_motion
        {
            self.task = Some(if mode == Mode::Gap {
                spawn(async move {
                    timer(GAP).await;
                    visible.set(false);
                    rect.set(target);
                })
            } else {
                slide(rect, target)
            });
        } else {
            visible.set(mode == Mode::Hover);
            rect.set(target);
        }
    }
}

fn slide(rect: Signal<Edges>, target: Edges) -> Spawned<()> {
    let from = rect.get_untracked();
    let start = nsh_core::time::now();
    spawn(async move {
        loop {
            let elapsed = next_frame().await.saturating_duration_since(start);
            let t = elapsed.as_secs_f32() * 1000. / SLIDE_MS;
            rect.set(step(from, target, t));
            if t >= 1. {
                break;
            }
        }
    })
}

fn smooth(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

fn step(from: Edges, to: Edges, t: f32) -> Edges {
    if t >= 1. {
        return to;
    }
    // Move the center first. Nested targets (e.g. wheel zoom) have little
    // travel, so start resizing immediately when one contains the other.
    let nested = |a: Edges, b: Edges| a[0] <= b[0] && a[1] <= b[1] && a[2] >= b[2] && a[3] >= b[3];
    let travel = smooth(t);
    let resize = if nested(from, to) || nested(to, from) {
        travel
    } else {
        smooth(((t - 0.4) / 0.6).max(0.))
    };
    let mut out = from;
    for i in 0..2 {
        let size = from[i + 2] - from[i];
        let delta = to[i + 2] - to[i] - size;
        let shift = to[i] - from[i] + delta * 0.5;
        let width = size + delta * resize;
        // A large box approaching a smaller one at a screen edge must
        // stay inside the union while its size catches up.
        let start = from[i] + shift * travel - delta * resize * 0.5;
        out[i] = start
            .min(from[i + 2].max(to[i + 2]) - width)
            .max(from[i].min(to[i]));
        out[i + 2] = out[i] + width;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slide_preserves_size_before_settling_and_can_reverse() {
        let a = [0., 10., 80., 42.];
        let b = [160., 90., 200., 154.];
        let mid = step(a, b, 0.25);
        assert!(mid[0] > a[0] && mid[1] > a[1]);
        assert_eq!(mid[2] - mid[0], 80.);
        assert_eq!(mid[3] - mid[1], 32.);
        assert_eq!(step(mid, a, 0.), mid);
        assert_eq!(step(mid, a, 1.1), a);
        assert_eq!(step(a, b, 1.), b);
    }

    #[test]
    fn nested_rectangles_resize_without_delay() {
        assert_eq!(
            step([0., 0., 32., 32.], [8., 8., 24., 24.], 0.25),
            [1.25, 1.25, 30.75, 30.75]
        );
    }

    #[test]
    fn approaching_a_tiny_edge_target_never_leaves_the_screen() {
        for i in 0..=100 {
            let [l, t, r, b] = step(
                [0., 0., 800., 600.],
                [999., 799., 1000., 800.],
                i as f32 / 100.,
            );
            assert!(0. <= l && l < r && r <= 1000.);
            assert!(0. <= t && t < b && b <= 800.);
        }
    }
}
