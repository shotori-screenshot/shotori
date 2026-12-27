//! Umbriel's window list remembers focus per workspace. Only the separate
//! focused-window query selects a global target. Output focus also works
//! on empty workspaces (#139).

use super::{CompositorSnapshot, SnapRect};
use crate::umbriel::{request, socket_path};
use serde_json::Value;
use std::time::{Duration, Instant};

pub(super) fn query() -> Option<CompositorSnapshot> {
    let path = socket_path()?;
    let deadline = Instant::now() + Duration::from_millis(800);
    snapshot(|cmd| {
        request(&path, cmd, &[], deadline)?
            .get_mut("ok")
            .map(Value::take)
    })
}

fn snapshot(ask: impl Fn(&str) -> Option<Value>) -> Option<CompositorSnapshot> {
    let outputs = ask("outputs")?;
    let mut snapshot = parse_outputs(&outputs)?;
    if let Some(windows) = ask("windows")
        && let Some(windows) = windows.as_array()
        && !windows.is_empty()
    {
        let focus = ask("focused-window");
        let id = focus.as_ref().and_then(|w| w.get("id")?.as_str());
        snapshot.rects = collect(outputs.as_array()?, windows, id);
    }
    Some(snapshot)
}

fn parse_outputs(outputs: &Value) -> Option<CompositorSnapshot> {
    let mut focused_output = None;
    for output in outputs.as_array()? {
        if !output.get("enabled")?.as_bool()? || !output.get("focused")?.as_bool()? {
            continue;
        }
        let name = output.get("name")?.as_str()?;
        if name.is_empty() || focused_output.is_some() {
            return None;
        }
        focused_output = Some(name.to_owned());
    }
    Some(CompositorSnapshot {
        rects: Vec::new(),
        focused_output,
    })
}

fn collect(outputs: &[Value], windows: &[Value], focus: Option<&str>) -> Vec<SnapRect> {
    windows
        .iter()
        .enumerate()
        .filter_map(|(index, window)| {
            let name = window.get("output")?.as_str()?;
            let output = outputs
                .iter()
                .find(|o| o["name"] == name && o["enabled"] == true)?;
            if window["visible"] != true
                || window["minimized"] == true
                || window["tab_hidden"] == true
            {
                return None;
            }
            let scratchpad = window["scratchpad"].as_str().is_some_and(|s| !s.is_empty());
            let pinned = window["pinned"] == true;
            if !scratchpad && !pinned && window["workspace"] != output["active_workspace"] {
                return None;
            }

            // A scrolled tile can still be "visible" but lie partly or wholly
            // over a neighboring monitor. IPC already uses global logical units.
            let coord = |v: &Value| Some(i32::try_from(v.as_i64()?).ok()? as f32);
            let ox = coord(&output["position"]["x"])?;
            let oy = coord(&output["position"]["y"])?;
            let ow = coord(&output["logical_size"]["width"])?;
            let oh = coord(&output["logical_size"]["height"])?;
            let x = coord(&window["x"])?;
            let y = coord(&window["y"])?;
            let w = coord(&window["w"])?;
            let h = coord(&window["h"])?;
            let left = x.max(ox);
            let top = y.max(oy);
            let width = (x + w).min(ox + ow) - left;
            let height = (y + h).min(oy + oh) - top;
            if width <= 0. || height <= 0. {
                return None;
            }

            // The list is most-recent first within a layer. A focused tile
            // can remain underneath an unfocused float or a pinned window.
            let layer: u64 = if scratchpad {
                4
            } else if window["fullscreen"] == true {
                3
            } else if pinned {
                2
            } else {
                u64::from(window["floating"] == true)
            };
            let rank = (layer << 32) | (windows.len() - index) as u64;
            let id = window.get("id")?.as_str()?;
            let focused = !id.is_empty() && Some(id) == focus;
            let pid = window["pid"]
                .as_u64()
                .and_then(|p| u32::try_from(p).ok())
                .filter(|p| *p > 0);
            Some(
                SnapRect::from_xywh(
                    left,
                    top,
                    width,
                    height,
                    window["app_id"].as_str().unwrap_or_default().to_owned(),
                    focused,
                    rank,
                )
                .with_independent_stacking()
                .with_unclipped_bounds(x, y, w, h)
                .with_identity(pid, window["title"].as_str().unwrap_or_default().to_owned()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn output() -> Value {
        json!({"enabled":true, "focused":true, "name":"DP-1", "active_workspace":"ws-1",
               "position":{"x":-800,"y":10},"logical_size":{"width":800,"height":600},"scale":1.25})
    }

    fn tile(id: &str) -> Value {
        json!({"id":id, "output":"DP-1", "workspace":"ws-1", "visible":true,
               "focused":true, "x":-100, "y":20, "w":200, "h":80,
               "app_id":"org.example.Editor", "pid":123, "title":"Editor"})
    }

    #[test]
    fn global_focus_uses_the_seat_even_when_two_workspaces_remember_focus() {
        let mut right = output();
        right["name"] = json!("DP-2");
        right["position"]["x"] = json!(0);
        right["focused"] = json!(false);
        right["active_workspace"] = json!("ws-2");
        let mut other = tile("other");
        other["output"] = json!("DP-2");
        other["workspace"] = json!("ws-2");
        other["x"] = json!(100);
        let snap = snapshot(|cmd| match cmd {
            "outputs" => Some(json!([output(), right])),
            "windows" => Some(json!([other, tile("seat")])),
            "focused-window" => Some(json!({"id":"seat"})),
            _ => panic!("unexpected query"),
        })
        .unwrap();
        assert_eq!(snap.rects.len(), 2);
        assert!(!snap.rects[0].focused);
        let w = snap.focused_window().unwrap();
        assert_eq!((w.x, w.y, w.width, w.height), (-100., 20., 100., 80.));
        assert_eq!(f32::from(w.unclipped_bounds.size.width), 200.);
        assert_eq!(
            (w.app_id.as_str(), w.pid, w.title.as_str()),
            ("org.example.Editor", Some(123), "Editor")
        );
    }

    #[test]
    fn missing_window_or_focus_replies_never_promote_remembered_focus() {
        for windows in [None, Some(json!([tile("old")]))] {
            let snap = snapshot(|cmd| match cmd {
                "outputs" => Some(json!([output()])),
                "windows" => windows.clone(),
                _ => None,
            })
            .unwrap();
            assert_eq!(snap.focused_output.as_deref(), Some("DP-1"));
            assert_eq!(snap.rects.len(), usize::from(windows.is_some()));
            assert!(snap.focused_window().is_none());
        }
    }

    #[test]
    fn hidden_stale_and_offscreen_windows_are_not_snap_targets() {
        for (key, value) in [
            ("visible", json!(false)),
            ("tab_hidden", json!(true)),
            ("minimized", json!(true)),
            ("workspace", json!("inactive")),
            ("output", json!("gone")),
            ("w", json!(0)),
            ("x", json!(0)),
            ("y", json!(610)),
            ("h", Value::Null),
        ] {
            let mut w = tile("old");
            w[key] = value;
            assert!(collect(&[output()], &[w], Some("old")).is_empty(), "{key}");
        }
        let mut hidden = output();
        hidden["enabled"] = json!(false);
        assert!(collect(&[hidden], &[tile("old")], None).is_empty());
    }

    #[test]
    fn floating_window_wins_hover_over_a_focused_tile() {
        let mut floater = tile("float");
        floater["floating"] = json!(true);
        floater["pid"] = json!(-1);
        let rects = collect(&[output()], &[tile("seat"), floater], Some("seat"));
        assert!(rects[0].focused);
        assert_eq!(rects[1].pid, None);
        assert_eq!(platform::windowsnap::hit_test(&rects, (-50., 40.)), Some(1));
    }

    #[test]
    fn screen_uses_the_enabled_focused_connector() {
        let reply = serde_json::json!({"ok":[
            {"enabled":true,"focused":false,"name":"DP-1"},
            {"enabled":false,"focused":true,"name":"DP-2"},
            {"enabled":true,"focused":true,"name":"HDMI-A-1","scale":1.25}
        ]});
        let snapshot = parse_outputs(&reply["ok"]).unwrap();
        assert_eq!(snapshot.focused_output.as_deref(), Some("HDMI-A-1"));
        assert!(snapshot.rects.is_empty());
    }

    #[test]
    fn no_focus_is_a_valid_snapshot_even_with_one_output() {
        for reply in [
            r#"{"ok":[]}"#,
            r#"{"ok":[{"enabled":true,"focused":false,"name":"DP-1"}]}"#,
        ] {
            assert_eq!(
                parse_outputs(&serde_json::from_str::<Value>(reply).unwrap()["ok"]),
                Some(CompositorSnapshot::default())
            );
        }
    }

    #[test]
    fn rejects_errors_malformed_and_ambiguous_focus() {
        for reply in [
            r#"{"err":"unavailable"}"#,
            r#"{"ok":{}}"#,
            r#"{"ok":[{"enabled":true,"focused":true}]}"#,
            r#"{"ok":[{"enabled":true,"focused":true,"name":""}]}"#,
            r#"{"ok":[{"enabled":true,"focused":true,"name":"A"},
                     {"enabled":true,"focused":true,"name":"B"}]}"#,
        ] {
            assert!(parse_outputs(&serde_json::from_str::<Value>(reply).unwrap()["ok"]).is_none());
        }
    }
}
