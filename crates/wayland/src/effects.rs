//! Temporary compositor transparency & blur guard for captures and long screenshots.
//!
//! Semi-transparent and blurred windows leave the stationary wallpaper or
//! underlying window visible behind foreground content (which confuses the
//! scroll stitcher or leaks backdrop into static screenshots when
//! `[capture] disable_transparency = true`).
//!
//! The shared guard runs right before capturing and its [`Drop`]
//! restores state immediately when the capture or scroll session ends
//! (before overlays open, pins stay alive, or a portal save dialog opens).
//!
//! Built-in `Auto` mode only touches compositors whose prior state can be
//! restored cleanly:
//! - **Hyprland** (`HYPRLAND_INSTANCE_SIGNATURE`): queries `j/getoption` for
//!   `decoration:blur:enabled` and `decoration:{active,inactive,fullscreen}_opacity`,
//!   sets only the modified options to opaque/unblurred, and restores the exact
//!   original values on drop.
//! - **niri** (`NIRI_SOCKET`): toggles `ToggleWindowRuleOpacity` on visible
//!   active-workspace windows (scoped to the capture rect for scroll capture,
//!   or across all outputs for full-screen capture; falling back to unpositioned
//!   active-workspace windows on niri ≤ 26.04) and toggles the exact same
//!   window IDs back on drop.
//! - **KDE KWin** (session D-Bus `org.kde.KWin /Effects`): if `blur` is loaded,
//!   unloads it for the capture and reloads it on drop.
//!
//! Compositors without a queryable/reversible IPC (e.g. SwayFX) and client-side
//! transparency (e.g. terminal self-rendered alpha) are handled via `Custom`
//! enter/exit shell commands.

use platform::effects::Restore;
use platform::effects::{CaptureRegion, EffectsScope};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;
use system::effects::log_tag;

use niri_ipc::{Action, Output, Reply, Request, Response, Window, Workspace};
use serde_json::Value;

/// Repaint grace period after compositor effects are modified so the
/// compositor renders opaque windows before screencopy grabs a frame.
pub const EFFECTS_SETTLE_DELAY: Duration = Duration::from_millis(120);

/// Hard cap for KWin D-Bus calls (matches `windowsnap`'s 1 s IPC ceiling).
const DBUS_TIMEOUT: Duration = Duration::from_secs(1);

/// Name of the detected built-in compositor supported by `Auto` mode, if any.
/// Used by the Settings UI to tell the user whether their current desktop is
/// handled automatically or needs `Custom` commands.
pub fn detected_builtin_compositor() -> Option<&'static str> {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        return Some("Hyprland");
    }
    if std::env::var_os(niri_ipc::socket::SOCKET_PATH_ENV).is_some() {
        return Some("niri");
    }
    if is_kde_session_env() {
        return Some("KDE KWin");
    }
    None
}

fn is_kde_session_env() -> bool {
    is_kde_session(
        std::env::var_os("KDE_FULL_SESSION").is_some(),
        std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
        std::env::var("XDG_SESSION_DESKTOP").ok().as_deref(),
    )
}

fn is_kde_session(
    kde_full_session: bool,
    current_desktop: Option<&str>,
    session_desktop: Option<&str>,
) -> bool {
    if kde_full_session {
        return true;
    }
    let mentions_kde = |s: &str| {
        let lower = s.to_ascii_lowercase();
        lower.contains("kde") || lower.contains("plasma")
    };
    current_desktop.is_some_and(mentions_kde) || session_desktop.is_some_and(mentions_kde)
}

// ── Auto dispatch ────────────────────────────────────────────────────

pub fn enter_auto(scope: &EffectsScope) -> Option<Restore> {
    let tag = log_tag(scope);
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
        return enter_hyprland(tag);
    }
    if std::env::var_os(niri_ipc::socket::SOCKET_PATH_ENV).is_some() {
        return enter_niri(scope);
    }
    if is_kde_session_env() {
        return enter_kwin_blur(tag);
    }
    None
}

// ── Hyprland ─────────────────────────────────────────────────────────

const HYPR_BLUR: &str = "decoration:blur:enabled";
const HYPR_ACTIVE_OPACITY: &str = "decoration:active_opacity";
const HYPR_INACTIVE_OPACITY: &str = "decoration:inactive_opacity";
const HYPR_FULLSCREEN_OPACITY: &str = "decoration:fullscreen_opacity";

fn parse_hyprland_bool(json: &str) -> Option<bool> {
    let v: Value = serde_json::from_str(json).ok()?;
    if let Some(b) = v.get("bool").and_then(Value::as_bool) {
        return Some(b);
    }
    v.get("int").and_then(Value::as_i64).map(|i| i != 0)
}

fn parse_hyprland_float(json: &str) -> Option<f64> {
    let v: Value = serde_json::from_str(json).ok()?;
    v.get("float")
        .and_then(Value::as_f64)
        .filter(|f| f.is_finite())
}

/// Decide which Hyprland `decoration:*` options need temporarily overriding
/// and what value to restore for each. Pure, unit-tested.
fn plan_hyprland_overrides(
    blur_enabled: Option<bool>,
    active_opacity: Option<f64>,
    inactive_opacity: Option<f64>,
    fullscreen_opacity: Option<f64>,
) -> Vec<(&'static str, &'static str, String)> {
    let mut plan = Vec::new();
    if blur_enabled == Some(true) {
        plan.push((HYPR_BLUR, "false", "true".to_owned()));
    }
    for (opt, current) in [
        (HYPR_ACTIVE_OPACITY, active_opacity),
        (HYPR_INACTIVE_OPACITY, inactive_opacity),
        (HYPR_FULLSCREEN_OPACITY, fullscreen_opacity),
    ] {
        if let Some(val) = current
            && (0.0..0.9999).contains(&val)
        {
            plan.push((opt, "1.0", format!("{val:.6}")));
        }
    }
    plan
}

fn hyprland_keyword_ok(reply: &str) -> bool {
    let trimmed = reply.trim();
    !trimmed.is_empty() && !trimmed.to_ascii_lowercase().contains("err")
}

fn enter_hyprland(tag: &'static str) -> Option<Restore> {
    use crate::windowsnap::hyprland::ipc_request;

    let blur = ipc_request(&format!("j/getoption {HYPR_BLUR}"))
        .as_deref()
        .and_then(parse_hyprland_bool);
    let active = ipc_request(&format!("j/getoption {HYPR_ACTIVE_OPACITY}"))
        .as_deref()
        .and_then(parse_hyprland_float);
    let inactive = ipc_request(&format!("j/getoption {HYPR_INACTIVE_OPACITY}"))
        .as_deref()
        .and_then(parse_hyprland_float);
    let fullscreen = ipc_request(&format!("j/getoption {HYPR_FULLSCREEN_OPACITY}"))
        .as_deref()
        .and_then(parse_hyprland_float);

    let plan = plan_hyprland_overrides(blur, active, inactive, fullscreen);
    if plan.is_empty() {
        return None;
    }

    let mut applied = Vec::new();
    for (opt, disable_val, restore_val) in plan {
        match ipc_request(&format!("keyword {opt} {disable_val}")) {
            Some(reply) if hyprland_keyword_ok(&reply) => {
                applied.push((opt, restore_val));
            }
            other => {
                eprintln!(
                    "[shotori] {tag}: Hyprland `keyword {opt} {disable_val}` did not succeed ({other:?})"
                );
            }
        }
    }
    if applied.is_empty() {
        return None;
    }
    println!(
        "[shotori] {tag}: temporarily disabled Hyprland transparency/blur ({} option(s))",
        applied.len()
    );
    Some(Box::new(move || restore_hyprland(tag, &applied)))
}

fn restore_hyprland(tag: &'static str, pairs: &[(&'static str, String)]) {
    use crate::windowsnap::hyprland::ipc_request;

    for (opt, orig_val) in pairs {
        if let Some(reply) = ipc_request(&format!("keyword {opt} {orig_val}")) {
            if !hyprland_keyword_ok(&reply) {
                eprintln!(
                    "[shotori] {tag}: Hyprland restore `keyword {opt} {orig_val}` replied {reply:?}"
                );
            }
        } else {
            eprintln!("[shotori] {tag}: Hyprland restore `keyword {opt} {orig_val}` failed");
        }
    }
}

// ── niri ─────────────────────────────────────────────────────────────

fn connect_niri() -> Option<BufReader<UnixStream>> {
    let path = std::env::var_os(niri_ipc::socket::SOCKET_PATH_ENV)?;
    let stream = UnixStream::connect(path).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(800)))
        .ok()?;
    stream
        .set_write_timeout(Some(Duration::from_millis(800)))
        .ok()?;
    Some(BufReader::new(stream))
}

fn niri_send(socket: &mut BufReader<UnixStream>, request: Request) -> Option<Reply> {
    let mut buf = serde_json::to_string(&request).ok()?;
    buf.push('\n');
    socket.get_mut().write_all(buf.as_bytes()).ok()?;
    buf.clear();
    socket.read_line(&mut buf).ok()?;
    serde_json::from_str(&buf).ok()
}

fn niri_output_logical_bounds(
    outputs: &HashMap<String, Output>,
    output_name: &str,
) -> Option<(f64, f64)> {
    outputs
        .get(output_name)
        .and_then(|o| o.logical)
        .map(|l| (l.width as f64, l.height as f64))
}

/// Visible output-local bounds `(x0, y0, x1, y1)` for a positioned niri window,
/// clipped to `output_bounds` when known. Returns `None` when the window is
/// unpositioned (`tile_pos_in_workspace_view == None`), degenerate, or scrolled
/// completely off-screen.
fn niri_window_visible_rect(
    w: &Window,
    output_bounds: Option<(f64, f64)>,
) -> Option<(f64, f64, f64, f64)> {
    let layout = &w.layout;
    let (vx, vy) = layout.tile_pos_in_workspace_view?;
    let (ww, wh) = layout.window_size;
    if ww <= 0 || wh <= 0 {
        return None;
    }
    let raw_x0 = vx + layout.window_offset_in_tile.0;
    let raw_y0 = vy + layout.window_offset_in_tile.1;
    let raw_x1 = raw_x0 + f64::from(ww);
    let raw_y1 = raw_y0 + f64::from(wh);
    let (x0, y0, x1, y1) = match output_bounds {
        Some((ow, oh)) => (
            raw_x0.max(0.0),
            raw_y0.max(0.0),
            raw_x1.min(ow),
            raw_y1.min(oh),
        ),
        None => (raw_x0, raw_y0, raw_x1, raw_y1),
    };
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// Choose which niri window IDs on `output_name`'s active workspace should have
/// `ToggleWindowRuleOpacity` toggled for `rect` (output-local logical px).
///
/// - When windows carry `tile_pos_in_workspace_view` (all floating windows,
///   plus visible tiled columns on niri > 26.04), any window intersecting
///   `rect` is selected.
/// - When no positioned window intersects `rect` (e.g. tiled columns on
///   niri ≤ 26.04 where `tile_pos_in_workspace_view` is `None`), falls back to
///   all unpositioned windows on `output_name`'s active workspace so side-by-side
///   or unfocused columns under the selection still turn opaque and restore
///   symmetrically.
fn select_niri_window_ids(
    windows: &[Window],
    workspaces: &[Workspace],
    outputs: &HashMap<String, Output>,
    output_name: &str,
    rect: CaptureRegion,
) -> Vec<u64> {
    let active_ws_ids: Vec<u64> = workspaces
        .iter()
        .filter(|ws| ws.is_active && ws.output.as_deref() == Some(output_name))
        .map(|ws| ws.id)
        .collect();
    if active_ws_ids.is_empty() {
        return Vec::new();
    }
    let output_bounds = niri_output_logical_bounds(outputs, output_name);

    let rx0 = f64::from(rect.x);
    let ry0 = f64::from(rect.y);
    let rx1 = f64::from(rect.x.saturating_add(rect.width));
    let ry1 = f64::from(rect.y.saturating_add(rect.height));

    let mut intersecting = Vec::new();
    let mut unpositioned = Vec::new();

    for w in windows {
        let Some(ws_id) = w.workspace_id else {
            continue;
        };
        if !active_ws_ids.contains(&ws_id) {
            continue;
        }
        if w.layout.tile_pos_in_workspace_view.is_some() {
            if let Some((x0, y0, x1, y1)) = niri_window_visible_rect(w, output_bounds)
                && x0 < rx1
                && x1 > rx0
                && y0 < ry1
                && y1 > ry0
            {
                intersecting.push(w.id);
            }
        } else {
            unpositioned.push(w.id);
        }
    }

    if !intersecting.is_empty() {
        intersecting
    } else {
        unpositioned
    }
}

/// Choose which niri window IDs across ALL outputs' active workspaces should
/// have `ToggleWindowRuleOpacity` toggled for a full-desktop screenshot.
///
/// Includes visible positioned tiled/floating windows (skipping scrolled-away
/// off-screen columns) as well as unpositioned active-workspace windows on
/// legacy niri ≤ 26.04.
fn select_niri_window_ids_all_outputs(
    windows: &[Window],
    workspaces: &[Workspace],
    outputs: &HashMap<String, Output>,
) -> Vec<u64> {
    let active_ws_bounds: HashMap<u64, Option<(f64, f64)>> = workspaces
        .iter()
        .filter(|ws| ws.is_active)
        .map(|ws| {
            let bounds = ws
                .output
                .as_deref()
                .and_then(|name| niri_output_logical_bounds(outputs, name));
            (ws.id, bounds)
        })
        .collect();
    if active_ws_bounds.is_empty() {
        return Vec::new();
    }

    let mut ids = Vec::new();
    for w in windows {
        let Some(ws_id) = w.workspace_id else {
            continue;
        };
        let Some(&output_bounds) = active_ws_bounds.get(&ws_id) else {
            continue;
        };
        if w.layout.tile_pos_in_workspace_view.is_some() {
            if niri_window_visible_rect(w, output_bounds).is_some() {
                ids.push(w.id);
            }
        } else {
            ids.push(w.id);
        }
    }
    ids
}

fn enter_niri(scope: &EffectsScope) -> Option<Restore> {
    let tag = log_tag(scope);
    let mut socket = connect_niri()?;
    let windows = match niri_send(&mut socket, Request::Windows) {
        Some(Reply::Ok(Response::Windows(v))) => v,
        _ => return None,
    };
    let workspaces = match niri_send(&mut socket, Request::Workspaces) {
        Some(Reply::Ok(Response::Workspaces(v))) => v,
        _ => return None,
    };
    let outputs = match niri_send(&mut socket, Request::Outputs) {
        Some(Reply::Ok(Response::Outputs(v))) => v,
        _ => return None,
    };

    let targets = match scope {
        EffectsScope::AllOutputs => {
            select_niri_window_ids_all_outputs(&windows, &workspaces, &outputs)
        }
        EffectsScope::ScrollRegion { output, rect } => {
            select_niri_window_ids(&windows, &workspaces, &outputs, output, *rect)
        }
    };
    if targets.is_empty() {
        return None;
    }

    let mut toggled = Vec::new();
    for id in targets {
        match niri_send(
            &mut socket,
            Request::Action(Action::ToggleWindowRuleOpacity { id: Some(id) }),
        ) {
            Some(Reply::Ok(_)) => toggled.push(id),
            other => {
                eprintln!(
                    "[shotori] {tag}: niri ToggleWindowRuleOpacity(id={id}) failed: {other:?}"
                );
            }
        }
    }
    if toggled.is_empty() {
        return None;
    }
    println!(
        "[shotori] {tag}: toggled niri window-rule opacity for {} window(s)",
        toggled.len()
    );
    Some(Box::new(move || restore_niri(tag, &toggled)))
}

fn restore_niri(tag: &'static str, ids: &[u64]) {
    let Some(mut socket) = connect_niri() else {
        eprintln!("[shotori] {tag}: could not reconnect to niri to restore window opacity");
        return;
    };
    for &id in ids {
        if !matches!(
            niri_send(
                &mut socket,
                Request::Action(Action::ToggleWindowRuleOpacity { id: Some(id) }),
            ),
            Some(Reply::Ok(_))
        ) {
            eprintln!("[shotori] {tag}: failed to restore niri opacity for window {id}");
        }
    }
}

// ── KDE KWin (session D-Bus) ─────────────────────────────────────────

fn run_with_timeout<T: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> T + Send + 'static,
    late: impl FnOnce(T) + Send + 'static,
) -> Option<T> {
    // A buffered send could succeed just as recv_timeout expires, losing
    // ownership of the restore action. Require a synchronous handoff.
    let (tx, rx) = std::sync::mpsc::sync_channel(0);
    std::thread::spawn(move || {
        if let Err(err) = tx.send(f()) {
            late(err.0);
        }
    });
    rx.recv_timeout(timeout).ok()
}

fn enter_kwin_blur(tag: &'static str) -> Option<Restore> {
    let unloaded = run_with_timeout(
        DBUS_TIMEOUT,
        || -> Result<bool, zbus::Error> {
            let conn = zbus::blocking::Connection::session()?;
            let reply = conn.call_method(
                Some("org.kde.KWin"),
                "/Effects",
                Some("org.kde.kwin.Effects"),
                "isEffectLoaded",
                &("blur",),
            )?;
            let loaded: bool = reply.body().deserialize()?;
            if !loaded {
                return Ok(false);
            }
            conn.call_method(
                Some("org.kde.KWin"),
                "/Effects",
                Some("org.kde.kwin.Effects"),
                "unloadEffect",
                &("blur",),
            )?;
            Ok(true)
        },
        move |result| {
            if let Ok(true) = result {
                restore_kwin_blur(tag);
            }
        },
    );

    match unloaded {
        Some(Ok(true)) => {
            println!("[shotori] {tag}: temporarily unloaded KDE KWin blur effect");
            Some(Box::new(move || restore_kwin_blur(tag)))
        }
        Some(Ok(false)) => None,
        Some(Err(e)) => {
            eprintln!("[shotori] {tag}: KDE KWin blur check/unload failed: {e}");
            None
        }
        None => {
            eprintln!("[shotori] {tag}: KDE KWin D-Bus call timed out");
            None
        }
    }
}

fn restore_kwin_blur(tag: &'static str) {
    let res = run_with_timeout(
        DBUS_TIMEOUT,
        || -> Result<(), zbus::Error> {
            let conn = zbus::blocking::Connection::session()?;
            conn.call_method(
                Some("org.kde.KWin"),
                "/Effects",
                Some("org.kde.kwin.Effects"),
                "loadEffect",
                &("blur",),
            )?;
            Ok(())
        },
        move |result| {
            if let Err(err) = result {
                eprintln!("[shotori] {tag}: late KWin restore failed: {err}");
            }
        },
    );
    match res {
        Some(Ok(())) => {}
        Some(Err(e)) => eprintln!("[shotori] {tag}: KDE KWin blur restore failed: {e}"),
        None => eprintln!("[shotori] {tag}: KDE KWin blur restore timed out"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_returns_late_effect_to_worker_for_restoration() {
        let (release, wait) = std::sync::mpsc::channel();
        let (restored, done) = std::sync::mpsc::channel();
        assert_eq!(
            run_with_timeout(
                Duration::ZERO,
                move || wait.recv().unwrap(),
                move |value| restored.send(value).unwrap()
            ),
            None
        );
        release.send(true).unwrap();
        assert!(done.recv_timeout(Duration::from_secs(2)).unwrap());
    }

    #[test]
    fn hyprland_parsers_and_override_planner_handle_all_option_states() {
        assert_eq!(
            parse_hyprland_bool(r#"{"option":"decoration:blur:enabled","int":1,"str":"1"}"#),
            Some(true)
        );
        assert_eq!(
            parse_hyprland_bool(r#"{"option":"decoration:blur:enabled","int":0,"str":"0"}"#),
            Some(false)
        );
        assert_eq!(parse_hyprland_bool(r#"{"bool":true}"#), Some(true));
        assert_eq!(parse_hyprland_bool("not json"), None);

        assert_eq!(
            parse_hyprland_float(r#"{"option":"decoration:active_opacity","float":0.85}"#),
            Some(0.85)
        );
        assert_eq!(parse_hyprland_float(r#"{"float":"bad"}"#), None);

        // Already opaque and blur off → no overrides needed.
        assert!(plan_hyprland_overrides(Some(false), Some(1.0), Some(1.0), Some(1.0)).is_empty());

        // Blur on + translucent active/inactive + opaque fullscreen → only the 3 active ones.
        let plan = plan_hyprland_overrides(Some(true), Some(0.9), Some(0.8), Some(1.0));
        assert_eq!(
            plan,
            vec![
                (HYPR_BLUR, "false", "true".to_owned()),
                (HYPR_ACTIVE_OPACITY, "1.0", "0.900000".to_owned()),
                (HYPR_INACTIVE_OPACITY, "1.0", "0.800000".to_owned()),
            ]
        );
        assert!(hyprland_keyword_ok("ok\n"));
        assert!(!hyprland_keyword_ok(""));
        assert!(!hyprland_keyword_ok("config option does not exist error"));
    }

    #[test]
    fn niri_selection_picks_intersecting_positioned_windows_and_falls_back_on_legacy_tiles() {
        let outputs: HashMap<String, Output> = [(
            "HDMI-A-1".to_owned(),
            serde_json::from_str(
                r#"{"name":"HDMI-A-1","make":"","model":"","serial":null,
                    "physical_size":[540,300],"modes":[],"current_mode":1,"is_custom_mode":false,
                    "vrr_supported":false,"vrr_enabled":false,
                    "logical":{"x":0,"y":0,"width":1920,"height":1080,"scale":1.0,"transform":"Normal"}}"#,
            )
            .unwrap(),
        )]
        .into_iter()
        .collect();
        let workspaces: Vec<Workspace> = vec![
            serde_json::from_str(
                r#"{"id":1,"idx":1,"name":"1","output":"HDMI-A-1","is_urgent":false,
                    "is_active":true,"is_focused":true,"active_window_id":10}"#,
            )
            .unwrap(),
            serde_json::from_str(
                r#"{"id":2,"idx":2,"name":"2","output":"HDMI-A-1","is_urgent":false,
                    "is_active":false,"is_focused":false,"active_window_id":99}"#,
            )
            .unwrap(),
        ];

        // Modern niri (positioned tiled + floating) + inactive workspace window.
        let modern_windows: Vec<Window> = vec![
            serde_json::from_str(
                r#"{"id":10,"title":"left","app_id":"kitty","pid":1,"workspace_id":1,
                    "is_focused":true,"is_floating":false,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":[1,1],"tile_size":[900.0,1000.0],
                    "window_size":[900,1000],"tile_pos_in_workspace_view":[10.0,20.0],
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
            serde_json::from_str(
                r#"{"id":11,"title":"right","app_id":"zen","pid":1,"workspace_id":1,
                    "is_focused":false,"is_floating":false,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":[2,1],"tile_size":[900.0,1000.0],
                    "window_size":[900,1000],"tile_pos_in_workspace_view":[950.0,20.0],
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
            serde_json::from_str(
                r#"{"id":99,"title":"hidden","app_id":"foot","pid":1,"workspace_id":2,
                    "is_focused":false,"is_floating":false,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":[1,1],"tile_size":[900.0,1000.0],
                    "window_size":[900,1000],"tile_pos_in_workspace_view":[10.0,20.0],
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
        ];

        let rect_right = CaptureRegion {
            x: 1000,
            y: 100,
            width: 500,
            height: 600,
        };
        assert_eq!(
            select_niri_window_ids(
                &modern_windows,
                &workspaces,
                &outputs,
                "HDMI-A-1",
                rect_right
            ),
            vec![11]
        );

        // Legacy niri <= 26.04: tiled windows report tile_pos_in_workspace_view = null.
        let legacy_windows: Vec<Window> = vec![
            serde_json::from_str(
                r#"{"id":20,"title":"tile1","app_id":"kitty","pid":1,"workspace_id":1,
                    "is_focused":true,"is_floating":false,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":[1,1],"tile_size":[900.0,1000.0],
                    "window_size":[900,1000],"tile_pos_in_workspace_view":null,
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
            serde_json::from_str(
                r#"{"id":21,"title":"tile2","app_id":"zen","pid":1,"workspace_id":1,
                    "is_focused":false,"is_floating":false,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":[2,1],"tile_size":[900.0,1000.0],
                    "window_size":[900,1000],"tile_pos_in_workspace_view":null,
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
            serde_json::from_str(
                r#"{"id":22,"title":"float-elsewhere","app_id":"imv","pid":1,"workspace_id":1,
                    "is_focused":false,"is_floating":true,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":null,"tile_size":[200.0,200.0],
                    "window_size":[200,200],"tile_pos_in_workspace_view":[10.0,10.0],
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
        ];
        // Selection outside the floating window falls back to the unpositioned tiled windows.
        assert_eq!(
            select_niri_window_ids(
                &legacy_windows,
                &workspaces,
                &outputs,
                "HDMI-A-1",
                rect_right
            ),
            vec![20, 21]
        );
        // Selection inside the floating window targets only that floating window.
        let rect_float = CaptureRegion {
            x: 20,
            y: 20,
            width: 100,
            height: 100,
        };
        assert_eq!(
            select_niri_window_ids(
                &legacy_windows,
                &workspaces,
                &outputs,
                "HDMI-A-1",
                rect_float
            ),
            vec![22]
        );
    }

    #[test]
    fn niri_all_outputs_selection_picks_visible_and_legacy_windows_across_active_workspaces() {
        let outputs: HashMap<String, Output> = [
            (
                "HDMI-A-1".to_owned(),
                serde_json::from_str(
                    r#"{"name":"HDMI-A-1","make":"","model":"","serial":null,
                        "physical_size":[540,300],"modes":[],"current_mode":1,"is_custom_mode":false,
                        "vrr_supported":false,"vrr_enabled":false,
                        "logical":{"x":0,"y":0,"width":1920,"height":1080,"scale":1.0,"transform":"Normal"}}"#,
                )
                .unwrap(),
            ),
            (
                "DP-1".to_owned(),
                serde_json::from_str(
                    r#"{"name":"DP-1","make":"","model":"","serial":null,
                        "physical_size":[600,340],"modes":[],"current_mode":1,"is_custom_mode":false,
                        "vrr_supported":false,"vrr_enabled":false,
                        "logical":{"x":1920,"y":0,"width":2560,"height":1440,"scale":1.0,"transform":"Normal"}}"#,
                )
                .unwrap(),
            ),
        ]
        .into_iter()
        .collect();

        let workspaces: Vec<Workspace> = vec![
            serde_json::from_str(
                r#"{"id":1,"idx":1,"name":"1","output":"HDMI-A-1","is_urgent":false,
                    "is_active":true,"is_focused":true,"active_window_id":10}"#,
            )
            .unwrap(),
            serde_json::from_str(
                r#"{"id":2,"idx":2,"name":"2","output":"HDMI-A-1","is_urgent":false,
                    "is_active":false,"is_focused":false,"active_window_id":99}"#,
            )
            .unwrap(),
            serde_json::from_str(
                r#"{"id":3,"idx":1,"name":"3","output":"DP-1","is_urgent":false,
                    "is_active":true,"is_focused":false,"active_window_id":30}"#,
            )
            .unwrap(),
        ];

        let windows: Vec<Window> = vec![
            // Visible tiled on HDMI-A-1
            serde_json::from_str(
                r#"{"id":10,"title":"visible-tile","app_id":"kitty","pid":1,"workspace_id":1,
                    "is_focused":true,"is_floating":false,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":[1,1],"tile_size":[900.0,1000.0],
                    "window_size":[900,1000],"tile_pos_in_workspace_view":[10.0,20.0],
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
            // Scrolled off-screen to the right on HDMI-A-1 (x >= 1920)
            serde_json::from_str(
                r#"{"id":11,"title":"offscreen-right","app_id":"zen","pid":1,"workspace_id":1,
                    "is_focused":false,"is_floating":false,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":[3,1],"tile_size":[900.0,1000.0],
                    "window_size":[900,1000],"tile_pos_in_workspace_view":[2100.0,20.0],
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
            // Visible floating on HDMI-A-1
            serde_json::from_str(
                r#"{"id":12,"title":"floating","app_id":"imv","pid":1,"workspace_id":1,
                    "is_focused":false,"is_floating":true,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":null,"tile_size":[300.0,200.0],
                    "window_size":[300,200],"tile_pos_in_workspace_view":[400.0,300.0],
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
            // Inactive workspace on HDMI-A-1
            serde_json::from_str(
                r#"{"id":99,"title":"inactive-ws","app_id":"foot","pid":1,"workspace_id":2,
                    "is_focused":false,"is_floating":false,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":[1,1],"tile_size":[900.0,1000.0],
                    "window_size":[900,1000],"tile_pos_in_workspace_view":[10.0,20.0],
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
            // Legacy unpositioned tiled window on active workspace on DP-1
            serde_json::from_str(
                r#"{"id":30,"title":"legacy-dp1","app_id":"alacritty","pid":1,"workspace_id":3,
                    "is_focused":false,"is_floating":false,"is_urgent":false,
                    "layout":{"pos_in_scrolling_layout":[1,1],"tile_size":[1200.0,1400.0],
                    "window_size":[1200,1400],"tile_pos_in_workspace_view":null,
                    "window_offset_in_tile":[0.0,0.0]},"focus_timestamp":null}"#,
            )
            .unwrap(),
        ];

        assert_eq!(
            select_niri_window_ids_all_outputs(&windows, &workspaces, &outputs),
            vec![10, 12, 30]
        );
    }

    #[test]
    fn kde_session_detection_checks_env_hints() {
        assert!(is_kde_session(true, None, None));
        assert!(is_kde_session(false, Some("KDE"), None));
        assert!(is_kde_session(false, Some("ubuntu:Plasma"), None));
        assert!(is_kde_session(false, None, Some("plasmawayland")));
        assert!(!is_kde_session(false, Some("niri"), Some("niri")));
        assert!(!is_kde_session(false, None, None));
    }
}
