//! # Window snapping: hover-highlight + click-to-select a whole window
//!
//! Wayland isolation means no client can ask "what window is under my
//! cursor" — no standard protocol exposes other clients' geometry. The
//! practical path is per-compositor IPC. Each backend
//! reports rects in its compositor's **global logical space**, which is
//! the same space [`crate::model::session`]'s selection state machine already
//! uses (verified against niri: output logical positions match the
//! capture geometry).
//!
//! ## Coverage on niri
//!
//! - **Floating windows (all versions) & tiled scrolling windows (niri > 26.04,
//!   upstream `niri#4711`)**: `tile_pos_in_workspace_view` plus `Workspace::is_active`
//!   yields visible window rects, clipped to each output's `logical` bounds so
//!   partially scrolled columns never bleed onto adjacent monitors.
//! - **Tiled windows on niri ≤ 26.04**: `tile_pos_in_workspace_view` is `None`
//!   for scrolling tiles and acts as the filter — pixel-based window-edge
//!   detection was prototyped and rejected because content edges inside windows
//!   score as strongly as real window boundaries (silently degrading beats
//!   mis-snapping).
//!
//! Backends (detected via environment variables, first successful reply wins):
//! - niri — `NIRI_SOCKET`, typed via the `niri-ipc` crate
//! - sway — `SWAYSOCK`, i3 IPC `GET_TREE` (rect field, decade-stable)
//! - Hyprland — `HYPRLAND_INSTANCE_SIGNATURE`, request socket `j/clients`
//!
//! Anything else (GNOME, KDE, river, labwc) → `query()` returns None and
//! the feature is silently off; behavior is identical to pre-snap builds.
//!
//! Interaction (see [`crate::ui::overlay`]): hovering outlines the window
//! under the cursor; an in-place click selects its rect; dragging keeps
//! the classic freehand region.

#[cfg(target_os = "linux")]
pub(crate) mod hyprland;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub(crate) use linux::advertised_backend;
#[cfg(target_os = "linux")]
mod niri;
#[cfg(target_os = "linux")]
mod sway;

use gpui_kit::*;

/// A visible toplevel in global logical coordinates, ready for
/// hit-testing. Built by whichever backend found its compositor.
/// `pub` with crate-private fields: the binary passes it through
/// opaquely into the session.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapRect {
    pub(crate) bounds: Bounds<Pixels>,
    pub(crate) app_id: String,
    pub(crate) focused: bool,
    /// Stacking / focus-recency tiebreaker (millisecond focus timestamp on
    /// niri, layer + MRU focus rank on sway and Hyprland; 0 when absent).
    pub(crate) recency: u64,
}

impl SnapRect {
    /// Shared tail of every backend's assembly: wrap an output-global
    /// logical rect plus metadata. Callers keep their own unit math
    /// (sources differ: f64 JSON numbers, f32 IPC sums); this only
    /// centralizes the field plumbing.
    pub fn from_xywh(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        app_id: String,
        focused: bool,
        recency: u64,
    ) -> Self {
        Self {
            bounds: Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            },
            app_id,
            focused,
            recency,
        }
    }
}

/// Visible windows + focused-output hint from one compositor IPC round.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompositorSnapshot {
    pub rects: Vec<SnapRect>,
    pub focused_output: Option<String>,
}

impl CompositorSnapshot {
    /// Bounds of the focused visible window, if the compositor reported one.
    pub fn focused_window(&self) -> Option<Bounds<Pixels>> {
        self.rects
            .iter()
            .filter(|r| r.focused)
            .max_by(|a, b| {
                a.recency.cmp(&b.recency).then_with(|| {
                    area(b)
                        .partial_cmp(&area(a))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            })
            .map(|r| r.bounds)
    }
}

/// Start IPC alongside screencopy. The timeout includes time spent
/// freezing the displays, even if the caller collects the result later.
pub struct SnapshotQuery {
    receiver: std::sync::mpsc::Receiver<anyhow::Result<CompositorSnapshot>>,
    deadline: std::time::Instant,
}

impl SnapshotQuery {
    #[cfg(target_os = "linux")]
    pub fn start() -> Option<Self> {
        match Self::start_with(linux::snapshot) {
            Ok(query) => Some(query),
            Err(error) => {
                eprintln!("[shotori] window snapshot unavailable: {error}");
                None
            }
        }
    }

    /// Supply one worker-safe native query. Its deadline includes the time
    /// spent acquiring pixels. Bound native waits even if the caller leaves.
    pub fn start_with(
        query: impl FnOnce(std::time::Instant) -> anyhow::Result<CompositorSnapshot> + Send + 'static,
    ) -> std::io::Result<Self> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        let (tx, receiver) = std::sync::mpsc::channel();
        std::thread::Builder::new()
            .name("shotori-window-snap".into())
            .spawn(move || {
                // A timed-out caller has already fallen back to manual selection.
                drop(tx.send(query(deadline)));
            })?;
        Ok(Self { receiver, deadline })
    }

    /// Optional snapping degrades to manual selection on any failure.
    pub fn finish(self) -> Option<CompositorSnapshot> {
        self.finish_result().ok()
    }

    /// Preserve explicit permission errors, unsupported discovery and timeouts
    /// for callers that need to distinguish them from a valid empty desktop.
    pub fn finish_result(self) -> anyhow::Result<CompositorSnapshot> {
        self.receiver.recv_timeout(
            self.deadline
                .saturating_duration_since(std::time::Instant::now()),
        )?
    }
}

pub fn query_snapshot() -> Option<CompositorSnapshot> {
    SnapshotQuery::start()?.finish()
}

/// Query the desktop once. None means discovery was unavailable or failed.
/// The whole IPC exchange runs on a helper thread with a hard 1s cap:
/// a wedged socket must never freeze the overlay startup.
pub fn query() -> Option<Vec<SnapRect>> {
    query_snapshot().map(|s| s.rects)
}

/// Which window (if any) contains a point. Focused wins, then the most
/// recently focused, then the smallest area — for overlapping floating
/// windows the innermost rect is almost always the intended target.
pub(crate) fn hit_test(rects: &[SnapRect], p: Point<Pixels>) -> Option<usize> {
    let (px, py) = (f32::from(p.x), f32::from(p.y));
    rects
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            let b = r.bounds;
            px >= f32::from(b.left())
                && px <= f32::from(b.right())
                && py >= f32::from(b.top())
                && py <= f32::from(b.bottom())
        })
        .max_by(|(_, a), (_, b)| {
            (a.focused, a.recency)
                .cmp(&(b.focused, b.recency))
                .then_with(|| {
                    area(b)
                        .partial_cmp(&area(a))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        })
        .map(|(i, _)| i)
}

fn area(r: &SnapRect) -> f32 {
    f32::from(r.bounds.size.width) * f32::from(r.bounds.size.height)
}

#[cfg(test)]
mod tests {
    // Deliberately not `use super::*`: the parent module's `use gpui_kit::*`
    // pulls gpui's own `test` attribute macro which shadows the built-in
    // #[test] (see the comment in selection.rs)
    use super::{CompositorSnapshot, SnapRect, hit_test};
    use gpui_kit::{Bounds, Pixels, Point, point, px, size};

    fn rect(x: f32, y: f32, w: f32, h: f32, focused: bool, recency: u64) -> SnapRect {
        SnapRect {
            bounds: Bounds {
                origin: point(px(x), px(y)),
                size: size(px(w), px(h)),
            },
            app_id: String::new(),
            focused,
            recency,
        }
    }

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    #[test]
    fn injected_window_source_preserves_focus_and_denial() {
        use crate::platform::BackendError;
        let snapshot = super::SnapshotQuery::start_with(|_| {
            Ok(CompositorSnapshot {
                rects: vec![rect(-200., 30., 160., 80., true, 1)],
                focused_output: Some("left".into()),
            })
        })
        .unwrap()
        .finish_result()
        .unwrap();
        assert_eq!(snapshot.focused_output.as_deref(), Some("left"));
        assert_eq!(snapshot.focused_window().unwrap().origin, at(-200., 30.));
        assert_eq!(hit_test(&snapshot.rects, at(-80., 50.)), Some(0));

        let denied = |_| Err(BackendError::PermissionDenied("window discovery").into());
        let error = super::SnapshotQuery::start_with(denied)
            .unwrap()
            .finish_result()
            .unwrap_err();
        assert_eq!(
            error.downcast_ref(),
            Some(&BackendError::PermissionDenied("window discovery"))
        );
        assert!(
            super::SnapshotQuery::start_with(denied)
                .unwrap()
                .finish()
                .is_none()
        );
    }

    #[test]
    fn expired_snapshot_returns_queued_results_without_waiting_for_late_ones() {
        let (tx, receiver) = std::sync::mpsc::channel();
        let deadline = std::time::Instant::now();
        tx.send(Ok(super::CompositorSnapshot::default())).unwrap();
        assert!(
            super::SnapshotQuery { receiver, deadline }
                .finish()
                .is_some()
        );
        let (_tx, receiver) = std::sync::mpsc::channel();
        assert!(
            super::SnapshotQuery { receiver, deadline }
                .finish()
                .is_none()
        );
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
            snap.focused_window(),
            Some(Bounds::new(
                point(px(100.), px(200.)),
                size(px(600.), px(400.))
            ))
        );
    }
}
