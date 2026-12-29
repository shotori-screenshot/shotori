//! Bounded AT-SPI discovery on a dedicated thread.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use zbus::{Connection, OwnedObjectPath, OwnedVariant, connection};

use super::{
    A11yBusStatus, A11yQueryResult, A11yRegion, A11yRole, CoordSpace, FrameCandidate, SnapRect,
    calibrate_window_transform, clip_and_filter_regions, higher_z_occluders, match_frames_to_snaps,
    next_traversal_depth,
};

const BUDGET: Duration = Duration::from_millis(250);
const SESSION_METHOD_TIMEOUT: Duration = Duration::from_millis(250);
const A11Y_METHOD_TIMEOUT: Duration = Duration::from_millis(60);
const MAX_VISITED_NODES: usize = 800;
const MAX_EFFECTIVE_DEPTH: u16 = 16;
const MAX_RAW_DEPTH: u16 = 40;
const MAX_CHILDREN_PER_NODE: usize = 128;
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
        7 | 8 | 11 | 12 | 15 | 26 | 32 | 35 | 37 | 40 | 42 | 43 | 44 | 45 | 51 | 52 | 56 | 62
        | 79 | 88 | 91 | 103 | 129 | 130 => (A11yRole::Control, true),
        6 | 18 | 27 | 80 | 100 | 106 | 107 => (A11yRole::Image, true),
        29 | 61 | 73 | 81 | 83 | 97 | 105 => (A11yRole::TextBlock, true),
        25 | 82 | 84 | 92..=96 => (A11yRole::Document, true),
        5 | 16 | 17 | 31 | 33 | 34 | 36 | 38 | 39 | 41 | 48 | 49 | 53 | 54 | 55 | 57 | 58 | 60
        | 63 | 65 | 66 | 71 | 72 | 85 | 87 | 90 | 98 | 99 | 101 | 102 | 109 | 110 => {
            (A11yRole::Container, true)
        }
        // Purely structural wrappers (`filler`, `root_pane`, `layered_pane`,
        // `viewport`, `scroll_pane` fallback etc.): traverse children, skip recording
        // unless needed.
        20 | 23 | 28 | 46 | 68 | 69 | 75 => (A11yRole::Other, false),
        _ => (A11yRole::Other, false),
    }
}

async fn connect_session_bus() -> Option<Connection> {
    connection::Builder::session()
        .method_timeout(SESSION_METHOD_TIMEOUT)
        .build()
        .await
        .ok()
}

async fn query_bus_status_on(session: &Connection) -> A11yBusStatus {
    let Ok(reply) = session
        .call_method(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.a11y.Status", "IsEnabled"),
        )
        .await
    else {
        return A11yBusStatus::Unavailable;
    };
    let Ok(val) = reply.body().deserialize::<OwnedVariant>() else {
        return A11yBusStatus::Unavailable;
    };
    match bool::try_from(val) {
        Ok(true) => A11yBusStatus::Enabled,
        Ok(false) => A11yBusStatus::Disabled,
        Err(_) => A11yBusStatus::Unavailable,
    }
}

pub(super) async fn query_bus_status() -> A11yBusStatus {
    let Some(session) = connect_session_bus().await else {
        return A11yBusStatus::Unavailable;
    };
    query_bus_status_on(&session).await
}

async fn bus_address(session: &Connection) -> Option<String> {
    let reply = session
        .call_method(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            Some("org.a11y.Bus"),
            "GetAddress",
            &(),
        )
        .await
        .ok()?;
    reply.body().deserialize().ok()
}

async fn connect_a11y_bus(deadline: Instant) -> (Option<Connection>, A11yBusStatus) {
    let session = connect_session_bus()
        .await
        .filter(|_| Instant::now() < deadline);
    let bus_status = match &session {
        Some(session) => query_bus_status_on(session).await,
        None => A11yBusStatus::Unavailable,
    };
    let address = match std::env::var("AT_SPI_BUS_ADDRESS") {
        Ok(addr) if !addr.trim().is_empty() => Some(addr),
        _ => match &session {
            Some(session) if Instant::now() < deadline => bus_address(session).await,
            _ => None,
        },
    };
    let connection = match address {
        Some(addr) if Instant::now() < deadline => connection::Builder::address(addr.as_str())
            .method_timeout(A11Y_METHOD_TIMEOUT)
            .build()
            .await
            .ok(),
        _ => None,
    };
    (connection, bus_status)
}

/// A slow provider may still finish one in-flight call after the deadline.
/// Never start another, especially in the per-index GetChildren fallback.
struct DiscoveryBus {
    connection: Connection,
    deadline: Instant,
}

impl DiscoveryBus {
    fn ready(&self) -> Option<&Connection> {
        (Instant::now() < self.deadline).then_some(&self.connection)
    }
}

async fn dbus_pid(bus: &DiscoveryBus, bus_name: &str) -> Option<u32> {
    let reply = bus
        .ready()?
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetConnectionUnixProcessID",
            &(bus_name,),
        )
        .await
        .ok()?;
    reply.body().deserialize::<u32>().ok()
}

async fn get_accessible_name(bus: &DiscoveryBus, dest: &str, path: &str) -> Option<String> {
    let reply = bus
        .ready()?
        .call_method(
            Some(dest),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.a11y.atspi.Accessible", "Name"),
        )
        .await
        .ok()?;
    let val: OwnedVariant = reply.body().deserialize().ok()?;
    String::try_from(val).ok()
}

async fn get_children(
    bus: &DiscoveryBus,
    dest: &str,
    path: &str,
) -> Vec<(String, OwnedObjectPath)> {
    let Some(conn) = bus.ready() else {
        return Vec::new();
    };
    if let Ok(reply) = conn
        .call_method(
            Some(dest),
            path,
            Some("org.a11y.atspi.Accessible"),
            "GetChildren",
            &(),
        )
        .await
        && let Ok(children) = reply.body().deserialize::<Vec<(String, OwnedObjectPath)>>()
    {
        return children.into_iter().take(MAX_CHILDREN_PER_NODE).collect();
    }
    if bus.ready().is_none() {
        return Vec::new();
    }
    let Ok(count_reply) = conn
        .call_method(
            Some(dest),
            path,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.a11y.atspi.Accessible", "ChildCount"),
        )
        .await
    else {
        return Vec::new();
    };
    let Ok(count_val) = count_reply.body().deserialize::<OwnedVariant>() else {
        return Vec::new();
    };
    let count = i32::try_from(count_val)
        .unwrap_or(0)
        .clamp(0, MAX_CHILDREN_PER_NODE as i32);
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        if bus.ready().is_none() {
            break;
        }
        if let Ok(child_reply) = conn
            .call_method(
                Some(dest),
                path,
                Some("org.a11y.atspi.Accessible"),
                "GetChildAtIndex",
                &(i,),
            )
            .await
            && let Ok(child) = child_reply
                .body()
                .deserialize::<(String, OwnedObjectPath)>()
        {
            out.push(child);
        }
    }
    out
}

async fn get_state(bus: &DiscoveryBus, dest: &str, path: &str) -> Vec<u32> {
    let Some(conn) = bus.ready() else {
        return Vec::new();
    };
    conn.call_method(
        Some(dest),
        path,
        Some("org.a11y.atspi.Accessible"),
        "GetState",
        &(),
    )
    .await
    .ok()
    .and_then(|r| r.body().deserialize::<Vec<u32>>().ok())
    .unwrap_or_default()
}

async fn get_role(bus: &DiscoveryBus, dest: &str, path: &str) -> u32 {
    let Some(conn) = bus.ready() else { return 0 };
    conn.call_method(
        Some(dest),
        path,
        Some("org.a11y.atspi.Accessible"),
        "GetRole",
        &(),
    )
    .await
    .ok()
    .and_then(|r| r.body().deserialize::<u32>().ok())
    .unwrap_or(0)
}

async fn get_extents(
    bus: &DiscoveryBus,
    dest: &str,
    path: &str,
    coord_type: CoordSpace,
) -> Option<(i32, i32, i32, i32)> {
    let reply = bus
        .ready()?
        .call_method(
            Some(dest),
            path,
            Some("org.a11y.atspi.Component"),
            "GetExtents",
            &(coord_type as u32,),
        )
        .await
        .ok()?;
    reply.body().deserialize::<(i32, i32, i32, i32)>().ok()
}

/// Large web documents can exhaust the traversal budget before the first
/// visible button. Ask for a direct hit first, then use the normal state,
/// geometry and occlusion filters. Unsupported providers fall back to BFS.
async fn child_at_point(
    bus: &DiscoveryBus,
    dest: &str,
    path: &str,
    transform: super::WindowTransform,
    pointer: &geometry::Point<geometry::Pixels>,
) -> Option<(String, OwnedObjectPath)> {
    let x = ((f32::from(pointer.x) - transform.origin_x) / transform.scale_x).round() as i32;
    let y = ((f32::from(pointer.y) - transform.origin_y) / transform.scale_y).round() as i32;
    let reply = bus
        .ready()?
        .call_method(
            Some(dest),
            path,
            Some("org.a11y.atspi.Component"),
            "GetAccessibleAtPoint",
            &(x, y, transform.coord_space as u32),
        )
        .await
        .ok()?;
    let (name, child) = reply
        .body()
        .deserialize::<(String, OwnedObjectPath)>()
        .ok()?;
    (!name.is_empty()
        && child.as_str() != "/org/a11y/atspi/null"
        && (name != dest || child.as_str() != path))
        .then_some((name, child))
}

pub(super) async fn query_visible_regions(
    snaps: &[SnapRect],
    pointer: &std::sync::OnceLock<geometry::Point<geometry::Pixels>>,
) -> A11yQueryResult {
    let started = Instant::now();
    if snaps.is_empty() {
        return A11yQueryResult::default();
    }
    let deadline = started + BUDGET;
    let (conn, bus_status) = connect_a11y_bus(deadline).await;
    let Some(conn) = conn else {
        return A11yQueryResult {
            elapsed_ms: started.elapsed().as_millis() as u64,
            bus_status,
            ..Default::default()
        };
    };
    let conn = DiscoveryBus {
        connection: conn,
        deadline,
    };

    let apps = get_children(
        &conn,
        "org.a11y.atspi.Registry",
        "/org/a11y/atspi/accessible/root",
    )
    .await;
    if apps.is_empty() {
        return A11yQueryResult {
            elapsed_ms: started.elapsed().as_millis() as u64,
            bus_status,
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
        let pid = dbus_pid(&conn, &bus_name).await;
        let name = get_accessible_name(&conn, &bus_name, app_path.as_str())
            .await
            .unwrap_or_default();
        let relevant = ordered_snaps.iter().any(|snap| {
            (pid.is_some() && snap.pid == pid) || {
                let app_tok = super::normalize_app_token(&name);
                let id_tok = super::normalize_app_token(&snap.app_id);
                !app_tok.is_empty()
                    && !id_tok.is_empty()
                    && (id_tok == app_tok || id_tok.contains(&app_tok) || app_tok.contains(&id_tok))
            }
        });
        if relevant {
            app_infos.push((bus_name, app_path, pid, name));
        }
    }

    // Prioritize apps owning the focused snap when collecting frames.
    app_infos.sort_by_key(|(_, _, pid, name)| {
        let matches_focused = ordered_snaps.iter().any(|s| {
            s.focused
                && ((pid.is_some() && s.pid == *pid) || {
                    let a = super::normalize_app_token(name);
                    let b = super::normalize_app_token(&s.app_id);
                    !a.is_empty() && !b.is_empty() && (a == b || a.contains(&b) || b.contains(&a))
                })
        });
        usize::from(!matches_focused)
    });

    // Collect all live top-level frames before matching so global best-first
    // assignment prevents hidden/other-workspace windows from stealing slots.
    let mut live_frames: Vec<(String, OwnedObjectPath, FrameCandidate)> = Vec::new();
    for (app_bus, app_path, pid, app_name) in app_infos {
        if Instant::now() >= deadline {
            break;
        }
        let frames = get_children(&conn, &app_bus, app_path.as_str()).await;
        for (frame_bus, frame_path) in frames {
            if Instant::now() >= deadline {
                break;
            }
            let states = get_state(&conn, &frame_bus, frame_path.as_str()).await;
            if has_state(&states, STATE_DEFUNCT) || has_state(&states, STATE_ICONIFIED) {
                continue;
            }
            let extents_win =
                get_extents(&conn, &frame_bus, frame_path.as_str(), CoordSpace::Window)
                    .await
                    .unwrap_or((0, 0, 0, 0));
            let extents_scr =
                get_extents(&conn, &frame_bus, frame_path.as_str(), CoordSpace::Screen)
                    .await
                    .unwrap_or((0, 0, 0, 0));
            if (extents_win.2 <= 0 || extents_win.3 <= 0)
                && (extents_scr.2 <= 0 || extents_scr.3 <= 0)
            {
                continue;
            }
            let title = get_accessible_name(&conn, &frame_bus, frame_path.as_str())
                .await
                .unwrap_or_default();
            live_frames.push((
                frame_bus,
                frame_path,
                FrameCandidate {
                    app_pid: pid,
                    app_name: app_name.clone(),
                    title,
                    extents_win,
                    extents_scr,
                },
            ));
        }
    }

    let candidates: Vec<FrameCandidate> = live_frames.iter().map(|(_, _, c)| c.clone()).collect();
    let mut matched_pairs = match_frames_to_snaps(&candidates, &ordered_snaps);
    if let Some(p) = pointer.get() {
        matched_pairs.sort_by_key(|&(_, ix)| !ordered_snaps[ix].bounds().contains(p));
    }

    let mut all_regions = Vec::new();
    let mut matched_windows = 0usize;
    let mut visited_nodes = 0usize;

    for (frame_ix, snap_ix) in matched_pairs {
        if Instant::now() >= deadline || visited_nodes >= MAX_VISITED_NODES {
            break;
        }
        let (frame_bus, frame_path, frame_meta) = &live_frames[frame_ix];
        matched_windows += 1;
        let owner_snap = &ordered_snaps[snap_ix];
        let owner_z_rank = owner_snap.z_rank();
        // Calibrate against the unclipped compositor window bounds so
        // partially scrolled tiles (niri) keep exact window-local origins.
        let transform = calibrate_window_transform(
            frame_meta.extents_win,
            frame_meta.extents_scr,
            owner_snap.unclipped_bounds,
        );
        let occluders = higher_z_occluders(&ordered_snaps, snap_ix);

        struct BfsNode {
            bus: String,
            path: OwnedObjectPath,
            effective_depth: u16,
            raw_depth: u16,
            parent_bounds: Option<geometry::Bounds<geometry::Pixels>>,
        }

        let mut raw_regions = Vec::new();
        let mut queue: VecDeque<BfsNode> = VecDeque::new();
        let mut nearby: VecDeque<BfsNode> = VecDeque::new();
        for (c_bus, c_path) in get_children(&conn, frame_bus, frame_path.as_str())
            .await
            .into_iter()
            .take(MAX_CHILDREN_PER_NODE)
        {
            queue.push_back(BfsNode {
                bus: c_bus,
                path: c_path,
                effective_depth: 1,
                raw_depth: 1,
                parent_bounds: Some(owner_snap.bounds()),
            });
        }

        let mut seen = std::collections::HashSet::new();
        if let Some(p) = pointer.get().filter(|p| owner_snap.bounds().contains(p))
            && let Some((bus, path)) =
                child_at_point(&conn, frame_bus, frame_path.as_str(), transform, p).await
        {
            nearby.push_front(BfsNode {
                bus,
                path,
                effective_depth: 1,
                raw_depth: 1,
                parent_bounds: Some(owner_snap.bounds()),
            });
        }
        while let Some(BfsNode {
            bus,
            path,
            effective_depth,
            raw_depth,
            parent_bounds,
        }) = nearby.pop_front().or_else(|| queue.pop_front())
        {
            if Instant::now() >= deadline || visited_nodes >= MAX_VISITED_NODES {
                break;
            }
            if !seen.insert((bus.clone(), path.clone())) {
                continue;
            }
            visited_nodes += 1;

            let node_states = get_state(&conn, &bus, path.as_str()).await;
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

            // Missing or invalid extents (e.g. Firefox `DOCUMENT_WEB` or
            // `Menu Bar` returning `(-1, -1, -1, -1)`) must NOT prune the
            // subtree: skip recording this container and keep walking its
            // visible children. Only prune when a valid box lies completely
            // outside the visible window viewport.
            let global_bounds = get_extents(&conn, &bus, path.as_str(), transform.coord_space)
                .await
                .and_then(|(ex, ey, ew, eh)| transform.map_rect(ex, ey, ew, eh));
            if let Some(gb) = global_bounds {
                let clipped = gb.intersect(&owner_snap.bounds());
                if f32::from(clipped.size.width) < 4.0 || f32::from(clipped.size.height) < 4.0 {
                    continue;
                }
                let role_id = get_role(&conn, &bus, path.as_str()).await;
                let (role, record) = classify_role(role_id);
                if record {
                    raw_regions.push(A11yRegion {
                        bounds: gb,
                        role,
                        depth: effective_depth,
                        z_rank: owner_z_rank,
                    });
                }
            }

            let (next_eff, next_raw) = next_traversal_depth(
                effective_depth,
                raw_depth,
                global_bounds,
                parent_bounds,
                owner_snap.bounds(),
            );
            if next_eff <= MAX_EFFECTIVE_DEPTH && next_raw <= MAX_RAW_DEPTH {
                let child_parent_bounds = global_bounds.or(parent_bounds);
                // Keep breadth-first order within each queue. A wide sidebar
                // should not exhaust the budget before the hovered pane.
                if let Some(p) = pointer
                    .get()
                    .filter(|p| global_bounds.is_some_and(|b| b.contains(p)))
                    && let Some((bus, path)) =
                        child_at_point(&conn, &bus, path.as_str(), transform, p).await
                {
                    nearby.push_front(BfsNode {
                        bus,
                        path,
                        effective_depth: next_eff,
                        raw_depth: next_raw,
                        parent_bounds: child_parent_bounds,
                    });
                }
                let children = if child_parent_bounds
                    .zip(pointer.get())
                    .is_some_and(|(b, p)| b.contains(p))
                {
                    &mut nearby
                } else {
                    &mut queue
                };
                for (c_bus, c_path) in get_children(&conn, &bus, path.as_str())
                    .await
                    .into_iter()
                    .take(MAX_CHILDREN_PER_NODE)
                {
                    children.push_back(BfsNode {
                        bus: c_bus,
                        path: c_path,
                        effective_depth: next_eff,
                        raw_depth: next_raw,
                        parent_bounds: child_parent_bounds,
                    });
                }
            }
        }

        all_regions.extend(clip_and_filter_regions(raw_regions, owner_snap, &occluders));
    }

    A11yQueryResult {
        regions: all_regions,
        matched_windows,
        visited_nodes,
        elapsed_ms: started.elapsed().as_millis() as u64,
        bus_status,
    }
}
