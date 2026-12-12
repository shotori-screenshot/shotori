//! Smart region detection: the pixel-based and AT-SPI2 semantic candidate
//! layer. Background analyses land per output or across the desktop and merge
//! into each screen's [`RegionDetector`]; these methods answer "what is under
//! the pointer" for the hover outline, the click snap and the wheel hierarchy
//! — debounced by the smart cursor and gated by the settings switches.

use std::sync::Arc;

use super::{Screen, ScreenshotSession};
use gpui_kit::*;

impl ScreenshotSession {
    // ── Smart regions (pixel-based + AT-SPI2 candidates) ────────────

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

    /// Map global logical bounds onto a specific screen's physical pixels.
    fn bounds_to_physical(
        screen: &Screen,
        global_bounds: Bounds<Pixels>,
    ) -> Option<crate::model::regiondetect::IntRect> {
        let screen_bounds = screen.bounds();
        let clipped = global_bounds.intersect(&screen_bounds);
        if clipped.size.width <= px(0.) || clipped.size.height <= px(0.) {
            return None;
        }
        let sx = screen.capture.width as f32 / f32::from(screen_bounds.size.width).max(1.);
        let sy = screen.capture.height as f32 / f32::from(screen_bounds.size.height).max(1.);
        let local = clipped.origin - screen_bounds.origin;
        Some(crate::model::regiondetect::IntRect {
            left: (f32::from(local.x) * sx).round() as i32,
            top: (f32::from(local.y) * sy).round() as i32,
            right: ((f32::from(local.x) + f32::from(clipped.size.width)) * sx).round() as i32,
            bottom: ((f32::from(local.y) + f32::from(clipped.size.height)) * sy).round() as i32,
        })
    }

    /// A detector rect (screen physical px) back into global logical
    /// coordinates — the session's selection space.
    fn to_logical_bounds(
        screen: &Screen,
        rect: crate::model::regiondetect::IntRect,
    ) -> Bounds<Pixels> {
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

    fn window_rects_for_screen(
        screen: &Screen,
        snaps: &[crate::platform::windowsnap::SnapRect],
    ) -> Vec<(crate::model::regiondetect::IntRect, bool, u64)> {
        snaps
            .iter()
            .filter_map(|snap| {
                Self::bounds_to_physical(screen, snap.bounds)
                    .map(|rect| (rect, snap.focused, snap.recency))
            })
            .collect()
    }

    fn a11y_candidates_for_screen(
        screen: &Screen,
        regions: &[crate::platform::a11y::A11yRegion],
    ) -> Vec<(crate::model::regiondetect::IntRect, f32, (bool, u64))> {
        use crate::platform::a11y::A11yRole;
        regions
            .iter()
            .filter_map(|region| {
                let rect = Self::bounds_to_physical(screen, region.bounds)?;
                let quality = match region.role {
                    A11yRole::Control | A11yRole::Image | A11yRole::TextBlock => 0.97,
                    A11yRole::Container | A11yRole::Other => 0.95,
                    A11yRole::Document => 0.93,
                };
                Some((rect, quality, region.z_rank))
            })
            .collect()
    }

    fn refresh_stationary_hover(&mut self) {
        // The wheel pins a geometric level even if an incoming detector
        // merges its edges. Normal pointer movement still releases the pin.
        if !self.smart_cursor.manual_level() {
            self.cursor_screen = None;
        }
        // The outline may light up under a pointer that has not moved
        // since the analysis landed — without this the first hover waits
        // for motion. Only while the session is still in its selection phase.
        if let Some(global) = self.pointer_global
            && !self.blocked
            && !self.selection.is_dragging()
            && !self.selection.is_selected()
            && !self.selection.is_editing()
            && !self.annotations.enabled()
        {
            self.hovered = self.snap_at(global);
        }
    }

    /// Install a screen's pixel detector (delivered by the background
    /// analysis in `main`). Compositor snap rects (with Z-order) and any
    /// already-arrived AT-SPI2 regions are injected so arrival order does
    /// not matter. Refreshes the hover under the (possibly stationary) pointer.
    pub fn set_region_detector(
        &mut self,
        name: &str,
        mut detector: crate::model::regiondetect::RegionDetector,
    ) {
        let Some(ix) = self
            .screens
            .iter()
            .position(|s| s.capture.output_name == name)
        else {
            return;
        };
        let windows = Self::window_rects_for_screen(&self.screens[ix], &self.snaps);
        detector.add_window_rects_with_z(&windows);
        if !self.a11y_regions.is_empty() {
            let a11y = Self::a11y_candidates_for_screen(&self.screens[ix], &self.a11y_regions);
            detector.add_a11y_candidates(&a11y);
        }
        self.screens[ix].detector = Some(Arc::new(detector));
        self.refresh_stationary_hover();
    }

    /// Install AT-SPI2 semantic regions (delivered by the background
    /// `shotori-a11y` thread in `main`). Merges into each intersecting
    /// screen's detector (or builds an empty detector with compositor
    /// windows when pixel detection is off or has not landed yet).
    pub fn set_a11y_regions(&mut self, regions: Vec<crate::platform::a11y::A11yRegion>) {
        self.a11y_regions = regions;
        if self.a11y_regions.is_empty() {
            return;
        }
        for screen in &mut self.screens {
            let a11y = Self::a11y_candidates_for_screen(screen, &self.a11y_regions);
            if a11y.is_empty() {
                continue;
            }
            let mut detector = if let Some(existing) = &screen.detector {
                (**existing).clone()
            } else {
                let mut empty = crate::model::regiondetect::RegionDetector::empty(
                    screen.capture.width as i32,
                    screen.capture.height as i32,
                );
                let windows = Self::window_rects_for_screen(screen, &self.snaps);
                empty.add_window_rects_with_z(&windows);
                empty
            };
            detector.add_a11y_candidates(&a11y);
            screen.detector = Some(Arc::new(detector));
        }
        self.refresh_stationary_hover();
    }

    #[cfg(test)]
    pub(super) fn set_smart_sources_for_test(&mut self, pixel: bool, a11y: bool) {
        self.smart_pixel_enabled = pixel;
        self.a11y_region_enabled = a11y;
    }

    fn smart_enabled(&self) -> bool {
        self.smart_pixel_enabled || self.a11y_region_enabled
    }

    pub(super) fn snap_at(&mut self, global: Point<Pixels>) -> Option<Bounds<Pixels>> {
        self.smart_region_at(global).or_else(|| {
            crate::platform::windowsnap::hit_test(&self.snaps, global)
                .map(|hit| self.snaps[hit].bounds)
        })
    }

    /// Query the smart layer at a global logical point: the hovered
    /// region (debounced, wheel-level respected), as global logical
    /// bounds. None when detection has not landed, the point has no
    /// candidate (or only the full screen, which reads as "no hit" —
    /// unless the user wheeled up to it explicitly).
    pub(super) fn smart_region_at(&mut self, global: Point<Pixels>) -> Option<Bounds<Pixels>> {
        // The settings switches are the feature's single off switch: when
        // both pixel smart_region and a11y_region are off, hover/click-snap
        // fall straight back to compositor window snapping.
        if !self.smart_enabled() {
            return None;
        }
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
    pub(crate) fn smart_step(&mut self, direction: i32) -> bool {
        if self.blocked
            // same off switch as `smart_region_at` — the wheel must not
            // resurrect a hierarchy the user turned off
            || !self.smart_enabled()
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
