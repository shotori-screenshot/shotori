//! # Display matching: pin each capture back to "the output it came from"
//!
//! **Why matching is needed**: without an explicit output, the compositor
//! picks a landing spot for a layer surface (multi-monitor = lottery; this
//! was the real culprit behind the "240Hz invisibility" bug). gpui's
//! `WindowOptions.display_id` can pin the window, but the id lives in gpui's
//! connection with no direct correspondence to the `wl_output` of the capture
//! connection.
//!
//! **Matching algorithm (one rule only — resist adding complexity)**:
//! `gpui-pre-linux` binds `wl_output` up to v4 and exposes the compositor's
//! `wl_output::Event::Name` through [`PlatformDisplay::uuid`] as
//! `Uuid::new_v5(&Uuid::NAMESPACE_DNS, name.as_bytes())`. Our capture
//! connection binds the same `wl_output` v4 global and receives the exact
//! same `output_name`. Matching on that UUID is geometry-independent and
//! scale-independent.
//!
//! Why NOT geometry matching: `gpui-pre-linux` does not bind `zxdg_output_v1`
//! and derives `display.bounds().origin` solely from deprecated
//! `wl_output::Event::Geometry`, where many Wayland compositors (Hyprland,
//! wlroots/KWin configs, etc.) report `(0, 0)` for every output. Because
//! GPUI stores outputs in a `HashMap`, origin-based matching randomly
//! assigned `(0, 0)` captures to the wrong monitor while leaving non-zero
//! `xdg_output` captures unmatched (`None`), causing monitors to duplicate,
//! swap, or stay un-dimmed (issue #63).
//!
//! **Timing**: `cx.displays()` is always empty during synchronous startup
//! (upstream zed#46378) and becomes available after the first event-loop
//! pass → [`await_display_ids`] polls inside an async task (~1 s cap).

use gpui_kit::*;
use std::borrow::Borrow;
use uuid::Uuid;

use crate::platform::capture::{BACKEND, Capture, DesktopBackend, DisplayGeometry};

/// The only property needed to pair either a frozen frame or a pin layout
/// with a native display. Borrowed captures remain usable without copying.
pub trait DisplayTarget {
    fn output_name(&self) -> &str;
}

impl<C: Borrow<Capture>> DisplayTarget for C {
    fn output_name(&self) -> &str {
        &self.borrow().output_name
    }
}

impl DisplayTarget for DisplayGeometry {
    fn output_name(&self) -> &str {
        &self.output_name
    }
}

/// Wait until `cx.displays()` is usable and match each capture to its GPUI
/// [`DisplayId`]. Outputs that time out (~1 s) get `None` — falling back to
/// compositor placement so at least a window opens.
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
    let displays = cx.displays();
    if displays.is_empty() {
        return false;
    }
    let display_uuids: Vec<(DisplayId, Option<Uuid>)> =
        displays.iter().map(|d| (d.id(), d.uuid().ok())).collect();
    let diag = match_targets(&BACKEND, &display_uuids, targets);
    if final_round {
        for d in &diag {
            eprintln!("[shotori] unmatched: {d}");
        }
    }
    targets.iter().all(|(_, d)| d.is_some())
}

/// Pure matching pass: pair each unmatched capture with an unclaimed display
/// whose UUID matches [`DesktopBackend::display_uuid`]. Returns diagnostic messages for any
/// captures still unmatched after this pass.
fn match_targets<C: DisplayTarget>(
    backend: &dyn DesktopBackend,
    displays: &[(DisplayId, Option<Uuid>)],
    targets: &mut [(C, Option<DisplayId>)],
) -> Vec<String> {
    let mut claimed: Vec<DisplayId> = targets.iter().filter_map(|(_, did)| *did).collect();
    let mut diag = Vec::new();
    for (cap, did) in targets.iter_mut() {
        if did.is_some() {
            continue;
        }
        let name = cap.output_name();
        let expected = backend.display_uuid(name);
        if let Some(expected) = expected
            && let Some((id, _)) = displays
                .iter()
                .find(|(id, uuid)| *uuid == Some(expected) && !claimed.contains(id))
        {
            *did = Some(*id);
            claimed.push(*id);
            continue;
        }
        diag.push(format!(
            "{}: expected uuid {:?}, actual displays={:?}",
            name, expected, displays
        ));
    }
    diag
}

/// The GPUI display a capture belongs to, by the `wl_output` name UUID rule.
/// `Window::display` is unreliable for layer-shell windows (the wayland
/// backend only learns their output from a later enter event — measured:
/// it returned `None` mid-session), so anything that must land on the
/// triggering output resolves its display through this instead.
pub(crate) fn display_for_capture(cap: &Capture, cx: &App) -> Option<DisplayId> {
    let expected = BACKEND.display_uuid(&cap.output_name)?;
    cx.displays()
        .into_iter()
        .find(|d| d.uuid().ok() == Some(expected))
        .map(|d| d.id())
}

// tests deliberately avoids `use super::*`: the parent module's
// `use gpui_kit::*` pulls gpui's test macro in and shadows the built-in
// #[test] (see the comment in selection.rs)
#[cfg(test)]
mod tests {
    use super::{BACKEND, DesktopBackend, match_targets};
    use crate::platform::capture::Capture;
    use gpui_kit::DisplayId;
    use uuid::Uuid;

    fn named_cap(name: &str, pos: (i32, i32), scale: f32) -> Capture {
        let mut cap = Capture::for_test(pos, scale);
        cap.output_name = name.into();
        cap
    }

    fn display(id: u64, name: &str) -> (DisplayId, Option<Uuid>) {
        (
            DisplayId::new(id),
            Some(Uuid::new_v5(&Uuid::NAMESPACE_DNS, name.as_bytes())),
        )
    }

    #[test]
    fn backend_identity_matches_only_the_remaining_display() {
        use crate::platform::capture::{DisplayGeometry, Synthetic};
        let backend = Synthetic(|| unreachable!("matching must not capture"));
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
        let diag = match_targets(&backend, &[(DisplayId::new(7), Some(id))], &mut targets);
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
            (named_cap("DP-1", (0, 0), 1.), None),
            (named_cap("HDMI-A-1", (1920, 0), 2.), None),
            (named_cap("DP-2", (-720, -100), 2.), None),
        ];
        let displays = vec![
            display(30, "DP-2"),
            display(20, "HDMI-A-1"),
            display(10, "DP-1"),
        ];

        let diag = match_targets(&BACKEND, &displays, &mut targets);
        assert!(diag.is_empty());
        assert_eq!(targets[0].1, Some(DisplayId::new(10)));
        assert_eq!(targets[1].1, Some(DisplayId::new(20)));
        assert_eq!(targets[2].1, Some(DisplayId::new(30)));
    }

    #[test]
    fn empty_output_name_never_matches() {
        assert_eq!(BACKEND.display_uuid(""), None);

        let mut targets = vec![(named_cap("", (0, 0), 1.), None)];
        let displays = vec![(DisplayId::new(1), None), display(2, "DP-1")];

        let diag = match_targets(&BACKEND, &displays, &mut targets);
        assert_eq!(targets[0].1, None);
        assert_eq!(diag.len(), 1);
    }

    #[test]
    fn missing_display_uuid_stays_unmatched_without_guessing() {
        // Compositor without wl_output v4 leaves display.uuid() = Err -> None.
        // We must not guess or randomly assign another monitor's DisplayId.
        let mut targets = vec![
            (named_cap("DP-1", (0, 0), 1.), None),
            (named_cap("HDMI-A-1", (1920, 0), 1.), None),
        ];
        let displays = vec![(DisplayId::new(1), None), (DisplayId::new(2), None)];

        let diag = match_targets(&BACKEND, &displays, &mut targets);
        assert_eq!(targets[0].1, None);
        assert_eq!(targets[1].1, None);
        assert_eq!(diag.len(), 2);
    }

    #[test]
    fn incremental_display_arrival_preserves_prior_matches() {
        // Round 1 sees only DP-1; round 2 sees both outputs.
        let mut targets = vec![
            (named_cap("DP-1", (0, 0), 1.), None),
            (named_cap("HDMI-A-1", (1920, 0), 1.), None),
        ];

        let diag1 = match_targets(&BACKEND, &[display(10, "DP-1")], &mut targets);
        assert_eq!(targets[0].1, Some(DisplayId::new(10)));
        assert_eq!(targets[1].1, None);
        assert_eq!(diag1.len(), 1);

        let diag2 = match_targets(
            &BACKEND,
            &[display(20, "HDMI-A-1"), display(10, "DP-1")],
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
            (named_cap("DP-1", (0, 0), 1.), None),
            (named_cap("DP-1", (1920, 0), 1.), None),
        ];
        let displays = vec![display(10, "DP-1")];

        let diag = match_targets(&BACKEND, &displays, &mut targets);
        assert_eq!(targets[0].1, Some(DisplayId::new(10)));
        assert_eq!(targets[1].1, None);
        assert_eq!(diag.len(), 1);
    }
}
