//! # Placement: the two-zone chrome layout contract
//!
//! The user-designed scheme (2026-09-26): the **label owns the top zone**
//! (above the selection, or inside its top-left corner when the selection
//! hugs the screen top) and the **toolbar owns the bottom zone** (below
//! the selection, or inside its bottom-left corner when it reaches the
//! screen bottom). The zones cannot intersect by construction, the label
//! never depends on the toolbar's existence (no "reserving room" jumps
//! while dragging), and nothing renders off-screen.
//!
//! Both anchors are pure functions; the invariant is enforced by a grid
//! sweep test over 35 selection geometries. `ui::hud` and `ui::toolbar`
//! consume these — this module is the single source of truth.

use ::geometry::*;

use crate::session::ScrollRect;
use crate::settings::Settings;

/// Rough label width covering the widest "3072 × 1920" + padding; the
/// height matches the rendered chip.
const LABEL_W: f32 = 110.;
pub const LABEL_H: f32 = 24.;

/// Inset kept between the box border and elements drawn INSIDE it —
/// flush against the border line looks glued-on (user-reported).
const INSET: f32 = 12.;

/// Width of one drag-grip strip at the toolbar's left/right edge.
pub const GRIP_W: f32 = 12.;
/// Visual stroke of the scroll-capture region frame (logical px).
pub const FRAME_STROKE: f32 = 2.;

/// Unified frosted capsule toolbar geometry: concentric 8px-radius 32px
/// controls inside a 14px-radius 44px bar (`14 - 6 = 8`).
pub const ROW_H: f32 = 44.;
pub const BAR_PAD: f32 = 8.;
pub const ROW_GAP: f32 = 8.;
pub const TB_H: f32 = ROW_H * 2. + ROW_GAP;
pub const TB_W: f32 = 748.;
pub const BTN_SIZE: f32 = 32.;
pub const BTN_GAP: f32 = 3.;
const BTN_PITCH: f32 = BTN_SIZE + BTN_GAP;
const SEP_PITCH: f32 = 11. + BTN_GAP;
pub const TOOLBAR_GAP: f32 = 10.;
/// Floor for the degenerate everything-hidden bar (grips + padding +
/// slack) — the basis must stay positive for the clamps.
const ROW1_W_MIN: f32 = 48.;

/// Breathing room kept between the lowest element and the screen edge —
/// "fits at exactly zero margin" still looks glued on (measured).
const EDGE_B: f32 = 12.;

/// Label placement: ABOVE the selection, or — when the selection hugs
/// the top of the screen — INSIDE the box at its top-left corner. Never
/// below (see the module doc).
pub fn label_anchor(b: &Bounds<Pixels>, ws: Size<Pixels>) -> (f32, f32) {
    let inside = f32::from(b.top()) < LABEL_H + 10.;
    let x = (f32::from(b.left()) + if inside { INSET } else { 0. })
        .clamp(4., (f32::from(ws.width) - LABEL_W - 4.).max(4.));
    let y = if inside {
        // inside, top-left corner
        f32::from(b.top()) + 8.
    } else {
        f32::from(b.top()) - LABEL_H - 6.
    };
    (x, y)
}

/// Toolbar placement: centered BELOW the selection, or — when the selection
/// reaches the bottom of the screen — INSIDE the box. Horizontally clamped;
/// `width`/`height` are the toolbar's current size basis (see [`toolbar_size`]).
pub fn toolbar_anchor(b: &Bounds<Pixels>, ws: Size<Pixels>, width: f32, height: f32) -> (f32, f32) {
    let gap = TOOLBAR_GAP;
    let inside = f32::from(b.bottom()) + height + gap + EDGE_B > f32::from(ws.height);
    let raw_x = f32::from(b.left()) + f32::from(b.size.width) * 0.5 - width * 0.5;
    let x = raw_x.clamp(8., (f32::from(ws.width) - width - 8.).max(8.));
    let y = if inside {
        f32::from(b.bottom()) - height - gap
    } else {
        f32::from(b.bottom()) + gap
    };
    (x, y.clamp(8., (f32::from(ws.height) - height - 8.).max(8.)))
}

/// The toolbar's full rect: [`toolbar_anchor`] plus the width clamp the
/// render side applies (the state's base width, or the window minus
/// breathing room on narrow screens). One source of truth for render,
/// cursor hit-tests and the drag clamp — they cannot drift apart.
pub fn toolbar_bounds(
    b: &Bounds<Pixels>,
    ws: Size<Pixels>,
    width: f32,
    height: f32,
) -> Bounds<Pixels> {
    let (x, y) = toolbar_anchor(b, ws, width, height);
    let w = width.min((f32::from(ws.width) - 16.).max(1.));
    Bounds {
        origin: point(px(x), px(y)),
        size: size(px(w), px(height)),
    }
}

/// Reserve both rows while editing. The configured tool row can be wider than
/// the options row; neither may extend beyond the shared drag/placement bounds.
pub fn toolbar_size(annotating: bool, settings: &Settings) -> (f32, f32) {
    toolbar_size_for_row(row1_basis(settings), annotating)
}

pub(super) fn toolbar_size_for_row(row1: f32, annotating: bool) -> (f32, f32) {
    if annotating {
        (TB_W.max(row1), TB_H)
    } else {
        (row1, ROW_H)
    }
}

/// The default (factory-row) single-row width basis — what the tests
/// assert against and what a fresh install renders.
#[cfg(any(test, feature = "test-support"))]
pub fn default_row1_basis() -> f32 {
    row1_basis(&crate::settings::Settings::default())
}

/// Single-row width basis for the capsule toolbar: `2px` border + `16px`
/// horizontal padding + `24px` two grips + `3px` grip-to-grip gap = `45px`
/// base, plus `35px` per button and `14px` per separator.
pub fn row1_basis(settings: &Settings) -> f32 {
    let buttons = settings.row1_button_count() as f32;
    let separators = settings.row1_separator_count() as f32;
    (45. + BTN_PITCH * buttons + SEP_PITCH * separators).max(ROW1_W_MIN)
}

/// Single-row width basis for the floating pin's annotation toolbar (no grips):
/// `2px` border + `16px` horizontal padding - `3px` trailing gap = `15px`
/// base (with `+2px` rounding margin), plus `35px` per button and `14px` per separator.
pub fn pin_row1_basis(settings: &Settings) -> f32 {
    let items = settings.pin_tool_row();
    let buttons = items
        .iter()
        .filter(|item| matches!(item, crate::settings::ToolbarItem::Button(_)))
        .count() as f32;
    let separators = items
        .iter()
        .filter(|item| matches!(item, crate::settings::ToolbarItem::Separator))
        .count() as f32;
    (17. + BTN_PITCH * buttons + SEP_PITCH * separators).max(ROW1_W_MIN)
}

pub fn pin_toolbar_size(has_options: bool, settings: &Settings) -> (f32, f32) {
    toolbar_size_for_row(pin_row1_basis(settings), has_options)
}

/// Standalone image and collage editors omit unavailable exits. Measure
/// their filtered rows so the grip clamps stay aligned at the screen edge.
pub(super) fn editor_row_basis(row: &[crate::settings::ToolbarItem]) -> f32 {
    let separators = row
        .iter()
        .filter(|i| matches!(i, crate::settings::ToolbarItem::Separator))
        .count();
    let buttons = row.len() - separators;
    (45. + BTN_PITCH * buttons as f32 + SEP_PITCH * separators as f32).max(ROW1_W_MIN)
}

pub fn image_row1_basis(settings: &Settings) -> f32 {
    editor_row_basis(&settings.image_editor_row())
}

pub fn image_toolbar_size(annotating: bool, settings: &Settings) -> (f32, f32) {
    toolbar_size_for_row(image_row1_basis(settings), annotating)
}

/// Snap a bounds to whole pixels for DISPLAY (dim strips, chrome,
/// toolbar). Edges are rounded independently (round(origin)+round(size)
/// can drift by 1px from round(origin+size)). Cropping keeps its own
/// physical-pixel rounding — this is purely a rendering concern.
pub fn round_px(b: Bounds<Pixels>) -> Bounds<Pixels> {
    let l = f32::from(b.left()).round();
    let t = f32::from(b.top()).round();
    let r = f32::from(b.right()).round();
    let btm = f32::from(b.bottom()).round();
    Bounds {
        origin: point(px(l), px(t)),
        size: size(px(r - l), px(btm - t)),
    }
}

/// Output-local frame strokes separated from the capture's sampling boundary.
pub fn frame_strokes(rect: ScrollRect) -> [Bounds<Pixels>; 4] {
    // Independent edge rounding and compositor filtering can sample beyond
    // the logical crop. Move only the chrome; keep every selected content row.
    const CAPTURE_GAP_PIXELS: f32 = 2.;
    let (x, y) = (
        rect.x as f32 - CAPTURE_GAP_PIXELS,
        rect.y as f32 - CAPTURE_GAP_PIXELS,
    );
    let (w, h) = (
        rect.width as f32 + 2. * CAPTURE_GAP_PIXELS,
        rect.height as f32 + 2. * CAPTURE_GAP_PIXELS,
    );
    [
        Bounds {
            origin: point(px(x - FRAME_STROKE), px(y - FRAME_STROKE)),
            size: size(px(w + 2. * FRAME_STROKE), px(FRAME_STROKE)),
        },
        Bounds {
            origin: point(px(x - FRAME_STROKE), px(y + h)),
            size: size(px(w + 2. * FRAME_STROKE), px(FRAME_STROKE)),
        },
        Bounds {
            origin: point(px(x - FRAME_STROKE), px(y)),
            size: size(px(FRAME_STROKE), px(h)),
        },
        Bounds {
            origin: point(px(x + w), px(y)),
            size: size(px(FRAME_STROKE), px(h)),
        },
    ]
}

/// Size of the move affordance that rides at the frame's top edge.
/// Small and outside the rect: it can never be captured. Sized as a
/// capsule (2:1 would be too thin to read), and close enough to the
/// stroke to belong to it — a distant floating lozenge read as random
/// decoration.
pub const FRAME_CHIP_W: f32 = 46.;
pub const FRAME_CHIP_H: f32 = 18.;
pub const FRAME_CHIP_GAP: f32 = 4.;

/// The move chip: a small grip centered above the frame (below it when
/// the frame touches the output top). `None` when neither side has room
/// — a full-height selection cannot show it without painting inside the
/// capture rect, and the strokes are not draggable anyway (only this
/// handle moves the frame, vertically).
pub fn frame_grab_chip(rect: ScrollRect, out_w: f32, out_h: f32) -> Option<Bounds<Pixels>> {
    let x = (rect.x as f32 + rect.width as f32 / 2. - FRAME_CHIP_W / 2.)
        .clamp(0., (out_w - FRAME_CHIP_W).max(0.));
    let above = rect.y as f32 - FRAME_CHIP_GAP - FRAME_CHIP_H;
    if above >= 0. {
        return Some(Bounds {
            origin: point(px(x), px(above)),
            size: size(px(FRAME_CHIP_W), px(FRAME_CHIP_H)),
        });
    }
    let below = rect.y as f32 + rect.height as f32 + FRAME_CHIP_GAP;
    (below + FRAME_CHIP_H <= out_h).then(|| Bounds {
        origin: point(px(x), px(below)),
        size: size(px(FRAME_CHIP_W), px(FRAME_CHIP_H)),
    })
}

/// The chrome-free frame toolbar's size (logical px):
/// [⇕] | [Pause][Copy][Save][Pin][✕].
pub const FRAME_TB_W: f32 = 226.;
pub const FRAME_TB_H: f32 = 38.;
/// Gap between the frame edge and its toolbar.
pub const FRAME_TB_GAP: f32 = 10.;

/// Compact floating control bar shown outside a live recording region.
/// Reserve 61 points for the clock, six points per edge for padding
/// and rim, and a gap before each button. The format trigger reserves
/// the longer label and its chevron so the finish targets never shift.
pub const RECORD_ACTIONS: usize = if cfg!(target_os = "linux") { 5 } else { 4 };
pub const RECORD_FORMAT_W: f32 = 54.;
pub const RECORD_BAR_W: f32 =
    61. + 12. + RECORD_ACTIONS as f32 * (BTN_SIZE + BTN_GAP) + RECORD_FORMAT_W + BTN_GAP;
/// Three fixed commands (Save, Copy, Cancel) follow the format trigger.
pub const RECORD_FORMAT_X: f32 = RECORD_BAR_W - 6. - 3. * (BTN_SIZE + BTN_GAP) - RECORD_FORMAT_W;
pub const RECORD_BAR_H: f32 = 38.;
pub const RECORD_BAR_GAP: f32 = 10.;
// Two 28-point menu rows plus the GTK inset, rim and compositor shadow.
const RECORD_MENU_CLEARANCE: i32 = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordMenuSide {
    Above,
    Below,
    WithinBar,
}

/// Keep a compositor from flipping a constrained popup into the recording.
/// A side-mounted deck can use either direction, even on short displays.
pub fn record_menu_side(crop: ScrollRect, deck: ScrollRect, height: i32) -> RecordMenuSide {
    let above = deck.y + deck.height <= crop.y;
    let below = deck.y >= crop.y + crop.height;
    if !above && height - deck.y - deck.height >= RECORD_MENU_CLEARANCE {
        RecordMenuSide::Below
    } else if !below && deck.y >= RECORD_MENU_CLEARANCE {
        RecordMenuSide::Above
    } else {
        RecordMenuSide::WithinBar
    }
}

/// Keep a compact hit target around the dots outside the recording.
const RECORD_GRIP_W: i32 = 54;
const RECORD_GRIP_H: i32 = 18;

/// Prefer the long-capture grip position. Near the top edge the HUD can
/// occupy the same space below the frame. Slide the grip beside it, or
/// use a free side for full-height regions. Never fall back inside the crop.
pub fn record_grab_chip(
    rect: ScrollRect,
    screen: (i32, i32),
    deck: Option<ScrollRect>,
) -> Option<Bounds<Pixels>> {
    let (w, h) = screen;
    let (cw, ch, gap) = (RECORD_GRIP_W, RECORD_GRIP_H, 6);
    if !rect.fits(w, h) || w < cw || h < ch {
        return None;
    }
    let fits = |x: i32, y: i32| {
        let chip = ScrollRect {
            x,
            y,
            width: cw,
            height: ch,
        };
        let clear = |r: ScrollRect| {
            x + cw <= r.x || x >= r.x + r.width || y + ch <= r.y || y >= r.y + r.height
        };
        (chip.fits(w, h) && clear(rect) && deck.is_none_or(clear)).then(|| {
            Bounds::new(
                point(px(x as f32), px(y as f32)),
                size(px(cw as f32), px(ch as f32)),
            )
        })
    };
    let x = (rect.x + (rect.width - cw) / 2).clamp(0, w - cw);
    for y in [rect.y - gap - ch, rect.y + rect.height + gap] {
        if y < 0 || y > h - ch {
            continue;
        }
        if let Some(b) = fits(x, y) {
            return Some(b);
        }
        if let Some(d) = deck {
            for next in [d.x - gap - cw, d.x + d.width + gap] {
                if let Some(b) = fits(next, y) {
                    return Some(b);
                }
            }
        }
    }
    let cy = (rect.y + (rect.height - ch) / 2).clamp(0, h - ch);
    for x in [rect.x - gap - cw, rect.x + rect.width + gap] {
        if let Some(b) = fits(x, cy) {
            return Some(b);
        }
        if let Some(d) = deck {
            for y in [d.y - gap - ch, d.y + d.height + gap] {
                if let Some(b) = fits(x, y) {
                    return Some(b);
                }
            }
        }
    }
    None
}

/// Preserve an accessible local HUD even when a nearly full-screen frame
/// would leave too little space on every side at the requested position.
pub fn move_record_frame(
    start: ScrollRect,
    screen: (i32, i32),
    delta: (i32, i32),
    local_hud: bool,
) -> ScrollRect {
    let (w, h) = screen;
    if !start.fits(w, h) {
        return start;
    }
    let target = ScrollRect {
        x: start.x.saturating_add(delta.0).clamp(0, w - start.width),
        y: start.y.saturating_add(delta.1).clamp(0, h - start.height),
        ..start
    };
    if !local_hud || record_deck(target, w, h).is_some() {
        return target;
    }
    let dx = (RECORD_BAR_GAP + RECORD_BAR_W) as i32;
    let dy = (RECORD_BAR_GAP + RECORD_BAR_H) as i32;
    [
        ScrollRect { y: dy, ..target },
        ScrollRect {
            y: h - target.height - dy,
            ..target
        },
        ScrollRect { x: dx, ..target },
        ScrollRect {
            x: w - target.width - dx,
            ..target
        },
    ]
    .into_iter()
    .filter(|r| record_deck(*r, w, h).is_some())
    .min_by_key(|r| r.x.abs_diff(target.x) + r.y.abs_diff(target.y))
    .unwrap_or(start)
}

/// Place the recording control bar strictly outside `rect` so it never burns
/// into recorded frames. Prefer space for the format menu as well.
pub fn record_deck(rect: ScrollRect, out_w: i32, out_h: i32) -> Option<ScrollRect> {
    if !rect.fits(out_w, out_h) {
        return None;
    }
    let bw = RECORD_BAR_W as i32;
    let bh = RECORD_BAR_H as i32;
    let gap = RECORD_BAR_GAP as i32;
    if out_w < bw || out_h < bh {
        return None;
    }
    let cx = (rect.x + (rect.width - bw) / 2).clamp(0, out_w - bw);
    let cy = (rect.y + (rect.height - bh) / 2).clamp(0, out_h - bh);

    let deck = |x, y| ScrollRect {
        x,
        y,
        width: bw,
        height: bh,
    };
    let below = deck(cx, rect.y + rect.height + gap);
    let above = deck(cx, rect.y - gap - bh);
    let right = deck(rect.x + rect.width + gap, cy);
    let left = deck(rect.x - gap - bw, cy);
    [below, above, right, left]
        .into_iter()
        .filter(|r| r.fits(out_w, out_h))
        .min_by_key(|&r| record_menu_side(rect, r, out_h) == RecordMenuSide::WithinBar)
}

/// Overlapping fallback. Hosts must exclude it from capture or auto-hide it.
pub fn filtered_record_deck((w, h): (i32, i32)) -> Option<ScrollRect> {
    let width = RECORD_BAR_W as i32;
    let height = RECORD_BAR_H as i32;
    if w < width || h < height {
        return None;
    }
    Some(ScrollRect {
        x: (w - width) / 2,
        y: (h - height - RECORD_BAR_GAP as i32).max(0),
        width,
        height,
    })
}

/// The preview panel's preferred logical width (`ui::scroll_bar` renders it).
pub const SCROLL_PANEL_W: f32 = 264.;
/// Minimum compact width when side clearance is tighter than [`SCROLL_PANEL_W`]
/// (e.g. a centered 1200px browser window on a 1600px logical laptop screen).
pub const SCROLL_PANEL_MIN_W: f32 = 160.;
/// Gap kept between the capture rect and the panel floating beside it.
/// Clears the frame's visible stroke ([`FRAME_STROKE`]) with room to
/// spare; 12 matches the codebase's other breathing-room insets.
pub const SCROLL_PANEL_GAP: f32 = 12.;
/// Breathing room between the panel and the output edges: the vertical
/// clamp of the beside-the-rect placement, and the other-output dock's
/// margins.
pub const SCROLL_PANEL_MARGIN: f32 = 10.;

/// Which side of the capture rect the preview panel floats on.
///
/// wlr-screencopy captures the fully-composited output — including our
/// own layer surfaces — so any chrome painted over the capture rect
/// burns into every folded frame. The panel therefore only floats on
/// a side that leaves at least [`scroll_panel_min_strip`] of space between
/// the rect and the output edge — hanging BESIDE the rect, not pinned to
/// the output edge (user-reported: an edge-docked preview reads as
/// disconnected from the region it previews); when no side qualifies
/// it moves to another output, or (single monitor) the session goes
/// chrome-free.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScrollPanelDock {
    Left,
    Right,
    /// No side of the capture output fits; another output exists — the
    /// panel lives there (peripheral, but visible and interactive).
    OtherOutput,
    /// Single monitor, no side fits: no panel at all. The frame window
    /// hosts the session alone (strokes stay strictly outside the rect,
    /// exits go through the keyboard).
    Hidden,
}

/// Full side strip for a full-width ([`SCROLL_PANEL_W`]) beside-the-rect panel.
pub fn scroll_panel_strip() -> f32 {
    SCROLL_PANEL_GAP + SCROLL_PANEL_W
}

/// Minimum side strip for a compact ([`SCROLL_PANEL_MIN_W`]) beside-the-rect panel.
pub fn scroll_panel_min_strip() -> f32 {
    SCROLL_PANEL_GAP + SCROLL_PANEL_MIN_W
}

/// Pick the panel dock for a capture rect. A side qualifies at full width
/// first (`>= 276px`), then at compact adaptive width (`>= 172px`); among
/// qualifying sides in the same tier prefer the right side.
pub fn plan_scroll_panel(rect: ScrollRect, out_w: f32, other_output: bool) -> ScrollPanelDock {
    let free_left = rect.x as f32;
    let free_right = out_w - (rect.x + rect.width) as f32;
    let full = scroll_panel_strip();
    match (free_left >= full, free_right >= full) {
        (true, false) => return ScrollPanelDock::Left,
        (false, true) => return ScrollPanelDock::Right,
        (true, true) => return ScrollPanelDock::Right,
        (false, false) => {}
    }
    let min_strip = scroll_panel_min_strip();
    match (free_left >= min_strip, free_right >= min_strip) {
        (true, false) => ScrollPanelDock::Left,
        (false, true) => ScrollPanelDock::Right,
        (true, true) => ScrollPanelDock::Right,
        (false, false) if other_output => ScrollPanelDock::OtherOutput,
        (false, false) => ScrollPanelDock::Hidden,
    }
}

/// Logical width of the docked preview panel: [`SCROLL_PANEL_W`] when room
/// allows, or an adaptive compact width (`[SCROLL_PANEL_MIN_W, SCROLL_PANEL_W]`)
/// sized strictly within the chosen side's clearance so the panel never
/// crosses [`SCROLL_PANEL_GAP`] into the capture rect.
pub fn scroll_panel_width(rect: ScrollRect, out_w: f32, dock: ScrollPanelDock) -> f32 {
    let free = match dock {
        ScrollPanelDock::Left => rect.x as f32,
        ScrollPanelDock::Right => out_w - (rect.x + rect.width) as f32,
        ScrollPanelDock::OtherOutput | ScrollPanelDock::Hidden => return SCROLL_PANEL_W,
    };
    let avail = (free - SCROLL_PANEL_GAP).max(SCROLL_PANEL_MIN_W);
    (avail - 4.)
        .max(SCROLL_PANEL_MIN_W)
        .min(avail)
        .min(SCROLL_PANEL_W)
        .floor()
}

/// The preview panel's layer-shell position as `(top, left)` margins of
/// a `TOP | LEFT` anchor (layer surfaces ignore `window_bounds`
/// origins): floating BESIDE the capture rect instead of pinned to the
/// output edge. Horizontally the panel hugs the rect across
/// [`SCROLL_PANEL_GAP`] on the dock's side at its resolved `panel_w`;
/// vertically it aligns with the top edge, clamped into the output.
pub fn scroll_panel_margins(
    rect: ScrollRect,
    out_w: f32,
    out_h: f32,
    panel_w: f32,
    panel_h: f32,
    dock: ScrollPanelDock,
) -> (f32, f32) {
    match dock {
        ScrollPanelDock::Left => (
            panel_top(rect, out_h, panel_h),
            (rect.x as f32 - SCROLL_PANEL_GAP - panel_w).max(0.),
        ),
        ScrollPanelDock::Right => (
            panel_top(rect, out_h, panel_h),
            (rect.x as f32 + rect.width as f32 + SCROLL_PANEL_GAP).min((out_w - panel_w).max(0.)),
        ),
        ScrollPanelDock::OtherOutput | ScrollPanelDock::Hidden => {
            (SCROLL_PANEL_MARGIN, SCROLL_PANEL_MARGIN)
        }
    }
}

/// Vertical placement: aligned with the rect, clamped into the output
/// with the strip margin (the `.max(lo)` keeps the clamp panic-free on
/// degenerate outputs — the same posture as [`clamp_moved_rect`]).
pub fn panel_top(rect: ScrollRect, out_h: f32, panel_h: f32) -> f32 {
    let lo = SCROLL_PANEL_MARGIN;
    let hi = (out_h - panel_h - SCROLL_PANEL_MARGIN).max(lo);
    (rect.y as f32).clamp(
        lo.min((out_h - panel_h).max(0.)),
        hi.min((out_h - panel_h).max(0.)),
    )
}

/// Side decks follow the top of the sample. For wide selections keep
/// the toolbar usable on a short horizontal strip, reserving the grip.
pub fn scroll_deck(rect: ScrollRect, w: i32, h: i32) -> Option<ScrollRect> {
    if !rect.fits(w, h) || w < 176 || h < 96 {
        return None;
    }
    let dock = plan_scroll_panel(rect, w as f32, false);
    if matches!(dock, ScrollPanelDock::Right | ScrollPanelDock::Left) {
        let width = scroll_panel_width(rect, w as f32, dock);
        let height = rect.height.max(184).min(h);
        let (y, x) = scroll_panel_margins(rect, w as f32, h as f32, width, height as f32, dock);
        return Some(ScrollRect {
            x: x as i32,
            y: y as i32,
            width: width as i32,
            height,
        });
    }
    // A short deck can still show the action row even when the well
    // cannot fit. Never clamp it back over the sample.
    let gap = (FRAME_CHIP_GAP + FRAME_CHIP_H + 4.) as i32;
    let width = rect.width.clamp(176, 460).min(w);
    let x = (rect.x + (rect.width - width) / 2).clamp(0, w - width);
    let below = h - rect.y - rect.height - gap;
    let above = rect.y - gap;
    let down = below >= 112 || (above < 112 && below >= above);
    let height = if down { below } else { above }.min(240);
    if height < 48 {
        return None;
    }
    let y = if down {
        rect.y + rect.height + gap
    } else {
        rect.y - gap - height
    };
    Some(ScrollRect {
        x,
        y,
        width,
        height,
    })
}

/// A horizontal strip must stay clear even during a drag. Side decks
/// can follow the selection because the x coordinates remain disjoint.
pub fn move_scroll_frame(
    rect: ScrollRect,
    dy: f32,
    out_h: i32,
    panel: Option<ScrollRect>,
) -> ScrollRect {
    let mut moved = clamp_moved_rect(rect, dy, out_h as f32);
    if let Some(p) = panel
        && p.x < rect.x + rect.width
        && p.x + p.width > rect.x
    {
        let gap = (FRAME_CHIP_GAP + FRAME_CHIP_H + 4.) as i32;
        if p.y >= rect.y + rect.height {
            moved.y = moved.y.min(p.y - gap - rect.height);
        } else {
            moved.y = moved.y.max(p.y + p.height + gap);
        }
    }
    moved
}

/// Where the frame's toolbar sits — a placement ladder that NEVER
/// paints inside the capture rect (the same screencopy-composites-our
/// -layers trap as the panel):
///
/// 1. centered below the frame's bottom edge;
/// 2. flipped above the frame's top edge;
/// 3. docked at the top of a side strip the panel does NOT occupy;
/// 4. `None` — not rendered (the panel's buttons / the keyboard carry
///    the exits; the grab bands are input-only and keep working).
///
/// The historical behavior clamped rung 2 to `y = 0`, which landed the
/// toolbar INSIDE any full-height selection — the top of every frame
/// burned a 198×32 toolbar into the long screenshot. Same geometry
/// feeds the render and the input region (one source per concept).
pub fn frame_toolbar(
    rect: ScrollRect,
    out_w: f32,
    out_h: f32,
    panel: ScrollPanelDock,
) -> Option<Bounds<Pixels>> {
    let (x, y, w, h) = (
        rect.x as f32,
        rect.y as f32,
        rect.width as f32,
        rect.height as f32,
    );
    let centered = |top: f32| Bounds {
        origin: point(
            px((x + w / 2. - FRAME_TB_W / 2.).clamp(0., (out_w - FRAME_TB_W).max(0.))),
            px(top),
        ),
        size: size(px(FRAME_TB_W), px(FRAME_TB_H)),
    };
    // Rung 1: below (the visual default — next to where the content
    // grows).
    if y + h + FRAME_TB_GAP + FRAME_TB_H <= out_h {
        return Some(centered(y + h + FRAME_TB_GAP));
    }
    // Rung 2: above. No `.max(0.)` clamp: a rung that does not fit
    // falls through instead of pushing the bar inside the rect.
    if y - FRAME_TB_GAP - FRAME_TB_H >= 0. {
        return Some(centered(y - FRAME_TB_GAP - FRAME_TB_H));
    }
    // Rung 3: a side strip, panel-free (the panel anchors top-to-bottom
    // of its strip — nothing else may live there). Prefer the wider
    // strip; both free (panel elsewhere/hidden) → Right, matching the
    // panel's default side.
    let free_left = x;
    let free_right = out_w - (x + w);
    let need = FRAME_TB_W + SCROLL_PANEL_MARGIN;
    let left_ok = panel != ScrollPanelDock::Left && free_left >= need;
    let right_ok = panel != ScrollPanelDock::Right && free_right >= need;
    let side = match (left_ok, right_ok) {
        (true, true) if free_left > free_right => Some(true),
        (_, true) => Some(false),
        (true, false) => Some(true),
        (false, false) => None,
    };
    side.map(|is_left| Bounds {
        origin: point(
            px(if is_left {
                SCROLL_PANEL_MARGIN
            } else {
                out_w - FRAME_TB_W - SCROLL_PANEL_MARGIN
            }),
            px(SCROLL_PANEL_MARGIN),
        ),
        size: size(px(FRAME_TB_W), px(FRAME_TB_H)),
    })
}

/// Move `rect` vertically by `dy`, clamped inside the output. Pure —
/// the unit tests drive drags through here.
///
/// Vertical is the ONLY frame motion: for the sheet, "frame moves down"
/// is indistinguishable from "content scrolls up", while a horizontal
/// jump desyncs the stitch (the folded columns stop matching) — free
/// frame movement shipped broken long screenshots. The frozen x also
/// keeps the region clear of the preview panel, which hangs beside the
/// rect at its frozen launch position (layer surfaces cannot
/// re-anchor; see [`scroll_panel_margins`]).
pub fn clamp_moved_rect(rect: ScrollRect, dy: f32, out_h: f32) -> ScrollRect {
    // Degenerate-output posture: never panic on inverted bounds.
    let clamp = |v: f32, hi: f32| if hi < 0. { 0. } else { v.clamp(0., hi) };
    ScrollRect {
        x: rect.x,
        y: clamp(rect.y as f32 + dy, out_h - rect.height as f32) as i32,
        width: rect.width,
        height: rect.height,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BTN_PITCH, FRAME_CHIP_GAP, FRAME_CHIP_H, FRAME_CHIP_W, FRAME_TB_H, FRAME_TB_W, LABEL_H,
        ROW_H, SCROLL_PANEL_GAP, SCROLL_PANEL_MARGIN, SCROLL_PANEL_MIN_W, SCROLL_PANEL_W,
        SEP_PITCH, ScrollPanelDock, TB_H, TB_W, TOOLBAR_GAP, clamp_moved_rect, default_row1_basis,
        frame_grab_chip, frame_strokes, frame_toolbar, label_anchor, plan_scroll_panel,
        scroll_panel_margins, scroll_panel_width, toolbar_anchor, toolbar_size,
    };
    use crate::session::ScrollRect;
    use ::geometry::{Bounds, Pixels, point, px, size};

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds {
            origin: point(px(x), px(y)),
            size: size(px(w), px(h)),
        }
    }

    fn screen() -> ::geometry::Size<Pixels> {
        size(px(1920.), px(1080.))
    }

    #[test]
    fn label_sits_above_by_default() {
        let (x, y) = label_anchor(&bounds(50., 100., 300., 200.), screen());
        assert_eq!((x, y), (50., 70.));
    }

    #[test]
    fn label_goes_inside_top_left_when_hugging_the_top() {
        let (x, y) = label_anchor(&bounds(50., 0., 300., 200.), screen());
        assert_eq!((x, y), (50. + 12., 8.));
    }

    #[test]
    fn label_stays_put_while_dragging_near_the_bottom() {
        // The label must not depend on the toolbar (which only exists after
        // release): a drag reaching the screen bottom keeps the label above
        let (_, y) = label_anchor(&bounds(50., 300., 300., 779.), screen());
        assert_eq!(y, 270.);
    }

    #[test]
    fn label_clamps_near_the_right_edge() {
        let (x, _) = label_anchor(&bounds(1900., 100., 20., 200.), screen());
        assert_eq!(x, 1920. - 110. - 4.);
    }

    #[test]
    fn toolbar_sits_below_by_default() {
        let basis = default_row1_basis();
        let (x, y) = toolbar_anchor(&bounds(600., 100., 300., 200.), screen(), basis, ROW_H);
        assert_eq!((x, y), (750. - basis * 0.5, 300. + TOOLBAR_GAP));
    }

    #[test]
    fn toolbar_goes_inside_when_reaching_the_bottom() {
        // two-row toolbar (annotating): the tall case
        let (x, y) = toolbar_anchor(&bounds(600., 300., 300., 780.), screen(), TB_W, TB_H);
        assert_eq!((x, y), (750. - TB_W * 0.5, 1080. - TB_H - TOOLBAR_GAP));
    }

    #[test]
    fn toolbar_clamps_horizontally() {
        // selections hugging either edge clamp within the screen margin
        let left_box = bounds(10., 200., 80., 200.);
        let (lx, _) = toolbar_anchor(&left_box, screen(), 500., ROW_H);
        assert_eq!(lx, 8.);

        let right_box = bounds(1800., 500., 100., 200.);
        let (rx, _) = toolbar_anchor(&right_box, screen(), TB_W, TB_H);
        assert_eq!(rx, 1920. - TB_W - 8.);
    }

    #[test]
    fn toolbar_size_switches_with_state() {
        let s = crate::settings::Settings::default();
        assert_eq!(toolbar_size(false, &s), (super::row1_basis(&s), ROW_H));
        assert_eq!(
            toolbar_size(true, &s),
            (TB_W.max(super::row1_basis(&s)), TB_H)
        );
    }

    #[test]
    fn toolbar_size_follows_the_configured_row() {
        use crate::settings::{DEFAULT_ROW, Settings, ToolbarButton, ToolbarItem};
        let baseline = default_row1_basis();
        // three buttons off: row one shrinks by exactly three pitches
        let mut s = Settings::default();
        s.set_row(
            DEFAULT_ROW
                .iter()
                .filter(|item| {
                    !matches!(
                        item,
                        ToolbarItem::Button(
                            ToolbarButton::Pin | ToolbarButton::Scroll | ToolbarButton::Text
                        )
                    )
                })
                .cloned()
                .collect(),
        );
        let (w, h) = toolbar_size(false, &s);
        assert_eq!(w, baseline - 3. * BTN_PITCH);
        assert_eq!(h, ROW_H);
        // Both rows contribute to the editing bounds
        assert_eq!(
            toolbar_size(true, &s),
            (TB_W.max(super::row1_basis(&s)), TB_H)
        );

        // an extra separator grows the basis by its pitch
        let mut s = Settings::default();
        s.set_row(
            DEFAULT_ROW
                .iter()
                .cloned()
                .chain([ToolbarItem::Separator])
                .collect(),
        );
        assert_eq!(toolbar_size(false, &s).0, baseline + SEP_PITCH);

        // empty row (hide everything): the floor keeps the basis positive
        let mut s = Settings::default();
        s.set_row(Vec::new());
        assert_eq!(toolbar_size(false, &s).0, super::ROW1_W_MIN);
    }

    #[test]
    fn zones_stay_disjoint_across_a_grid_of_selections() {
        // The scheme's core invariant: the label zone (top) and the toolbar
        // zone (bottom) never overlap and never leave the screen — swept
        // over a representative grid of selection geometries, with the
        // toolbar at its tallest (two rows while annotating).
        for top in [0., 4., 34., 50., 78., 200., 800.] {
            for bottom in [top + 40., 1000., 1040., 1072., 1080.] {
                if bottom <= top || bottom > 1080. {
                    continue;
                }
                let b = bounds(50., top, 300., bottom - top);
                let (_, ly) = label_anchor(&b, screen());
                let (_, ty) = toolbar_anchor(&b, screen(), TB_W, TB_H);
                assert!(ly >= 0., "label off-screen for {b:?}");
                assert!(
                    ty >= 0. && ty + TB_H <= 1080.,
                    "toolbar off-screen for {b:?}"
                );
                assert!(
                    ly + LABEL_H <= ty,
                    "zones overlap for {b:?}: label {}..{}, toolbar {ty}..{}",
                    ly,
                    ly + LABEL_H,
                    ty + TB_H
                );
            }
        }
    }

    fn rect(x: i32, y: i32) -> ScrollRect {
        ScrollRect {
            x,
            y,
            width: 400,
            height: 300,
        }
    }

    #[test]
    fn drag_moves_and_clamps_inside_the_output() {
        // vertical-only motion (the ⇕ handle): x is frozen at the
        // rect's position, y clamps to the output
        let moved = clamp_moved_rect(rect(100, 100), -40., 1080.);
        assert_eq!((moved.x, moved.y), (100, 60));
        // clamped at the top edge
        let clamped = clamp_moved_rect(rect(100, 100), -500., 1080.);
        assert_eq!((clamped.x, clamped.y), (100, 0));
        // clamped at the bottom edge (region fully on-screen)
        let clamped = clamp_moved_rect(rect(100, 900), 5000., 1080.);
        assert_eq!(
            (clamped.x, clamped.y),
            (100, 1080 - 300),
            "the region must stay fully inside the output"
        );
        // size never changes — drags move, they do not resize
        assert_eq!((moved.width, moved.height), (400, 300));
    }

    #[test]
    fn scroll_deck_tracks_edges_and_stays_clear_during_drag() {
        let r = rect(200, 150);
        let p = super::scroll_deck(r, 1200, 800).unwrap();
        assert_eq!((p.x, p.y, p.height), (612, 150, 300));
        assert_eq!(
            super::scroll_deck(rect(740, 120), 1200, 800).unwrap().x,
            464
        );
        for y in [0, 40, 240, 440, 500] {
            let r = ScrollRect {
                width: 1100,
                ..rect(50, y)
            };
            let p = super::scroll_deck(r, 1200, 800).unwrap();
            assert!(p.fits(1200, 800));
            for dy in [-2000., 0., 2000.] {
                let next = super::move_scroll_frame(r, dy, 800, Some(p));
                assert!(next.fits(1200, 800));
                assert!(next.y + next.height + 22 <= p.y || p.y + p.height + 22 <= next.y);
            }
        }
    }

    #[test]
    fn preview_panel_floats_beside_the_capture_rect() {
        // Right dock: the panel's left edge hangs SCROLL_PANEL_GAP to
        // the right of the rect, aligned at the top.
        let (top, left) = scroll_panel_margins(
            rect(100, 200),
            1920.,
            1080.,
            SCROLL_PANEL_W,
            400.,
            ScrollPanelDock::Right,
        );
        assert_eq!(left, 100. + 400. + SCROLL_PANEL_GAP);
        assert_eq!(top, 200.);
        // Left dock: mirrored — the panel's right edge sits GAP left of
        // the rect (this rect leaves room on that side).
        let (top, left) = scroll_panel_margins(
            rect(600, 200),
            1920.,
            1080.,
            SCROLL_PANEL_W,
            400.,
            ScrollPanelDock::Left,
        );
        assert_eq!(left, 600. - SCROLL_PANEL_GAP - SCROLL_PANEL_W);
        assert_eq!(top, 200.);
        // A rect near the output bottom clamps the panel back on-screen.
        let (top, _) = scroll_panel_margins(
            rect(100, 900),
            1920.,
            1080.,
            SCROLL_PANEL_W,
            400.,
            ScrollPanelDock::Right,
        );
        assert_eq!(top, 1080. - 400. - SCROLL_PANEL_MARGIN);
        // Another output has no rect to hug: the historical edge corner.
        let (top, left) = scroll_panel_margins(
            rect(100, 200),
            1920.,
            1080.,
            SCROLL_PANEL_W,
            400.,
            ScrollPanelDock::OtherOutput,
        );
        assert_eq!((top, left), (SCROLL_PANEL_MARGIN, SCROLL_PANEL_MARGIN));
        // A dock that does not fit (defensive — the planner would have
        // returned Hidden) clamps against the output instead of going
        // off-screen.
        let (_, left) = scroll_panel_margins(
            rect(100, 200),
            1920.,
            1080.,
            SCROLL_PANEL_W,
            400.,
            ScrollPanelDock::Left,
        );
        assert_eq!(left, 0.);
    }

    #[test]
    fn panel_beside_the_rect_never_overlaps_it() {
        // The session's burn-in guard: the panel is frozen at its
        // launch position and the frame moves VERTICALLY only, so
        // launch-time x-disjointness must hold for every docked
        // geometry (a horizontal drag that slid the region under the
        // panel is structurally impossible — clamp_moved_rect has no
        // dx). Swept like the selection's two-zone grid above.
        let panel_h = 680.; // tall launch-time height basis
        for x in [0, 50, 200, 300, 960, 1500] {
            for w in [16, 200, 400, 800, 1300, 1700] {
                if x + w > 1920 {
                    continue;
                }
                let r = ScrollRect {
                    x,
                    y: 100,
                    width: w,
                    height: 500,
                };
                let dock = plan_scroll_panel(r, 1920., false);
                let region = bounds(x as f32, 100., w as f32, 500.);
                for side in [ScrollPanelDock::Left, ScrollPanelDock::Right] {
                    if dock != side {
                        continue; // only the planned side actually docks
                    }
                    let panel_w = scroll_panel_width(r, 1920., side);
                    let (top, left) = scroll_panel_margins(r, 1920., 1080., panel_w, panel_h, side);
                    let panel = bounds(left, top, panel_w, panel_h);
                    let inter = region.intersect(&panel);
                    assert!(
                        f32::from(inter.size.width) <= 0. || f32::from(inter.size.height) <= 0.,
                        "panel {panel:?} must not overlap the region {region:?} ({side:?})"
                    );
                    // and stays fully on the output
                    assert!(left >= 0. && left + panel_w <= 1920.);
                    assert!(top >= SCROLL_PANEL_MARGIN && top + panel_h <= 1080.);
                }
            }
        }
    }

    #[test]
    fn scroll_frame_clears_capture_rounding_and_filter_footprint() {
        // Screencopy and the UI round independently. Reserve an outward
        // pixel for compositor filtering around the captured rectangle.
        for scale in [1.0f32, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0] {
            for origin in [0, 1, 17, 100, 101] {
                for (width, height) in [(16, 17), (399, 301), (800, 600)] {
                    let rect = ScrollRect {
                        x: origin,
                        y: origin + 1,
                        width,
                        height,
                    };
                    let left = (rect.x as f32 * scale).floor() - 1.;
                    let top = (rect.y as f32 * scale).floor() - 1.;
                    let right = ((rect.x + width) as f32 * scale).ceil() + 1.;
                    let bottom = ((rect.y + height) as f32 * scale).ceil() + 1.;
                    for stroke in frame_strokes(rect) {
                        let sl = (f32::from(stroke.left()) * scale).floor();
                        let st = (f32::from(stroke.top()) * scale).floor();
                        let sr = (f32::from(stroke.right()) * scale).ceil();
                        let sb = (f32::from(stroke.bottom()) * scale).ceil();
                        assert!(
                            sr <= left || sl >= right || sb <= top || st >= bottom,
                            "frame {stroke:?} reaches capture footprint at {scale}x: {rect:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn grab_chip_stays_outside_the_capture_rect() {
        // Above by default, centered on the frame.
        let chip = frame_grab_chip(rect(100, 100), 1920., 1080.).unwrap();
        assert_eq!(
            f32::from(chip.origin.x),
            100. + 400. / 2. - FRAME_CHIP_W / 2.
        );
        assert_eq!(
            f32::from(chip.origin.y),
            100. - FRAME_CHIP_GAP - FRAME_CHIP_H
        );
        // At the output top it flips below the frame.
        let chip = frame_grab_chip(rect(100, 0), 1920., 1080.).unwrap();
        assert_eq!(f32::from(chip.origin.y), 0. + 300. + FRAME_CHIP_GAP);
        // Full height leaves nowhere legal: no chip at all.
        let full = ScrollRect {
            x: 100,
            y: 0,
            width: 400,
            height: 1080,
        };
        assert!(frame_grab_chip(full, 1920., 1080.).is_none());
        // Never outside the output horizontally.
        let chip = frame_grab_chip(rect(1800, 100), 1920., 1080.).unwrap();
        assert!(f32::from(chip.right()) <= 1920.);
    }

    #[test]
    fn frame_toolbar_below_by_default_flips_at_the_top_clamps_x() {
        let dock = ScrollPanelDock::Right;
        // centered under the frame's bottom edge, one gap below
        let below = frame_toolbar(rect(100, 100), 1920., 1080., dock).unwrap();
        assert_eq!(
            (
                f32::from(below.origin.x),
                f32::from(below.origin.y),
                f32::from(below.size.width),
                f32::from(below.size.height)
            ),
            (
                100. + 400. / 2. - FRAME_TB_W / 2.,
                100. + 300. + 10.,
                FRAME_TB_W,
                FRAME_TB_H
            )
        );
        // a frame near the screen bottom: the toolbar flips ABOVE the
        // frame's top edge instead of leaving the output
        let r = ScrollRect {
            x: 100,
            y: 760,
            width: 400,
            height: 300,
        };
        let flipped = frame_toolbar(r, 1920., 1080., dock).unwrap();
        assert_eq!(f32::from(flipped.origin.y), 760. - 10. - FRAME_TB_H);
        // near the right edge the bar pins into the output
        let r = ScrollRect {
            x: 1800,
            y: 100,
            width: 100,
            height: 100,
        };
        let pinned = frame_toolbar(r, 1920., 1080., dock).unwrap();
        assert_eq!(f32::from(pinned.origin.x), 1920. - FRAME_TB_W);
    }

    #[test]
    fn frame_toolbar_never_sits_inside_a_full_height_rect() {
        // The historical bug: a full-height selection (the classic
        // tall-column long screenshot) flipped the toolbar "above" and
        // clamped it to y = 0 — INSIDE the capture region, so every
        // folded frame carried a 198×32 toolbar at its top. The
        // ladder must find somewhere outside or hide the bar instead.
        let full_height = ScrollRect {
            x: 760,
            y: 0,
            width: 400,
            height: 1080,
        };
        // sides fit (760 left, 760 right) — the toolbar docks into the
        // panel-FREE strip's top; with the panel right that is the left
        // strip (verified in full below), and it must never overlap the
        // capture region.
        let docked = frame_toolbar(full_height, 1920., 1080., ScrollPanelDock::Right).unwrap();
        let region = bounds(
            full_height.x as f32,
            full_height.y as f32,
            full_height.width as f32,
            full_height.height as f32,
        );
        let inter = region.intersect(&docked);
        assert!(
            f32::from(inter.size.width) <= 0. || f32::from(inter.size.height) <= 0.,
            "toolbar must not overlap the capture region: {docked:?} ∩ {region:?}"
        );

        // the panel occupies the right strip → the toolbar takes the
        // panel-free LEFT strip
        let left = frame_toolbar(full_height, 1920., 1080., ScrollPanelDock::Right).unwrap();
        assert_eq!(
            (f32::from(left.origin.x), f32::from(left.origin.y)),
            (SCROLL_PANEL_MARGIN, SCROLL_PANEL_MARGIN)
        );

        // panel LEFT → toolbar RIGHT
        let right = frame_toolbar(full_height, 1920., 1080., ScrollPanelDock::Left).unwrap();
        assert_eq!(
            (f32::from(right.origin.x), f32::from(right.origin.y)),
            (
                1920. - FRAME_TB_W - SCROLL_PANEL_MARGIN,
                SCROLL_PANEL_MARGIN
            )
        );

        // full-screen rect: no strip exists anywhere — hidden, never
        // inside (whatever the panel does)
        let full_screen = ScrollRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        };
        assert_eq!(
            frame_toolbar(full_screen, 1920., 1080., ScrollPanelDock::Right),
            None
        );
        assert_eq!(
            frame_toolbar(full_screen, 1920., 1080., ScrollPanelDock::Hidden),
            None
        );
    }

    #[test]
    fn scroll_panel_docks_where_it_fits() {
        let full = |w: i32| ScrollRect {
            x: 0,
            y: 0,
            width: w,
            height: 1080,
        };
        // partial-width rect: the wider free side wins
        assert_eq!(
            plan_scroll_panel(full(1000), 1920., false),
            ScrollPanelDock::Right
        );
        assert_eq!(
            plan_scroll_panel(
                ScrollRect {
                    x: 920,
                    y: 0,
                    width: 1000,
                    height: 1080
                },
                1920.,
                false
            ),
            ScrollPanelDock::Left
        );
        // one-sided full fit docks that side (320 ≥ 276 on the right)
        assert_eq!(
            plan_scroll_panel(full(1600), 1920., false),
            ScrollPanelDock::Right
        );
        assert_eq!(
            scroll_panel_width(full(1600), 1920., ScrollPanelDock::Right),
            SCROLL_PANEL_W
        );
        // a 220px remainder (>= 188 compact threshold) docks an adaptive compact panel
        assert_eq!(
            plan_scroll_panel(full(1700), 1920., false),
            ScrollPanelDock::Right
        );
        let compact_w = scroll_panel_width(full(1700), 1920., ScrollPanelDock::Right);
        assert!(
            (SCROLL_PANEL_MIN_W..SCROLL_PANEL_W).contains(&compact_w),
            "expected compact panel width, got {compact_w}"
        );
        // a 150px remainder (< 188 compact threshold) hides on single monitor
        assert_eq!(
            plan_scroll_panel(full(1770), 1920., false),
            ScrollPanelDock::Hidden
        );
        // neither side fits: another output wins over hiding
        assert_eq!(
            plan_scroll_panel(full(1920), 1920., true),
            ScrollPanelDock::OtherOutput
        );
        assert_eq!(
            plan_scroll_panel(full(1920), 1920., false),
            ScrollPanelDock::Hidden
        );
    }

    #[test]
    fn recording_grip_avoids_the_crop_and_hud() {
        use super::{record_deck, record_grab_chip};
        let screen = (1600, 1000);
        for (x, y, width, height) in [
            (150, 150, 500, 400),
            (0, 0, 500, 400),
            (0, 0, 1600, 940),
            (0, 600, 1600, 400),
            (0, 0, 1100, 1000),
            (600, 0, 1000, 1000),
            (0, 0, 16, 16),
        ] {
            let rect = ScrollRect {
                x,
                y,
                width,
                height,
            };
            let deck = record_deck(rect, screen.0, screen.1);
            let grip = record_grab_chip(rect, screen, deck).unwrap();
            let (l, t, r, b) = (
                f32::from(grip.left()),
                f32::from(grip.top()),
                f32::from(grip.right()),
                f32::from(grip.bottom()),
            );
            assert!(l >= 0. && t >= 0. && r <= 1600. && b <= 1000.);
            for area in [Some(rect), deck].into_iter().flatten() {
                assert!(
                    r <= area.x as f32
                        || l >= (area.x + area.width) as f32
                        || b <= area.y as f32
                        || t >= (area.y + area.height) as f32
                );
            }
        }
        let full = ScrollRect {
            x: 0,
            y: 0,
            width: 1600,
            height: 1000,
        };
        assert!(record_grab_chip(full, screen, None).is_none());
        assert!(record_grab_chip(full, (0, 0), None).is_none());
    }

    #[test]
    fn recording_pan_clamps_and_keeps_a_local_deck_reachable() {
        use super::{move_record_frame, record_deck};
        let start = ScrollRect {
            x: 0,
            y: 0,
            width: 960,
            height: 740,
        };
        let screen = (1000, 800);
        let edge = move_record_frame(start, screen, (i32::MAX, i32::MAX), true);
        assert_eq!(
            edge,
            ScrollRect {
                x: 40,
                y: 60,
                ..start
            }
        );
        assert_eq!(move_record_frame(edge, screen, (-100, -100), true), start);
        let free = move_record_frame(start, screen, (20, 30), false);
        assert_eq!(free.y, 30);
        assert!(record_deck(free, 1000, 800).is_none());
        let docked = move_record_frame(start, screen, (20, 30), true);
        assert_eq!(docked.x, 20);
        assert!(record_deck(docked, 1000, 800).is_some());
        assert_eq!(move_record_frame(start, (0, 0), (1, 1), false), start);
    }

    #[test]
    fn filtered_deck_is_reachable_even_on_exact_fit_and_rejects_tiny_outputs() {
        use super::{RECORD_BAR_H, RECORD_BAR_W, filtered_record_deck};
        let w = RECORD_BAR_W as i32;
        let h = RECORD_BAR_H as i32;
        assert!(filtered_record_deck((w - 1, h)).is_none());
        assert!(filtered_record_deck((w, h - 1)).is_none());
        assert!(filtered_record_deck((0, 0)).is_none());
        for size in [(w, h), (w + 1, h + 2), (1512, 982)] {
            let deck = filtered_record_deck(size).unwrap();
            assert!(deck.fits(size.0, size.1));
            assert_eq!(deck.x, (size.0 - w) / 2);
        }
    }

    #[test]
    fn record_menu_prefers_clearance_and_stays_in_the_bar_for_narrow_margins() {
        use super::{RecordMenuSide::*, record_deck, record_menu_side};

        for (x, y, width, height, expected) in [
            (320, 152, 640, 400, Below),
            // There is room for the bar below, but GTK would flip its menu.
            (320, 346, 640, 400, Above),
            (320, 380, 640, 400, Above),
            (550, 20, 640, 760, Below),
            (100, 20, 640, 760, Below),
            (260, 12, 760, 732, WithinBar),
            (260, 56, 760, 738, WithinBar),
        ] {
            let crop = ScrollRect {
                x,
                y,
                width,
                height,
            };
            let deck = record_deck(crop, 1280, 800).unwrap();
            assert_eq!(record_menu_side(crop, deck, 800), expected, "{crop:?}");
            if expected == Above {
                assert!(deck.y + deck.height <= crop.y);
            }
        }
    }

    #[test]
    fn record_deck_never_overlaps_selection() {
        use super::record_deck;
        let disjoint = |a: ScrollRect, b: ScrollRect| {
            a.x + a.width <= b.x
                || b.x + b.width <= a.x
                || a.y + a.height <= b.y
                || b.y + b.height <= a.y
        };
        let cases = [
            // Prefers below
            ScrollRect {
                x: 200,
                y: 200,
                width: 400,
                height: 300,
            },
            // Touches bottom -> above
            ScrollRect {
                x: 200,
                y: 700,
                width: 400,
                height: 380,
            },
            // Full height, room on right
            ScrollRect {
                x: 100,
                y: 0,
                width: 500,
                height: 1080,
            },
            // Full height touching right, room on left
            ScrollRect {
                x: 1000,
                y: 0,
                width: 920,
                height: 1080,
            },
        ];
        for rect in cases {
            let deck = record_deck(rect, 1920, 1080).expect("expected deck placement");
            assert!(deck.fits(1920, 1080));
            assert!(disjoint(rect, deck), "rect={rect:?} deck={deck:?}");
        }
        // Fullscreen single monitor -> None
        assert!(
            record_deck(
                ScrollRect {
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                },
                1920,
                1080,
            )
            .is_none()
        );
    }
}
