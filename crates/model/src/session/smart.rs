//! Smart region detection: pixel and semantic candidates. The
//! background analysis lands per output as a [`RegionDetector`];
//! these methods answer "what is under the pointer" for the hover
//! outline, the click snap and the wheel hierarchy — debounced by the
//! smart cursor, gated by the settings switch.

use std::sync::Arc;

use super::{Screen, ScreenshotSession};
use ::geometry::*;

use crate::regiondetect::{IntRect, RegionDetector};
use crate::selection::Selection;

/// Freeze the hierarchy too: semantic results can arrive mid-drag.
pub(super) struct SmartRange {
    screen: usize,
    detector: Arc<RegionDetector>,
    anchor: IntRect,
}

impl ScreenshotSession {
    /// Only cell-to-cell changes snap. Ordinary drags track the pointer.
    pub fn is_dragging_smart_range(&self) -> bool {
        self.smart_range.is_some() && self.selection.is_dragging()
    }

    pub(super) fn begin_smart_range(&mut self, global: Point<Pixels>) {
        let (Some(bounds), Some(ix)) = (self.press_snap, self.screen_index_at(global)) else {
            return;
        };
        let screen = &self.screens[ix];
        let Some(detector) = &screen.detector else {
            return;
        };
        let (left, top) = Self::to_physical(screen, bounds.origin);
        let (right, bottom) = Self::to_physical(screen, bounds.bottom_right());
        let anchor = IntRect::new(left, top, right, bottom);
        if detector.range_anchor(anchor) {
            self.smart_range = Some(SmartRange {
                screen: ix,
                detector: detector.clone(),
                anchor,
            });
            self.selection = Selection::Dragging {
                start: bounds.origin,
                current: bounds.bottom_right(),
            };
        }
    }

    pub(super) fn drag_smart_range(&mut self, global: Point<Pixels>) -> bool {
        let Some(range) = &self.smart_range else {
            return false;
        };
        let screen = &self.screens[range.screen];
        let (x, y) = Self::to_physical(screen, global);
        let Some(peer) = range.detector.range_peer(range.anchor, x, y) else {
            return false;
        };
        let bounds = Self::to_logical_bounds(screen, range.anchor)
            .union(&Self::to_logical_bounds(screen, peer));
        let changed = self.selection.bounds() != Some(bounds);
        self.selection = Selection::Dragging {
            start: bounds.origin,
            current: bounds.bottom_right(),
        };
        changed
    }

    // ── Smart regions (pixel-based candidates) ─────────────────────

    /// The screen whose bounds contain a global logical point.
    fn screen_index_at(&self, global: Point<Pixels>) -> Option<usize> {
        self.screens
            .iter()
            .position(|s| s.bounds().contains(&global))
    }

    /// A screen's physical-pixel coordinate for a global logical point
    /// (the detector's native space).
    fn to_physical(screen: &Screen, global: Point<Pixels>) -> (i32, i32) {
        let bounds = screen.bounds();
        let sx = screen.capture.width as f32 / f32::from(bounds.size.width).max(1.);
        let sy = screen.capture.height as f32 / f32::from(bounds.size.height).max(1.);
        (
            ((f32::from(global.x - bounds.origin.x)) * sx).round() as i32,
            ((f32::from(global.y - bounds.origin.y)) * sy).round() as i32,
        )
    }

    /// A detector rect (screen physical px) back into global logical
    /// coordinates — the session's selection space.
    fn to_logical_bounds(screen: &Screen, rect: crate::regiondetect::IntRect) -> Bounds<Pixels> {
        let bounds = screen.bounds();
        let sx = f32::from(bounds.size.width) / (screen.capture.width as f32).max(1.);
        let sy = f32::from(bounds.size.height) / (screen.capture.height as f32).max(1.);
        let origin = bounds.origin;
        Bounds {
            origin: point(
                px(rect.left as f32 * sx) + origin.x,
                px(rect.top as f32 * sy) + origin.y,
            ),
            size: size(
                px((rect.right - rect.left) as f32 * sx),
                px((rect.bottom - rect.top) as f32 * sy),
            ),
        }
    }

    /// Install a screen's detector (delivered by the background
    /// analysis in the NSH host). The compositor snap rects are injected as
    /// window candidates so the wheel hierarchy can step out to whole
    /// windows even where pixel detection found nothing. Refreshes the
    /// hover under the stationary pointer and reports whether it needs repainting.
    pub fn set_region_detector(
        &mut self,
        name: &str,
        mut detector: crate::regiondetect::RegionDetector,
    ) -> bool {
        let Some(ix) = self
            .screens
            .iter()
            .position(|s| s.capture.output_name == name)
        else {
            return false;
        };
        let screen_bounds = self.screens[ix].bounds();
        let capture = self.screens[ix].capture.clone();
        // Snap rects live in global logical space; the detector wants
        // this screen's PHYSICAL pixels. Clip to the screen first — a
        // window straddling two outputs must not import the other
        // output's pixels into this detector's coordinate space.
        let sx = capture.width as f32 / f32::from(screen_bounds.size.width).max(1.);
        let sy = capture.height as f32 / f32::from(screen_bounds.size.height).max(1.);
        let windows: Vec<_> = self
            .snaps
            .iter()
            .filter_map(|snap| {
                let b = snap.bounds().intersect(&screen_bounds);
                if b.size.width <= px(0.) || b.size.height <= px(0.) {
                    return None;
                }
                let local = b.origin - screen_bounds.origin;
                let (raised, rank) = snap.z_rank();
                Some((
                    crate::regiondetect::IntRect {
                        left: (f32::from(local.x) * sx).round() as i32,
                        top: (f32::from(local.y) * sy).round() as i32,
                        right: ((f32::from(local.x) + f32::from(b.size.width)) * sx).round() as i32,
                        bottom: ((f32::from(local.y) + f32::from(b.size.height)) * sy).round()
                            as i32,
                    },
                    raised,
                    rank,
                ))
            })
            .collect();
        detector.add_window_rects_with_z(&windows);
        self.screens[ix].detector = Some(Arc::new(detector));
        // Results from a second output must not reset a wheel level on the first.
        if self.cursor_screen == Some(ix) && !self.smart_cursor.manual_level() {
            self.cursor_screen = None;
        }
        let Some(global) = self.pointer_global else {
            return false;
        };
        self.screen_index_at(global) == Some(ix)
            && self.hover_at(name, global - screen_bounds.origin)
    }

    /// Query the smart layer at a global logical point: the hovered
    /// region (debounced, wheel-level respected), as global logical
    /// bounds. None when detection has not landed, the point has no
    /// candidate (or only the full screen, which reads as "no hit" —
    /// unless the user wheeled up to it explicitly).
    pub(super) fn smart_region_at(&mut self, global: Point<Pixels>) -> Option<Bounds<Pixels>> {
        // Only enabled sources publish detectors. Once installed, a detector
        // may contain semantic controls alone.
        let ix = self.screen_index_at(global)?;
        let detector = self.screens[ix].detector.clone()?;
        if self.cursor_screen != Some(ix) {
            self.smart_cursor.reset();
            self.cursor_screen = Some(ix);
        }
        let (x, y) = Self::to_physical(&self.screens[ix], global);
        let rect = self.smart_cursor.hover(&detector, x, y);
        if rect == detector.image_bounds() && !self.smart_cursor.manual_level() {
            return None; // full-screen = miss → fall back to snaps
        }
        Some(Self::to_logical_bounds(&self.screens[ix], rect))
    }

    /// Wheel step through the region hierarchy under the pointer:
    /// positive grows to the parent, negative shrinks to the child.
    /// Only meaningful in the pre-selection phase; returns whether the
    /// event was consumed (a detector must have landed).
    pub fn smart_step(&mut self, direction: i32) -> bool {
        if self.blocked
            || self.annotations.enabled()
            || self.annotations.tool().is_some()
            || self.selection.bounds().is_some()
            || self.selection.is_dragging()
            || self.selection.is_editing()
        {
            return false;
        }
        let Some(global) = self.pointer_global else {
            return false;
        };
        let Some(ix) = self.screen_index_at(global) else {
            return false;
        };
        let Some(detector) = self.screens[ix].detector.clone() else {
            return false;
        };
        if self.cursor_screen != Some(ix) {
            self.smart_cursor.reset();
            self.cursor_screen = Some(ix);
        }
        let (x, y) = Self::to_physical(&self.screens[ix], global);
        let rect = self.smart_cursor.step(&detector, x, y, direction);
        self.hovered = Some(Self::to_logical_bounds(&self.screens[ix], rect));
        true
    }
}
