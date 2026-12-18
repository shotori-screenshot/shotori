//! # Display matching: pin each capture back to "the output it came from"
//!
//! **Why matching is needed**: without an explicit output, the compositor
//! picks a landing spot for a layer surface (multi-monitor = lottery; this
//! was the real culprit behind the "240Hz invisibility" bug). gpui's
//! `WindowOptions.display_id` can pin the window, but the id lives in gpui's
//! connection with no direct correspondence to the `wl_output` of the capture
//! connection.
//!
//! Match only the identity supplied by the driver. Multiple displays can
//! have the same reported origin, so a geometry fallback can duplicate
//! captures and leave one output uncovered (issue #63).
//!
//! **Timing**: `cx.displays()` is always empty during synchronous startup
//! (upstream zed#46378) and becomes available after the first event-loop
//! pass → [`await_display_ids`] polls inside an async task (~1 s cap).

use gpui_kit::*;

use uuid::Uuid;

use crate::backend;
use crate::capture::{Capture, DesktopBackend};

pub use ::platform::capture::DisplayTarget;

/// Global logical geometry and measured scale for auxiliary surfaces.
#[derive(Clone)]
pub struct Output {
    pub bounds: Bounds<Pixels>,
    pub display_id: Option<DisplayId>,
    pub scale: f32,
}

// Replace the entire snapshot at startup. A second app in the same process
// must never inherit stale IDs from a previous GPUI connection.
#[derive(Clone, Default)]
struct Layout(Vec<(String, Output)>);
impl Global for Layout {}

pub fn install_layout(
    cx: &mut App,
    targets: impl IntoIterator<Item = (crate::capture::DisplayGeometry, Option<DisplayId>)>,
) {
    let outputs = targets
        .into_iter()
        .map(|(info, display_id)| {
            let (w, h) = info.logical_size;
            let (x, y) = info.logical_pos;
            (
                info.output_name,
                Output {
                    bounds: Bounds::new(point(px(x as f32), px(y as f32)), size(px(w), px(h))),
                    display_id,
                    scale: info.display_scale.max(1.),
                },
            )
        })
        .collect();
    cx.set_global(Layout(outputs));
}

impl Layout {
    // Revalidate the startup IDs before opening another window. An output
    // may have disappeared or its ID may now belong to another monitor.
    fn current(cx: &App) -> Self {
        let mut layout = cx.try_global::<Self>().cloned().unwrap_or_default();
        let displays = display_ids(cx);
        for (name, output) in &mut layout.0 {
            output.display_id = output.display_id.filter(|id| {
                backend()
                    .display_uuid(name)
                    .and_then(|uuid| unique_display(&displays, uuid))
                    == Some(*id)
            });
        }
        layout
    }

    fn scroll_outputs(&self, name: &str) -> anyhow::Result<(Output, Option<Output>)> {
        let mut targets = self.0.iter().filter(|(key, _)| key == name);
        let Some((_, current)) = targets.next() else {
            anyhow::bail!("unknown scroll output {name}")
        };
        anyhow::ensure!(
            targets.next().is_none() && current.display_id.is_some(),
            "no unique display for scroll output {name}"
        );
        let other = self
            .0
            .iter()
            .map(|(_, output)| output)
            .find(|o| o.display_id.is_some() && o.display_id != current.display_id);
        Ok((current.clone(), other.cloned()))
    }
}

pub fn outputs(cx: &App) -> Vec<Output> {
    Layout::current(cx)
        .0
        .into_iter()
        .map(|(_, output)| output)
        .collect()
}

/// Resolve the frame and optional preview from one display snapshot.
pub fn scroll_outputs(cx: &App, name: &str) -> anyhow::Result<(Output, Option<Output>)> {
    Layout::current(cx).scroll_outputs(name)
}

fn display_ids(cx: &App) -> Vec<(DisplayId, Option<Uuid>)> {
    cx.displays()
        .iter()
        .map(|d| (d.id(), d.uuid().ok()))
        .collect()
}

/// Wait until `cx.displays()` is usable and match each capture to its GPUI
/// [`DisplayId`]. An unresolved ID cannot host an interactive surface.
pub async fn await_display_ids<C: DisplayTarget>(
    caps: Vec<C>,
    cx: &AsyncApp,
) -> Vec<(C, Option<DisplayId>)> {
    let mut targets: Vec<(C, Option<DisplayId>)> = caps.into_iter().map(|c| (c, None)).collect();
    for attempt in 0..20 {
        let all_matched = cx.update(|cx| match_all(cx, &mut targets, attempt == 19));
        if all_matched {
            break;
        }
        // 10 ms for the first four rounds (displays usually appear within
        // one event-loop pass — the old flat 50 ms cost a full round of
        // it), 50 ms afterwards; worst-case wait stays ~1 s
        let delay = std::time::Duration::from_millis(if attempt < 4 { 10 } else { 50 });
        cx.background_executor().timer(delay).await;
    }
    targets
}

/// One matching round; diagnostics are only printed on `final_round`
/// (avoid spamming one line every 50 ms).
fn match_all<C: DisplayTarget>(
    cx: &App,
    targets: &mut [(C, Option<DisplayId>)],
    final_round: bool,
) -> bool {
    let displays = display_ids(cx);
    let diag = match_targets(backend(), &displays, targets);
    if final_round {
        for d in &diag {
            eprintln!("[shotori] unmatched: {d}");
        }
    }
    targets.iter().all(|(_, d)| d.is_some())
}

fn unique_display(displays: &[(DisplayId, Option<Uuid>)], expected: Uuid) -> Option<DisplayId> {
    let mut matches = displays.iter().filter(|(_, uuid)| *uuid == Some(expected));
    let first = matches.next()?.0;
    matches.next().is_none().then_some(first)
}

/// Pure matching pass: pair each capture with an unclaimed display
/// whose UUID matches [`DesktopBackend::display_uuid`]. Returns diagnostic messages for any
/// captures still unmatched after this pass.
fn match_targets<C: DisplayTarget>(
    backend: &dyn DesktopBackend,
    displays: &[(DisplayId, Option<Uuid>)],
    targets: &mut [(C, Option<DisplayId>)],
) -> Vec<String> {
    // A hotplug between polling rounds can invalidate an earlier match.
    // Recompute from one snapshot so an ID cannot outlive its connector.
    let mut claimed = Vec::new();
    let mut diag = Vec::new();
    for (cap, did) in targets.iter_mut() {
        *did = None;
        let Some(name) = cap.native_name() else {
            diag.push("session-only output has no native identity".into());
            continue;
        };
        let expected = backend.display_uuid(name);
        if let Some(expected) = expected
            && let Some(id) = unique_display(displays, expected)
            && !claimed.contains(&id)
        {
            *did = Some(id);
            claimed.push(id);
            continue;
        }
        diag.push(format!(
            "{}: expected uuid {:?}, actual displays={:?}",
            name, expected, displays
        ));
    }
    diag
}

/// The GPUI display a capture belongs to, by the backend identity rule.
/// `Window::display` is unreliable for layer-shell windows (the wayland
/// backend only learns their output from a later enter event — measured:
/// it returned `None` mid-session), so anything that must land on the
/// triggering output resolves its display through this instead.
pub fn display_for_capture(cap: &Capture, cx: &App) -> Option<DisplayId> {
    let expected = backend().display_uuid(cap.native_name()?)?;
    let displays = display_ids(cx);
    unique_display(&displays, expected)
}

// tests deliberately avoids `use super::*`: the parent module's
// `use gpui_kit::*` pulls gpui's test macro in and shadows the built-in
// #[test] (see the comment in selection.rs)
#[cfg(test)]
mod tests {
    use super::{DesktopBackend, match_targets};
    use crate::capture::{Capture, Synthetic};
    use gpui_kit::DisplayId;
    use uuid::Uuid;

    // Fixtures use literal UUIDs so these tests can run with any selected driver.
    const DRIVER: Synthetic = Synthetic(|| unreachable!("matching must not capture"));
    const PRIMARY: &str = "00000000-0000-0000-0000-000000000001";
    const RIGHT: &str = "00000000-0000-0000-0000-000000000002";
    const LEFT: &str = "00000000-0000-0000-0000-000000000003";

    fn named_cap(name: &str, pos: (i32, i32), scale: f32) -> Capture {
        let mut cap = Capture::for_test(pos, scale);
        cap.output_name = name.into();
        cap
    }

    #[gpui_kit::test]
    fn mirrored_outputs_keep_distinct_ids(cx: &mut gpui_kit::TestAppContext) {
        use crate::capture::DisplayGeometry;
        cx.update(|cx| {
            let targets = [("a", 1), ("b", 2)].map(|(name, id)| {
                (
                    DisplayGeometry::from(&named_cap(name, (0, 0), 1.)),
                    Some(DisplayId::new(id)),
                )
            });
            super::install_layout(cx, targets);
            let layout = cx.global::<super::Layout>();
            let (current, other) = layout.scroll_outputs("b").unwrap();
            assert_eq!(current.display_id, Some(DisplayId::new(2)));
            assert_eq!(other.unwrap().display_id, Some(DisplayId::new(1)));
            assert!(layout.scroll_outputs("missing").is_err());
            super::install_layout(cx, []);
            assert!(super::scroll_outputs(cx, "b").is_err());
        })
    }

    fn display(id: u64, name: &str) -> (DisplayId, Option<Uuid>) {
        (DisplayId::new(id), Some(Uuid::parse_str(name).unwrap()))
    }

    #[test]
    fn backend_identity_matches_only_the_remaining_display() {
        use crate::capture::DisplayGeometry;
        let id = Uuid::from_u128(42);
        let mut targets = vec![
            (
                DisplayGeometry::from(&named_cap(&id.to_string(), (0, 0), 1.)),
                None,
            ),
            (
                DisplayGeometry::from(&named_cap(&Uuid::from_u128(43).to_string(), (0, 0), 2.)),
                None,
            ),
        ];
        let diag = match_targets(&DRIVER, &[(DisplayId::new(7), Some(id))], &mut targets);
        assert_eq!(targets[0].1, Some(DisplayId::new(7)));
        assert_eq!(targets[1].1, None);
        assert_eq!(diag.len(), 1);
    }

    #[test]
    fn matches_multi_monitor_regardless_of_display_order_or_geometry() {
        // Reproduces issue #63: two monitors in reversed HashMap order,
        // different logical positions and scales — matching uses output name
        // UUID alone, never wl_output::Geometry origin.
        let mut targets = vec![
            (named_cap(PRIMARY, (0, 0), 1.), None),
            (named_cap(RIGHT, (1920, 0), 2.), None),
            (named_cap(LEFT, (-720, -100), 2.), None),
        ];
        let displays = vec![display(30, LEFT), display(20, RIGHT), display(10, PRIMARY)];

        let diag = match_targets(&DRIVER, &displays, &mut targets);
        assert!(diag.is_empty());
        assert_eq!(targets[0].1, Some(DisplayId::new(10)));
        assert_eq!(targets[1].1, Some(DisplayId::new(20)));
        assert_eq!(targets[2].1, Some(DisplayId::new(30)));
    }

    #[test]
    fn empty_output_name_never_matches() {
        assert_eq!(DRIVER.display_uuid(""), None);

        let mut targets = vec![(named_cap("", (0, 0), 1.), None)];
        let displays = vec![(DisplayId::new(1), None), display(2, PRIMARY)];

        let diag = match_targets(&DRIVER, &displays, &mut targets);
        assert_eq!(targets[0].1, None);
        assert_eq!(diag.len(), 1);
    }

    #[test]
    fn session_label_never_matches_even_if_a_display_has_the_same_name() {
        let mut cap = named_cap(PRIMARY, (0, 0), 1.);
        cap.identity = platform::capture::OutputIdentity::SessionOnly;
        let mut targets = [(crate::capture::DisplayGeometry::from(&cap), None)];
        match_targets(&DRIVER, &[display(10, PRIMARY)], &mut targets);
        assert!(targets[0].1.is_none());
    }

    #[test]
    fn missing_display_uuid_stays_unmatched_without_guessing() {
        // Compositor without wl_output v4 leaves display.uuid() = Err -> None.
        // We must not guess or randomly assign another monitor's DisplayId.
        let mut targets = vec![
            (named_cap(PRIMARY, (0, 0), 1.), None),
            (named_cap(RIGHT, (1920, 0), 1.), None),
        ];
        let displays = vec![(DisplayId::new(1), None), (DisplayId::new(2), None)];

        let diag = match_targets(&DRIVER, &displays, &mut targets);
        assert_eq!(targets[0].1, None);
        assert_eq!(targets[1].1, None);
        assert_eq!(diag.len(), 2);
    }

    #[test]
    fn hotplug_and_duplicate_ids_cannot_leave_a_stale_match() {
        let mut targets = [(named_cap(PRIMARY, (0, 0), 1.), Some(DisplayId::new(10)))];
        match_targets(&DRIVER, &[display(10, RIGHT)], &mut targets);
        assert!(targets[0].1.is_none());
        match_targets(
            &DRIVER,
            &[display(11, PRIMARY), display(12, PRIMARY)],
            &mut targets,
        );
        assert!(targets[0].1.is_none());
    }

    #[test]
    fn incremental_display_arrival_preserves_prior_matches() {
        // The primary display arrives before the second display.
        let mut targets = vec![
            (named_cap(PRIMARY, (0, 0), 1.), None),
            (named_cap(RIGHT, (1920, 0), 1.), None),
        ];

        let diag1 = match_targets(&DRIVER, &[display(10, PRIMARY)], &mut targets);
        assert_eq!(targets[0].1, Some(DisplayId::new(10)));
        assert_eq!(targets[1].1, None);
        assert_eq!(diag1.len(), 1);

        let diag2 = match_targets(
            &DRIVER,
            &[display(20, RIGHT), display(10, PRIMARY)],
            &mut targets,
        );
        assert!(diag2.is_empty());
        assert_eq!(targets[0].1, Some(DisplayId::new(10)));
        assert_eq!(targets[1].1, Some(DisplayId::new(20)));
    }

    #[test]
    fn never_assigns_same_display_id_twice() {
        // Defensive: even if two captures somehow carried the same name,
        // the second cannot steal or duplicate the first's DisplayId.
        let mut targets = vec![
            (named_cap(PRIMARY, (0, 0), 1.), None),
            (named_cap(PRIMARY, (1920, 0), 1.), None),
        ];
        let displays = vec![display(10, PRIMARY)];

        let diag = match_targets(&DRIVER, &displays, &mut targets);
        assert_eq!(targets[0].1, Some(DisplayId::new(10)));
        assert_eq!(targets[1].1, None);
        assert_eq!(diag.len(), 1);
    }
}
