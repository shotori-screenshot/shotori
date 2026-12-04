//! # AT-SPI2 semantic region discovery
//!
//! Queries running applications over the Linux AT-SPI2 D-Bus (`org.a11y.Bus`)
//! and maps their visible widget/DOM bounding boxes into Shotori's
//! desktop-global logical coordinate space.
//!
//! ## Why Wayland needs compositor anchoring
//!
//! Native Wayland clients are isolated from global output coordinates, so
//! `Component.GetExtents(SCREEN)` often reports `(0, 0)`-based or surface-local
//! positions. Here we anchor each AT-SPI2 top-level frame to a compositor
//! [`SnapRect`] (via PID + title/app-id matching) and calibrate a per-window
//! [`WindowTransform`] using `CoordType::Window` (or `CoordType::Screen` for
//! XWayland when its origin matches `SnapRect`), automatically detecting
//! logical-vs-physical scale factors across HiDPI outputs.

use gpui_kit::{Bounds, Pixels, point, px, size};

use super::windowsnap::SnapRect;

/// Semantic category of an AT-SPI2 node mapped to Shotori selection concepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum A11yRole {
    Control,
    Container,
    Image,
    TextBlock,
    Document,
    Other,
}

/// A visible UI or DOM region discovered from the accessibility tree, in
/// desktop-global logical coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct A11yRegion {
    pub bounds: Bounds<Pixels>,
    pub role: A11yRole,
    pub depth: u16,
}

/// Result of a bounded AT-SPI2 discovery pass.
#[derive(Clone, Debug, Default)]
pub struct A11yQueryResult {
    pub regions: Vec<A11yRegion>,
    pub matched_windows: usize,
    pub visited_nodes: usize,
    pub elapsed_ms: u64,
}

/// Query AT-SPI2 for visible UI/DOM regions inside the given compositor windows.
///
/// Intended to run on a dedicated background OS thread so startup and overlay
/// rendering are never blocked. Returns an empty result when AT-SPI2 is
/// unavailable or on non-Linux platforms.
pub fn query_visible_regions(snaps: &[SnapRect]) -> A11yQueryResult {
    #[cfg(target_os = "linux")]
    {
        linux::query_visible_regions(snaps)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = snaps;
        A11yQueryResult::default()
    }
}

/// Normalize an application identifier or accessible name for fuzzy fallback
/// matching (lowercase, strip `.desktop` suffix and reverse-DNS prefixes).
fn normalize_app_token(raw: &str) -> String {
    let trimmed = raw.trim().to_ascii_lowercase();
    let no_desktop = trimmed.strip_suffix(".desktop").unwrap_or(&trimmed);
    let tail = no_desktop.rsplit('.').next().unwrap_or(no_desktop);
    tail.strip_suffix("-browser")
        .or_else(|| tail.strip_suffix("-bin"))
        .unwrap_or(tail)
        .to_owned()
}

/// Match an AT-SPI2 top-level window/frame to an unused compositor [`SnapRect`].
///
/// Exact PID matches take priority (breaking ties for multi-window processes by
/// exact title, substring title, and focus/recency), falling back to normalized
/// application-name matching when PIDs differ (e.g., launcher/wrapper stubs).
fn match_frame_to_snap(
    app_pid: Option<u32>,
    app_name: &str,
    frame_title: &str,
    snaps: &[SnapRect],
    used: &[bool],
) -> Option<usize> {
    let app_tok = normalize_app_token(app_name);
    let frame_title_lc = frame_title.trim().to_ascii_lowercase();

    let mut best: Option<(u8, bool, u64, usize)> = None;
    for (idx, snap) in snaps.iter().enumerate() {
        if used.get(idx).copied().unwrap_or(false) {
            continue;
        }
        let pid_hit = app_pid.is_some() && snap.pid == app_pid;
        let id_tok = normalize_app_token(&snap.app_id);
        let id_hit = !app_tok.is_empty()
            && !id_tok.is_empty()
            && (id_tok == app_tok || id_tok.contains(&app_tok) || app_tok.contains(&id_tok));

        if !pid_hit && !id_hit {
            continue;
        }

        let snap_title_lc = snap.title.trim().to_ascii_lowercase();
        let title_tier: u8 = if !frame_title_lc.is_empty() && !snap_title_lc.is_empty() {
            if frame_title_lc == snap_title_lc {
                3
            } else if snap_title_lc.contains(&frame_title_lc)
                || frame_title_lc.contains(&snap_title_lc)
            {
                2
            } else {
                0
            }
        } else {
            1
        };
        let tier = if pid_hit { 10 + title_tier } else { title_tier };
        let candidate_key = (tier, snap.focused, snap.recency, usize::MAX - idx);
        if best.is_none_or(|b| candidate_key > b) {
            best = Some((tier, snap.focused, snap.recency, idx));
        }
    }
    best.map(|(_, _, _, idx)| idx)
}

/// AT-SPI2 coordinate mode used to query children of a matched window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CoordSpace {
    Screen = 0,
    Window = 1,
}

/// Mapping from AT-SPI2 component coordinates to desktop-global logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct WindowTransform {
    coord_space: CoordSpace,
    origin_x: f32,
    origin_y: f32,
    scale_x: f32,
    scale_y: f32,
}

impl WindowTransform {
    fn map_rect(&self, x: i32, y: i32, w: i32, h: i32) -> Option<Bounds<Pixels>> {
        if w <= 0 || h <= 0 {
            return None;
        }
        Some(Bounds {
            origin: point(
                px(self.origin_x + x as f32 * self.scale_x),
                px(self.origin_y + y as f32 * self.scale_y),
            ),
            size: size(px(w as f32 * self.scale_x), px(h as f32 * self.scale_y)),
        })
    }
}

/// Calibrate how an AT-SPI2 frame's extents map onto a compositor [`SnapRect`].
///
/// Checks whether `frame_scr` already matches `snap` in global coordinates
/// (typical for XWayland) vs `frame_win` (typical for native Wayland where
/// screen origin is `(0, 0)` or CSD-offset). Also detects physical-vs-logical
/// coordinate scaling when AT-SPI2 reports scaled toolkit pixels.
fn calibrate_window_transform(
    frame_win: (i32, i32, i32, i32),
    frame_scr: (i32, i32, i32, i32),
    snap: Bounds<Pixels>,
) -> WindowTransform {
    let snap_x = f32::from(snap.origin.x);
    let snap_y = f32::from(snap.origin.y);
    let snap_w = f32::from(snap.size.width).max(1.0);
    let snap_h = f32::from(snap.size.height).max(1.0);

    // Prefer Window coordinates when available and positive in size; fall back
    // to Screen coordinates only when Window extents are invalid.
    let (coord_space, fw, fh) = if frame_win.2 > 0 && frame_win.3 > 0 {
        // If `frame_scr` matches the global snap origin (e.g. XWayland on a
        // non-zero monitor or floating window), Screen coords map 1:1 with
        // fewer CSD-offset surprises.
        let (sx, sy, sw, sh) = frame_scr;
        let scr_scale_x = if sw > 0 { snap_w / sw as f32 } else { 1.0 };
        let scr_scale_y = if sh > 0 { snap_h / sh as f32 } else { 1.0 };
        let scr_matches_origin = sw > 0
            && sh > 0
            && (sx as f32 * scr_scale_x - snap_x).abs() <= 4.0
            && (sy as f32 * scr_scale_y - snap_y).abs() <= 4.0
            && (snap_x.abs() > 2.0 || snap_y.abs() > 2.0);
        if scr_matches_origin {
            (CoordSpace::Screen, sw, sh)
        } else {
            (CoordSpace::Window, frame_win.2, frame_win.3)
        }
    } else {
        (CoordSpace::Screen, frame_scr.2.max(1), frame_scr.3.max(1))
    };

    let rx = snap_w / fw.max(1) as f32;
    let ry = snap_h / fh.max(1) as f32;
    // Detect uniform HiDPI mismatch (e.g. 1.5x or 2.0x physical-to-logical, or
    // vice versa). Small differences inside 0.90..=1.10 are usually CSD shadow
    // margins and stay 1:1.
    let (scale_x, scale_y) =
        if (rx - ry).abs() <= 0.08 && !(0.90..=1.10).contains(&((rx + ry) * 0.5)) {
            let s = (rx + ry) * 0.5;
            (s, s)
        } else {
            (1.0, 1.0)
        };

    let (raw_ox, raw_oy) = match coord_space {
        CoordSpace::Window => (frame_win.0, frame_win.1),
        CoordSpace::Screen => (frame_scr.0, frame_scr.1),
    };
    let origin_x = match coord_space {
        CoordSpace::Window => snap_x - raw_ox as f32 * scale_x,
        CoordSpace::Screen => {
            if (raw_ox as f32 * scale_x - snap_x).abs() <= 48.0 {
                0.0
            } else {
                snap_x - raw_ox as f32 * scale_x
            }
        }
    };
    let origin_y = match coord_space {
        CoordSpace::Window => snap_y - raw_oy as f32 * scale_y,
        CoordSpace::Screen => {
            if (raw_oy as f32 * scale_y - snap_y).abs() <= 48.0 {
                0.0
            } else {
                snap_y - raw_oy as f32 * scale_y
            }
        }
    };

    WindowTransform {
        coord_space,
        origin_x,
        origin_y,
        scale_x,
        scale_y,
    }
}

/// Bounds of all compositor windows stacked strictly ABOVE `snaps[owner_ix]`.
fn higher_z_occluders(snaps: &[SnapRect], owner_ix: usize) -> Vec<Bounds<Pixels>> {
    let owner = &snaps[owner_ix];
    snaps
        .iter()
        .enumerate()
        .filter(|&(idx, other)| {
            idx != owner_ix && (other.focused, other.recency) > (owner.focused, owner.recency)
        })
        .map(|(_, other)| other.bounds)
        .collect()
}

fn rect_area(b: Bounds<Pixels>) -> f32 {
    f32::from(b.size.width).max(0.0) * f32::from(b.size.height).max(0.0)
}

fn nearly_same_bounds(a: Bounds<Pixels>, b: Bounds<Pixels>, tol: f32) -> bool {
    (f32::from(a.origin.x) - f32::from(b.origin.x)).abs() <= tol
        && (f32::from(a.origin.y) - f32::from(b.origin.y)).abs() <= tol
        && (f32::from(a.right()) - f32::from(b.right())).abs() <= tol
        && (f32::from(a.bottom()) - f32::from(b.bottom())).abs() <= tol
}

/// Clip extracted AT-SPI2 regions to `owner_snap.bounds`, reject tiny/full-window
/// duplicates, drop regions occluded by higher-Z windows, and deduplicate
/// near-identical boxes (keeping deeper/more specific nodes).
fn clip_and_filter_regions(
    raw: Vec<A11yRegion>,
    owner_snap: &SnapRect,
    occluders: &[Bounds<Pixels>],
) -> Vec<A11yRegion> {
    let mut kept: Vec<A11yRegion> = Vec::new();
    for mut item in raw {
        let clipped = item.bounds.intersect(&owner_snap.bounds);
        let w = f32::from(clipped.size.width);
        let h = f32::from(clipped.size.height);
        if w < 8.0 || h < 8.0 {
            continue;
        }
        // The outer window frame itself is already represented by `SnapRect`.
        if nearly_same_bounds(clipped, owner_snap.bounds, 3.0) {
            continue;
        }
        // Skip regions whose center is covered by a higher-Z window or >85%
        // of whose area sits behind an occluding window.
        let center = clipped.center();
        let area = w * h;
        let occluded = occluders.iter().any(|occ| {
            if occ.contains(&center) {
                return true;
            }
            let inter = clipped.intersect(occ);
            rect_area(inter) > area * 0.85
        });
        if occluded {
            continue;
        }
        item.bounds = clipped;

        if let Some(existing) = kept
            .iter_mut()
            .find(|other| nearly_same_bounds(other.bounds, item.bounds, 2.0))
        {
            if item.depth > existing.depth
                || (item.depth == existing.depth && item.role == A11yRole::Control)
            {
                *existing = item;
            }
        } else {
            kept.push(item);
        }
    }
    kept
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    use zbus::blocking::{Connection, connection};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};

    use super::{
        A11yQueryResult, A11yRegion, A11yRole, CoordSpace, SnapRect, calibrate_window_transform,
        clip_and_filter_regions, higher_z_occluders, match_frame_to_snap,
    };

    const BUDGET: Duration = Duration::from_millis(250);
    const MAX_VISITED_NODES: usize = 600;
    const MAX_DEPTH: u16 = 14;
    const MAX_CHILDREN_PER_NODE: usize = 64;

    // `AtspiStateType` indices from `/usr/include/at-spi-2.0/atspi/atspi-constants.h`.
    const STATE_DEFUNCT: u32 = 6;
    const STATE_ICONIFIED: u32 = 15;
    const STATE_SHOWING: u32 = 25;
    const STATE_VISIBLE: u32 = 30;

    fn has_state(states: &[u32], state: u32) -> bool {
        let word = (state / 32) as usize;
        let bit = 1u32 << (state % 32);
        states.get(word).is_some_and(|w| (w & bit) != 0)
    }

    fn classify_role(role: u32) -> (A11yRole, bool) {
        // `AtspiRole` values from `/usr/include/at-spi-2.0/atspi/atspi-constants.h`.
        match role {
            7 | 8 | 11 | 12 | 15 | 26 | 32 | 35 | 37 | 40 | 42 | 43 | 44 | 45 | 51 | 52 | 56
            | 62 | 79 | 88 | 91 | 103 | 129 | 130 => (A11yRole::Control, true),
            6 | 18 | 27 | 80 | 100 | 106 | 107 => (A11yRole::Image, true),
            29 | 61 | 73 | 81 | 83 | 97 | 105 => (A11yRole::TextBlock, true),
            25 | 82 | 84 | 92..=96 => (A11yRole::Document, true),
            5 | 16 | 17 | 31 | 33 | 34 | 36 | 38 | 39 | 41 | 48 | 49 | 53 | 54 | 55 | 57 | 58
            | 60 | 63 | 65 | 66 | 71 | 72 | 85 | 87 | 90 | 98 | 99 | 101 | 102 | 109 | 110 => {
                (A11yRole::Container, true)
            }
            // Purely structural wrappers (`filler`, `root_pane`, `layered_pane`,
            // `viewport`, `scroll_pane` fallback etc.): traverse children, skip recording
            // unless needed.
            20 | 23 | 28 | 46 | 68 | 69 | 75 => (A11yRole::Other, false),
            _ => (A11yRole::Other, false),
        }
    }

    fn connect_a11y_bus() -> Option<Connection> {
        let addr = std::env::var("AT_SPI_BUS_ADDRESS")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let session = Connection::session().ok()?;
                let reply = session
                    .call_method(
                        Some("org.a11y.Bus"),
                        "/org/a11y/bus",
                        Some("org.a11y.Bus"),
                        "GetAddress",
                        &(),
                    )
                    .ok()?;
                reply.body().deserialize::<String>().ok()
            })?;
        connection::Builder::address(addr.as_str())
            .ok()?
            .build()
            .ok()
    }

    fn dbus_pid(conn: &Connection, bus_name: &str) -> Option<u32> {
        let reply = conn
            .call_method(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                Some("org.freedesktop.DBus"),
                "GetConnectionUnixProcessID",
                &(bus_name,),
            )
            .ok()?;
        reply.body().deserialize::<u32>().ok()
    }

    fn get_accessible_name(conn: &Connection, dest: &str, path: &str) -> Option<String> {
        let reply = conn
            .call_method(
                Some(dest),
                path,
                Some("org.freedesktop.DBus.Properties"),
                "Get",
                &("org.a11y.atspi.Accessible", "Name"),
            )
            .ok()?;
        let val: OwnedValue = reply.body().deserialize().ok()?;
        String::try_from(val).ok()
    }

    fn get_children(conn: &Connection, dest: &str, path: &str) -> Vec<(String, OwnedObjectPath)> {
        if let Ok(reply) = conn.call_method(
            Some(dest),
            path,
            Some("org.a11y.atspi.Accessible"),
            "GetChildren",
            &(),
        ) && let Ok(children) = reply.body().deserialize::<Vec<(String, OwnedObjectPath)>>()
        {
            return children;
        }
        let Ok(count_reply) = conn.call_method(
            Some(dest),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.a11y.atspi.Accessible", "ChildCount"),
        ) else {
            return Vec::new();
        };
        let Ok(count_val) = count_reply.body().deserialize::<OwnedValue>() else {
            return Vec::new();
        };
        let count = i32::try_from(count_val)
            .unwrap_or(0)
            .clamp(0, MAX_CHILDREN_PER_NODE as i32);
        let mut out = Vec::with_capacity(count as usize);
        for i in 0..count {
            if let Ok(child_reply) = conn.call_method(
                Some(dest),
                path,
                Some("org.a11y.atspi.Accessible"),
                "GetChildAtIndex",
                &(i,),
            ) && let Ok(child) = child_reply
                .body()
                .deserialize::<(String, OwnedObjectPath)>()
            {
                out.push(child);
            }
        }
        out
    }

    fn get_state(conn: &Connection, dest: &str, path: &str) -> Vec<u32> {
        conn.call_method(
            Some(dest),
            path,
            Some("org.a11y.atspi.Accessible"),
            "GetState",
            &(),
        )
        .ok()
        .and_then(|r| r.body().deserialize::<Vec<u32>>().ok())
        .unwrap_or_default()
    }

    fn get_role(conn: &Connection, dest: &str, path: &str) -> u32 {
        conn.call_method(
            Some(dest),
            path,
            Some("org.a11y.atspi.Accessible"),
            "GetRole",
            &(),
        )
        .ok()
        .and_then(|r| r.body().deserialize::<u32>().ok())
        .unwrap_or(0)
    }

    fn get_extents(
        conn: &Connection,
        dest: &str,
        path: &str,
        coord_type: CoordSpace,
    ) -> Option<(i32, i32, i32, i32)> {
        let reply = conn
            .call_method(
                Some(dest),
                path,
                Some("org.a11y.atspi.Component"),
                "GetExtents",
                &(coord_type as u32,),
            )
            .ok()?;
        reply.body().deserialize::<(i32, i32, i32, i32)>().ok()
    }

    pub(super) fn query_visible_regions(snaps: &[SnapRect]) -> A11yQueryResult {
        let started = Instant::now();
        if snaps.is_empty() {
            return A11yQueryResult::default();
        }
        let Some(conn) = connect_a11y_bus() else {
            return A11yQueryResult::default();
        };
        let deadline = started + BUDGET;

        let apps = get_children(
            &conn,
            "org.a11y.atspi.Registry",
            "/org/a11y/atspi/accessible/root",
        );
        if apps.is_empty() {
            return A11yQueryResult {
                elapsed_ms: started.elapsed().as_millis() as u64,
                ..Default::default()
            };
        }

        // Order snaps focused-first so the active window claims its budget first.
        let mut ordered_snaps = snaps.to_vec();
        ordered_snaps.sort_by(|a, b| {
            (b.focused, b.recency)
                .cmp(&(a.focused, a.recency))
                .then_with(|| a.app_id.cmp(&b.app_id))
        });

        let mut app_infos: Vec<(String, OwnedObjectPath, Option<u32>, String)> = Vec::new();
        for (bus_name, app_path) in apps {
            if Instant::now() >= deadline {
                break;
            }
            let pid = dbus_pid(&conn, &bus_name);
            let name = get_accessible_name(&conn, &bus_name, app_path.as_str()).unwrap_or_default();
            let relevant = ordered_snaps.iter().any(|snap| {
                (pid.is_some() && snap.pid == pid) || {
                    let app_tok = super::normalize_app_token(&name);
                    let id_tok = super::normalize_app_token(&snap.app_id);
                    !app_tok.is_empty()
                        && !id_tok.is_empty()
                        && (id_tok == app_tok
                            || id_tok.contains(&app_tok)
                            || app_tok.contains(&id_tok))
                }
            });
            if relevant {
                app_infos.push((bus_name, app_path, pid, name));
            }
        }

        // Prioritize apps owning the focused snap.
        app_infos.sort_by_key(|(_, _, pid, name)| {
            let matches_focused = ordered_snaps.iter().any(|s| {
                s.focused
                    && ((pid.is_some() && s.pid == *pid) || {
                        let a = super::normalize_app_token(name);
                        let b = super::normalize_app_token(&s.app_id);
                        !a.is_empty()
                            && !b.is_empty()
                            && (a == b || a.contains(&b) || b.contains(&a))
                    })
            });
            usize::from(!matches_focused)
        });

        let mut used_snaps = vec![false; ordered_snaps.len()];
        let mut all_regions = Vec::new();
        let mut matched_windows = 0usize;
        let mut visited_nodes = 0usize;

        for (app_bus, app_path, pid, app_name) in app_infos {
            if Instant::now() >= deadline || visited_nodes >= MAX_VISITED_NODES {
                break;
            }
            let frames = get_children(&conn, &app_bus, app_path.as_str());
            for (frame_bus, frame_path) in frames {
                if Instant::now() >= deadline || visited_nodes >= MAX_VISITED_NODES {
                    break;
                }
                let states = get_state(&conn, &frame_bus, frame_path.as_str());
                if has_state(&states, STATE_DEFUNCT) || has_state(&states, STATE_ICONIFIED) {
                    continue;
                }
                let title =
                    get_accessible_name(&conn, &frame_bus, frame_path.as_str()).unwrap_or_default();
                let Some(snap_ix) =
                    match_frame_to_snap(pid, &app_name, &title, &ordered_snaps, &used_snaps)
                else {
                    continue;
                };
                let frame_win =
                    get_extents(&conn, &frame_bus, frame_path.as_str(), CoordSpace::Window)
                        .unwrap_or((0, 0, 0, 0));
                let frame_scr =
                    get_extents(&conn, &frame_bus, frame_path.as_str(), CoordSpace::Screen)
                        .unwrap_or((0, 0, 0, 0));
                if frame_win.2 <= 0 && frame_scr.2 <= 0 {
                    continue;
                }

                used_snaps[snap_ix] = true;
                matched_windows += 1;
                let owner_snap = &ordered_snaps[snap_ix];
                let transform = calibrate_window_transform(frame_win, frame_scr, owner_snap.bounds);
                let occluders = higher_z_occluders(&ordered_snaps, snap_ix);

                let mut raw_regions = Vec::new();
                let mut queue: VecDeque<(String, OwnedObjectPath, u16)> = VecDeque::new();
                for (c_bus, c_path) in get_children(&conn, &frame_bus, frame_path.as_str())
                    .into_iter()
                    .take(MAX_CHILDREN_PER_NODE)
                {
                    queue.push_back((c_bus, c_path, 1));
                }

                while let Some((bus, path, depth)) = queue.pop_front() {
                    if Instant::now() >= deadline || visited_nodes >= MAX_VISITED_NODES {
                        break;
                    }
                    visited_nodes += 1;

                    let node_states = get_state(&conn, &bus, path.as_str());
                    if has_state(&node_states, STATE_DEFUNCT) {
                        continue;
                    }
                    // In AT-SPI2, background tabs and offscreen deck panels keep
                    // `VISIBLE` (not display:none) while dropping `SHOWING`; only
                    // nodes with both `VISIBLE` and `SHOWING` are actually onscreen.
                    if !node_states.is_empty()
                        && (!has_state(&node_states, STATE_VISIBLE)
                            || !has_state(&node_states, STATE_SHOWING))
                    {
                        continue;
                    }

                    let Some((ex, ey, ew, eh)) =
                        get_extents(&conn, &bus, path.as_str(), transform.coord_space)
                    else {
                        continue;
                    };
                    let Some(global_bounds) = transform.map_rect(ex, ey, ew, eh) else {
                        continue;
                    };
                    // Viewport pruning: off-screen scrolled DOM subtrees do not
                    // intersect the visible window at all.
                    let clipped = global_bounds.intersect(&owner_snap.bounds);
                    if f32::from(clipped.size.width) < 4.0 || f32::from(clipped.size.height) < 4.0 {
                        continue;
                    }

                    let role_id = get_role(&conn, &bus, path.as_str());
                    let (role, record) = classify_role(role_id);
                    if record {
                        raw_regions.push(A11yRegion {
                            bounds: global_bounds,
                            role,
                            depth,
                        });
                    }

                    if depth < MAX_DEPTH {
                        for (c_bus, c_path) in get_children(&conn, &bus, path.as_str())
                            .into_iter()
                            .take(MAX_CHILDREN_PER_NODE)
                        {
                            queue.push_back((c_bus, c_path, depth + 1));
                        }
                    }
                }

                all_regions.extend(clip_and_filter_regions(raw_regions, owner_snap, &occluders));
            }
        }

        A11yQueryResult {
            regions: all_regions,
            matched_windows,
            visited_nodes,
            elapsed_ms: started.elapsed().as_millis() as u64,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        A11yRegion, A11yRole, CoordSpace, SnapRect, calibrate_window_transform,
        clip_and_filter_regions, higher_z_occluders, match_frame_to_snap,
    };
    use gpui_kit::{Bounds, point, px, size};

    fn snap(
        rect: (f32, f32, f32, f32),
        app_id: &str,
        pid: Option<u32>,
        title: &str,
        focused: bool,
        recency: u64,
    ) -> SnapRect {
        SnapRect::from_xywh(
            rect.0,
            rect.1,
            rect.2,
            rect.3,
            app_id.to_owned(),
            focused,
            recency,
        )
        .with_identity(pid, title.to_owned())
    }

    #[test]
    fn frame_matching_prefers_exact_pid_and_title_then_app_id_fallback() {
        let snaps = vec![
            snap(
                (0., 0., 800., 900.),
                "firefox",
                Some(100),
                "Docs — Mozilla Firefox",
                false,
                10,
            ),
            snap(
                (800., 0., 800., 900.),
                "firefox",
                Some(100),
                "Inbox — Mozilla Firefox",
                true,
                20,
            ),
            snap(
                (1600., 0., 600., 500.),
                "org.gnome.Nautilus",
                Some(200),
                "Files",
                false,
                5,
            ),
        ];
        let mut used = vec![false; snaps.len()];

        // Two windows share PID 100: title disambiguates Docs vs Inbox.
        let docs_ix = match_frame_to_snap(
            Some(100),
            "firefox",
            "Docs — Mozilla Firefox",
            &snaps,
            &used,
        );
        assert_eq!(docs_ix, Some(0));
        used[0] = true;

        let inbox_ix = match_frame_to_snap(Some(100), "firefox", "Inbox", &snaps, &used);
        assert_eq!(inbox_ix, Some(1));
        used[1] = true;

        // Fallback when PID is absent/different but app name matches normalized app_id.
        let nautilus_ix = match_frame_to_snap(None, "nautilus", "Files", &snaps, &used);
        assert_eq!(nautilus_ix, Some(2));
    }

    #[test]
    fn calibrates_wayland_window_coords_fractional_hidpi_and_xwayland_screen_coords() {
        // Native Wayland on a second monitor (origin 1600, 100), logical size 1000x700,
        // while AT-SPI2 reports 1.5x toolkit coordinates (1500x1050) and a CSD origin offset.
        let wayland_snap = Bounds::new(point(px(1600.), px(100.)), size(px(1000.), px(700.)));
        let tf = calibrate_window_transform((18, 24, 1500, 1050), (0, 0, 1500, 1050), wayland_snap);
        assert_eq!(tf.coord_space, CoordSpace::Window);
        let btn = tf.map_rect(168, 174, 150, 45).expect("valid button");
        assert!((f32::from(btn.origin.x) - 1700.0).abs() < 0.5);
        assert!((f32::from(btn.origin.y) - 200.0).abs() < 0.5);
        assert!((f32::from(btn.size.width) - 100.0).abs() < 0.5);
        assert!((f32::from(btn.size.height) - 30.0).abs() < 0.5);

        // XWayland window at (200, 150) where Screen extents already report global coords.
        let xw_snap = Bounds::new(point(px(200.), px(150.)), size(px(800.), px(600.)));
        let tf_xw = calibrate_window_transform((0, 0, 800, 600), (200, 150, 800, 600), xw_snap);
        assert_eq!(tf_xw.coord_space, CoordSpace::Screen);
        let panel = tf_xw.map_rect(220, 190, 300, 200).expect("valid panel");
        assert_eq!(
            panel,
            Bounds::new(point(px(220.), px(190.)), size(px(300.), px(200.)))
        );
    }

    #[test]
    fn clipping_removes_occluded_degenerate_and_full_window_duplicates() {
        let snaps = vec![
            snap(
                (0., 0., 1000., 800.),
                "firefox",
                Some(10),
                "Page",
                false,
                10,
            ),
            snap(
                (300., 200., 500., 400.),
                "dialog",
                Some(20),
                "Modal",
                true,
                50,
            ),
        ];
        let occluders = higher_z_occluders(&snaps, 0);
        assert_eq!(occluders.len(), 1);

        let raw = vec![
            // Full window duplicate → dropped
            A11yRegion {
                bounds: snaps[0].bounds,
                role: A11yRole::Container,
                depth: 1,
            },
            // Covered by modal dialog → dropped
            A11yRegion {
                bounds: Bounds::new(point(px(400.), px(300.)), size(px(120.), px(40.))),
                role: A11yRole::Control,
                depth: 4,
            },
            // Visible button outside dialog, partially clipped on left → kept
            A11yRegion {
                bounds: Bounds::new(point(px(-10.), px(50.)), size(px(100.), px(32.))),
                role: A11yRole::Control,
                depth: 3,
            },
            // Duplicate near-identical rect at higher depth replaces shallower container
            A11yRegion {
                bounds: Bounds::new(point(px(1.), px(50.)), size(px(90.), px(32.))),
                role: A11yRole::Control,
                depth: 5,
            },
        ];

        let kept = clip_and_filter_regions(raw, &snaps[0], &occluders);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].depth, 5);
        assert_eq!(
            kept[0].bounds,
            Bounds::new(point(px(1.), px(50.)), size(px(90.), px(32.)))
        );
    }

    /// Live diagnostic probe against a running compositor + AT-SPI2 session.
    /// Run manually inside headless sway via `cargo test --lib platform::a11y::tests::a11y_live_probe -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn a11y_live_probe() {
        let snapshot = crate::platform::windowsnap::query_snapshot().unwrap_or_default();
        let res = super::query_visible_regions(&snapshot.rects);
        let windows_json: Vec<serde_json::Value> = snapshot
            .rects
            .iter()
            .map(|r| {
                serde_json::json!({
                    "app_id": r.app_id,
                    "pid": r.pid,
                    "title": r.title,
                    "x": f32::from(r.bounds.origin.x),
                    "y": f32::from(r.bounds.origin.y),
                    "w": f32::from(r.bounds.size.width),
                    "h": f32::from(r.bounds.size.height),
                    "focused": r.focused,
                })
            })
            .collect();
        let regions_json: Vec<serde_json::Value> = res
            .regions
            .iter()
            .map(|r| {
                serde_json::json!({
                    "x": f32::from(r.bounds.origin.x),
                    "y": f32::from(r.bounds.origin.y),
                    "w": f32::from(r.bounds.size.width),
                    "h": f32::from(r.bounds.size.height),
                    "role": format!("{:?}", r.role),
                    "depth": r.depth,
                })
            })
            .collect();
        let payload = serde_json::json!({
            "matched_windows": res.matched_windows,
            "visited_nodes": res.visited_nodes,
            "elapsed_ms": res.elapsed_ms,
            "windows": windows_json,
            "regions": regions_json,
        });
        let json = payload.to_string();
        if let Ok(out_path) = std::env::var("SHOTORI_A11Y_PROBE_OUT") {
            std::fs::write(&out_path, &json).expect("write probe json");
        }
        println!("{json}");
    }
}
