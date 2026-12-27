//! # Window snapping: hover-highlight + click-to-select a whole window
//!
//! Wayland isolation means no client can ask "what window is under my
//! cursor" — no standard protocol exposes other clients' geometry. The
//! practical path is per-compositor IPC. Each backend
//! reports rects in its compositor's **global logical space**, which is
//! the same space `model::session`'s selection state machine already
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
//! - Umbriel — `UMBRIEL_SOCKET` or its per-display default, `outputs`,
//!   `windows` and `focused-window`
//!
//! Anything else (GNOME, KDE, river, labwc) → `query()` returns None and
//! the feature is silently off; behavior is identical to pre-snap builds.
//!
//! Interaction (see `editor::overlay`): hovering outlines the window
//! under the cursor; an in-place click selects its rect; dragging keeps
//! the classic freehand region.

pub use ::platform::windowsnap::{CompositorSnapshot, SnapRect};
/// Start IPC alongside screencopy. The timeout includes time spent
/// freezing the displays, even if the caller collects the result later.
pub struct SnapshotQuery {
    receiver: std::sync::mpsc::Receiver<anyhow::Result<CompositorSnapshot>>,
    deadline: std::time::Instant,
}

impl SnapshotQuery {
    pub fn try_start() -> std::io::Result<Self> {
        use platform::driver::Platform;
        Self::start_with(|deadline| crate::backend().snapshot(deadline))
    }

    pub fn start() -> Option<Self> {
        match Self::try_start() {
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

#[cfg(test)]
mod tests {
    use super::{CompositorSnapshot, SnapRect};
    use ::platform::windowsnap::hit_test;
    fn rect(x: f32, y: f32, w: f32, h: f32, focused: bool, recency: u64) -> SnapRect {
        SnapRect::from_xywh(x, y, w, h, String::new(), focused, recency)
    }

    #[test]
    fn injected_window_source_preserves_focus_and_denial() {
        use crate::BackendError;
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
        assert_eq!(
            snapshot.focused_window().map(|r| (r.x, r.y)),
            Some((-200., 30.))
        );
        assert_eq!(hit_test(&snapshot.rects, (-80., 50.)), Some(0));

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
}
