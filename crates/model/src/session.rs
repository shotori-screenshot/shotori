//! Shared screenshot selection and captures for every overlay in one session.
//!
//! This module is the session core: the state (screens, selection,
//! pointer, toolbar drag), the selection gestures and the geometry
//! mapping. Child modules include [`smart`] (pixel-based
//! region detection), [`annotations`] (annotation-tool glue),
//! [`crop`] (selection geometry and pixels), [`export`] (export and native
//! layer composition), and [`raster_preview`] (optional software preview).
//! Session tests
//! stay centralized here — they share one fixture set and drive the
//! session through its public surface.
use std::sync::Arc;

use ::geometry::*;

use crate::selection::Selection;
use ::platform::capture::Capture;

/// How far a press on an annotation shape may travel before it stops
/// being a click (select) and turns into a draw stroke instead.
const CLICK_SLOP: f32 = 4.;

// One inset for placement, editing and movement; the outline is painted inside
// the text bounds, so no separate border outset may consume this breathing room.

#[derive(Clone)]
struct Screen {
    capture: Arc<Capture>,
    logical_size: Size<Pixels>,
    /// Pixel-based smart-region candidates for this output's frozen
    /// capture (see [`crate::regiondetect`]). None until the
    /// background analysis lands — hover/click fall back to the
    /// compositor snap rects until then.
    detector: Option<Arc<crate::regiondetect::RegionDetector>>,
}

/// An in-flight move of the selected shape(s) (issue #5 phase B, group
/// drags since the marquee): the press-time snapshots plus the press
/// point — every move re-derives each shape from its snapshot, and
/// commit records one `Edit`/`EditMany`.
struct MoveDrag {
    /// Every shape that moves, primary last; each with its press-time
    /// snapshot.
    before: Vec<(usize, annotation::Shape)>,
    /// Computing freehand outlines can tessellate a whole stroke. Every
    /// motion clamps against the same press-time ink.
    movement_bounds: Option<Bounds<Pixels>>,
    press: Point<Pixels>,
    /// Present when Alt+drag cloned the selection so release records one
    /// `AddMany` step and Escape removes the uncommitted clones.
    cloned: Option<annotation::CloneDrag>,
}

/// The marquee (rubber-band) selection in flight: a drag that started
/// on blank canvas under the select tool. The rectangle lives in global
/// logical coordinates; release picks every shape whose frame
/// intersects it.
struct MarqueeDrag {
    start: Point<Pixels>,
    current: Point<Pixels>,
    /// Shift held at press: keep the existing selection and add the
    /// marquee's hits to it instead of replacing.
    additive: bool,
    /// The selection as it was at press time — the additive base (a
    /// plain marquee replaces it, so it only matters for Shift).
    base: Vec<usize>,
}

/// An in-flight handle drag (issue #5 phase C): which handle anchor of
/// the selected shape, plus the press-time snapshot. The anchor
/// follows the pointer exactly (no snapping yet); commit records one
/// Edit.
struct HandleDrag {
    press: Point<Pixels>,
    ix: usize,
    anchor: usize,
    before: annotation::Shape,
}

/// The magnifier loupe's target (issue #19): the desktop-global point a
/// precision drag is placing — a selection CORNER resize (an edge drag
/// aims a line, not a pixel) or any placed-shape handle drag
/// (endpoints, corners and vertices are all point placements). The
/// CONTENT centers on the focus; the INSET floats `outward`, the ±1
/// diagonal away from the resized body — visible beside the point when
/// fine-tuning, out of the way when not (covering the point itself
/// blocks the coarse pass; tried, reverted).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loupe {
    /// The point being placed (desktop-global).
    pub focus: Point<Pixels>,
    /// ±1 per axis: the diagonal away from the resized body.
    pub outward: (f32, f32),
}

/// The brush eraser's pointer chrome (issue #14), already mapped into
/// the asking window's local coordinates. The ring shows exactly the
/// circle deletion tests against ("what you see is what erases").
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EraserChrome {
    pub center: Point<Pixels>,
    pub radius: f32,
}

impl Screen {
    fn pixel_scale(&self) -> Option<f32> {
        let width = f32::from(self.logical_size.width);
        let height = f32::from(self.logical_size.height);
        if !width.is_finite() || !height.is_finite() || width < 1. || height < 1. {
            return None;
        }
        let scale = self.capture.width as f32 / width;
        (scale > 0.).then_some(scale)
    }

    fn bounds(&self) -> Bounds<Pixels> {
        Bounds {
            origin: point(
                px(self.capture.logical_pos.0 as f32),
                px(self.capture.logical_pos.1 as f32),
            ),
            size: self.logical_size,
        }
    }
}

pub struct RasterSelection {
    scale: f32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub bounds: Bounds<Pixels>,
}

pub use ::platform::scroll::ScrollRect;

pub struct ScreenshotSession {
    screens: Vec<Screen>,
    selection: Selection,
    active_output: Option<String>,
    selection_gesture: Option<editing::SelectionGesture>,
    nudge: Option<editing::NudgeGesture>,
    /// The pointer's last known position in GLOBAL desktop coordinates,
    /// reported by whichever window actually receives its events. Under
    /// Wayland's implicit grab a gesture's events all go to the PRESS
    /// window — the window the pointer physically sits over may have
    /// never seen a single move. Cursor affordances therefore read THIS
    /// (mapped into their own window), not a per-window position, or a
    /// state flip that lands chrome under a "fresh" window shows a
    /// stale cursor until the user wiggles the mouse.
    pointer_global: Option<Point<Pixels>>,
    /// A press that landed on a selectable annotation shape, waiting to
    /// resolve: release without motion CLICKS (select), motion past
    /// CLICK_SLOP converts it into a normal draw stroke starting at the
    /// press point (draw-through — pressing on a shape never blocks
    /// drawing, issue #5). Flags store `(shift, alt)` at press time.
    pending_click: Option<(usize, Point<Pixels>, bool, bool)>,
    /// The marquee selection in flight (select tool, press on blank
    /// canvas). Set at press and dropped on release; a press that never
    /// leaves CLICK_SLOP is a click (deselect), not a marquee.
    marquee: Option<MarqueeDrag>,
    /// Drag-move of the selected annotation in flight (phase B). Set
    /// when a press on the ALREADY-SELECTED shape moves past the click
    /// slop; the shape follows the pointer until release.
    moving: Option<MoveDrag>,
    /// Handle drag of the selected annotation in flight (phase C):
    /// grabbed an endpoint/vertex/corner of the selected shape.
    handle_drag: Option<HandleDrag>,
    blocked: bool,
    /// The user-dragged toolbar position (window-local to the ACTIVE
    /// output); None → the placement anchor decides. Reset by a NEW
    /// selection or a change of host window — moving/resizing the
    /// current selection keeps it (the user put it there deliberately).
    pin_anchor: Option<Bounds<Pixels>>,
    image_source: Option<image_layer::ImageSource>,
    collage_count: Option<usize>,
    toolbar_pos: Option<Point<Pixels>>,
    /// Set while the toolbar is being dragged by an edge grip.
    toolbar_drag: Option<ToolbarDrag>,
    /// The grip strips as last PAINTED on this output (window-local),
    /// reported by the measure canvas inside each grip element at paint
    /// time. The cursor's grab affordance reads THIS, not the basis
    /// derivation in [`ScreenshotSession::toolbar_grips`] — a stale
    /// width basis once put the right strip ~70px left of the rendered
    /// grip, over the buttons (user-reported; the two-row state sized
    /// the bar at the pre-customization TB_W while row one had grown to
    /// its configured width). One frame stale after any geometry
    /// change (paint runs after the render that reads it); the
    /// derivation stays as the first-frame fallback.
    toolbar_grips_reported: Option<(String, Bounds<Pixels>, Bounds<Pixels>)>,
    /// Window-snap targets in global logical coordinates; empty when the
    /// compositor exposes no supported IPC — see [`::platform::windowsnap`]
    snaps: Vec<::platform::windowsnap::SnapRect>,
    /// The hover outline's rect (GLOBAL logical coordinates), whichever
    /// source produced it: a smart detected region (which includes the
    /// snap windows injected as candidates) or, before detection has
    /// landed, a raw compositor snap rect.
    hovered: Option<Bounds<Pixels>>,
    /// Smart-selection hover state (debounce + manual wheel level) —
    /// see [`crate::regiondetect::SelectionCursor`]. Lives in the
    /// owning screen's PHYSICAL pixel space; `cursor_screen` pins it.
    smart_cursor: crate::regiondetect::SelectionCursor,
    cursor_screen: Option<usize>,
    crosshair_enabled: bool,
    loupe_enabled: bool,
    loupe_on_select_enabled: bool,
    /// Snapshot the preview at press. Neither release jitter nor a detector
    /// arriving during the gesture may replace it, including a miss.
    press_snap: Option<Bounds<Pixels>>,
    smart_range: Option<smart::SmartRange>,
    annotations: annotation::Annotations,
    /// Optional CLI `--tool` armed as soon as the first finalized selection lands.
    pending_tool: Option<annotation::ShapeKind>,
    raster: raster_preview::RasterPreview,
}

impl ScreenshotSession {
    pub fn new(captures: Vec<Arc<Capture>>, snaps: Vec<::platform::windowsnap::SnapRect>) -> Self {
        let cfg = crate::settings::current();
        Self {
            screens: captures
                .into_iter()
                .map(|capture| Screen {
                    logical_size: {
                        let (w, h) = capture.logical_size_f32();
                        size(px(w), px(h))
                    },
                    capture,
                    detector: None,
                })
                .collect(),
            selection: Selection::Idle,
            active_output: None,
            selection_gesture: None,
            nudge: None,
            pointer_global: None,
            pending_click: None,
            marquee: None,
            moving: None,
            handle_drag: None,
            blocked: false,
            pin_anchor: None,
            image_source: None,
            collage_count: None,
            toolbar_pos: None,
            toolbar_drag: None,
            toolbar_grips_reported: None,
            snaps,
            hovered: None,
            smart_cursor: Default::default(),
            cursor_screen: None,
            crosshair_enabled: cfg.capture().crosshair,
            loupe_enabled: cfg.capture().loupe,
            loupe_on_select_enabled: cfg.capture().loupe_on_select,
            press_snap: None,
            smart_range: None,
            // Placement behavior (auto-select on draw) comes from the
            // persisted settings, read once per capture — the overlay
            // session is rebuilt for every screenshot, there is no
            // live reload.
            annotations: cfg.new_annotations(),
            pending_tool: None,
            raster: Default::default(),
        }
    }

    /// Dedicated single-screen session backing in-pin annotation (`output_name = "pin"`).
    /// Base coordinates span `(0, 0 .. logical_size.width, logical_size.height)`.
    pub fn for_pin(
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        logical_size: Size<Pixels>,
        annotations: annotation::Annotations,
    ) -> Self {
        let capture = Arc::new(Capture {
            output_name: "pin".into(),
            identity: ::platform::capture::OutputIdentity::SessionOnly,
            logical_pos: (0, 0),
            logical_size: Some((
                f32::from(logical_size.width).round().max(1.) as i32,
                f32::from(logical_size.height).round().max(1.) as i32,
            )),
            scale: 1.,
            transform: ::platform::capture::Transform::Normal,
            width: width.max(1),
            height: height.max(1),
            rgba,
        });
        let mut session = Self::new(vec![capture], Vec::new());
        session.set_size("pin", logical_size);
        session.selection = Selection::Selected {
            bounds: Bounds::new(point(px(0.), px(0.)), logical_size),
        };
        session.active_output = Some("pin".into());
        session.annotations = annotations;
        session
    }

    pub fn take_annotations(&mut self) -> annotation::Annotations {
        self.finish_nudge();
        self.cancel_annotation();
        self.annotations.finish_polyline();
        self.annotations.deselect();
        std::mem::take(&mut self.annotations)
    }

    /// A stale overlay must never substitute another output for its crop.
    fn screen_bounds(&self, name: &str) -> Option<Bounds<Pixels>> {
        self.screens
            .iter()
            .find(|s| s.capture.output_name == name)
            .map(Screen::bounds)
    }

    /// Full-screen selection: the union of every screen's bounds — the
    /// `full` subcommand's non-interactive path. A cross-screen union
    /// exports at the highest participating density with transparent
    /// gaps, exactly like a user-drawn spanning selection.
    pub fn select_all(&mut self) {
        self.select_all_on(None);
    }

    /// Ctrl+A: cycle the selection between "this whole screen" and
    /// "every screen". Any state (idle, partial drag, another screen's
    /// selection) lands on the current screen first — that reads as
    /// "select all" to a user looking at one monitor — the second press
    /// spans everything, the third wraps back. Returns whether the
    /// selection changed.
    pub fn cycle_select_all(&mut self, name: &str) -> bool {
        if let Some(anchor) = self.image_anchor() {
            self.finish_nudge();
            self.cancel_selection_gesture();
            let current = self.selection.bounds();
            self.toolbar_pos = None;
            self.set_active_output(name);
            self.selection = Selection::Selected { bounds: anchor };
            if let Some(before) = current {
                self.annotations.record_selection(before, anchor);
            }
            self.apply_pending_tool();
            return current != Some(anchor);
        }
        let Some(screen_bounds) = self
            .screens
            .iter()
            .find(|s| s.capture.output_name == name)
            .map(|s| s.bounds())
        else {
            return false; // unregistered output — overlay contract broken
        };
        let Some(union) = self
            .screens
            .iter()
            .map(|s| s.bounds())
            .reduce(|a, b| a.union(&b))
        else {
            return false;
        };
        self.finish_nudge();
        self.cancel_selection_gesture();
        let current = self.selection.bounds();
        let next = if current == Some(union) {
            screen_bounds // all → this screen (wrap)
        } else if current == Some(screen_bounds) {
            union // this screen → all
        } else {
            screen_bounds // idle / partial / elsewhere → this screen
        };
        self.toolbar_pos = None; // the selection was replaced: re-anchor
        self.set_active_output(name);
        self.selection = Selection::Selected { bounds: next };
        if let Some(before) = current {
            self.annotations.record_selection(before, next);
        }
        self.apply_pending_tool();
        current != Some(next)
    }

    pub fn set_size(&mut self, name: &str, logical_size: Size<Pixels>) -> bool {
        if [logical_size.width, logical_size.height]
            .into_iter()
            .any(|v| !f32::from(v).is_finite() || v < px(1.))
        {
            return false;
        }
        // An unknown name (stale configure after an unmap) is a no-op, not
        // a panic — the bool contract already means "nothing changed".
        let Some(screen) = self
            .screens
            .iter_mut()
            .find(|s| s.capture.output_name == name)
        else {
            return false;
        };
        if screen.logical_size == logical_size {
            return false;
        }
        screen.logical_size = logical_size;
        self.raster.invalidate_geometry();
        true
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }
    pub fn blocked(&self) -> bool {
        self.blocked
    }
    pub fn set_blocked(&mut self, blocked: bool) {
        self.blocked = blocked;
    }
    pub fn active_on(&self, name: &str) -> bool {
        self.active_output.as_deref() == Some(name)
    }

    /// Change the host window of the toolbar-carrying selection. A
    /// dragged toolbar position is LOCAL to its host window — a new host
    /// must re-anchor (the same coordinates would mean somewhere else
    /// entirely on another screen).
    fn set_active_output(&mut self, name: &str) {
        if self.active_output.as_deref() != Some(name) {
            self.toolbar_pos = None;
        }
        self.active_output = Some(name.to_owned());
    }

    /// A finalized selection must carry its chrome with it. The size
    /// label and toolbar render only on the active output — but a
    /// move/resize edit (or a fresh drag) released with the selection
    /// living on a DIFFERENT output leaves `active_output` stale:
    /// Wayland's implicit grab delivers the whole gesture to the window
    /// where the press happened, and only `pointer_down` re-hosts. The
    /// result was both screens blank (the old one no longer intersects
    /// the selection, the new one is not "active") until the next click
    /// bailed it out. Follow the selection to the output holding its
    /// largest intersection. STICKY: the incumbent host wins ties — an
    /// ambiguous straddle across the seam must not churn the chrome to
    /// the other window (and a same-host call is a no-op, keeping any
    /// dragged toolbar position).
    fn follow_selection_host(&mut self) {
        let Some(bounds) = self.selection.bounds() else {
            return; // no finalized selection: nothing to follow
        };
        let overlap = |screen: &Screen| {
            let o = screen.bounds().intersect(&bounds);
            f32::from(o.size.width) * f32::from(o.size.height)
        };
        let incumbent = self
            .active_output
            .as_deref()
            .and_then(|name| self.screens.iter().find(|s| s.capture.output_name == name))
            .map(overlap)
            .unwrap_or(0.);
        // only a STRICTLY larger intersection dethrones the incumbent
        let challenger = self
            .screens
            .iter()
            .filter(|s| overlap(s) > incumbent)
            .map(|s| (s.capture.output_name.clone(), overlap(s)))
            .max_by(|a, b| {
                // total_cmp: overlap() is finite by construction, but the
                // comparator must not panic if that ever changes.
                a.1.total_cmp(&b.1)
            });
        if let Some((name, _)) = challenger {
            self.set_active_output(&name);
        }
    }

    pub fn local_bounds(&self, name: &str) -> Option<Bounds<Pixels>> {
        let screen = self.screen_bounds(name)?;
        let mut bounds = self.selection.bounds()?.intersect(&screen);
        if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
            return None;
        }
        bounds.origin -= screen.origin;
        Some(bounds)
    }

    pub fn backdrop_bounds(&self, name: &str) -> Option<Bounds<Pixels>> {
        self.local_bounds(name)?;
        let mut bounds = self.selection.bounds()?;
        bounds.origin -= self.screen_origin(name);
        Some(bounds)
    }

    pub fn begin(&mut self, name: &str, local: Point<Pixels>) {
        if self.blocked {
            return;
        }
        let global = local + self.screen_origin(name);
        self.smart_range = None;
        self.press_snap = self
            .hovered
            .filter(|b| b.contains(&global))
            .or_else(|| self.snap_target(global));
        self.hovered = None; // the outline steps aside for the real interaction
        self.finish_nudge();
        if let Some(before) = self.selection_snapshot() {
            self.selection_gesture = Some(editing::SelectionGesture::Reselect(before));
        } else {
            self.annotations.reset();
        }
        self.toolbar_pos = None; // a NEW selection re-anchors the toolbar
        self.set_active_output(name);
        self.selection.begin(global);
    }

    /// The union of every screen's bounds — the "desktop" a selection can
    /// occupy. Move/resize clamps to it (a selection cannot leave the
    /// captured area).
    fn desktop_bounds(&self) -> Option<Bounds<Pixels>> {
        self.screens
            .iter()
            .map(|s| s.bounds())
            .reduce(|a, b| a.union(&b))
    }

    /// Window-local → global logical coordinates for one output.
    pub fn to_global(&self, name: &str, local: Point<Pixels>) -> Point<Pixels> {
        local + self.screen_origin(name)
    }

    pub fn screen_origin(&self, name: &str) -> Point<Pixels> {
        // Infallible coordinate transforms use identity after an unmap.
        self.screen_bounds(name)
            .map(|b| b.origin)
            .unwrap_or_default()
    }

    /// The pointer's last known global position — see the field docs.
    pub fn pointer_global(&self) -> Option<Point<Pixels>> {
        self.pointer_global
    }

    /// That position mapped into this output's LOCAL coordinates
    /// (unclamped: the pointer may legitimately sit over another
    /// output, in which case the mapped point lies outside this
    /// window — hit-tests simply miss).
    pub fn pointer_in(&self, name: &str) -> Option<Point<Pixels>> {
        Some(self.pointer_global? - self.screen_bounds(name)?.origin)
    }

    /// This output's overlay window size (logical px), as last reported by
    /// [`ScreenshotSession::set_size`]. Chrome geometry (toolbar anchor)
    /// needs it outside render — e.g. the cursor's toolbar hit-test.
    pub fn overlay_size(&self, name: &str) -> Option<Size<Pixels>> {
        self.screen_bounds(name)
            .map(|b| b.size)
            .filter(|s| s.width > px(0.) && s.height > px(0.))
    }

    pub fn drag_to(&mut self, name: &str, local: Point<Pixels>) -> bool {
        if self.blocked {
            return false;
        }
        let global = self.to_global(name, local);
        if let Some(editing::SelectionGesture::Pending { press, .. }) = &self.selection_gesture {
            let delta = global - *press;
            if f32::from(delta.x).hypot(f32::from(delta.y)) <= CLICK_SLOP {
                return false;
            }
            self.selection.begin(*press);
            self.toolbar_pos = None;
            self.set_active_output(name);
            if let Some(editing::SelectionGesture::Pending { before, .. }) =
                self.selection_gesture.take()
            {
                self.selection_gesture = Some(editing::SelectionGesture::Reselect(before));
            }
        }
        if self.is_dragging_smart_range() {
            return self.drag_smart_range(global);
        }
        self.selection.drag_to(global)
    }

    pub fn end(&mut self, name: &str, local: Point<Pixels>) {
        if self.blocked {
            return;
        }
        self.drag_to(name, local);
        if matches!(
            self.selection_gesture,
            Some(editing::SelectionGesture::Pending { .. })
        ) {
            self.cancel_selection_gesture();
            return;
        }
        // drag_to already resolved the release sample, including a gap
        // between cells where the previous valid endpoint should stand.
        if let Selection::Dragging { current, .. } = self.selection {
            self.selection.end(current);
        }
        if self.selection_gesture.is_some() && !self.selection.is_selected() {
            self.cancel_selection_gesture();
            return;
        }
        // An in-place click (< selection::MIN_SIZE) leaves Idle — if a
        // smart region or a compositor window sits under the PRESS
        // point, select its rect instead (smart selection / window
        // snapping). A real drag still wins: freehand beats snap.
        if !self.selection.is_dragging() && !self.selection.is_selected() {
            if let Some(bounds) = self.press_snap {
                self.selection = Selection::Selected { bounds };
            }
            self.smart_cursor.reset();
        }
        self.finish_selection();
    }

    /// Commit the displayed rectangle without replaying motion with the
    /// shortcut's modifiers. A sliver must stay draggable, never snap.
    pub fn confirm_selection_drag(&mut self) -> bool {
        if self.blocked {
            return false;
        }
        if let Selection::Dragging { current, .. } = self.selection {
            let mut candidate = self.selection;
            candidate.end(current);
            if !candidate.is_selected() {
                return false;
            }
            self.selection = candidate;
            self.finish_selection();
        } else if self.selection.is_editing() {
            self.finish_selection_edit();
        } else {
            return false;
        }
        true
    }

    fn finish_selection_edit(&mut self) {
        self.selection.end_edit();
        self.follow_selection_host();
        self.smart_range = None;
        self.press_snap = None;
        self.commit_selection_gesture();
    }

    fn finish_selection(&mut self) {
        self.smart_range = None;
        self.press_snap = None;
        // A fresh drag can finish over the seam on another output — the
        // chrome host must follow the selection there, exactly like an
        // edit-release does (see `follow_selection_host`).
        self.follow_selection_host();
        self.commit_selection_gesture();
        self.apply_pending_tool();
    }

    fn snap_target(&mut self, global: Point<Pixels>) -> Option<Bounds<Pixels>> {
        self.smart_region_at(global).or_else(|| {
            crate::windowsnap::hit_test(&self.snaps, global)
                .map(|hit| crate::windowsnap::bounds(&self.snaps[hit]))
        })
    }

    /// Track the region under the cursor for the hover outline. Returns
    /// whether the hover changed so callers can schedule a repaint.
    /// Suppressed while dragging — the freehand region takes over — and
    /// while a modal is open. A FINALIZED selection ends the phase
    /// entirely: once the user has picked a region (drawn or snapped),
    /// hunting for more candidates under the pointer is noise, not a
    /// hint. The smart layer answers first (it has the compositor
    /// windows injected as candidates); the raw snap rects are the
    /// fallback until its background analysis lands.
    pub fn hover_at(&mut self, name: &str, local: Point<Pixels>) -> bool {
        if self.blocked
            || self.selection.is_dragging()
            || self.selection.is_selected()
            || self.selection.is_editing()
            || self.toolbar_drag.is_some()
            || self.annotations.enabled()
        {
            return false;
        }
        let global = local + self.screen_origin(name);
        let next = self.snap_target(global);
        if next == self.hovered {
            return false;
        }
        self.hovered = next;
        true
    }

    /// Accept the displayed target without querying a potentially newer detector.
    pub fn select_hovered(&mut self) -> bool {
        if self.blocked || !matches!(self.selection, Selection::Idle) {
            return false;
        }
        let Some(bounds) = self.hovered else {
            return false;
        };
        if !self.select_bounds(bounds) {
            return false;
        }
        self.smart_cursor.reset();
        true
    }

    /// The hovered region's rect in this output's local coordinates, for
    /// the hover outline; None when not hovering anything visible here.
    /// Also None once a selection is finalized — a stale `hovered` set
    /// before the selection landed (Ctrl+A mid-hover) must not paint.
    pub fn hover_bounds(&self, name: &str) -> Option<Bounds<Pixels>> {
        if self.blocked || self.selection.is_selected() {
            return None;
        }
        let screen = self.screen_bounds(name)?;
        let mut b = self.hovered?.intersect(&screen);
        if b.size.width <= px(0.) || b.size.height <= px(0.) {
            return None;
        }
        b.origin -= screen.origin;
        Some(b)
    }

    pub fn cancel_drag(&mut self) {
        if let Some(drag) = self.toolbar_drag.take() {
            // Esc mid-toolbar-drag: back to where it was. One Esc, one
            // thing — the selection below is untouched.
            self.toolbar_pos = drag.restore;
            return;
        }
        if self.cancel_selection_gesture() {
            return;
        }
        self.smart_range = None;
        self.press_snap = None;
        self.hovered = None;
        self.smart_cursor.reset();
        self.selection.cancel_drag();
    }

    pub fn annotations(&self) -> &annotation::Annotations {
        &self.annotations
    }
}

mod annotations;
mod crop;
pub use crop::SelectionGeometry;
mod editing;
mod export;
mod image_layer;
mod inline_text;
pub use inline_text::InlineText;
mod pin_layer;
mod preset;
mod raster_preview;
pub use raster_preview::DragPreviewPlanes;
mod smart;

mod toolbar;
use toolbar::ToolbarDrag;
#[cfg(test)]
mod tests {
    use super::ScreenshotSession;
    use crate::selection::Selection;
    use crate::session::ScrollRect;
    use ::geometry::{Bounds, point, px, size};
    use ::platform::capture::Capture;
    use std::sync::Arc;
    #[test]
    fn move_drag_preview_matches_full_rasterization() {
        use annotation::ShapeKind;

        // The lens variant covers the replay-set expansion: a magnifier
        // always re-rasterizes with the dragged shapes, or its content
        // would show the pre-drag composite.
        for lens in [false, true] {
            let mut capture = Capture::for_test((0, 0), 1.);
            capture.output_name = "left".into();
            capture.width = 640;
            capture.height = 480;
            capture.rgba = [90, 120, 60, 255].repeat(640 * 480);
            let mut session = ScreenshotSession::new(vec![Arc::new(capture)], Vec::new());
            {
                let s = &mut session;
                s.select_all();
                let area = s.selection.bounds().unwrap();
                s.edit_annotations(|a| {
                    a.toggle(ShapeKind::Pencil);
                    a.set_tool_size(10.);
                    for base_y in [120_u32, 320] {
                        a.begin(point(px(60.), px(base_y as f32)), area, false);
                        for k in 1..30_u32 {
                            a.drag_to(
                                point(
                                    px(60. + k as f32 * 14.),
                                    px(base_y as f32 + (k % 5) as f32 * 6.),
                                ),
                                area,
                                false,
                            );
                        }
                        a.end();
                    }
                    a.toggle(ShapeKind::Mosaic);
                    a.set_tool_size(16.);
                    a.begin(point(px(200.), px(380.)), area, false);
                    a.drag_to(point(px(420.), px(460.)), area, false);
                    a.end();
                    if lens {
                        a.toggle(ShapeKind::Magnifier);
                        a.begin(point(px(400.), px(60.)), area, false);
                        a.drag_to(point(px(560.), px(200.)), area, false);
                        a.end();
                    }
                    a.select_index(0);
                });
                let press = s.annotations.selected().unwrap().bounds.center();
                s.pointer_down("left", press, false, false);
                // Drag in bursts with a preview refresh between them,
                // exactly like render frames during a move gesture.
                for burst in 0..6_u32 {
                    let dest =
                        press + point(px((burst + 1) as f32 * 9.), px((burst % 3) as f32 * 5.));
                    s.pointer_move("left", dest, false);
                    s.filtered_preview("left");
                }
                let (_, preview) = s.filtered_preview("left").unwrap();
                // Expected: the full non-split pipeline over the exact
                // same state — the split replay must be pixel-identical.
                let committed = s.annotations.committed().to_vec();
                let cache = s.raster.cache.borrow();
                let original = cache.as_ref().unwrap();
                let mut pixels = original.original.rgba.clone();
                annotation::Annotations::rasterize_shapes(
                    committed.iter(),
                    &mut pixels,
                    original.original.width,
                    original.original.height,
                    original.original.bounds.origin,
                    original.original.scale,
                );
                let expected = annotation::render_image::rgba_to_render_image(
                    pixels,
                    original.original.width,
                    original.original.height,
                );
                assert_eq!(
                    preview.rgba.as_slice(),
                    expected.rgba.as_slice(),
                    "split replay diverged (lens={lens})"
                );
                // Release keeps the final frame — the split composite
                // already equals the full replay, no rebuild fires.
                drop(cache);
                s.pointer_up("left", press + point(px(54.), px(10.)), false);
                let (_, after) = s.filtered_preview("left").unwrap();
                assert!(Arc::ptr_eq(&preview, &after), "release rebuilt the frame");
            };
        }
    }

    #[test]
    fn lens_option_changes_publish_current_pixels_without_worker() {
        use annotation::{LensOption, ShapeKind};

        let mut capture = Capture::for_test((0, 0), 1.);
        capture.output_name = "left".into();
        capture.width = 800;
        capture.height = 800;
        capture.rgba = [50, 100, 150, 255].repeat(800 * 800);
        let mut session = ScreenshotSession::new(vec![Arc::new(capture)], Vec::new());
        {
            let s = &mut session;
            s.select_all();
            let area = s.selection.bounds().unwrap();
            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Magnifier);
                a.begin(point(px(80.), px(80.)), area, false);
                a.drag_to(point(px(350.), px(350.)), area, false);
                a.end();
                a.select_index(0);
            });
            let (_, before) = s.filtered_preview("left").unwrap();
            s.edit_annotations(|a| a.set_lens_connector(annotation::LensConnector::CenterDot));
            let (_, during) = s.request_filtered_preview("left").unwrap();
            assert!(!Arc::ptr_eq(&before, &during));
            assert!(!s.is_preview_busy());
            for option in [LensOption::Annotations, LensOption::Smooth] {
                s.edit_annotations(|a| a.set_lens_option(option, false));
                let (_, during) = s.request_filtered_preview("left").unwrap();
                assert!(!s.is_preview_busy());
                let mut pixels = [50, 100, 150, 255].repeat(800 * 800);
                s.annotations
                    .rasterize(&mut pixels, 800, 800, point(px(0.), px(0.)), 1.);
                let expected = annotation::render_image::rgba_to_render_image(pixels, 800, 800);
                assert_eq!(during.rgba.as_slice(), expected.rgba.as_slice());
                assert!(Arc::ptr_eq(
                    &s.request_filtered_preview("left").unwrap().1,
                    &during
                ));
            }
        };
        session.drain_preview();
        {
            let s = &mut session;
            let (_, preview) = s.request_filtered_preview("left").unwrap();
            assert!(!s.is_preview_busy());
            let (w, h, pixels) = s.crop("left").unwrap();
            let expected = annotation::render_image::rgba_to_render_image(pixels, w, h);
            assert_eq!(preview.rgba.as_slice(), expected.rgba.as_slice());
        };
    }

    #[test]
    fn lens_source_outline_tracks_both_shapes_without_rebuilding_the_image() {
        use annotation::{LensOption, ShapeKind};

        for ellipse in [false, true] {
            let mut cap = Capture::for_test((0, 0), 1.);
            cap.output_name = "left".into();
            cap.width = 600;
            cap.height = 600;
            cap.rgba = vec![255; 600 * 600 * 4];
            let mut session = ScreenshotSession::new(vec![Arc::new(cap)], Vec::new());
            {
                let s = &mut session;
                s.select_all();
                let area = s.selection.bounds().unwrap();
                s.edit_annotations(|a| {
                    a.toggle(ShapeKind::Rectangle);
                    a.begin(point(px(20.), px(20.)), area, false);
                    a.drag_to(point(px(80.), px(80.)), area, false);
                    a.end();
                    a.toggle(ShapeKind::Magnifier);
                    a.set_lens_option(LensOption::Ellipse, ellipse);
                    a.begin(point(px(100.), px(100.)), area, false);
                });
                let (_, image) = s.request_filtered_preview("left").unwrap();
                for x in 110..450 {
                    let end = point(px(x as f32), px(450.));
                    s.pointer_move("left", end, false);
                    let outline = s.local_lens_draft_outline("left").unwrap();
                    assert_eq!(
                        outline.kind,
                        if ellipse {
                            ShapeKind::Ellipse
                        } else {
                            ShapeKind::Rectangle
                        }
                    );
                    assert_eq!(outline.bounds.bottom_right(), end);
                    assert!(Arc::ptr_eq(
                        &s.request_filtered_preview("left").unwrap().1,
                        &image
                    ));
                    assert!(!s.is_preview_busy());
                }
                // Export still sees the live mark; only interactive preview defers it.
                assert_ne!(
                    s.crop("left").unwrap().2,
                    s.crop_without_freehand_draft("left").unwrap().2
                );
                s.pointer_up("left", point(px(450.), px(450.)), false);
                assert!(s.local_lens_draft_outline("left").is_none());
                assert!(!Arc::ptr_eq(
                    &s.request_filtered_preview("left").unwrap().1,
                    &image
                ));
                assert!(!s.is_preview_busy());
            };
            session.drain_preview();
            {
                let s = &mut session;
                let (_, image) = s.request_filtered_preview("left").unwrap();
                let (w, h, pixels) = s.crop("left").unwrap();
                let expected = annotation::render_image::rgba_to_render_image(pixels, w, h);
                assert_eq!(image.rgba.as_slice(), expected.rgba.as_slice());
            };
        }
    }

    #[test]
    fn confirmed_text_enlargement_stays_inside_capture_and_history() {
        let mut cap = Capture::for_test((0, 0), 1.);
        cap.output_name = "left".into();
        cap.width = 300;
        cap.height = 200;
        cap.rgba = vec![255; 300 * 200 * 4];
        let mut s = ScreenshotSession::new(vec![Arc::new(cap)], Vec::new());
        s.select_all();
        s.edit_annotations(|a| {
            a.set_tool_size(24.);
            a.add_text(
                Bounds::new(point(px(80.), px(50.)), size(px(150.), px(100.))),
                "Example\nSecond line".into(),
            );
        });
        let before = s.annotations.selected().unwrap().clone();
        s.edit_annotations(|a| a.apply_size(96.));
        let enlarged = s.annotations.selected().unwrap().clone();
        assert!(enlarged.bounds.right() <= px(298.));
        assert!(enlarged.bounds.bottom() <= px(198.));
        assert_eq!(enlarged.text, before.text);
        assert!(enlarged.size() > before.size());
        s.undo();
        assert_eq!(s.annotations.committed()[0], before);
        s.redo();
        assert_eq!(s.annotations.committed()[0], enlarged);
        s.edit_annotations(|a| {
            a.select_index(0);
        });
        for _ in 0..100 {
            s.edit_annotations(|a| {
                a.step_size(true);
            });
        }
        assert!(s.annotations.committed()[0].bounds.right() <= px(298.));
        assert!(s.annotations.committed()[0].bounds.bottom() <= px(198.));
    }

    #[test]
    fn first_text_input_updates_lens_before_confirmation() {
        use annotation::ShapeKind;

        let mut cap = Capture::for_test((0, 0), 1.);
        cap.output_name = "left".into();
        cap.width = 240;
        cap.height = 240;
        cap.rgba = vec![255; 240 * 240 * 4];
        let mut session = ScreenshotSession::new(vec![Arc::new(cap)], Vec::new());
        {
            let s = &mut session;
            s.select_all();
            let area = s.selection.bounds().unwrap();
            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Magnifier);
                a.begin(point(px(20.), px(20.)), area, false);
                a.drag_to(point(px(90.), px(90.)), area, false);
                a.end();
                a.toggle(ShapeKind::Text);
            });
            s.filtered_preview("left").unwrap();
            let bounds = Bounds::new(point(px(30.), px(35.)), size(px(60.), px(36.)));
            for value in ["A", "AB", ""] {
                s.preview_text(bounds, value.into());
                assert_eq!(s.annotations.committed().len(), 1);
                let (_, image) = s.request_filtered_preview("left").unwrap();
                let mut pixels = vec![255; 240 * 240 * 4];
                s.annotations
                    .rasterize(&mut pixels, 240, 240, point(px(0.), px(0.)), 1.);
                let expected = annotation::render_image::rgba_to_render_image(pixels, 240, 240);
                assert_eq!(image.rgba.as_slice(), expected.rgba.as_slice());
            }
            s.finish_text_edit(false);
            assert_eq!(s.annotations.committed().len(), 1);
            assert!(s.annotations.editing_text().is_none());
        };
    }

    #[test]
    fn drawing_over_lens_keeps_text_entry_and_repeated_badges_available() {
        use annotation::ShapeKind;
        let mut capture = Capture::for_test((0, 0), 1.);
        capture.output_name = "left".into();
        capture.width = 600;
        capture.height = 600;
        capture.rgba = vec![255; 600 * 600 * 4];
        let mut s = ScreenshotSession::new(vec![Arc::new(capture)], Vec::new());
        s.select_all();
        let area = s.selection.bounds().unwrap();
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Magnifier);
            a.begin(point(px(20.), px(20.)), area, false);
            a.drag_to(point(px(80.), px(80.)), area, false);
            a.end();
            a.toggle(ShapeKind::Text);
        });
        let destination = s.annotations.committed()[0]
            .magnified_bounds()
            .unwrap()
            .center();
        let source = point(px(40.), px(40.));
        assert!(s.annotations.hit_test(source).is_some());
        assert!(s.annotations.interaction_hit_test(source).is_none());
        assert!(s.text_bounds("left", source, 16.).is_some());
        s.edit_annotations(|a| a.toggle(ShapeKind::Number));
        for p in [source, point(px(65.), px(65.)), destination] {
            s.pointer_down("left", p, false, false);
            s.pointer_up("left", p, false);
            assert_eq!(s.annotations.tool(), Some(ShapeKind::Number));
            assert_eq!(s.annotations.selected().unwrap().kind, ShapeKind::Number);
        }
        assert_eq!(s.annotations.committed().len(), 4);
        assert_eq!(s.annotations.committed()[1].number, Some(1));
        assert_eq!(s.annotations.committed()[2].number, Some(2));
        assert_eq!(s.annotations.committed()[3].number, Some(3));
        s.finish_or_exit_annotation();
        assert!(
            s.annotations
                .interaction_hit_test(point(px(30.), px(70.)))
                .is_some()
        );
    }

    #[test]
    fn text_drag_and_later_ink_remain_current_inside_lens() {
        use annotation::ShapeKind;

        let mut cap = Capture::for_test((0, 0), 1.);
        cap.output_name = "left".into();
        cap.width = 240;
        cap.height = 240;
        cap.rgba = vec![255; 240 * 240 * 4];
        let mut session = ScreenshotSession::new(vec![Arc::new(cap)], Vec::new());
        let verify = |s: &mut ScreenshotSession| {
            let (_, image) = s.request_filtered_preview("left").unwrap();
            let mut pixels = vec![255; 240 * 240 * 4];
            s.annotations
                .rasterize(&mut pixels, 240, 240, point(px(0.), px(0.)), 1.);
            let expected = annotation::render_image::rgba_to_render_image(pixels, 240, 240);
            assert_eq!(image.rgba.as_slice(), expected.rgba.as_slice());
        };
        {
            let s = &mut session;
            s.select_all();
            let area = s.selection.bounds().unwrap();
            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Spotlight);
                a.begin(point(px(10.), px(10.)), area, false);
                a.drag_to(point(px(220.), px(220.)), area, false);
                a.end();
            });
            s.filtered_preview("left").unwrap();
            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Magnifier);
                a.begin(point(px(20.), px(20.)), area, false);
                a.drag_to(point(px(90.), px(90.)), area, false);
                a.end();
            });
            // Unselected heavy changes still use the worker; text edits must
            // supersede an already running job rather than revive its old pixels.
            s.edit_annotations(|a| a.deselect());
            s.request_filtered_preview("left");
            assert!(s.is_preview_busy());
            let bounds = s.text_bounds("left", point(px(30.), px(35.)), 18.).unwrap();
            s.edit_annotations(|a| {
                a.add_text(bounds, "Sample".into());
            });
            verify(s);
            let press = s.annotations.selected().unwrap().bounds.center();
            s.pointer_down("left", press, false, false);
            for delta in [8., 16.] {
                s.pointer_move("left", press + point(px(delta), px(delta)), false);
                assert!(s.is_body_moving());
                verify(s);
            }
            s.pointer_up("left", press + point(px(16.), px(16.)), false);
            verify(s);
        };
        session.drain_preview();
        verify(&mut session);
        {
            let s = &mut session;
            s.undo();
            s.filtered_preview("left").unwrap();
            verify(s);
            s.redo();
            s.filtered_preview("left").unwrap();
            verify(s);
            let area = s.selection.bounds().unwrap();
            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Pencil);
                a.begin(point(px(25.), px(25.)), area, false);
                a.drag_to(point(px(85.), px(85.)), area, false);
            });
            s.filtered_preview("left").unwrap();
            s.edit_annotations(|a| {
                a.end();
            });
            let (_, image) = s.filtered_preview("left").unwrap();
            let mut pixels = vec![255; 240 * 240 * 4];
            s.annotations
                .rasterize(&mut pixels, 240, 240, point(px(0.), px(0.)), 1.);
            let expected = annotation::render_image::rgba_to_render_image(pixels, 240, 240);
            assert_eq!(image.rgba.as_slice(), expected.rgba.as_slice());
        };
    }

    #[test]
    fn image_annotation_drags_keep_complete_frames_across_pauses_and_release() {
        use annotation::ShapeKind;

        for kind in [ShapeKind::Magnifier, ShapeKind::Spotlight] {
            let mut cap = Capture::for_test((0, 0), 1.);
            cap.output_name = "left".into();
            cap.width = 600;
            cap.height = 600;
            cap.rgba = vec![255; 600 * 600 * 4];
            let mut session = ScreenshotSession::new(vec![Arc::new(cap)], Vec::new());
            {
                let s = &mut session;
                s.select_all();
                let area = s.selection.bounds().unwrap();
                s.edit_annotations(|a| {
                    a.toggle(ShapeKind::Rectangle);
                    a.begin(point(px(30.), px(30.)), area, false);
                    a.drag_to(point(px(100.), px(100.)), area, false);
                    a.end();
                    a.toggle(kind);
                    a.begin(point(px(120.), px(120.)), area, false);
                    a.drag_to(point(px(380.), px(380.)), area, false);
                });
                s.filtered_preview("left").unwrap();
                s.pointer_move("left", point(px(400.), px(400.)), false);
                assert!(s.request_filtered_preview("left").is_some());
            };
            session.drain_preview();
            {
                let s = &mut session;
                // A held pointer at rest must not schedule more jobs or alternate images.
                let (_, image) = s.request_filtered_preview("left").unwrap();
                let (w, h, pixels) =
                    if kind == ShapeKind::Magnifier && s.annotations.draft_shape().is_some() {
                        s.crop_without_freehand_draft("left").unwrap()
                    } else {
                        s.crop("left").unwrap()
                    };
                let expected = annotation::render_image::rgba_to_render_image(pixels, w, h);
                assert_eq!(image.rgba.as_slice(), expected.rgba.as_slice());
                for _ in 0..4 {
                    s.pointer_move("left", point(px(400.), px(400.)), false);
                    let (_, idle) = s.request_filtered_preview("left").unwrap();
                    assert!(Arc::ptr_eq(&image, &idle));
                    assert!(!s.is_preview_busy());
                }
                s.pointer_move("left", point(px(410.), px(410.)), false);
                assert!(s.request_filtered_preview("left").is_some());
                s.pointer_up("left", point(px(410.), px(410.)), false);
                assert!(s.request_filtered_preview("left").is_some());
            };
            session.drain_preview();
            {
                let s = &mut session;
                let shape = s.annotations.selected().unwrap();
                let press = if kind == ShapeKind::Magnifier {
                    shape.magnified_bounds().unwrap().bottom_right() - point(px(20.), px(20.))
                } else {
                    shape.bounds.center()
                };
                s.pointer_down("left", press, false, false);
                let destination = press - point(px(25.), px(25.));
                s.pointer_move("left", destination, false);
                assert!(s.is_body_moving());
                assert!(
                    s.request_filtered_preview("left").is_some(),
                    "{kind:?} cleared the frame"
                );
                // Move drags replay synchronously over the split plane;
                // the retired per-frame worker is the bug this test
                // guards against.
                assert!(!s.is_preview_busy(), "{kind:?} spawned a drag worker");
                if kind == ShapeKind::Magnifier {
                    // No executor drain: every pointer update must already contain
                    // the new lens pixels used by the current selection frame.
                    for step in 1..8 {
                        s.pointer_move("left", destination - point(px(step as f32), px(0.)), false);
                        let (_, image) = s.request_filtered_preview("left").unwrap();
                        let original = s.crop_original("left").unwrap();
                        let mut pixels = original.2;
                        s.annotations.rasterize(
                            &mut pixels,
                            original.0,
                            original.1,
                            point(px(0.), px(0.)),
                            1.,
                        );
                        let expected = annotation::render_image::rgba_to_render_image(
                            pixels, original.0, original.1,
                        );
                        assert_eq!(image.rgba.as_slice(), expected.rgba.as_slice());
                        assert!(!s.is_preview_busy());
                    }
                }
                s.pointer_move("left", destination - point(px(5.), px(5.)), false);
                assert!(s.request_filtered_preview("left").is_some());
                s.pointer_up("left", destination, false);
                assert!(s.request_filtered_preview("left").is_some());
            };
            session.drain_preview();
            {
                let s = &mut session;
                let (_, image) = s.request_filtered_preview("left").unwrap();
                let (w, h, pixels) =
                    if kind == ShapeKind::Magnifier && s.annotations.draft_shape().is_some() {
                        s.crop_without_freehand_draft("left").unwrap()
                    } else {
                        s.crop("left").unwrap()
                    };
                let expected = annotation::render_image::rgba_to_render_image(pixels, w, h);
                assert_eq!(image.rgba.as_slice(), expected.rgba.as_slice());
                assert!(!s.is_preview_busy());
            };
        }
    }

    #[test]
    fn background_preview_preserves_release_and_never_reuses_a_cancelled_gesture() {
        use annotation::ShapeKind;

        let mut cap = Capture::for_test((0, 0), 1.);
        cap.output_name = "left".into();
        cap.width = 560;
        cap.height = 560;
        cap.rgba = vec![255; 560 * 560 * 4];
        let mut session = ScreenshotSession::new(vec![Arc::new(cap)], Vec::new());
        {
            let s = &mut session;
            s.select_all();
            s.edit_annotations(|a| a.toggle(ShapeKind::Blur));
            // Exercise raster jobs directly: pressing on an existing blur
            // now selects/moves it instead of starting another stroke.
            let selection = s.selection.bounds().unwrap();
            s.edit_annotations(|a| a.begin(point(px(0.), px(0.)), selection, false));
            s.pointer_move("left", point(px(540.), px(540.)), false);
            s.filtered_preview("left").unwrap();
            s.pointer_move("left", point(px(560.), px(560.)), false);
            assert!(s.request_filtered_preview("left").is_some());
            assert!(s.is_preview_busy());
            s.pointer_up("left", point(px(560.), px(560.)), false);
            // Keep the last completed preview visible until the final one arrives.
            assert!(s.request_filtered_preview("left").is_some());
        };
        session.drain_preview();
        {
            let s = &mut session;
            // the committed blur auto-selected (select-on-place); this
            // second gesture must DRAW again, not move it
            s.edit_annotations(|a| a.deselect());
            let selection = s.selection.bounds().unwrap();
            s.edit_annotations(|a| a.begin(point(px(0.), px(0.)), selection, false));
            s.pointer_move("left", point(px(540.), px(540.)), false);
            s.filtered_preview("left").unwrap();
            s.pointer_move("left", point(px(560.), px(560.)), false);
            assert!(s.request_filtered_preview("left").is_some());
            s.cancel_annotation();
            s.edit_annotations(|a| a.deselect());
            // Same tool and same start position, but a distinct gesture.
            let selection = s.selection.bounds().unwrap();
            s.edit_annotations(|a| a.begin(point(px(0.), px(0.)), selection, false));
            s.pointer_move("left", point(px(520.), px(520.)), false);
            assert!(s.request_filtered_preview("left").is_none());
        };
        session.drain_preview();
        {
            let s = &mut session;
            assert!(!s.is_preview_busy());
            assert!(s.request_filtered_preview("left").is_some());
            assert_eq!(
                s.raster.cache.borrow().as_ref().unwrap().draft_generation,
                s.annotations.draft_generation()
            );
        };
    }

    #[test]
    fn background_preview_coalesces_updates_and_rejects_cancelled_geometry() {
        use annotation::ShapeKind;

        let mut cap = Capture::for_test((0, 0), 1.);
        cap.output_name = "left".into();
        cap.width = 560;
        cap.height = 560;
        cap.rgba = (0..560 * 560)
            .flat_map(|i| [(i % 251) as u8, 70, 140, 255])
            .collect();
        let mut session = ScreenshotSession::new(vec![Arc::new(cap)], Vec::new());
        let immediate = {
            let s = &mut session;
            s.select_all();
            s.edit_annotations(|a| a.toggle(ShapeKind::Blur));
            let selection = s.selection.bounds().unwrap();
            s.edit_annotations(|a| a.begin(point(px(0.), px(0.)), selection, false));
            s.pointer_move("left", point(px(560.), px(560.)), false);
            assert!(s.request_filtered_preview("left").is_none());
            assert!(s.is_preview_busy());
            for i in 0..8 {
                s.pointer_move("left", point(px(520. + i as f32 * 4.), px(540.)), false);
                s.request_filtered_preview("left");
                assert!(s.is_preview_busy());
            }
            // Copy before draining the preview worker. The original 560-wide
            // draft would also blur the right-hand strip beyond the release.
            s.pointer_up("left", point(px(540.), px(540.)), false);
            assert!(s.is_preview_busy());
            let copy = s.crop_job("left", true)().unwrap();
            let raw = s.crop_job("left", false)().unwrap();
            assert_eq!((copy.width, copy.height), (560, 560));
            assert!(copy.rgba != raw.rgba);
            for (y, (marked, original)) in copy
                .rgba
                .as_chunks::<{ 560 * 4 }>()
                .0
                .iter()
                .zip(raw.rgba.as_chunks::<{ 560 * 4 }>().0)
                .enumerate()
            {
                let start = if y < 540 { 540 * 4 } else { 0 };
                assert!(
                    marked[start..] == original[start..],
                    "blur escaped on row {y}"
                );
            }
            copy.rgba
        };
        session.drain_preview();
        {
            let s = &mut session;
            assert!(!s.is_preview_busy());
            let (_, image) = s.request_filtered_preview("left").unwrap();
            assert!(immediate == s.crop("left").unwrap().2);
            let expected = immediate;
            assert_eq!(image.rgba.as_slice(), expected);
            s.edit_annotations(|a| a.deselect());
            let selection = s.selection.bounds().unwrap();
            s.edit_annotations(|a| a.begin(point(px(0.), px(0.)), selection, false));
            s.pointer_move("left", point(px(560.), px(560.)), false);
            s.request_filtered_preview("left");
            assert!(s.is_preview_busy());
            s.cancel_annotation();
            s.undo();
            assert!(s.request_filtered_preview("left").is_none());
        };
        session.drain_preview();
        {
            let s = &mut session;
            assert!(!s.is_preview_busy());
            assert!(s.request_filtered_preview("left").is_none());
            assert!(s.raster.cache.borrow().is_none());
            let selection = s.selection.bounds().unwrap();
            s.edit_annotations(|a| a.begin(point(px(0.), px(0.)), selection, false));
            s.pointer_move("left", point(px(560.), px(560.)), false);
            s.request_filtered_preview("left");
            assert!(s.is_preview_busy());
            s.set_size("left", size(px(300.), px(300.)));
        };
        session.drain_preview();
        {
            let s = &mut session;
            assert!(!s.is_preview_busy());
            let (_, actual) = s.request_filtered_preview("left").unwrap();
            let expected = s.crop("left").unwrap().2;

            assert_eq!(actual.rgba.as_slice(), expected);
        };
    }

    fn frame(name: &str, pos: (i32, i32), scale: f32, color: [u8; 4]) -> Capture {
        let mut cap = Capture::for_test(pos, scale);
        cap.output_name = name.into();
        cap.width = (100. * scale) as u32;
        cap.height = (100. * scale) as u32;
        cap.rgba = color.repeat((cap.width * cap.height) as usize);
        cap
    }

    fn screen(name: &str, pos: (i32, i32), scale: f32, color: [u8; 4]) -> Arc<Capture> {
        Arc::new(frame(name, pos, scale, color))
    }

    fn session() -> ScreenshotSession {
        use ::platform::capture::{Synthetic, capture_with};

        // Exercise the production frame boundary in the mixed-DPI selection,
        // annotation and PNG export tests, without requiring a compositor.
        let backend = Synthetic(|| {
            Ok(vec![
                frame("left", (-100, 20), 1., [255, 0, 0, 255]),
                frame("right", (0, 0), 2., [0, 255, 0, 255]),
            ])
        });
        let frames = capture_with(&backend).unwrap();
        ScreenshotSession::new(frames.into_iter().map(Arc::new).collect(), Vec::new())
    }

    #[test]
    fn pin_crop_keeps_global_geometry_independent_of_trigger_output() {
        let mut s = session();
        s.begin("left", point(px(80.), px(20.)));
        s.end("right", point(px(40.), px(90.)));
        let expected = Bounds::new(point(px(-20.), px(40.)), size(px(60.), px(50.)));
        for output in ["left", "right"] {
            let crop = s.crop_for_pin(output).unwrap();
            assert_eq!(crop.bounds, expected);
            assert_eq!((crop.width, crop.height), (120, 100));
            assert_eq!(crop.rgba, s.crop(output).unwrap().2);
        }
        // Native-pixel rounding and clipping must also be reflected in the
        // pin's origin, rather than using the unrounded requested selection.
        let mut s = ScreenshotSession::new(
            vec![screen("single", (-100, 20), 1.25, [255; 4])],
            Vec::new(),
        );
        s.begin("single", point(px(10.3), px(11.6)));
        s.end("single", point(px(50.3), px(61.6)));
        let crop = s.crop_for_pin("single").unwrap();
        assert_eq!(crop.bounds.origin, point(px(-89.6), px(32.)));
        assert_eq!(
            crop.bounds.size,
            size(px(crop.width as f32 / 1.25), px(crop.height as f32 / 1.25))
        );
    }

    fn snap(x: f32, y: f32, w: f32, h: f32) -> ::platform::windowsnap::SnapRect {
        ::platform::windowsnap::SnapRect::from_xywh(x, y, w, h, "fixture".into(), false, 0)
    }

    #[test]
    fn ctrl_a_cycles_screen_then_union_then_wraps() {
        let mut s = session();
        let right = s.screens[1].bounds(); // "right" is the fixture's focused-ish screen
        let union = s
            .screens
            .iter()
            .map(|sc| sc.bounds())
            .reduce(|a, b| a.union(&b))
            .unwrap();

        // idle → this screen
        assert!(s.cycle_select_all("right"));
        assert_eq!(s.selection().bounds(), Some(right));
        // this screen → every screen
        assert!(s.cycle_select_all("right"));
        assert_eq!(s.selection().bounds(), Some(union));
        // all → wraps back to this screen
        assert!(s.cycle_select_all("right"));
        assert_eq!(s.selection().bounds(), Some(right));
    }

    #[test]
    fn ctrl_a_from_a_partial_selection_lands_on_the_whole_screen() {
        let mut s = session();
        // a user-drawn partial rectangle somewhere else
        s.selection = Selection::Selected {
            bounds: Bounds {
                origin: point(px(-40.), px(60.)),
                size: size(px(100.), px(50.)),
            },
        };
        assert!(s.cycle_select_all("left"));
        assert_eq!(s.selection().bounds(), Some(s.screens[0].bounds()));
        // and anchors the active output
        assert_eq!(s.active_output.as_deref(), Some("left"));
    }

    #[test]
    fn scroll_region_maps_local_logical_and_refuses_cross_output() {
        let mut s = session();
        // fully inside "right" (global (0,0)..(100,100), logical)
        s.selection = Selection::Selected {
            bounds: Bounds {
                origin: point(px(10.), px(20.)),
                size: size(px(50.), px(40.)),
            },
        };
        assert_eq!(
            s.scroll_region("right"),
            Some(ScrollRect {
                x: 10,
                y: 20,
                width: 50,
                height: 40
            })
        );
        // the same selection is not "right"+'s to capture from another
        // output's perspective, and a selection hanging off the screen
        // edge is refused outright (no partial clamping — the scroll
        // target would be ambiguous)
        assert_eq!(s.scroll_region("left"), None);
        s.selection = Selection::Selected {
            bounds: Bounds {
                origin: point(px(-30.), px(10.)),
                size: size(px(100.), px(30.)),
            },
        };
        assert_eq!(s.scroll_region("left"), None);
        assert_eq!(s.scroll_region("right"), None);
        // degenerate (no selection): nothing to scroll
        s.selection = Selection::Idle;
        assert_eq!(s.scroll_region("right"), None);
    }

    #[test]
    fn ctrl_a_on_an_unknown_output_is_a_no_op() {
        let mut s = session();
        assert!(!s.cycle_select_all("nope"));
        assert!(s.selection().bounds().is_none());
    }

    #[test]
    fn absent_outputs_have_no_pointer_or_fallback_crop() {
        for mut s in [ScreenshotSession::new(vec![], vec![]), session()] {
            let local = point(px(5.), px(10.));
            s.pointer_global = Some(local);
            assert_eq!(s.to_global("missing", local), local);
            assert_eq!(s.pointer_in("missing"), None);
            assert!(s.crop_original("missing").is_none());
            assert!(s.crop_job("missing", false)().is_none());
        }
    }

    #[test]
    fn select_all_spans_every_screen_with_a_ready_selection() {
        let mut s = session();
        assert!(s.selection().bounds().is_none());
        s.select_all();
        let expected = s
            .screens
            .iter()
            .map(|sc| sc.bounds())
            .reduce(|a, b| a.union(&b))
            .unwrap();
        assert_eq!(s.selection().bounds(), Some(expected));
        // And it must rasterize through the normal export path
        let (w, h, _) = s.crop_original("right").unwrap();
        assert!(w > 0 && h > 0);
    }

    #[test]
    fn selecting_another_output_replaces_the_previous_selection() {
        let mut s = session();
        s.begin("left", point(px(10.), px(10.)));
        s.end("left", point(px(30.), px(30.)));
        assert!(s.local_bounds("left").is_some());
        s.begin("right", point(px(10.), px(10.)));
        s.end("right", point(px(30.), px(30.)));
        assert!(s.local_bounds("left").is_none());
        assert!(s.local_bounds("right").is_some());
        assert!(!s.active_on("left"));
        // A shortcut delivered to the old window still exports the new selection.
        let (w, h, pixels) = s.crop("left").unwrap();
        assert_eq!((w, h), (40, 40));
        assert!(
            pixels
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [0, 255, 0, 255])
        );
    }

    #[test]
    fn cross_output_drag_normalizes_negative_origins_and_mixed_dpi() {
        let mut s = session();
        s.begin("right", point(px(20.), px(60.)));
        assert!(s.drag_to("left", point(px(80.), px(20.))));
        s.end("left", point(px(80.), px(20.)));
        let bounds = s.selection().bounds().unwrap();
        assert_eq!(bounds.origin, point(px(-20.), px(40.)));
        assert_eq!(bounds.size, size(px(40.), px(20.)));
        let (w, h, pixels) = s.crop("left").unwrap();
        assert_eq!((w, h), (80, 40));
        for row in pixels.chunks_exact(w as usize * 4) {
            assert!(
                row[..40 * 4]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| *p == [255, 0, 0, 255])
            );
            assert!(
                row[40 * 4..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|p| *p == [0, 255, 0, 255])
            );
        }
    }

    #[test]
    fn drag_grab_can_finish_outside_its_original_window() {
        let mut s = session();
        s.begin("left", point(px(80.), px(20.)));
        s.end("left", point(px(120.), px(40.)));
        assert!(s.selection.is_selected());
        assert!(s.local_bounds("right").is_some());
        assert_eq!(s.crop("left").unwrap().0, 80);
    }

    #[test]
    fn chrome_follows_a_selection_moved_to_another_output() {
        let mut s = session();
        s.set_size("left", size(px(100.), px(100.)));
        s.set_size("right", size(px(100.), px(100.)));
        // a selection fully on "right", made there: chrome lives there
        s.begin("right", point(px(10.), px(10.)));
        s.end("right", point(px(60.), px(60.)));
        assert!(s.active_on("right"));
        assert!(s.toolbar_bounds("right").is_some());

        // move it across the seam: press inside on right's window, drag
        // and release with the pointer already on "left" — Wayland's
        // implicit grab delivers the WHOLE gesture to the press window
        s.pointer_down("right", point(px(30.), px(30.)), false, false);
        assert!(s.selection.is_editing());
        s.pointer_move("right", point(px(-40.), px(50.)), false);
        s.pointer_up("right", point(px(-40.), px(50.)), false);

        // regression: without the rehost both screens rendered nothing
        // (old host no longer intersects, new host not "active") until
        // the next click re-hosted via pointer_down
        assert!(s.selection.is_selected());
        assert!(s.local_bounds("left").is_some(), "label render input");
        assert!(s.active_on("left"), "the chrome host follows the selection");
        assert!(
            s.toolbar_bounds("left").is_some(),
            "toolbar re-hosts on release"
        );
        assert!(s.toolbar_bounds("right").is_none());

        // a FRESH drag released with the bulk on another output rehosts
        // too (press screen ≠ host screen from the start)
        s.begin("right", point(px(5.), px(40.)));
        s.drag_to("right", point(px(-50.), px(60.)));
        s.end("right", point(px(-50.), px(60.)));
        assert!(s.active_on("left"), "largest-intersection output wins");
        assert!(s.toolbar_bounds("left").is_some());
    }

    #[test]
    fn background_crop_keeps_the_requested_geometry_across_later_edits() {
        let mut s = session();
        s.select_all();
        let before = s.crop("left").unwrap();
        let job = s.crop_job("left", true);
        s.set_size("left", size(px(40.), px(40.)));
        let result = job().unwrap();
        assert_eq!((result.width, result.height, result.rgba), before);
    }

    #[test]
    fn invalid_output_sizes_do_not_poison_the_composite() {
        let mut s = session();
        s.select_all();
        let before = s.crop("left").unwrap();
        for invalid in [0., f32::NAN, f32::INFINITY, 0.001] {
            assert!(!s.set_size("left", size(px(invalid), px(100.))));
            assert!(!s.set_size("left", size(px(100.), px(invalid))));
        }
        assert_eq!(s.crop("left").unwrap(), before);
    }

    #[test]
    fn live_selection_rounds_each_logical_edge_on_negative_outputs() {
        let mut s = ScreenshotSession::new(vec![screen("a", (-100, -100), 1.5, [255; 4])], vec![]);
        let select = |s: &mut ScreenshotSession, left, right| {
            s.begin("a", point(px(left), px(0.5)));
            s.end("a", point(px(right), px(100.)));
            s.scroll_region("a")
        };
        // 15.8 logical points can cover 15 or 16 whole columns.
        assert_eq!(select(&mut s, 1.6, 17.4), None);
        let rect = select(&mut s, 1.4, 17.2).unwrap();
        assert_eq!((rect.x, rect.y, rect.width, rect.height), (1, 1, 16, 99));
        let chip = s.selection_geometry().unwrap();
        assert_eq!(chip.logical.origin, point(px(-99.), px(-99.)));
        assert_eq!(chip.logical.size, size(px(16.), px(99.)));
        let crop = s.original_selection("a").unwrap();
        assert_eq!(chip.physical, Some((crop.width, crop.height)));
        assert_eq!(select(&mut s, 80., 100.1), None);
        assert_eq!(select(&mut s, 80., 100.).unwrap().width, 20);
    }

    #[test]
    fn subpixel_seam_keeps_real_pixels_and_skips_empty_tiles() {
        const RED: [u8; 4] = [255, 0, 0, 255];
        const GREEN: [u8; 4] = [0, 255, 0, 255];
        for (scale, overhang, expected, green_columns) in [
            (1., 0., 17, 0),
            (1., 0.35, 17, 0),
            (1., 0.75, 18, 1),
            (2., 0.2, 17, 0),
            (2., 0.35, 35, 1),
        ] {
            let mut s = ScreenshotSession::new(
                vec![
                    screen("a", (-100, 0), 1., RED),
                    screen("b", (0, 0), scale, GREEN),
                ],
                Vec::new(),
            );
            s.begin("a", point(px(83.), px(10.)));
            s.end("a", point(px(100. + overhang), px(30.)));
            let crop = s.crop_for_pin("b").expect("valid part of the selection");
            let chip = s.selection_geometry().unwrap();
            assert_eq!(chip.physical, Some((crop.width, crop.height)));
            assert_eq!(chip.preview_scale, crop.scale);
            assert_eq!(crop.width, expected);
            assert_eq!(crop.height, if expected == 35 { 40 } else { 20 });
            let mut row = RED.repeat((expected - green_columns) as usize);
            row.extend(GREEN.repeat(green_columns as usize));
            assert_eq!(crop.rgba, row.repeat(crop.height as usize));
            assert_eq!(s.crop_job("a", false)().unwrap().rgba, crop.rgba);
            assert_eq!(s.scroll_region("a").is_some(), overhang == 0.);
        }
    }

    #[test]
    fn both_fractional_edges_keep_the_last_column_across_a_seam() {
        const RED: [u8; 4] = [255, 0, 0, 255];
        const GREEN: [u8; 4] = [0, 255, 0, 255];
        for (scale, expected_width, expected_height) in
            [(1., 19, 20), (1.25, 23, 25), (1.5, 27, 30)]
        {
            let mut s = ScreenshotSession::new(
                vec![
                    screen("a", (-100, 0), scale, RED),
                    screen("b", (0, 0), scale, GREEN),
                ],
                vec![],
            );
            s.begin("a", point(px(82.49), px(10.)));
            s.end("b", point(px(0.51), px(30.)));
            let crop = s.crop_for_pin("b").unwrap();
            assert_eq!((crop.width, crop.height), (expected_width, expected_height));
            assert_eq!(
                s.selection_geometry().unwrap().physical,
                Some((crop.width, crop.height))
            );
            let mut row = RED.repeat(expected_width as usize - 1);
            row.extend(GREEN);
            assert_eq!(crop.rgba, row.repeat(expected_height as usize));
        }
    }

    #[test]
    fn malformed_participating_capture_is_not_an_empty_seam() {
        let mut invalid = frame("invalid", (100, 0), 1., [0; 4]);
        invalid.rgba.truncate(4);
        let mut s = ScreenshotSession::new(
            vec![screen("valid", (0, 0), 1., [255; 4]), Arc::new(invalid)],
            vec![],
        );
        s.select_all();
        assert!(s.original_selection("valid").is_none());
        assert!(s.crop_job("valid", false)().is_none());
    }

    #[test]
    fn vertical_seam_ignores_a_subpixel_strip_above_the_crop() {
        let mut s = ScreenshotSession::new(
            vec![
                screen("above", (0, -100), 1., [255; 4]),
                screen("below", (0, 0), 1.5, [0, 30, 50, 255]),
            ],
            Vec::new(),
        );
        s.begin("below", point(px(40.), px(20.)));
        s.end("below", point(px(10.), px(-0.35)));
        let crop = s.original_selection("below").unwrap();
        assert_eq!((crop.width, crop.height), (45, 30));
        assert_eq!(crop.bounds.origin, point(px(10.), px(0.)));
        assert_eq!(crop.rgba, [0, 30, 50, 255].repeat(45 * 30));
    }

    #[test]
    fn desktop_gaps_are_transparent_and_fractional_scale_uses_window_size() {
        let mut s = ScreenshotSession::new(
            vec![
                screen("top", (0, 0), 1.25, [255, 0, 0, 255]),
                screen("bottom", (0, 120), 1.5, [0, 255, 0, 255]),
            ],
            Vec::new(),
        );
        s.set_size("top", size(px(100.), px(100.)));
        s.set_size("bottom", size(px(100.), px(100.)));
        s.begin("top", point(px(10.), px(90.)));
        s.end("bottom", point(px(30.), px(10.)));
        let (w, h, pixels) = s.crop("top").unwrap();
        assert_eq!((w, h), (30, 60));
        assert!(pixels[15 * 30 * 4..45 * 30 * 4].iter().all(|b| *b == 0));
    }

    #[test]
    fn modal_state_blocks_all_outputs_and_cancel_is_shared() {
        let mut s = session();
        s.begin("left", point(px(10.), px(10.)));
        s.drag_to("left", point(px(40.), px(40.)));
        s.set_blocked(true);
        s.begin("right", point(px(20.), px(20.)));
        assert!(!s.drag_to("right", point(px(70.), px(70.))));
        s.end("right", point(px(70.), px(70.)));
        assert!(s.active_on("left"));
        assert!(s.selection().is_dragging());
        s.set_blocked(false);
        s.cancel_drag();
        assert!(s.local_bounds("left").is_none());
        assert!(s.local_bounds("right").is_none());
    }

    // ── Window snapping ────────────────────────────────────────────

    /// "right" spans global (0,0)-(100,100) logical; one snap window at
    /// (20,30) sized 40x50 sits on it.
    fn snapped_session() -> ScreenshotSession {
        ScreenshotSession::new(
            vec![screen("right", (0, 0), 2., [0, 255, 0, 255])],
            vec![snap(20., 30., 40., 50.)],
        )
    }

    #[test]
    fn click_on_a_window_snaps_the_selection_to_its_rect() {
        let mut s = snapped_session();
        s.begin("right", point(px(50.), px(50.)));
        s.end("right", point(px(51.), px(51.))); // < 2px: a click, not a drag
        assert!(s.selection().is_selected());
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(20.), px(30.)));
        assert_eq!(b.size, size(px(40.), px(50.)));
        // crop lands in physical pixels (scale 2)
        assert_eq!(s.crop("right").unwrap().0, 80);
    }

    #[test]
    fn click_off_windows_still_clears() {
        let mut s = snapped_session();
        s.begin("right", point(px(5.), px(5.))); // click outside every window
        s.end("right", point(px(6.), px(6.)));
        assert!(!s.selection().is_selected());
    }

    #[test]
    fn real_drag_over_a_window_still_wins() {
        let mut s = snapped_session();
        s.begin("right", point(px(50.), px(50.))); // inside the window
        s.end("right", point(px(90.), px(90.))); // real drag: freehand beats snap
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(50.), px(50.)));
        assert_eq!(b.size, size(px(40.), px(40.)));
    }

    #[test]
    fn accepting_hover_keeps_the_global_rect_and_chooses_the_dominant_output() {
        let mut s = ScreenshotSession::new(
            vec![
                screen("left", (-100, 20), 1., [255, 0, 0, 255]),
                screen("right", (0, 0), 1.25, [0, 255, 0, 255]),
            ],
            vec![snap(-10., 30., 40., 50.)],
        );
        assert!(s.hover_at("left", point(px(95.), px(20.))));
        s.set_blocked(true);
        assert!(!s.select_hovered());
        s.set_blocked(false);
        assert!(s.select_hovered());
        assert!(s.active_on("right"));
        let bounds = s.selection().bounds().unwrap();
        assert_eq!(bounds.origin, point(px(-10.), px(30.)));
        assert_eq!(bounds.size, size(px(40.), px(50.)));
        assert!(!s.select_hovered());
    }

    #[test]
    fn hover_tracks_windows_and_yields_local_bounds() {
        let mut s = ScreenshotSession::new(
            vec![
                screen("left", (-100, 20), 1., [255, 0, 0, 255]),
                screen("right", (0, 0), 2., [0, 255, 0, 255]),
            ],
            vec![snap(20., 30., 40., 50.)],
        );
        // entering / leaving flips the hover
        assert!(s.hover_at("right", point(px(30.), px(40.))));
        assert!(!s.hover_at("right", point(px(31.), px(41.)))); // same window
        let b = s.hover_bounds("right").unwrap();
        assert_eq!(b.origin, point(px(20.), px(30.)));
        assert_eq!(b.size, size(px(40.), px(50.)));
        assert!(s.hover_bounds("left").is_none()); // rect lives on right
        assert!(s.hover_at("right", point(px(5.), px(5.)))); // leave → None
        assert!(s.hover_bounds("right").is_none());

        // suppressed while dragging; press clears the outline
        s.hover_at("right", point(px(30.), px(40.)));
        s.begin("right", point(px(30.), px(40.)));
        assert!(!s.hover_at("right", point(px(35.), px(45.))));
        assert!(s.hover_bounds("right").is_none());
    }

    // ── Smart regions (pixel-based candidates) ────────────────────

    /// "right": global (0,0)-(100,100) logical, scale 2 → 200×200
    /// physical. One detected UI region at logical (20,30)-(100,70)
    /// (physical 40,60-200,140) plus a snap window at (0,0)-(100,80)
    /// that `set_region_detector` injects as a parent candidate.
    fn waiting_session() -> ScreenshotSession {
        ScreenshotSession::new(
            vec![screen("right", (0, 0), 2., [0, 255, 0, 255])],
            vec![snap(0., 0., 100., 80.)],
        )
    }

    fn detector() -> crate::regiondetect::RegionDetector {
        use crate::regiondetect::{IntRect, RegionCandidate, RegionDetector, Sources};
        RegionDetector::from_candidates(
            200,
            200,
            vec![RegionCandidate::synthetic(
                IntRect::new(40, 60, 200, 140),
                0.9,
                Sources::CONTOUR,
            )],
        )
    }

    fn smart_session() -> ScreenshotSession {
        let mut s = waiting_session();
        s.set_region_detector("right", detector());
        s
    }

    #[test]
    fn detector_before_press_refines_the_stationary_preview() {
        let mut s = waiting_session();
        let p = point(px(50.), px(50.));
        s.pointer_move("right", p, false);
        assert!(s.hover_at("right", p));
        let window = s.hover_bounds("right").unwrap();
        assert!(s.set_region_detector("right", detector()));
        let region = s.hover_bounds("right").unwrap();
        assert_ne!(region, window);
        s.begin("right", p);
        s.end("right", p);
        assert_eq!(s.selection().bounds(), Some(region));
    }

    #[test]
    fn detector_during_press_cannot_replace_a_window_or_a_miss() {
        for mut s in [
            waiting_session(),
            ScreenshotSession::new(vec![screen("right", (0, 0), 2., [0, 255, 0, 255])], vec![]),
        ] {
            let p = point(px(50.), px(50.));
            s.pointer_move("right", p, false);
            s.hover_at("right", p);
            let shown = s.hover_bounds("right");
            s.begin("right", p);
            assert!(!s.set_region_detector("right", detector()));
            s.end("right", p);
            assert_eq!(s.selection().bounds(), shown);
        }
    }

    #[test]
    fn another_outputs_detector_preserves_the_manual_window_level() {
        let mut s = ScreenshotSession::new(
            vec![
                screen("right", (0, 0), 2., [0, 255, 0, 255]),
                screen("left", (-100, 0), 2., [0, 0, 0, 255]),
            ],
            vec![snap(0., 0., 100., 80.)],
        );
        let p = point(px(50.), px(50.));
        s.pointer_move("right", p, false);
        assert!(s.set_region_detector("right", detector()));
        assert!(s.smart_step(1));
        let shown = s.hover_bounds("right");
        assert!(!s.set_region_detector("left", detector()));
        assert!(!s.hover_at("right", p));
        assert_eq!(s.hover_bounds("right"), shown);
    }

    #[test]
    fn smart_hover_outlines_the_detected_region() {
        let mut s = smart_session();
        // entering the region: outline in local coordinates
        assert!(s.hover_at("right", point(px(50.), px(50.))));
        let b = s.hover_bounds("right").unwrap();
        assert_eq!(b.origin, point(px(20.), px(30.)));
        assert_eq!(b.size, size(px(80.), px(40.)));
        // same region: no repaint
        assert!(!s.hover_at("right", point(px(51.), px(51.))));
        // inside the injected window but outside the region: the window
        // candidate (the smart layer) outlines the whole window
        assert!(s.hover_at("right", point(px(5.), px(5.))));
        let b = s.hover_bounds("right").unwrap();
        assert_eq!(b.origin, point(px(0.), px(0.)));
        assert_eq!(b.size, size(px(100.), px(80.)));
        // a point no candidate covers: no outline (the plain-snap
        // fallback path is covered by hover_tracks_windows_…)
        assert!(s.hover_at("right", point(px(5.), px(90.))));
        assert!(s.hover_bounds("right").is_none());
    }

    #[test]
    fn click_snaps_to_the_smart_region_and_drag_still_wins() {
        let mut s = smart_session();
        s.begin("right", point(px(50.), px(50.)));
        s.end("right", point(px(51.), px(51.))); // click → the region
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(20.), px(30.)));
        assert_eq!(b.size, size(px(80.), px(40.)));
        // freehand still beats snapping
        s.cancel_drag();
        s.begin("right", point(px(50.), px(50.)));
        s.drag_to("right", point(px(90.), px(90.)));
        s.end("right", point(px(90.), px(90.)));
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(50.), px(50.)));
        assert_eq!(b.size, size(px(40.), px(40.)));
    }

    fn table_session() -> ScreenshotSession {
        use crate::regiondetect::{IntRect, RegionCandidate, RegionDetector, Sources};
        let mut s = waiting_session();
        let cells = [
            (10, 10, 50, 50),
            (52, 10, 120, 50),
            (122, 10, 190, 50),
            (10, 52, 50, 94),
            (10, 96, 50, 150),
            (122, 96, 190, 150),
            (130, 102, 180, 140),
            (52, 96, 120, 150),
            (0, 0, 198, 154),
            (60, 18, 100, 40),
        ]
        .map(|(l, t, r, b)| {
            RegionCandidate::synthetic(IntRect::new(l, t, r, b), 0.9, Sources::CONTOUR)
        });
        s.set_region_detector(
            "right",
            RegionDetector::from_candidates(200, 200, cells.into()),
        );
        s
    }

    #[test]
    fn shift_range_turns_in_either_order_and_retracts_from_the_original_cell() {
        let at = |x, y| point(px(x), px(y));
        for corner in [at(80., 15.), at(15., 60.)] {
            let mut s = table_session();
            s.pointer_down("right", at(15., 15.), false, true);
            s.pointer_move("right", corner, true);
            s.pointer_move("right", at(80., 60.), true);
            let full = Bounds::new(at(5., 5.), size(px(90.), px(70.)));
            assert_eq!(s.selection().bounds(), Some(full));
            // The rule between B3 and C3 keeps the previous endpoint.
            s.pointer_move("right", at(60.5, 60.), true);
            assert_eq!(s.selection().bounds(), Some(full));
            s.pointer_move("right", at(40., 60.), true);
            assert_eq!(
                s.selection().bounds(),
                Some(Bounds::new(at(5., 5.), size(px(55.), px(70.))))
            );
            s.pointer_up("right", at(40., 15.), false);
            assert_eq!(
                s.selection().bounds(),
                Some(Bounds::new(at(5., 5.), size(px(55.), px(20.))))
            );
        }
    }

    #[test]
    fn shift_range_diagonal_release_can_skip_the_turn_and_one_missing_corner() {
        let mut s = table_session();
        // Step out of the nested label to start on the whole cell.
        let start = point(px(80.), px(60.));
        s.pointer_move("right", start, false);
        assert!(s.smart_step(1));
        s.pointer_down("right", start, false, true);
        assert_eq!(
            s.selection().bounds().unwrap().origin,
            point(px(61.), px(48.))
        );
        // C2 is missing. A3 still connects C3 to A2.
        s.pointer_up("right", point(px(15.), px(35.)), false);
        assert_eq!(
            s.selection().bounds(),
            Some(Bounds::new(point(px(5.), px(26.)), size(px(90.), px(49.))))
        );
    }

    #[test]
    fn shift_range_reverses_across_nested_content_and_holds_on_rules() {
        let mut s = table_session();
        let at = |x| point(px(x), px(15.));
        s.pointer_down("right", at(10.), false, true);
        assert_eq!(
            s.selection().bounds(),
            Some(Bounds::new(point(px(5.), px(5.)), size(px(20.), px(20.))))
        );
        s.set_region_detector("right", detector());
        s.pointer_move("right", at(80.), false);
        assert_eq!(s.selection().bounds().unwrap().right(), px(95.));
        s.pointer_move("right", at(40.), false);
        assert_eq!(s.selection().bounds().unwrap().right(), px(60.));
        s.pointer_up("right", at(60.5), false);
        assert!(s.selection().is_selected());
        assert_eq!(
            s.selection().bounds(),
            Some(Bounds::new(point(px(5.), px(5.)), size(px(55.), px(20.))))
        );
    }

    #[test]
    fn shift_range_upward_release_shortcut_and_cancel() {
        let mut s = table_session();
        let at = |y| point(px(15.), px(y));
        s.pointer_down("right", at(60.), false, true);
        s.pointer_move("right", at(35.), true);
        s.cancel_drag();
        s.pointer_up("right", at(35.), false);
        assert!(s.selection().bounds().is_none());
        s.pointer_down("right", at(60.), false, true);
        s.pointer_up("right", at(15.), true);
        let column = Bounds::new(point(px(5.), px(5.)), size(px(20.), px(70.)));
        assert_eq!(s.selection().bounds(), Some(column));
        let mut s = table_session();
        s.pointer_down("right", at(15.), false, true);
        s.pointer_move("right", at(60.), true);
        assert!(s.confirm_selection_drag());
        assert_eq!(s.selection().bounds(), Some(column));
    }

    #[test]
    fn shift_range_ignores_window_fallback_and_plain_drag_stays_free() {
        for (mut s, shift) in [(waiting_session(), true), (table_session(), false)] {
            let start = point(px(10.), px(10.));
            s.pointer_down("right", start, false, shift);
            s.pointer_up("right", point(px(40.), px(20.)), shift);
            assert_eq!(
                s.selection().bounds(),
                Some(Bounds::new(start, size(px(30.), px(10.))))
            );
        }
    }

    #[test]
    fn wheel_steps_the_smart_hierarchy_and_click_keeps_the_level() {
        let mut s = smart_session();
        s.pointer_move("right", point(px(50.), px(50.)), false);
        // up: the detected region → its parent (the injected window)
        assert!(s.smart_step(1));
        let b = s.hover_bounds("right").unwrap();
        assert_eq!(b.origin, point(px(0.), px(0.)));
        assert_eq!(b.size, size(px(100.), px(80.)));
        // A second pass on the same output must not replace the user's
        // explicit wheel choice with the default child.
        assert!(!s.set_region_detector("right", detector()));
        assert_eq!(s.hover_bounds("right"), Some(b));
        // up again: no larger parent → the whole screen
        assert!(s.smart_step(1));
        assert_eq!(
            s.hover_bounds("right").unwrap().size,
            size(px(100.), px(100.))
        );
        // down: back through the window into the region
        assert!(s.smart_step(-1));
        assert_eq!(
            s.hover_bounds("right").unwrap().size,
            size(px(100.), px(80.))
        );
        assert!(s.smart_step(-1));
        let b = s.hover_bounds("right").unwrap();
        assert_eq!(b.origin, point(px(20.), px(30.)));
        assert_eq!(b.size, size(px(80.), px(40.)));
        // a click accepts the wheel-chosen level (the region)
        s.begin("right", point(px(50.), px(50.)));
        s.end("right", point(px(51.), px(51.)));
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(20.), px(30.)));
        assert_eq!(b.size, size(px(80.), px(40.)));
    }

    #[test]
    fn smart_step_is_gated_to_the_selection_phase() {
        let mut s = smart_session();
        assert!(!s.smart_step(1)); // no pointer seen yet
        s.pointer_move("right", point(px(50.), px(50.)), false);
        assert!(s.smart_step(1));
        // a finalized selection ends the phase
        s.begin("right", point(px(10.), px(10.)));
        s.end("right", point(px(60.), px(60.)));
        assert!(s.selection().is_selected());
        assert!(!s.smart_step(1));
        // so does a lit annotation tool (the wheel steps its size there)
        s.edit_annotations(|a| a.toggle(annotation::ShapeKind::Rectangle));
        assert!(!s.smart_step(-1));
    }

    #[test]
    fn hover_stops_once_a_selection_exists() {
        let mut s = smart_session();
        assert!(s.hover_at("right", point(px(50.), px(50.))));
        assert!(s.hover_bounds("right").is_some());
        // a user-drawn freehand selection ends the smart phase: no more
        // candidate hunting under the pointer
        s.begin("right", point(px(5.), px(5.)));
        s.drag_to("right", point(px(30.), px(30.)));
        s.end("right", point(px(30.), px(30.)));
        assert!(s.selection().is_selected());
        assert!(!s.hover_at("right", point(px(50.), px(50.))));
        assert!(s.hover_bounds("right").is_none());
        // even a stale hover (set before the selection landed, e.g.
        // Ctrl+A mid-hover) must not paint
        let mut s = smart_session();
        assert!(s.hover_at("right", point(px(50.), px(50.))));
        s.cycle_select_all("right");
        assert!(s.selection().is_selected());
        assert!(s.hover_bounds("right").is_none());
    }

    // ── In-place selection editing (move / resize) ────────────────

    #[test]
    fn move_selection_after_release_preserves_annotations() {
        let mut s = session();
        s.begin("left", point(px(10.), px(10.)));
        s.end("left", point(px(30.), px(30.))); // global (-90,30) 20×20
        s.edit_annotations(|a| a.toggle(annotation::ShapeKind::Rectangle));
        s.pointer_down("left", point(px(12.), px(12.)), false, false);
        s.pointer_up("left", point(px(28.), px(28.)), false);
        assert_eq!(s.annotations().visible().count(), 1);
        // untoggle: back to selection mode (editing only works without a tool)
        s.edit_annotations(|a| a.toggle(annotation::ShapeKind::Rectangle));

        // press the interior, drag, release → translated, annotations intact
        s.pointer_down("left", point(px(20.), px(20.)), false, false); // global (-80,40): interior
        assert!(s.selection().is_editing());
        assert!(!s.selection().is_selected()); // toolbar hides mid-edit
        s.pointer_move("left", point(px(40.), px(40.)), false); // global (-60,60)
        s.pointer_up("left", point(px(40.), px(40.)), false);
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(-70.), px(50.))); // +20,+20
        assert_eq!(b.size, size(px(20.), px(20.)));
        assert!(s.selection().is_selected());
        assert_eq!(s.annotations().visible().count(), 1); // NOT reset by the edit
    }

    #[test]
    fn resize_selection_by_corner_handle() {
        let mut s = session();
        s.begin("left", point(px(10.), px(10.)));
        s.end("left", point(px(30.), px(30.))); // global (-90,30) 20×20
        // press right at the bottom-right corner (within the 8px band)
        s.pointer_down("left", point(px(30.), px(30.)), false, false);
        assert!(s.selection().is_editing());
        s.pointer_move("left", point(px(50.), px(60.)), false); // global (-50,80)
        s.pointer_up("left", point(px(50.), px(60.)), false);
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(-90.), px(30.))); // top-left pinned
        assert_eq!(b.size, size(px(40.), px(50.)));
        // and the export path follows the new bounds
        assert_eq!(s.crop("left").unwrap().0, 40);
    }

    #[test]
    fn crosshair_tracks_pointer_until_selection_is_finalized() {
        let mut s = session();
        s.set_crosshair_for_test(true);
        assert!(s.pointer_hud_follows_pointer());
        assert!(s.local_crosshair("left").is_none());

        // Aiming on left output updates local crosshair and ignores right output.
        s.pointer_move("left", point(px(15.), px(25.)), false);
        assert_eq!(s.local_crosshair("left"), Some(point(px(15.), px(25.))));
        assert!(s.local_crosshair("right").is_none());

        // Moving onto right output routes crosshair there.
        s.pointer_move("right", point(px(40.), px(30.)), false);
        assert!(s.local_crosshair("left").is_none());
        assert_eq!(s.local_crosshair("right"), Some(point(px(40.), px(30.))));

        // Dragging a selection still tracks pointer until release.
        s.pointer_down("left", point(px(10.), px(10.)), false, false);
        s.pointer_move("left", point(px(35.), px(45.)), false);
        assert!(s.selection().is_dragging());
        assert!(s.pointer_hud_follows_pointer());
        assert_eq!(s.local_crosshair("left"), Some(point(px(35.), px(45.))));

        // Finalizing hides crosshairs and stops pointer-tracking HUD repaints.
        s.pointer_up("left", point(px(35.), px(45.)), false);
        assert!(s.selection().is_selected());
        assert!(!s.pointer_hud_follows_pointer());
        assert!(s.local_crosshair("left").is_none());

        // Blocked session suppresses crosshairs even while Idle.
        let mut s2 = session();
        s2.set_crosshair_for_test(true);
        s2.pointer_move("left", point(px(10.), px(10.)), false);
        s2.set_blocked(true);
        assert!(!s2.pointer_hud_follows_pointer());
        assert!(s2.local_crosshair("left").is_none());
    }

    #[test]
    fn loupe_on_select_tracks_aim_and_drag_and_respects_master_switch() {
        use super::Loupe;
        use annotation::ShapeKind;

        // Default: loupe = true, loupe_on_select = false -> no aim or fresh-drag loupe.
        let mut s = session();
        s.pointer_move("left", point(px(15.), px(25.)), false);
        assert!(!s.pointer_hud_follows_pointer());
        assert!(s.local_loupe("left").is_none());
        s.begin("left", point(px(15.), px(25.)));
        s.drag_to("left", point(px(40.), px(50.)));
        assert!(s.local_loupe("left").is_none());

        // Opt-in enabled: loupe tracks Idle aim and Dragging across quadrants & outputs.
        let mut s = session();
        s.set_hud_options_for_test(false, true, true);
        assert!(s.pointer_hud_follows_pointer());
        assert!(s.local_loupe("left").is_none()); // no pointer yet

        s.pointer_move("left", point(px(15.), px(25.)), false);
        assert_eq!(
            s.local_loupe("left"),
            Some(Loupe {
                focus: point(px(15.), px(25.)),
                outward: (1., 1.),
            })
        );
        assert!(s.local_loupe("right").is_none());

        s.pointer_move("right", point(px(30.), px(20.)), false);
        assert!(s.local_loupe("left").is_none());
        assert_eq!(
            s.local_loupe("right"),
            Some(Loupe {
                focus: point(px(30.), px(20.)),
                outward: (1., 1.),
            })
        );

        // Dragging in all four quadrants places outward away from drag origin.
        for (start, current, outward) in [
            ((20., 20.), (40., 50.), (1., 1.)),
            ((40., 50.), (15., 20.), (-1., -1.)),
            ((20., 50.), (45., 20.), (1., -1.)),
            ((40., 20.), (15., 50.), (-1., 1.)),
        ] {
            let mut q = session();
            q.set_hud_options_for_test(false, true, true);
            q.begin("left", point(px(start.0), px(start.1)));
            q.drag_to("left", point(px(current.0), px(current.1)));
            assert_eq!(
                q.local_loupe("left"),
                Some(Loupe {
                    focus: point(px(current.0), px(current.1)),
                    outward,
                })
            );
        }

        // Cross-monitor drag from left onto right routes loupe to right.
        let mut cross = session();
        cross.set_hud_options_for_test(false, true, true);
        cross.pointer_down("left", point(px(20.), px(20.)), false, false);
        // left origin is (-100, 20), width 100; right origin is (0, 0), width 200.
        // left-local (140, 10) = global (40, 30) = right-local (40, 30).
        cross.pointer_move("left", point(px(140.), px(10.)), false);
        assert!(cross.local_loupe("left").is_none());
        assert_eq!(
            cross.local_loupe("right"),
            Some(Loupe {
                focus: point(px(40.), px(30.)),
                outward: (1., -1.),
            })
        );

        // Releasing finalizes Selected and clears the aim/drag loupe.
        cross.pointer_up("left", point(px(140.), px(10.)), false);
        assert!(cross.selection().is_selected());
        assert!(cross.local_loupe("left").is_none());
        assert!(cross.local_loupe("right").is_none());
        assert!(!cross.pointer_hud_follows_pointer());

        // Starting a reselection drag outside Selected past CLICK_SLOP re-enables loupe.
        cross.pointer_down("right", point(px(10.), px(10.)), false, false);
        assert!(cross.local_loupe("right").is_none()); // still Pending within slop
        cross.pointer_move("right", point(px(30.), px(35.)), false);
        assert!(cross.selection().is_dragging());
        assert_eq!(
            cross.local_loupe("right"),
            Some(Loupe {
                focus: point(px(30.), px(35.)),
                outward: (1., 1.),
            })
        );

        // Blocking suppresses both loupe and pointer-HUD tracking.
        cross.set_blocked(true);
        assert!(cross.local_loupe("right").is_none());
        assert!(!cross.pointer_hud_follows_pointer());

        // Master switch off (loupe = false, loupe_on_select = true) suppresses every loupe.
        let mut off = session();
        off.set_hud_options_for_test(false, false, true);
        assert!(!off.pointer_hud_follows_pointer());
        off.pointer_move("left", point(px(15.), px(25.)), false);
        assert!(off.local_loupe("left").is_none());
        off.pointer_down("left", point(px(10.), px(10.)), false, false);
        off.pointer_move("left", point(px(30.), px(30.)), false);
        assert!(off.local_loupe("left").is_none());
        off.pointer_up("left", point(px(30.), px(30.)), false);
        // Corner resize also suppressed when master loupe = false.
        off.pointer_down("left", point(px(30.), px(30.)), false, false);
        off.pointer_move("left", point(px(40.), px(40.)), false);
        assert!(off.local_loupe("left").is_none());
        off.pointer_up("left", point(px(40.), px(40.)), false);
        // Annotation handle drag also suppressed when master loupe = false.
        let sel = off.selection().bounds().unwrap();
        let local = |p: ::geometry::Point<::geometry::Pixels>| p - point(px(-100.), px(20.));
        off.edit_annotations(|a| {
            a.toggle(ShapeKind::Line);
            a.begin(point(px(-90.), px(30.)), sel, false);
            a.drag_to(point(px(-70.), px(50.)), sel, false);
            a.end();
            a.toggle(ShapeKind::Select);
        });
        let line = off.annotations().committed()[0].clone();
        let mid = point(
            (line.points[0].x + line.points[1].x) / 2.,
            (line.points[0].y + line.points[1].y) / 2.,
        );
        off.pointer_down("left", local(mid), false, false);
        off.pointer_up("left", local(mid), false);
        off.pointer_down("left", local(line.points[1]), false, false);
        off.pointer_move("left", local(line.points[1] + point(px(5.), px(5.))), false);
        assert!(off.local_loupe("left").is_none());
    }

    #[test]
    fn loupe_tracks_the_dragged_selection_corner() {
        let mut s = session();
        s.begin("left", point(px(10.), px(10.)));
        s.end("left", point(px(30.), px(30.))); // global (-90,30) 20×20
        // grab the bottom-right corner, drag to local (50,60) →
        // global (-50,80)
        s.pointer_down("left", point(px(30.), px(30.)), false, false);
        s.pointer_move("left", point(px(50.), px(60.)), false);
        let loupe = s.local_loupe("left").expect("corner drag → loupe");
        assert_eq!(loupe.focus, point(px(50.), px(60.))); // global − left origin
        assert_eq!(loupe.outward, (1., 1.)); // BR → away is down-right
        assert!(s.local_loupe("right").is_none()); // focus is on left
        s.pointer_up("left", point(px(50.), px(60.)), false);
        assert!(s.local_loupe("left").is_none()); // gesture over → none
    }

    #[test]
    fn edge_resize_and_moves_get_no_loupe() {
        let mut s = session();
        s.begin("left", point(px(10.), px(10.)));
        s.end("left", point(px(30.), px(30.)));
        // top-EDGE midpoint grab: aims a line, not a pixel
        s.pointer_down("left", point(px(20.), px(10.)), false, false);
        s.pointer_move("left", point(px(20.), px(5.)), false);
        assert!(s.local_loupe("left").is_none());
        s.pointer_up("left", point(px(20.), px(5.)), false);
        // interior move: no precise point either
        s.pointer_down("left", point(px(20.), px(20.)), false, false);
        s.pointer_move("left", point(px(25.), px(25.)), false);
        assert!(s.local_loupe("left").is_none());
        s.pointer_up("left", point(px(25.), px(25.)), false);
    }

    #[test]
    fn loupe_tracks_a_shape_handle_drag() {
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        let sel = s.selection.bounds().unwrap();
        let local = |p: ::geometry::Point<::geometry::Pixels>| p - point(px(-100.), px(20.));
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Line);
            a.begin(point(px(10.), px(10.)), sel, false);
            a.drag_to(point(px(60.), px(60.)), sel, false);
            a.end();
            a.toggle(ShapeKind::Select); // click-select needs the mode
        });
        let line = s.annotations().committed()[0].clone();
        // select, then drag the END handle without releasing
        let mid = point(
            (line.points[0].x + line.points[1].x) / 2.,
            (line.points[0].y + line.points[1].y) / 2.,
        );
        s.pointer_down("left", local(mid), false, false);
        s.pointer_up("left", local(mid), false);
        let target = point(px(80.), px(20.));
        s.pointer_down("left", local(line.points[1]), false, false);
        s.pointer_move("left", local(target), false);
        // The handle now lives on the RIGHT output (target is global
        // (80,20)): the loupe routes to the output that OWNS the focus,
        // even though the drag events keep coming from the left window
        // (implicit grab).
        let loupe = s.local_loupe("right").expect("handle drag → loupe");
        assert_eq!(loupe.focus, point(px(80.), px(20.))); // global − right origin
        assert!(s.local_loupe("left").is_none());
        assert_eq!(loupe.outward, (1., 1.)); // endpoint sits BR of center
        s.pointer_up("left", local(target), false);
        assert!(s.local_loupe("right").is_none());
    }

    #[test]
    fn outside_press_waits_for_a_reselection_drag_and_keeps_annotations() {
        let mut s = session();
        s.begin("left", point(px(10.), px(10.)));
        s.end("left", point(px(30.), px(30.)));
        s.edit_annotations(|a| a.toggle(annotation::ShapeKind::Rectangle));
        s.pointer_down("left", point(px(15.), px(15.)), false, false);
        s.pointer_up("left", point(px(25.), px(25.)), false);
        assert_eq!(s.annotations().visible().count(), 1);
        // Outside presses preserve the crop until an intentional drag.
        s.edit_annotations(|a| a.toggle(annotation::ShapeKind::Rectangle));
        s.pointer_down("left", point(px(60.), px(60.)), false, false);
        assert!(s.selection().is_selected());
        s.pointer_move("left", point(px(80.), px(80.)), false);
        assert!(s.selection().is_dragging());
        s.pointer_up("left", point(px(80.), px(80.)), false);
        assert_eq!(s.annotations().visible().count(), 1);
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(-40.), px(80.)));
    }

    #[test]
    fn esc_reverts_an_inflight_move() {
        let mut s = session();
        s.begin("left", point(px(10.), px(10.)));
        s.end("left", point(px(30.), px(30.)));
        s.pointer_down("left", point(px(20.), px(20.)), false, false);
        s.pointer_move("left", point(px(60.), px(60.)), false);
        s.cancel_drag();
        assert!(s.selection().is_selected());
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(-90.), px(30.)));
        assert_eq!(b.size, size(px(20.), px(20.)));
    }

    #[test]
    fn cross_screen_move_translates_globally() {
        let mut s = session();
        s.begin("left", point(px(80.), px(20.)));
        s.end("right", point(px(20.), px(60.))); // global (-20,40) 40×20, spans the seam
        // grab the part that lives on the RIGHT screen…
        s.pointer_down("right", point(px(10.), px(50.)), false, false); // global (10,50): interior
        // …and the drag continues with the LEFT overlay delivering events
        // (left origin is (-100,20): local (90,40) → global (-10,60))
        s.pointer_move("left", point(px(90.), px(40.)), false);
        s.pointer_up("left", point(px(90.), px(40.)), false);
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(-40.), px(50.)));
        assert_eq!(b.size, size(px(40.), px(20.)));
        assert_eq!(
            s.local_bounds("left").unwrap(),
            Bounds {
                origin: point(px(60.), px(30.)),
                size: size(px(40.), px(20.))
            }
        );
        assert!(s.local_bounds("right").is_none()); // fully on the left now
    }

    #[test]
    fn in_place_click_inside_selection_keeps_it_even_over_a_snap_window() {
        let mut s = snapped_session();
        s.begin("right", point(px(25.), px(35.)));
        s.end("right", point(px(55.), px(75.)));
        // a click (no drag) at a point that ALSO sits on a snap window:
        // editing semantics win — the current selection is kept, no re-snap
        s.pointer_down("right", point(px(40.), px(55.)), false, false);
        s.pointer_up("right", point(px(40.), px(55.)), false);
        assert!(s.selection().is_selected());
        let b = s.selection().bounds().unwrap();
        assert_eq!(b.origin, point(px(25.), px(35.)));
        assert_eq!(b.size, size(px(30.), px(40.)));
    }

    #[test]
    fn editing_suppresses_the_window_hover_outline() {
        let mut s = snapped_session();
        s.begin("right", point(px(25.), px(35.)));
        s.end("right", point(px(55.), px(75.)));
        s.pointer_down("right", point(px(40.), px(55.)), false, false); // move grab
        assert!(!s.hover_at("right", point(px(30.), px(40.)))); // over a window, but editing
        assert!(s.hover_bounds("right").is_none());
        s.pointer_up("right", point(px(40.), px(55.)), false);
        // released, but the selection still exists: the hover phase is
        // over (no candidate hunting under a finalized selection)
        assert!(!s.hover_at("right", point(px(30.), px(40.))));
        assert!(s.hover_bounds("right").is_none());
    }

    // ── Toolbar dragging ───────────────────────────────────────────

    #[test]
    fn rectangle_crosses_mixed_dpi_outputs_and_is_encoded_but_not_used_for_ocr() {
        let mut s = session();
        s.begin("left", point(px(80.), px(20.)));
        s.end("right", point(px(20.), px(60.)));
        s.edit_annotations(|a| a.toggle(annotation::ShapeKind::Rectangle));
        s.pointer_down("left", point(px(90.), px(25.)), false, false);
        s.pointer_up("right", point(px(10.), px(55.)), false);
        let (w, h, pixels) = s.crop("right").unwrap();
        let png = crate::export::encode_png(w, h, &pixels).unwrap();
        let decoded = image::load_from_memory(&png).unwrap().into_rgba8();
        let color = s.annotations().color().0.to_be_bytes();
        assert_eq!(decoded.get_pixel(20, 10).0, color);
        assert_eq!(decoded.get_pixel(40, 10).0, color);
        assert_eq!(decoded.get_pixel(40, 20).0, [0, 255, 0, 255]);
        let (_, _, original) = s.crop_original("left").unwrap();
        assert_eq!(
            &original[(10 * w as usize + 40) * 4..(10 * w as usize + 40) * 4 + 4],
            &[0, 255, 0, 255]
        );
    }
    #[test]
    fn ellipse_crosses_mixed_dpi_outputs_with_an_unmarked_center_and_ocr_source() {
        let mut s = session();
        s.begin("left", point(px(80.), px(20.)));
        s.end("right", point(px(20.), px(60.)));
        s.edit_annotations(|a| {
            a.toggle(annotation::ShapeKind::Ellipse);
            a.set_color(4);
        });
        s.pointer_down("left", point(px(90.), px(25.)), false, false);
        s.pointer_up("right", point(px(10.), px(55.)), false);
        let left = s.local_annotations("left")[0].clone();
        let right = s.local_annotations("right")[0].clone();
        assert_eq!(left.bounds.origin, point(px(90.), px(25.)));
        assert_eq!(right.bounds.origin, point(px(-10.), px(45.)));
        let (w, h, pixels) = s.crop("right").unwrap();
        let png = crate::export::encode_png(w, h, &pixels).unwrap();
        let decoded = image::load_from_memory(&png).unwrap().into_rgba8();
        let color = s.annotations().color().0.to_be_bytes();
        for (x, y) in [(21, 20), (58, 20), (40, 11), (40, 28)] {
            assert_eq!(decoded.get_pixel(x, y).0, color);
        }
        assert_eq!(decoded.get_pixel(40, 20).0, [0, 255, 0, 255]);
        assert_eq!(decoded.get_pixel(20, 10).0, [255, 0, 0, 255]);
        let (_, _, original) = s.crop_original("left").unwrap();
        assert_eq!(
            &original[(11 * w as usize + 40) * 4..(11 * w as usize + 40) * 4 + 4],
            &[0, 255, 0, 255]
        );
    }
    #[test]
    fn line_and_polyline_cross_outputs_and_export_without_floating_preview() {
        for kind in [
            annotation::ShapeKind::Line,
            annotation::ShapeKind::Arrow,
            annotation::ShapeKind::Polyline,
            annotation::ShapeKind::Pencil,
        ] {
            let mut s = session();
            s.begin("left", point(px(80.), px(20.)));
            s.end("right", point(px(20.), px(60.)));
            s.edit_annotations(|a| {
                a.toggle(kind);
                a.set_color(4);
            });
            s.pointer_down("left", point(px(90.), px(30.)), false, false);
            if kind == annotation::ShapeKind::Polyline {
                s.pointer_up("left", point(px(90.), px(30.)), false);
                s.pointer_down("right", point(px(10.), px(50.)), false, false);
            }
            s.pointer_up("right", point(px(10.), px(50.)), false);
            s.pointer_move("right", point(px(10.), px(58.)), false);
            s.edit_annotations(|a| a.finish_polyline());
            let left = s.local_annotations("left");
            let right = s.local_annotations("right");
            assert_eq!(left[0].points[0], point(px(90.), px(30.)));
            assert_eq!(right[0].points[0], point(px(-10.), px(50.)));
            let (w, h, pixels) = s.crop("left").unwrap();
            let png = crate::export::encode_png(w, h, &pixels).unwrap();
            let decoded = image::load_from_memory(&png).unwrap().into_rgba8();
            let color = s.annotations().color().0.to_be_bytes();
            assert_eq!(decoded.get_pixel(25, 20).0, color);
            assert_eq!(decoded.get_pixel(55, 20).0, color);
            assert_eq!(decoded.get_pixel(60, 35).0, [0, 255, 0, 255]);
            let (_, _, original) = s.crop_original("right").unwrap();
            assert_eq!(
                &original[(20 * w as usize + 55) * 4..(20 * w as usize + 55) * 4 + 4],
                &[0, 255, 0, 255]
            );
        }
    }
    #[test]
    fn text_crosses_outputs_with_shared_preview_and_history() {
        let mut s = session();
        s.begin("left", point(px(80.), px(20.)));
        s.end("right", point(px(40.), px(90.)));
        let bounds = s.text_bounds("left", point(px(85.), px(25.)), 24.).unwrap();
        s.edit_annotations(|a| {
            a.set_tool_size(16.);
            a.set_color(4);
            a.add_text(bounds, "MMMM 中文".into());
        });
        let original = s.crop_original("left").unwrap().2;
        let (w, _, pixels) = s.crop("left").unwrap();
        let mut sides = [false; 2];
        for (i, (before, after)) in original
            .as_chunks::<4>()
            .0
            .iter()
            .zip(pixels.as_chunks::<4>().0.iter())
            .enumerate()
        {
            if before != after {
                sides[usize::from(i % w as usize >= 40)] = true;
            }
        }
        assert_eq!(sides, [true, true]);
        let (_, left) = s.filtered_preview("left").unwrap();
        let (_, right) = s.filtered_preview("right").unwrap();
        assert!(Arc::ptr_eq(&left, &right));
        s.undo();
        assert_eq!(s.crop("left").unwrap().2, original);
        s.redo();
        assert_eq!(s.crop("right").unwrap().2, pixels);
    }

    fn assert_preview_matches_export(s: &ScreenshotSession) {
        // While a freehand draft is live the preview intentionally lacks
        // its ink: the stroke rides as a vector overlay (Overlay::render)
        // and only committed marks are baked into the image.
        let draft_live = s.annotations().draft_shape().is_some_and(|shape| {
            (shape.is_freehand() && !s.annotations().composite_draft())
                || shape.kind == annotation::ShapeKind::Magnifier
        });
        // The oracle must not reuse the incremental preview under test.
        let cached = s.raster.cache.borrow_mut().take();
        let pixels = if draft_live {
            s.crop_without_freehand_draft("left").unwrap().2
        } else {
            s.crop("left").unwrap().2
        };
        *s.raster.cache.borrow_mut() = cached;
        match s.filtered_preview("left") {
            Some((_, preview)) => {
                let actual = preview.rgba.as_slice();
                assert_eq!(actual.len(), pixels.len());
                let mismatch = actual.iter().zip(&pixels).position(|(a, b)| a != b);
                assert!(
                    mismatch.is_none(),
                    "preview differs at byte {mismatch:?}; draft {:?}",
                    s.annotations().draft_shape().map(|shape| shape.kind)
                );
                let (_, other) = s.filtered_preview("right").unwrap();
                assert!(Arc::ptr_eq(&preview, &other));
            }
            // No raster shapes left (the object eraser may delete them
            // all): the vector path renders instead, on every output.
            None => assert!(s.filtered_preview("right").is_none()),
        }
    }

    #[test]
    fn clear_all_annotations_keep_selection_and_frozen_capture() {
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        let sel = s.selection.bounds().unwrap();
        let pristine = s.crop("left").unwrap().2;
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Rectangle);
            a.begin(point(px(0.), px(10.)), sel, false);
            a.drag_to(point(px(40.), px(50.)), sel, false);
            a.end();
            // a raster-preview kind (mosaic) flips the session onto the
            // filtered path, so the wipe must invalidate that cache too
            a.toggle(ShapeKind::Mosaic);
            a.begin(point(px(50.), px(10.)), sel, false);
            a.drag_to(point(px(80.), px(50.)), sel, false);
            a.end();
        });
        let marked = s.crop("left").unwrap().2;
        assert_ne!(marked, pristine);
        let _ = s.filtered_preview("left");

        let mut cleared = false;
        s.edit_annotations(|a| cleared = a.clear_all());
        assert!(cleared);
        // annotations only: the selection region and the frozen capture
        // are exactly what they were before any mark existed
        assert_eq!(s.selection.bounds(), Some(sel));
        assert_eq!(s.crop("left").unwrap().2, pristine);
        // the raster path itself switches off — no filter kinds remain,
        // so the preview cache is dropped instead of being reused
        assert!(s.filtered_preview("left").is_none());
        assert!(s.raster.cache.borrow().is_none());

        // one undo restores every mark, still without touching the region
        s.undo();
        assert_eq!(s.crop("left").unwrap().2, marked);
        assert_eq!(s.selection.bounds(), Some(sel));
    }

    #[test]
    fn magnified_image_moves_independently_near_the_source_boundary() {
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        let selection = s.selection.bounds().unwrap();
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Magnifier);
            a.begin(point(px(-90.), px(40.)), selection, false);
            a.drag_to(point(px(-80.), px(50.)), selection, false);
            a.end();
            a.toggle(ShapeKind::Select);
        });
        let before = s.annotations().committed()[0].clone();
        let image = before.magnified_bounds().unwrap();
        let start = image.center() - point(px(-100.), px(20.));
        let end = start - point(px(20.), px(0.));
        s.pointer_down("left", start, false, false);
        s.pointer_move("left", end, false);
        s.pointer_move("left", end, false);
        s.pointer_up("left", end, false);
        let after = s.annotations().committed()[0].clone();
        assert_eq!(after.bounds, before.bounds);
        assert_eq!(
            after.magnified_bounds().unwrap().origin,
            image.origin - point(px(20.), px(0.))
        );
        assert_preview_matches_export(&s);
        s.undo();
        assert_eq!(s.annotations().committed()[0], before);
        s.redo();
        assert_eq!(s.annotations().committed()[0], after);
        let start = after.magnified_bounds().unwrap().center() - point(px(-100.), px(20.));
        s.pointer_down("left", start, false, false);
        s.pointer_move("left", start + point(px(15.), px(10.)), false);
        s.cancel_annotation();
        assert_eq!(s.annotations().committed()[0], after);
    }

    #[test]
    fn click_selects_shapes_and_drag_moves_the_hit_shape() {
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        let sel = s.selection.bounds().unwrap();
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Rectangle);
            a.begin(point(px(0.), px(10.)), sel, false); // global (0,10) → (40,50)
            a.drag_to(point(px(40.), px(50.)), sel, false);
            a.end();
            // selection is the select tool's job now — switch to it
            a.toggle(ShapeKind::Select);
        });

        // single click on the left edge band selects
        s.pointer_down("left", point(px(101.), px(5.)), false, false); // local → global (1,25)
        s.pointer_up("left", point(px(101.), px(5.)), false);
        assert!(s.annotations().selected().is_some());

        // click on blank canvas deselects — blank INSIDE the selection:
        // with the select tool a blank press is region editing, and a
        // blank press OUTSIDE would start a fresh selection (wiping
        // the annotations) before this click-selects anything again
        s.pointer_down("left", point(px(150.), px(60.)), false, false); // global (50,80)
        s.pointer_up("left", point(px(150.), px(60.)), false);
        assert!(s.annotations().selected().is_none());

        // Dragging a hit shape selects and moves it even if it was deselected.
        let before = s.annotations().committed()[0].clone();
        s.pointer_down("left", point(px(101.), px(5.)), false, false);
        s.pointer_move("left", point(px(160.), px(60.)), false);
        assert!(s.annotations().draft_shape().is_none());
        s.pointer_up("left", point(px(160.), px(60.)), false);
        assert!(s.annotations().selected().is_some());
        assert_eq!(s.annotations().committed().len(), 1);
        assert_ne!(s.annotations().committed()[0].bounds, before.bounds);
        s.undo();
        assert_eq!(s.annotations().committed()[0], before);

        // a press that only wiggles within the slop still click-selects
        s.pointer_down("left", point(px(101.), px(5.)), false, false);
        s.pointer_move("left", point(px(103.), px(7.)), false); // < CLICK_SLOP
        s.pointer_up("left", point(px(103.), px(7.)), false);
        assert!(s.annotations().selected().is_some());
        assert_eq!(s.annotations().committed().len(), 1);
    }

    #[test]
    fn marquee_selects_every_swept_shape_and_shift_toggles_membership() {
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        let sel = s.selection.bounds().unwrap();
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Rectangle);
            a.begin(point(px(-90.), px(10.)), sel, false); // A → (-60,40)
            a.drag_to(point(px(-60.), px(40.)), sel, false);
            a.end();
            a.begin(point(px(-40.), px(10.)), sel, false); // B → (-10,40)
            a.drag_to(point(px(-10.), px(40.)), sel, false);
            a.end();
            a.toggle(ShapeKind::Select);
        });
        assert_eq!(s.annotations().committed().len(), 2);

        // a blank-canvas drag sweeps both marks: local (5,-15) → (95,25)
        // is global (-95,5) → (-5,45), clear of either shape's ink
        s.pointer_down("left", point(px(5.), px(-15.)), false, false);
        s.pointer_move("left", point(px(95.), px(25.)), false);
        s.pointer_up("left", point(px(95.), px(25.)), false);
        assert_eq!(s.annotations().selected_count(), 2);

        // a press that never leaves the click slop is a CLICK on blank
        // canvas, so it clears instead of picking up a sliver
        s.pointer_down("left", point(px(150.), px(90.)), false, false);
        s.pointer_up("left", point(px(151.), px(90.)), false);
        assert_eq!(s.annotations().selected_count(), 0);

        // Shift+click adds a shape to a non-empty selection, and a
        // second Shift+click takes it back out
        s.pointer_down("left", point(px(11.), px(5.)), false, false); // A, plain click
        s.pointer_up("left", point(px(11.), px(5.)), false);
        assert_eq!(s.annotations().selected_count(), 1);
        s.pointer_down("left", point(px(61.), px(5.)), false, true); // B, Shift
        s.pointer_up("left", point(px(61.), px(5.)), false);
        assert_eq!(s.annotations().selected_count(), 2);
        s.pointer_down("left", point(px(61.), px(5.)), false, true); // B again, Shift
        s.pointer_up("left", point(px(61.), px(5.)), false);
        assert_eq!(s.annotations().selected_count(), 1);
        s.pointer_down("left", point(px(61.), px(5.)), false, true);
        s.pointer_up("left", point(px(61.), px(5.)), false);
        assert_eq!(s.annotations().selected_count(), 2);

        // dragging a member of the selection moves the WHOLE group and
        // records a single history step
        let marks = s.annotations().committed().to_vec();
        s.pointer_down("left", point(px(11.), px(5.)), false, false); // A's left edge
        s.pointer_move("left", point(px(21.), px(15.)), false);
        s.pointer_up("left", point(px(21.), px(15.)), false);
        let moved = s.annotations().committed().to_vec();
        for (before, after) in marks.iter().zip(&moved) {
            assert_eq!(
                after.bounds.origin,
                before.bounds.origin + point(px(10.), px(10.))
            );
        }
        s.undo();
        assert_eq!(s.annotations().committed(), marks);

        // deleting the multi-selection is one step too
        s.pointer_down("left", point(px(5.), px(-15.)), false, false);
        s.pointer_move("left", point(px(95.), px(25.)), false);
        s.pointer_up("left", point(px(95.), px(25.)), false);
        assert_eq!(s.annotations().selected_count(), 2);
        s.edit_annotations(|a| {
            assert!(a.delete_selected());
        });
        assert!(s.annotations().committed().is_empty());
        s.undo();
        assert_eq!(s.annotations().committed(), marks);
    }

    #[test]
    fn shift_click_on_a_handle_toggles_instead_of_grabbing_it() {
        // Shift is the toggle modifier and a small shape's body lies
        // almost entirely inside a handle's grab radius: had the handle
        // branch kept priority, the one mark the user meant to Shift out
        // of the selection would instead start resizing itself.
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        let sel = s.selection.bounds().unwrap();
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Rectangle);
            a.begin(point(px(-90.), px(10.)), sel, false); // A → (-60,40)
            a.drag_to(point(px(-60.), px(40.)), sel, false);
            a.end();
            a.toggle(ShapeKind::Select);
        });
        s.pointer_down("left", point(px(11.), px(5.)), false, false);
        s.pointer_up("left", point(px(11.), px(5.)), false);
        assert_eq!(s.annotations().selected_count(), 1);

        // the bottom-right corner handle of A: global (-60,40) → local (40,20)
        s.pointer_down("left", point(px(40.), px(20.)), false, true);
        s.pointer_up("left", point(px(40.), px(20.)), false);
        assert_eq!(s.annotations().selected_count(), 0);
    }

    #[test]
    fn draw_tools_ink_over_shapes_instead_of_selecting() {
        // The 2026-10-06 flip: a draw tool's press ALWAYS draws —
        // parking a click-select on existing ink would both eat the
        // stroke and surprise-select. Selection is the select tool's
        // exclusive job.
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        let sel = s.selection.bounds().unwrap();
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Rectangle);
            a.begin(point(px(0.), px(10.)), sel, false); // → (40,50)
            a.drag_to(point(px(40.), px(50.)), sel, false);
            a.end();
            a.toggle(ShapeKind::Pencil); // stays active for the next press
        });
        // press ON the placed rectangle's edge and drag: a new stroke
        // is inked over it, nothing gets selected
        s.pointer_down("left", point(px(101.), px(5.)), false, false); // global (1,25)
        s.pointer_move("left", point(px(130.), px(40.)), false);
        s.pointer_up("left", point(px(130.), px(40.)), false);
        assert_eq!(s.annotations().committed().len(), 2);
        assert_eq!(s.annotations().selected_index(), Some(1));
    }

    #[test]
    fn select_tool_blank_press_marquees_and_leaves_the_region_alone() {
        // Blank canvas under the select tool is the marquee now: the
        // region no longer moves when a press starts inside it — that
        // was the pre-marquee fall-through to region editing.
        let mut s = session();
        s.begin("left", point(px(10.), px(10.)));
        s.end("left", point(px(60.), px(60.))); // global (-90,30)-(-40,80)
        s.edit_annotations(|a| a.toggle(annotation::ShapeKind::Select));
        assert!(!s.annotations().enabled());
        let before = s.selection.bounds().unwrap();
        s.pointer_down("left", point(px(30.), px(30.)), false, false); // global (-70,50): interior
        s.pointer_move("left", point(px(40.), px(35.)), false); // delta (10,5)
        let marquee = s.marquee_bounds_local("left").expect("marquee is live");
        assert_eq!(marquee.size, size(px(10.), px(5.)));
        s.pointer_up("left", point(px(40.), px(35.)), false);
        assert!(s.marquee_bounds_local("left").is_none());
        assert_eq!(s.selection.bounds(), Some(before));
    }

    #[test]
    fn dragging_the_selection_moves_it_and_undo_restores() {
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        let sel = s.selection.bounds().unwrap();
        let rect = Bounds::new(point(px(0.), px(10.)), size(px(40.), px(40.)));
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Rectangle);
            a.begin(rect.origin, sel, false);
            a.drag_to(rect.bottom_right(), sel, false);
            a.end();
            a.toggle(ShapeKind::Select); // click-select needs the mode
        });
        // global → "left"-window local: left's origin is (-100, 20)
        let local = |p: ::geometry::Point<::geometry::Pixels>| p - point(px(-100.), px(20.));
        // a point on the rectangle's left edge band (width 3)
        let edge = |b: Bounds<::geometry::Pixels>| point(b.left() + px(2.), b.top() + px(15.));

        // click-select
        s.pointer_down("left", local(edge(rect)), false, false);
        s.pointer_up("left", local(edge(rect)), false);
        assert!(s.annotations().selected().is_some());

        // press again and DRAG: the selected shape moves
        let delta = point(px(30.), px(10.));
        let moved_origin = rect.origin + delta;
        s.pointer_down("left", local(rect.center()), false, false);
        s.pointer_move("left", local(rect.center() + delta), false);
        s.pointer_up("left", local(rect.center() + delta), false);
        let now = s.annotations().selected().unwrap().bounds;
        assert_eq!(now.origin, moved_origin);
        assert_eq!(now.size, rect.size);

        // one Edit entry: undo restores the pre-move position
        s.undo();
        assert_eq!(s.annotations().committed()[0].bounds.origin, rect.origin);
        s.redo();
        assert_eq!(s.annotations().committed()[0].bounds.origin, moved_origin);

        // Escape mid-move restores the press-time snapshot. Undo/redo
        // dropped the selection — click to reselect first.
        s.pointer_down("left", local(edge(rect) + delta), false, false);
        s.pointer_up("left", local(edge(rect) + delta), false);
        assert!(s.annotations().selected().is_some());
        s.pointer_down("left", local(rect.center() + delta), false, false);
        s.pointer_move(
            "left",
            local(rect.center() + delta + point(px(50.), px(0.))),
            false,
        );
        assert!(s.is_body_moving());
        s.cancel_annotation();
        assert!(!s.is_body_moving());
        assert_eq!(s.annotations().committed()[0].bounds.origin, moved_origin);
    }

    #[test]
    fn handle_drags_edit_geometry_and_undo_restores() {
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        let sel = s.selection.bounds().unwrap();
        let local = |p: ::geometry::Point<::geometry::Pixels>| p - point(px(-100.), px(20.));

        // a line; endpoints may be snapped — read them back
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Line);
            a.begin(point(px(10.), px(10.)), sel, false);
            a.drag_to(point(px(60.), px(60.)), sel, false);
            a.end();
            a.toggle(ShapeKind::Select); // click-select needs the mode
        });
        let line = s.annotations().committed()[0].clone();
        // click-select at the midpoint, then grab the END handle and
        // drag it (grabbing the handle must not move the whole shape)
        let mid = point(
            (line.points[0].x + line.points[1].x) / 2.,
            (line.points[0].y + line.points[1].y) / 2.,
        );
        s.pointer_down("left", local(mid), false, false);
        s.pointer_up("left", local(mid), false);
        assert!(s.annotations().selected().is_some());

        let target = point(px(80.), px(20.));
        s.pointer_down("left", local(line.points[1]), false, false);
        s.pointer_move("left", local(target), false);
        s.pointer_up("left", local(target), false);
        let edited = s.annotations().committed()[0].clone();
        assert_eq!(edited.points[1], target);
        assert_eq!(edited.points[0], line.points[0]); // anchor moved only
        s.undo();
        assert_eq!(s.annotations().committed()[0].points, line.points);

        // rectangle: grab the BR handle and drag THROUGH the fixed TL
        // corner — bounds re-normalize like drawing did
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Rectangle);
            a.begin(point(px(0.), px(10.)), sel, false);
            a.drag_to(point(px(40.), px(50.)), sel, false);
            a.end();
            a.toggle(ShapeKind::Select); // click-select needs the mode
        });
        s.pointer_down("left", local(point(px(2.), px(25.))), false, false);
        s.pointer_up("left", local(point(px(2.), px(25.))), false);
        let br = {
            let b = s.annotations().selected().unwrap().bounds;
            point(b.right() - px(2.), b.bottom() - px(2.))
        };
        let through = point(px(-20.), px(-10.));
        s.pointer_down("left", local(br), false, false);
        s.pointer_move("left", local(through), false);
        s.pointer_up("left", local(through), false);
        let after = s.annotations().selected().unwrap().bounds;
        assert!(after.left() < px(0.) && after.top() < px(10.));
        assert_eq!(after.bottom_right(), point(px(0.), px(10.)));
        let frame = s.annotations().selected().unwrap().selection_box();
        assert!(sel.contains(&frame.origin) && sel.contains(&frame.bottom_right()));

        // Escape mid-handle-drag restores the press-time snapshot
        let br = point(after.right() - px(2.), after.bottom() - px(2.));
        s.pointer_down("left", local(br), false, false);
        s.pointer_move("left", local(point(px(60.), px(70.))), false);
        assert!(s.handle_drag_anchor().is_some());
        s.cancel_annotation();
        assert!(s.handle_drag_anchor().is_none());
        assert_eq!(s.annotations().committed()[1].bounds, after);
    }

    #[test]
    fn dense_geometric_histories_use_composite_and_survive_undo() {
        use annotation::ShapeKind;
        for kind in [ShapeKind::Rectangle, ShapeKind::Number] {
            let mut s = session();
            s.select_all();
            s.edit_annotations(|a| a.toggle(kind));
            let sel = s.selection.bounds().unwrap();
            for i in 0..65 {
                // Drive the annotation API directly — this test is about
                // the preview/export pipeline, and pointer_down's
                // hit-priority selection (issue #5) would swallow presses
                // landing on earlier strokes
                s.edit_annotations(|a| {
                    a.begin(point(px((i % 40) as f32 - 90.), px(50.)), sel, false);
                    a.drag_to(point(px(25.), px(60.)), sel, false);
                    a.end();
                });
                if i == 62 {
                    assert!(s.filtered_preview("left").is_none());
                }
                if i >= 63 {
                    assert_preview_matches_export(&s);
                }
            }
            s.undo();
            assert_preview_matches_export(&s);
            s.undo();
            assert!(s.filtered_preview("left").is_none());
            s.redo();
            assert_preview_matches_export(&s);
        }
    }

    #[test]
    fn lenses_and_spotlights_keep_cached_preview_identical_to_export() {
        use annotation::{LensOption, ShapeKind};
        let mut s = session();
        s.select_all();
        let selection = s.selection.bounds().unwrap();
        for kind in [
            ShapeKind::Mosaic,
            ShapeKind::Rectangle,
            ShapeKind::Magnifier,
            ShapeKind::Spotlight,
            ShapeKind::Spotlight,
        ] {
            s.edit_annotations(|a| {
                if a.edit_kind() == Some(kind) {
                    a.toggle(kind);
                }
                a.toggle(kind);
                if kind == ShapeKind::Magnifier {
                    a.set_lens_option(LensOption::Annotations, false);
                }
                a.begin(point(px(-40.), px(40.)), selection, false);
                a.drag_to(point(px(-10.), px(65.)), selection, false);
            });
            assert_preview_matches_export(&s);
            s.edit_annotations(|a| a.end());
            assert_preview_matches_export(&s);
            if kind == ShapeKind::Spotlight {
                s.edit_annotations(|a| {
                    a.select_index(a.committed().len() - 1);
                    a.set_spotlight_outline(true);
                    a.set_spotlight_outline_width(4.);
                    a.end_size_drag();
                });
                assert_preview_matches_export(&s);
            }
            s.edit_annotations(|a| {
                a.step_size(true);
            });
            assert_preview_matches_export(&s);
        }
        let completed = s.crop("left").unwrap().2;
        s.undo();
        assert_preview_matches_export(&s);
        s.redo();
        assert_preview_matches_export(&s);
        assert_eq!(s.crop("left").unwrap().2, completed);
    }

    #[test]
    fn incremental_preview_preserves_filter_order_erasure_and_history() {
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        // Mixed DPI, negative desktop coordinates and transparent gaps.
        let sel = s.selection.bounds().unwrap();
        for kind in [
            ShapeKind::Blur,
            ShapeKind::Rectangle,
            ShapeKind::Mosaic,
            ShapeKind::Eraser,
            ShapeKind::Pencil,
            ShapeKind::Highlighter,
        ] {
            s.edit_annotations(|a| a.toggle(kind));
            // Bypass selection so every gesture starts over earlier ink;
            // object-eraser sweeps delete whole crossed marks and invalidate
            // the raster preview cache accordingly.
            s.edit_annotations(|a| a.begin(point(px(-30.), px(45.)), sel, false));
            for x in [5., 15., 30.] {
                s.pointer_move("right", point(px(x), px(60.)), false);
                assert_preview_matches_export(&s);
            }
            s.pointer_up("right", point(px(35.), px(65.)), false);
            assert_preview_matches_export(&s);
        }
        let completed = s.crop("left").unwrap().2;
        s.edit_annotations(|a| a.begin(point(px(-25.), px(50.)), sel, false));
        s.pointer_move("right", point(px(45.), px(70.)), false);
        assert_preview_matches_export(&s);
        s.cancel_annotation();
        assert_preview_matches_export(&s);
        assert_eq!(s.crop("left").unwrap().2, completed);
        for _ in 0..5 {
            s.undo();
            assert_preview_matches_export(&s);
        }
        for _ in 0..5 {
            s.redo();
            assert_preview_matches_export(&s);
        }
        assert_eq!(s.crop("left").unwrap().2, completed);
        // Changing display geometry invalidates even an unchanged history.
        s.set_size("left", size(px(80.), px(80.)));
        assert_preview_matches_export(&s);
    }

    #[test]
    fn eraser_chrome_rings_only_on_the_pointed_output() {
        use annotation::ShapeKind;
        let mut s = session();
        s.select_all();
        s.set_size("left", size(px(100.), px(60.)));
        s.set_size("right", size(px(96.), px(60.)));
        s.edit_annotations(|a| a.toggle(ShapeKind::Eraser));
        // idle pointer over the LEFT output: only its window rings —
        // every other output's unclamped mapping falls outside its
        // own window and must stay silent
        s.pointer_move("left", point(px(50.), px(30.)), false);
        assert!(s.eraser_chrome("left").is_some());
        assert_eq!(s.eraser_chrome("right"), None);
    }

    #[test]
    fn eraser_deletes_touched_marks_across_outputs_and_undo_restores() {
        use annotation::ShapeKind;
        {
            let kind = ShapeKind::Eraser;
            let mut s = session();
            s.begin("left", point(px(80.), px(20.)));
            s.end("right", point(px(40.), px(90.)));
            let selection = s.selection.bounds().unwrap();
            let pristine = s.crop_original("left").unwrap().2;
            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Line);
                a.set_tool_size(4.);
                a.set_color(0);
                // Line 0: spans the output seam — will be touched by the sweep.
                a.begin(point(px(-15.), px(60.)), selection, false);
                a.drag_to(point(px(35.), px(60.)), selection, false);
                a.end();
                // Line 1: sits lower down (inside y=40..90) — untouched by y=50..70 sweep.
                a.begin(point(px(-15.), px(82.)), selection, false);
                a.drag_to(point(px(35.), px(82.)), selection, false);
                a.end();
            });
            let both_marked = s.crop("left").unwrap().2;
            assert_ne!(both_marked, pristine);

            s.edit_annotations(|a| {
                a.toggle(kind);
                a.set_tool_size(8.);
                a.begin(point(px(-5.), px(50.)), selection, false);
                a.drag_to(point(px(5.), px(70.)), selection, false);
                a.end();
            });
            // Touching the seam removes the entire crossed line, leaving only line 1.
            assert_eq!(s.annotations().committed().len(), 1);
            let after_one = s.crop("left").unwrap().2;
            assert_eq!(s.crop("right").unwrap().2, after_one);
            assert_ne!(after_one, both_marked);
            assert_ne!(after_one, pristine);
            assert_preview_matches_export(&s);

            s.undo();
            assert_eq!(s.annotations().committed().len(), 2);
            assert_eq!(s.crop("left").unwrap().2, both_marked);
            s.redo();
            assert_eq!(s.annotations().committed().len(), 1);
            assert_eq!(s.crop("right").unwrap().2, after_one);
        }
    }

    #[test]
    fn filters_share_export_pixels_across_outputs_and_invalidate_on_undo() {
        for kind in [annotation::ShapeKind::Mosaic, annotation::ShapeKind::Blur] {
            let mut s = session();
            s.begin("left", point(px(80.), px(20.)));
            s.end("right", point(px(20.), px(60.)));
            let original = s.crop_original("left").unwrap().2;
            s.edit_annotations(|a| a.toggle(kind));
            s.pointer_down("right", point(px(18.), px(58.)), false, false);
            s.pointer_up("left", point(px(82.), px(22.)), false);
            let (w, h, pixels) = s.crop("left").unwrap();
            assert_ne!(pixels, original);
            let (left_bounds, left) = s.filtered_preview("left").unwrap();
            let (right_bounds, right) = s.filtered_preview("right").unwrap();
            assert!(Arc::ptr_eq(&left, &right));
            assert_eq!(
                left_bounds.origin - right_bounds.origin,
                point(px(100.), px(-20.))
            );

            assert_eq!(left.rgba, pixels);
            let encoded = crate::export::encode_png(w, h, &pixels).unwrap();
            assert_eq!(
                image::load_from_memory(&encoded)
                    .unwrap()
                    .into_rgba8()
                    .into_raw(),
                pixels
            );
            assert_eq!(s.crop_original("right").unwrap().2, original);
            s.undo();
            assert!(s.filtered_preview("left").is_none());
            assert_eq!(s.crop("left").unwrap().2, original);
            s.redo();
            assert_eq!(s.crop("left").unwrap().2, pixels);
            s.pointer_down("left", point(px(82.), px(22.)), false, false);
            s.pointer_move("right", point(px(5.), px(55.)), false);
            let (_, draft) = s.filtered_preview("left").unwrap();
            assert!(!Arc::ptr_eq(&left, &draft));
            s.cancel_annotation();
            assert_eq!(s.crop("left").unwrap().2, pixels);
        }
    }

    #[test]
    fn highlighter_crosses_mixed_dpi_outputs_and_leaves_ocr_unmarked() {
        let mut s = session();
        s.begin("left", point(px(80.), px(20.)));
        s.end("right", point(px(20.), px(60.)));
        s.edit_annotations(|a| {
            a.toggle(annotation::ShapeKind::Highlighter);
            a.set_color(4);
        });
        s.pointer_down("left", point(px(90.), px(30.)), false, false);
        s.pointer_up("right", point(px(10.), px(50.)), false);
        assert_eq!(
            s.local_annotations("right")[0].points[0],
            point(px(-10.), px(50.))
        );
        let (w, h, marked) = s.crop("left").unwrap();
        let (_, _, original) = s.crop_original("right").unwrap();
        let png = crate::export::encode_png(w, h, &marked).unwrap();
        let decoded = image::load_from_memory(&png).unwrap().into_rgba8();
        let color = s.annotations().color().0.to_be_bytes();
        for (x, y) in [(25, 20), (55, 20)] {
            let at = ((y * w + x) * 4) as usize;
            for channel in 0..3 {
                let expected =
                    (original[at + channel] as f32 * color[channel] as f32 / 255.).round() as u8;
                assert_eq!(decoded.get_pixel(x, y)[channel], expected);
            }
            assert_ne!(&marked[at..at + 3], &original[at..at + 3]);
        }
        s.undo();
        assert_eq!(s.crop("left").unwrap().2, original);
        s.redo();
        assert_eq!(s.crop("left").unwrap().2, marked);
    }

    #[test]
    fn number_pointer_projects_badge_and_arrow_to_each_output_together() {
        let mut s = session();
        s.begin("left", point(px(0.), px(0.)));
        s.end("right", point(px(90.), px(95.)));
        s.edit_annotations(|a| a.toggle(annotation::ShapeKind::Number));
        s.pointer_down("left", point(px(40.), px(40.)), false, false);
        s.pointer_up("right", point(px(50.), px(60.)), false);
        let global = s.annotations().committed()[0].clone();
        assert_eq!(global.bounds.center(), point(px(-60.), px(60.)));
        assert_eq!(global.number_tip(), Some(point(px(50.), px(60.))));
        s.edit_annotations(|a| {
            a.select_index(0);
        });
        for output in ["left", "right"] {
            let mut expected = global.clone();
            expected.translate(-s.screen_origin(output));
            assert_eq!(s.local_annotations(output), vec![expected.clone()]);
            assert_eq!(s.selected_shapes_local(output), vec![expected]);
        }
        assert_ne!(
            s.crop("right").unwrap().2,
            s.crop_original("right").unwrap().2
        );
        s.undo();
        assert!(s.annotations().committed().is_empty());
    }

    #[test]
    fn sequence_numbers_are_global_across_screens_and_export_across_the_seam() {
        let mut s = session();
        s.begin("left", point(px(80.), px(0.)));
        s.end("right", point(px(20.), px(100.)));
        s.edit_annotations(|a| {
            a.toggle(annotation::ShapeKind::Number);
            a.set_color(4);
        });
        s.pointer_down("left", point(px(98.), px(20.)), false, false);
        s.pointer_up("left", point(px(98.), px(20.)), false);
        s.pointer_down("right", point(px(2.), px(75.)), false, false);
        s.pointer_up("right", point(px(2.), px(75.)), false);
        assert_eq!(
            s.annotations()
                .visible()
                .map(|mark| mark.number.unwrap())
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(
            s.local_annotations("left")[0].bounds.origin,
            point(px(82.), px(4.))
        );
        assert_eq!(
            s.local_annotations("right")[0].bounds.origin,
            point(px(-18.), px(24.))
        );
        let (w, h, pixels) = s.crop("right").unwrap();
        let png = crate::export::encode_png(w, h, &pixels).unwrap();
        let decoded = image::load_from_memory(&png).unwrap().into_rgba8();
        let color = s.annotations().color().0.to_be_bytes();
        assert_eq!(decoded.get_pixel(10, 40).0, color);
        assert_eq!(decoded.get_pixel(56, 40).0, color);
        assert_ne!(s.crop_original("left").unwrap().2, pixels);
        s.undo();
        assert_eq!(s.annotations().next_number(), 2);
    }

    #[test]
    fn placed_number_badge_can_be_selected_dragged_and_recolored() {
        let mut s = session();
        s.begin("left", point(px(0.), px(0.)));
        s.end("left", point(px(100.), px(100.)));
        s.edit_annotations(|a| a.toggle(annotation::ShapeKind::Number));
        s.pointer_down("left", point(px(50.), px(50.)), false, false);
        s.pointer_up("left", point(px(50.), px(50.)), false);
        assert_eq!(s.annotations().visible().count(), 1);
        let orig_pos = s.annotations().visible().next().unwrap().bounds.origin;

        s.edit_annotations(|a| {
            a.deselect();
            a.toggle(annotation::ShapeKind::Number);
            a.toggle(annotation::ShapeKind::Select);
        });
        assert!(!s.annotations().enabled()); // select is a mode, not a draw tool
        assert!(s.annotations().selected().is_none());

        s.pointer_down("left", point(px(50.), px(50.)), false, false);
        s.pointer_up("left", point(px(50.), px(50.)), false);
        assert_eq!(s.annotations().selected_index(), Some(0));

        s.edit_annotation_settings(|a| a.set_color(1));
        assert_eq!(
            s.annotations().selected().unwrap().color,
            crate::settings::current().annotation_colors()[1]
        );

        s.pointer_down("left", point(px(50.), px(50.)), false, false);
        s.pointer_move("left", point(px(60.), px(65.)), false);
        s.pointer_up("left", point(px(60.), px(65.)), false);
        let moved_pos = s.annotations().visible().next().unwrap().bounds.origin;
        assert_ne!(moved_pos, orig_pos);
        assert_eq!(s.annotations().visible().count(), 1);
    }

    #[test]
    fn moving_text_keeps_the_same_inset_on_all_four_edges() {
        let mut s = session();
        s.select_all();
        let selection = s.selection.bounds().unwrap();
        let bounds = Bounds::new(
            selection.origin + point(px(30.), px(30.)),
            size(px(40.), px(35.)),
        );
        s.edit_annotations(|a| {
            a.toggle(annotation::ShapeKind::Text);
            a.add_text(bounds, "text".into());
            a.toggle(annotation::ShapeKind::Select); // moving needs the mode
        });
        let origin = s.screen_origin("left");
        for target in [
            selection.origin - point(px(100.), px(100.)),
            selection.bottom_right() + point(px(100.), px(100.)),
        ] {
            let before = s.annotations().committed()[0].bounds;
            s.pointer_down("left", before.center() - origin, false, false);
            s.pointer_move("left", target - origin, false);
            s.pointer_up("left", target - origin, false);
            let after = s.annotations().committed()[0].bounds;
            assert_eq!(after.size, before.size);
            assert!(after.left() >= selection.left() + px(2.));
            assert!(after.top() >= selection.top() + px(2.));
            assert!(after.right() <= selection.right() - px(2.));
            assert!(after.bottom() <= selection.bottom() - px(2.));
            if target.x < selection.left() {
                assert_eq!(after.origin, selection.origin + point(px(2.), px(2.)));
            } else {
                assert_eq!(
                    after.bottom_right(),
                    selection.bottom_right() - point(px(2.), px(2.))
                );
            }
            s.undo();
            assert_eq!(s.annotations().committed()[0].bounds, before);
        }
    }

    #[test]
    fn text_bounds_stop_at_selection_edges_and_reject_insufficient_space() {
        let mut s = session();
        s.begin("left", point(px(10.), px(10.)));
        s.end("left", point(px(200.), px(200.)));
        let bounds = s.text_bounds("left", point(px(50.), px(50.)), 24.).unwrap();
        let selection = s.selection().bounds().unwrap();
        assert_eq!(
            bounds.bottom_right(),
            selection.bottom_right() - point(px(2.), px(2.))
        );
        let local_origin = selection.origin - s.screen_origin("left");
        let at_corner = s.text_bounds("left", local_origin, 24.).unwrap();
        assert_eq!(at_corner.origin, selection.origin + point(px(2.), px(2.)));
        let half_line =
            selection.bottom_right() - s.screen_origin("left") - point(px(50.), px(20.));
        assert!(s.text_bounds("left", half_line, 24.).is_none());
        assert!(s.text_bounds("left", half_line, 12.).is_some());
        let near_edge = selection.bottom_right() - s.screen_origin("left") - point(px(3.), px(3.));
        assert!(s.text_bounds("left", near_edge, 24.).is_none());
    }

    fn sized_session(width: u32, height: u32) -> ScreenshotSession {
        let mut cap = Capture::for_test((0, 0), 1.);
        cap.output_name = "screen".into();
        cap.width = width;
        cap.height = height;
        cap.rgba = [40, 70, 100, 255].repeat((width * height) as usize);
        let mut session = ScreenshotSession::new(vec![Arc::new(cap)], Vec::new());
        session.select_all();
        session
    }

    #[test]
    fn lens_preview_restores_cancel_undo_and_refreshes_new_marks() {
        use annotation::ShapeKind;
        let mut s = sized_session(640, 480);
        let area = s.selection.bounds().unwrap();
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Magnifier);
            a.begin(point(px(80.), px(220.)), area, false);
            a.drag_to(point(px(240.), px(300.)), area, false);
            a.end();
        });
        let check = |s: &ScreenshotSession| {
            let (_, image) = s.filtered_preview("screen").unwrap();
            let (w, h, mut pixels) = s.crop_original("screen").unwrap();
            s.annotations.rasterize(&mut pixels, w, h, area.origin, 1.);
            let expected = annotation::render_image::rgba_to_render_image(pixels, w, h);
            assert_eq!(image.rgba.as_slice(), expected.rgba.as_slice());
        };
        check(&s);
        let original = s.annotations.committed().to_vec();
        for part in 0..3 {
            let shape = s.annotations.selected().unwrap();
            let press = match part {
                0 => shape.magnified_bounds().unwrap().center(),
                1 => shape.bounds.center(),
                _ => shape.bounds.bottom_right(),
            };
            s.pointer_down("screen", press, false, false);
            s.pointer_move("screen", press + point(px(-12.), px(-15.)), false);
            assert_ne!(s.annotations.committed(), original);
            check(&s);
            assert!(s.cancel_annotation());
            assert_eq!(s.annotations.committed(), original);
            check(&s);
            s.pointer_down("screen", press, false, false);
            s.pointer_move("screen", press + point(px(-12.), px(-15.)), false);
            s.pointer_up("screen", press + point(px(-12.), px(-15.)), false);
            check(&s);
            s.undo();
            check(&s);
            assert_eq!(s.annotations.committed(), original);
            s.redo();
            check(&s);
            s.undo();
            s.edit_annotations(|a| {
                a.select_index(0);
            });
        }
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Pencil);
            a.begin(point(px(100.), px(240.)), area, false);
            a.drag_to(point(px(200.), px(260.)), area, false);
        });
        check(&s);
        s.edit_annotations(|a| a.end());
        check(&s);
        s.edit_annotations(|a| {
            a.select_index(0);
            a.move_selected_lens(point(px(-16.), px(12.)));
        });
        check(&s);
    }

    #[test]
    fn lens_drag_with_annotations_disabled_ignores_other_marks() {
        use annotation::{LensOption, ShapeKind};
        let mut s = sized_session(480, 360);
        let area = s.selection.bounds().unwrap();
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Rectangle);
            a.begin(point(px(80.), px(80.)), area, false);
            a.drag_to(point(px(180.), px(180.)), area, false);
            a.end();
            a.toggle(ShapeKind::Magnifier);
            a.set_lens_option(LensOption::Annotations, false);
            a.begin(point(px(90.), px(90.)), area, false);
            a.drag_to(point(px(170.), px(170.)), area, false);
            a.end();
            a.toggle(ShapeKind::Pencil);
            a.begin(point(px(20.), px(20.)), area, false);
            a.drag_to(point(px(400.), px(300.)), area, false);
            a.end();
        });
        let check = |s: &ScreenshotSession| {
            let (_, image) = s.filtered_preview("screen").unwrap();
            let (w, h, pixels) = s.crop("screen").unwrap();
            let expected = annotation::render_image::rgba_to_render_image(pixels, w, h);
            assert_eq!(image.rgba.as_slice(), expected.rgba.as_slice());
        };
        check(&s);
        // Dragging the lens itself (with annotations=false and a later Pencil above it)
        let lens_center = s.annotations.committed()[1]
            .magnified_bounds()
            .unwrap()
            .center();
        s.pointer_down("screen", lens_center, false, false);
        s.pointer_move("screen", lens_center + point(px(10.), px(10.)), false);
        check(&s);
        s.pointer_up("screen", lens_center + point(px(10.), px(10.)), false);
        check(&s);
        // Dragging the unrelated rectangle while an annotations=false lens exists
        s.pointer_down("screen", point(px(80.), px(130.)), false, false);
        s.pointer_move("screen", point(px(75.), px(125.)), false);
        check(&s);
        s.pointer_up("screen", point(px(75.), px(125.)), false);
        check(&s);
    }

    #[test]
    fn first_freehand_frame_preserves_previously_vector_painted_marks() {
        use annotation::ShapeKind;
        for kind in [ShapeKind::Pencil, ShapeKind::Highlighter] {
            let mut s = sized_session(320, 240);
            let area = s.selection.bounds().unwrap();
            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Rectangle);
                a.begin(point(px(30.), px(30.)), area, false);
                a.drag_to(point(px(250.), px(180.)), area, false);
                a.end();
            });
            assert!(!s.uses_raster_preview());
            let (w, h, base) = s.crop("screen").unwrap();
            let expected = annotation::render_image::rgba_to_render_image(base, w, h);
            s.edit_annotations(|a| {
                a.toggle(kind);
                a.set_highlighter_blend(annotation::HighlightBlend::Translucent);
                a.begin(point(px(50.), px(60.)), area, false);
            });
            for x in [50., 75., 100.] {
                s.pointer_move("screen", point(px(x), px(70.)), false);
                let (_, image) = s.filtered_preview("screen").unwrap();
                assert_eq!(
                    image.rgba.as_slice(),
                    expected.rgba.as_slice(),
                    "{kind:?} at {x}"
                );
            }
        }
    }

    #[test]
    #[ignore = "manual performance measurement; no timing assertion"]
    fn benchmark_magnifier_drag_preview() {
        use annotation::ShapeKind;
        let mut s = sized_session(2560, 1440);
        let area = s.selection.bounds().unwrap();
        s.edit_annotations(|a| {
            a.toggle(ShapeKind::Pencil);
            for row in 0..8 {
                a.begin(point(px(40.), px(50. + row as f32 * 70.)), area, false);
                for i in 1..300 {
                    a.drag_to(
                        point(
                            px(40. + i as f32 * 6.),
                            px(50. + row as f32 * 70. + (i % 9) as f32),
                        ),
                        area,
                        false,
                    );
                }
                a.end();
            }
            a.toggle(ShapeKind::Magnifier);
            a.begin(point(px(100.), px(850.)), area, false);
            a.drag_to(point(px(820.), px(1050.)), area, false);
            a.end();
        });
        s.filtered_preview("screen").unwrap();
        let mut times = Vec::new();
        for _ in 0..30 {
            let start = std::time::Instant::now();
            s.edit_annotations(|a| a.move_selected_lens(point(px(1.), px(-1.))));
            s.filtered_preview("screen").unwrap();
            times.push(start.elapsed());
        }
        times.sort();
        eprintln!(
            "lens 2560x1440 / 8 strokes / 1440x400 destination / 30 updates: median {:?}, max {:?}",
            times[15], times[29]
        );
    }
}
