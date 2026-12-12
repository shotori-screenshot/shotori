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

/// Status of the Linux desktop AT-SPI2 accessibility bus (`org.a11y.Status`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum A11yBusStatus {
    /// Desktop AT-SPI2 bus is reachable and `IsEnabled` is true.
    Enabled,
    /// Desktop AT-SPI2 bus is reachable, but `IsEnabled` is false.
    Disabled,
    /// AT-SPI2 bus service is unavailable or platform is not Linux.
    #[default]
    Unavailable,
}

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
    /// Owning compositor window's `(focused, recency)` Z-order rank so buried
    /// background windows cannot punch through foreground non-A11Y windows.
    pub z_rank: (bool, u64),
}

/// Result of a bounded AT-SPI2 discovery pass.
#[derive(Clone, Debug, Default)]
pub struct A11yQueryResult {
    pub regions: Vec<A11yRegion>,
    pub matched_windows: usize,
    pub visited_nodes: usize,
    pub elapsed_ms: u64,
    pub bus_status: A11yBusStatus,
}

/// Check whether the desktop AT-SPI2 bus is enabled in the current session.
pub fn query_bus_status() -> A11yBusStatus {
    #[cfg(target_os = "linux")]
    {
        linux::query_bus_status()
    }
    #[cfg(not(target_os = "linux"))]
    {
        A11yBusStatus::Unavailable
    }
}

/// Explicitly enable the desktop AT-SPI2 accessibility bus on the session bus.
///
/// Intended to be invoked only on explicit user action (e.g. Settings button).
pub fn enable_a11y_bus() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        linux::enable_a11y_bus()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("AT-SPI2 is only available on Linux".to_owned())
    }
}

/// Query AT-SPI2 for visible UI/DOM regions inside the given compositor windows.
///
/// Intended to run on a dedicated background OS thread so startup and overlay
/// rendering are never blocked. Returns an empty result when AT-SPI2 is
/// unavailable or on non-Linux platforms.
pub fn query_visible_regions(snaps: &[SnapRect]) -> A11yQueryResult {
    #[cfg(target_os = "linux")]
    {
        query_near_pointer(snaps, &Default::default())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = snaps;
        A11yQueryResult::default()
    }
}

/// The overlay can supply its first pointer sample while discovery is already
/// running. Never wait for input: stationary launches may have no sample.
#[cfg(target_os = "linux")]
pub fn query_near_pointer(
    snaps: &[SnapRect],
    pointer: &std::sync::OnceLock<gpui_kit::Point<Pixels>>,
) -> A11yQueryResult {
    linux::query_visible_regions(snaps, pointer)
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

/// Metadata of one active AT-SPI2 top-level frame used for global matching
/// against visible compositor [`SnapRect`] windows.
#[derive(Clone, Debug)]
struct FrameCandidate {
    app_pid: Option<u32>,
    app_name: String,
    title: String,
    extents_win: (i32, i32, i32, i32),
    extents_scr: (i32, i32, i32, i32),
}

fn frame_positive_size(frame: &FrameCandidate) -> Option<(f32, f32)> {
    if frame.extents_win.2 > 0 && frame.extents_win.3 > 0 {
        Some((frame.extents_win.2 as f32, frame.extents_win.3 as f32))
    } else if frame.extents_scr.2 > 0 && frame.extents_scr.3 > 0 {
        Some((frame.extents_scr.2 as f32, frame.extents_scr.3 as f32))
    } else {
        None
    }
}

/// Classify how closely a frame's reported extents match a compositor snap's
/// unclipped size: `2` = ~1:1 logical match, `1` = uniform HiDPI scale match,
/// `0` = aspect-ratio mismatch or missing size.
fn frame_size_tier(frame: &FrameCandidate, snap: &SnapRect) -> u8 {
    let Some((fw, fh)) = frame_positive_size(frame) else {
        return 0;
    };
    let sw = f32::from(snap.unclipped_bounds.size.width).max(1.0);
    let sh = f32::from(snap.unclipped_bounds.size.height).max(1.0);
    let rx = sw / fw;
    let ry = sh / fh;
    let max_r = rx.max(ry);
    let min_r = rx.min(ry);
    if (0.35..=3.0).contains(&max_r) && (max_r - min_r) <= 0.08 * max_r {
        if (0.90..=1.12).contains(&rx) && (0.90..=1.12).contains(&ry) {
            2
        } else {
            1
        }
    } else {
        0
    }
}

/// Globally match active AT-SPI2 frames to compositor [`SnapRect`] windows,
/// highest confidence first.
///
/// Doing global best-first assignment (rather than greedy `GetChildren` order)
/// prevents an inactive-workspace or scrolled-out frame from the same process
/// from stealing the visible window's slot before the real visible frame is
/// inspected. Returns `(frame_ix, snap_ix)` pairs ordered focused/recent first.
fn match_frames_to_snaps(frames: &[FrameCandidate], snaps: &[SnapRect]) -> Vec<(usize, usize)> {
    use std::cmp::Reverse;

    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    struct MatchScore {
        pid_hit: bool,
        title_tier: u8,
        size_tier: u8,
        focused: bool,
        recency: u64,
        frame_order: Reverse<usize>,
        snap_order: Reverse<usize>,
    }

    let mut scored: Vec<(MatchScore, usize, usize)> = Vec::new();

    for (frame_ix, frame) in frames.iter().enumerate() {
        let app_tok = normalize_app_token(&frame.app_name);
        let frame_title_lc = frame.title.trim().to_ascii_lowercase();
        for (snap_ix, snap) in snaps.iter().enumerate() {
            let pid_hit = frame.app_pid.is_some() && snap.pid == frame.app_pid;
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
            let size_tier = frame_size_tier(frame, snap);

            // Reject frames whose non-empty title is completely unrelated AND
            // whose aspect ratio does not match (typical of off-workspace
            // windows from multi-window apps like Ghostty or Firefox).
            if title_tier == 0 && size_tier == 0 {
                continue;
            }

            scored.push((
                MatchScore {
                    pid_hit,
                    title_tier,
                    size_tier,
                    focused: snap.focused,
                    recency: snap.recency,
                    frame_order: Reverse(frame_ix),
                    snap_order: Reverse(snap_ix),
                },
                frame_ix,
                snap_ix,
            ));
        }
    }

    scored.sort_by_key(|a| Reverse(a.0));

    let mut used_frames = vec![false; frames.len()];
    let mut used_snaps = vec![false; snaps.len()];
    let mut matches = Vec::new();
    for (_, frame_ix, snap_ix) in scored {
        if used_frames[frame_ix] || used_snaps[snap_ix] {
            continue;
        }
        used_frames[frame_ix] = true;
        used_snaps[snap_ix] = true;
        matches.push((frame_ix, snap_ix));
    }

    // Traverse focused / most-recent windows first so they claim the budget.
    matches.sort_by(|&(_, a), &(_, b)| {
        (snaps[b].focused, snaps[b].recency)
            .cmp(&(snaps[a].focused, snaps[a].recency))
            .then_with(|| a.cmp(&b))
    });
    matches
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

/// Compute `(next_effective_depth, next_raw_depth)` when descending through a
/// node during BFS. Pure pass-through wrappers (missing/invalid extents, or
/// bounds identical to the parent or outer window — common in 20+ layer
/// GTK4/Adwaita widget trees and Firefox `DOCUMENT_WEB`) do not consume
/// effective depth, while `raw_depth` still enforces a hard upper bound.
fn next_traversal_depth(
    effective_depth: u16,
    raw_depth: u16,
    node_bounds: Option<Bounds<Pixels>>,
    parent_bounds: Option<Bounds<Pixels>>,
    window_bounds: Bounds<Pixels>,
) -> (u16, u16) {
    let pass_through = match node_bounds {
        None => true,
        Some(gb) => {
            nearly_same_bounds(gb, window_bounds, 2.0)
                || parent_bounds.is_some_and(|pb| nearly_same_bounds(gb, pb, 2.0))
        }
    };
    let next_eff = if pass_through {
        effective_depth
    } else {
        effective_depth.saturating_add(1)
    };
    (next_eff, raw_depth.saturating_add(1))
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    use zbus::blocking::{Connection, connection};
    use zbus::zvariant::{OwnedObjectPath, OwnedValue};

    use super::{
        A11yBusStatus, A11yQueryResult, A11yRegion, A11yRole, CoordSpace, FrameCandidate, SnapRect,
        calibrate_window_transform, clip_and_filter_regions, higher_z_occluders,
        match_frames_to_snaps, next_traversal_depth,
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

    fn connect_session_bus() -> Option<Connection> {
        connection::Builder::session()
            .ok()?
            .method_timeout(SESSION_METHOD_TIMEOUT)
            .build()
            .ok()
    }

    fn query_bus_status_on(session: &Connection) -> A11yBusStatus {
        let Ok(reply) = session.call_method(
            Some("org.a11y.Bus"),
            "/org/a11y/bus",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.a11y.Status", "IsEnabled"),
        ) else {
            return A11yBusStatus::Unavailable;
        };
        let Ok(val) = reply.body().deserialize::<OwnedValue>() else {
            return A11yBusStatus::Unavailable;
        };
        match bool::try_from(val) {
            Ok(true) => A11yBusStatus::Enabled,
            Ok(false) => A11yBusStatus::Disabled,
            Err(_) => A11yBusStatus::Unavailable,
        }
    }

    pub(super) fn query_bus_status() -> A11yBusStatus {
        let Some(session) = connect_session_bus() else {
            return A11yBusStatus::Unavailable;
        };
        query_bus_status_on(&session)
    }

    pub(super) fn enable_a11y_bus() -> Result<(), String> {
        let session =
            connect_session_bus().ok_or_else(|| "D-Bus session bus unavailable".to_owned())?;
        session
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.freedesktop.DBus.Properties"),
                "Set",
                &(
                    "org.a11y.Status",
                    "IsEnabled",
                    zbus::zvariant::Value::from(true),
                ),
            )
            .map_err(|err| err.to_string())?;
        Ok(())
    }

    fn connect_a11y_bus(deadline: Instant) -> (Option<Connection>, A11yBusStatus) {
        let session = connect_session_bus().filter(|_| Instant::now() < deadline);
        let bus_status = session
            .as_ref()
            .map(query_bus_status_on)
            .unwrap_or(A11yBusStatus::Unavailable);
        let addr = std::env::var("AT_SPI_BUS_ADDRESS")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let session = session.as_ref().filter(|_| Instant::now() < deadline)?;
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
            });
        let conn = addr.filter(|_| Instant::now() < deadline).and_then(|addr| {
            connection::Builder::address(addr.as_str())
                .ok()?
                .method_timeout(A11Y_METHOD_TIMEOUT)
                .build()
                .ok()
        });
        (conn, bus_status)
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

    fn dbus_pid(bus: &DiscoveryBus, bus_name: &str) -> Option<u32> {
        let reply = bus
            .ready()?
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

    fn get_accessible_name(bus: &DiscoveryBus, dest: &str, path: &str) -> Option<String> {
        let reply = bus
            .ready()?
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

    fn get_children(bus: &DiscoveryBus, dest: &str, path: &str) -> Vec<(String, OwnedObjectPath)> {
        let Some(conn) = bus.ready() else {
            return Vec::new();
        };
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
        if bus.ready().is_none() {
            return Vec::new();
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
            if bus.ready().is_none() {
                break;
            }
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

    fn get_state(bus: &DiscoveryBus, dest: &str, path: &str) -> Vec<u32> {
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
        .ok()
        .and_then(|r| r.body().deserialize::<Vec<u32>>().ok())
        .unwrap_or_default()
    }

    fn get_role(bus: &DiscoveryBus, dest: &str, path: &str) -> u32 {
        let Some(conn) = bus.ready() else { return 0 };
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
            .ok()?;
        reply.body().deserialize::<(i32, i32, i32, i32)>().ok()
    }

    pub(super) fn query_visible_regions(
        snaps: &[SnapRect],
        pointer: &std::sync::OnceLock<gpui_kit::Point<gpui_kit::Pixels>>,
    ) -> A11yQueryResult {
        let started = Instant::now();
        if snaps.is_empty() {
            return A11yQueryResult::default();
        }
        let deadline = started + BUDGET;
        let (conn, bus_status) = connect_a11y_bus(deadline);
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
        );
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

        // Prioritize apps owning the focused snap when collecting frames.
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

        // Collect all live top-level frames before matching so global best-first
        // assignment prevents hidden/other-workspace windows from stealing slots.
        let mut live_frames: Vec<(String, OwnedObjectPath, FrameCandidate)> = Vec::new();
        for (app_bus, app_path, pid, app_name) in app_infos {
            if Instant::now() >= deadline {
                break;
            }
            let frames = get_children(&conn, &app_bus, app_path.as_str());
            for (frame_bus, frame_path) in frames {
                if Instant::now() >= deadline {
                    break;
                }
                let states = get_state(&conn, &frame_bus, frame_path.as_str());
                if has_state(&states, STATE_DEFUNCT) || has_state(&states, STATE_ICONIFIED) {
                    continue;
                }
                let extents_win =
                    get_extents(&conn, &frame_bus, frame_path.as_str(), CoordSpace::Window)
                        .unwrap_or((0, 0, 0, 0));
                let extents_scr =
                    get_extents(&conn, &frame_bus, frame_path.as_str(), CoordSpace::Screen)
                        .unwrap_or((0, 0, 0, 0));
                if (extents_win.2 <= 0 || extents_win.3 <= 0)
                    && (extents_scr.2 <= 0 || extents_scr.3 <= 0)
                {
                    continue;
                }
                let title =
                    get_accessible_name(&conn, &frame_bus, frame_path.as_str()).unwrap_or_default();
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

        let candidates: Vec<FrameCandidate> =
            live_frames.iter().map(|(_, _, c)| c.clone()).collect();
        let mut matched_pairs = match_frames_to_snaps(&candidates, &ordered_snaps);
        if let Some(p) = pointer.get() {
            matched_pairs.sort_by_key(|&(_, ix)| !ordered_snaps[ix].bounds.contains(p));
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
            let owner_z_rank = (owner_snap.focused, owner_snap.recency);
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
                parent_bounds: Option<gpui_kit::Bounds<gpui_kit::Pixels>>,
            }

            let mut raw_regions = Vec::new();
            let mut queue: VecDeque<BfsNode> = VecDeque::new();
            let mut nearby: VecDeque<BfsNode> = VecDeque::new();
            for (c_bus, c_path) in get_children(&conn, frame_bus, frame_path.as_str())
                .into_iter()
                .take(MAX_CHILDREN_PER_NODE)
            {
                queue.push_back(BfsNode {
                    bus: c_bus,
                    path: c_path,
                    effective_depth: 1,
                    raw_depth: 1,
                    parent_bounds: Some(owner_snap.bounds),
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

                // Missing or invalid extents (e.g. Firefox `DOCUMENT_WEB` or
                // `Menu Bar` returning `(-1, -1, -1, -1)`) must NOT prune the
                // subtree: skip recording this container and keep walking its
                // visible children. Only prune when a valid box lies completely
                // outside the visible window viewport.
                let global_bounds = get_extents(&conn, &bus, path.as_str(), transform.coord_space)
                    .and_then(|(ex, ey, ew, eh)| transform.map_rect(ex, ey, ew, eh));
                if let Some(gb) = global_bounds {
                    let clipped = gb.intersect(&owner_snap.bounds);
                    if f32::from(clipped.size.width) < 4.0 || f32::from(clipped.size.height) < 4.0 {
                        continue;
                    }
                    let role_id = get_role(&conn, &bus, path.as_str());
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
                    owner_snap.bounds,
                );
                if next_eff <= MAX_EFFECTIVE_DEPTH && next_raw <= MAX_RAW_DEPTH {
                    let child_parent_bounds = global_bounds.or(parent_bounds);
                    // Keep breadth-first order within each queue. A wide sidebar
                    // should not exhaust the budget before the hovered pane.
                    let children = if child_parent_bounds
                        .zip(pointer.get())
                        .is_some_and(|(b, p)| b.contains(p))
                    {
                        &mut nearby
                    } else {
                        &mut queue
                    };
                    for (c_bus, c_path) in get_children(&conn, &bus, path.as_str())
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
}

#[cfg(test)]
mod tests {
    use super::{
        A11yRegion, A11yRole, CoordSpace, FrameCandidate, SnapRect, calibrate_window_transform,
        clip_and_filter_regions, higher_z_occluders, match_frames_to_snaps, next_traversal_depth,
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

    fn frame(
        pid: Option<u32>,
        app_name: &str,
        title: &str,
        win_size: (i32, i32),
    ) -> FrameCandidate {
        FrameCandidate {
            app_pid: pid,
            app_name: app_name.to_owned(),
            title: title.to_owned(),
            extents_win: (0, 0, win_size.0, win_size.1),
            extents_scr: (0, 0, win_size.0, win_size.1),
        }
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
        let frames = vec![
            frame(Some(100), "firefox", "Docs — Mozilla Firefox", (800, 900)),
            frame(Some(100), "firefox", "Inbox", (800, 900)),
            frame(None, "nautilus", "Files", (600, 500)),
        ];

        let matches = match_frames_to_snaps(&frames, &snaps);
        // Focused Inbox window is ordered first for traversal budget.
        assert_eq!(matches, vec![(1, 1), (0, 0), (2, 2)]);
    }

    #[test]
    fn off_workspace_frame_never_steals_visible_window_slot() {
        // Live Ghostty regression: AT-SPI2 lists an inactive-workspace 2016x1086
        // frame BEFORE the active-workspace 1000x1086 frame sharing the same PID.
        let snaps = vec![snap(
            (1032., 50., 1000., 1086.),
            "com.mitchellh.ghostty",
            Some(427_306),
            "jb ~/W/s/mantle",
            true,
            50,
        )];
        let frames = vec![
            frame(
                Some(427_306),
                "Unnamed",
                "Other Workspace Tab",
                (2016, 1086),
            ),
            frame(Some(427_306), "Unnamed", "jb ~/W/s/mantle", (1000, 1086)),
            frame(Some(427_306), "Unnamed", "Scrolled Off Tab", (2016, 1086)),
        ];
        assert_eq!(match_frames_to_snaps(&frames, &snaps), vec![(1, 0)]);

        // Even if only the mismatched off-workspace frame exists, both title and
        // aspect ratio disagree so it must be rejected rather than mis-anchored.
        let only_offscreen = vec![frames[0].clone()];
        assert!(match_frames_to_snaps(&only_offscreen, &snaps).is_empty());
    }

    #[test]
    fn frame_matching_tiebreak_prefers_earlier_snap_index() {
        let snaps = vec![
            snap((0., 0., 500., 400.), "app", Some(7), "", false, 0),
            snap((500., 0., 500., 400.), "app", Some(7), "", false, 0),
        ];
        let frames = vec![frame(Some(7), "app", "", (500, 400))];
        assert_eq!(match_frames_to_snaps(&frames, &snaps), vec![(0, 0)]);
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
    fn partially_scrolled_window_calibrates_on_unclipped_bounds_and_clips_to_visible() {
        // Niri tile scrolled 200px past the left edge of the monitor: unclipped
        // window is (-200, 50, 1000, 800), visible clipped rect is (0, 50, 800, 800).
        let scrolled = snap((0., 50., 800., 800.), "firefox", Some(42), "Page", true, 10)
            .with_unclipped_bounds(-200., 50., 1000., 800.);
        let tf = calibrate_window_transform(
            (0, 0, 1000, 800),
            (0, 0, 1000, 800),
            scrolled.unclipped_bounds,
        );
        // A button at window-local x=300 sits at global x=100 (not x=300!).
        let btn = tf.map_rect(300, 100, 120, 40).expect("valid button");
        assert_eq!(
            btn,
            Bounds::new(point(px(100.), px(150.)), size(px(120.), px(40.)))
        );
        let kept = clip_and_filter_regions(
            vec![A11yRegion {
                bounds: btn,
                role: A11yRole::Control,
                depth: 3,
                z_rank: (true, 10),
            }],
            &scrolled,
            &[],
        );
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].bounds, btn);
    }

    #[test]
    fn pass_through_wrappers_and_missing_extents_do_not_consume_effective_depth() {
        let win = Bounds::new(point(px(0.), px(0.)), size(px(1000.), px(1086.)));
        // Repeated full-window GTK4/Adwaita containers keep effective_depth flat.
        let mut eff = 1;
        let mut raw = 1;
        for _ in 0..22 {
            (eff, raw) = next_traversal_depth(eff, raw, Some(win), Some(win), win);
        }
        assert_eq!(eff, 1);
        assert_eq!(raw, 23);

        // Missing/invalid extents container (e.g. Firefox DOCUMENT_WEB) also stays flat.
        let (eff2, raw2) = next_traversal_depth(eff, raw, None, Some(win), win);
        assert_eq!(eff2, 1);
        assert_eq!(raw2, 24);

        // A genuine sub-region increments effective depth.
        let sub = Bounds::new(point(px(40.), px(120.)), size(px(200.), px(40.)));
        let (eff3, raw3) = next_traversal_depth(eff2, raw2, Some(sub), Some(win), win);
        assert_eq!(eff3, 2);
        assert_eq!(raw3, 25);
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
                z_rank: (false, 10),
            },
            // Covered by modal dialog → dropped
            A11yRegion {
                bounds: Bounds::new(point(px(400.), px(300.)), size(px(120.), px(40.))),
                role: A11yRole::Control,
                depth: 4,
                z_rank: (false, 10),
            },
            // Visible button outside dialog, partially clipped on left → kept
            A11yRegion {
                bounds: Bounds::new(point(px(-10.), px(50.)), size(px(100.), px(32.))),
                role: A11yRole::Control,
                depth: 3,
                z_rank: (false, 10),
            },
            // Duplicate near-identical rect at higher depth replaces shallower container
            A11yRegion {
                bounds: Bounds::new(point(px(1.), px(50.)), size(px(90.), px(32.))),
                role: A11yRole::Control,
                depth: 5,
                z_rank: (false, 10),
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
            "bus_status": format!("{:?}", res.bus_status),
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
