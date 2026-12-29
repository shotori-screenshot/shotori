//! Optional raster preview for hosts that poll the model's software worker.
//! Native canvas layers and export stay independent of the worker lifecycle.

use super::{RasterSelection, ScreenshotSession, crop::crop_pixels};
use ::geometry::*;
use annotation::render_image::RasterImage;
use std::sync::Arc;

mod replay;

#[derive(Default)]
pub(super) struct RasterPreview {
    pub(super) cache: std::cell::RefCell<Option<FilterPreview>>,
    drag: Option<DragOverlayCache>,
    task: Option<PendingPreview>,
    display: Option<DisplayPreview>,
    geometry_revision: u64,
}

impl RasterPreview {
    pub(super) fn invalidate_geometry(&mut self) {
        // The worker may still own a large snapshot. Let it drain, but its
        // revision cannot replace pixels or drag planes at the new scale.
        self.geometry_revision = self.geometry_revision.wrapping_add(1);
        self.display = None;
        self.cache.get_mut().take();
        self.drag = None;
    }
}

pub(super) struct FilterPreview {
    selection: Option<Bounds<Pixels>>,
    committed: Vec<annotation::Shape>,
    draft: Option<annotation::Shape>,
    pub(super) draft_generation: u64,
    pub(super) original: RasterSelection,
    // Background exports retain a snapshot. Editing stays in-place
    // unless an export is still reading the same frame.
    pixels: Arc<Vec<u8>>,
    image: Arc<RasterImage>,
    stroke: Option<annotation::StrokePreview>,
    /// Split-plane state for a live move/handle drag (see replay.rs):
    /// `base` composites every committed shape EXCEPT the replay set,
    /// so each drag frame repaints only the dragged shapes.
    moved: Option<MovedReplay>,
    magnifier: Option<annotation::MagnifierPreview>,
}

/// The stable half of a drag- or nudge-in-progress composite. `indices`
/// covers the edited shapes, every Spotlight/Magnifier, and any higher-Z
/// shapes whose padded footprint transitively overlaps the replay set so
/// committed Z-order and Blur/Mosaic filters over dragged ink stay exact.
/// `prev_dirty` records the physical pixel rectangle `(x0, y0, x1, y1)`
/// painted on the previous frame so only that band is restored from `base`
/// instead of cloning the full canvas per step (#32).
struct MovedReplay {
    indices: Vec<usize>,
    base: Vec<u8>,
    prev_dirty: Option<(usize, usize, usize, usize)>,
}

/// Split raster planes for a live body-move drag (#32), mapped
/// into the requesting window's local coordinates. Every `Arc<RasterImage>`
/// shares its allocation across pointer moves to avoid copying the
/// 8–33 MB full-selection canvas per move.
pub struct DragPreviewPlanes {
    pub base: (Bounds<Pixels>, Arc<RasterImage>),
    pub dragged: (Bounds<Pixels>, Arc<RasterImage>),
    pub above: Option<(Bounds<Pixels>, Arc<RasterImage>)>,
}

struct DragOverlayCache {
    selection: Option<Bounds<Pixels>>,
    scale: f32,
    indices: Vec<usize>,
    anchor_ix: usize,
    baked_anchor_origin: Point<Pixels>,
    static_shapes: Vec<(usize, annotation::Shape)>,
    base_bounds: Bounds<Pixels>,
    base_image: Arc<RasterImage>,
    sprite: (Bounds<Pixels>, Arc<RasterImage>),
    above: Option<(Bounds<Pixels>, Arc<RasterImage>)>,
}

struct DisplayPreview {
    selection: Option<Bounds<Pixels>>,
    committed: Vec<annotation::Shape>,
    draft_kind: Option<annotation::ShapeKind>,
    draft_generation: u64,
    bounds: Bounds<Pixels>,
    image: Arc<RasterImage>,
}

struct PendingPreview {
    task: std::thread::JoinHandle<Option<FilterPreview>>,
    output: String,
    geometry_revision: u64,
    selection: Option<Bounds<Pixels>>,
}

impl ScreenshotSession {
    pub fn is_preview_busy(&self) -> bool {
        self.raster.task.is_some()
    }

    pub fn clear_drag_preview_planes(&mut self) {
        self.raster.drag.take();
    }

    /// Zero-reupload GPU split-plane preview for a live body-move drag (#32),
    /// plus seamless holdover while a post-release heavy background composite
    /// drains (`self.raster.task.is_some()`).
    ///
    /// Why this exists alongside `MovedReplay`: even a sub-millisecond CPU
    /// drag-layer blit still paid ~5–8 ms/frame @ 4K in full-canvas `Vec<u8>`
    /// clones + RGBA→BGRA swizzling, and minting a fresh `RasterImage` forced
    /// the old texture atlas to upload ~33 MB over PCIe every pointer move. Keeping
    /// `base`, `sprite`, and optional `above` as stable `Arc<RasterImage>`
    /// buffers reduces per-move work to a `Bounds` origin add (~0 ms, 0 uploads).
    pub fn request_drag_preview_planes(&mut self, output: &str) -> Option<DragPreviewPlanes> {
        use annotation::{Annotations, ShapeKind};
        if !self.uses_raster_preview()
            || self.annotations.editing_text().is_some()
            || self.annotations.draft_shape().is_some()
            || self.handle_drag.is_some()
        {
            self.raster.drag.take();
            return None;
        }
        let selection = self.selection.bounds()?;
        let committed = self.annotations.committed();
        let screen_origin = self.screen_origin(output);

        let project = |cache: &DragOverlayCache| -> Option<DragPreviewPlanes> {
            let anchor_shape = committed.get(cache.anchor_ix)?;
            let raw_delta = anchor_shape.bounds.origin - cache.baked_anchor_origin;
            let snapped_delta = point(
                px((f32::from(raw_delta.x) * cache.scale).round() / cache.scale),
                px((f32::from(raw_delta.y) * cache.scale).round() / cache.scale),
            );
            let mut base_bounds = cache.base_bounds;
            base_bounds.origin -= screen_origin;
            let mut drag_bounds = cache.sprite.0;
            drag_bounds.origin += snapped_delta - screen_origin;
            let above = cache.above.as_ref().map(|&(mut b, ref img)| {
                b.origin -= screen_origin;
                (b, img.clone())
            });
            Some(DragPreviewPlanes {
                base: (base_bounds, cache.base_image.clone()),
                dragged: (drag_bounds, cache.sprite.1.clone()),
                above,
            })
        };

        if !self.is_body_moving() {
            if self.raster.task.is_some()
                && let Some(cache) = self.raster.drag.as_ref()
                && cache.selection == Some(selection)
                && committed.len() == cache.static_shapes.len() + cache.indices.len()
                && cache
                    .static_shapes
                    .iter()
                    .all(|(ix, shape)| committed.get(*ix) == Some(shape))
                && cache.indices.iter().all(|&ix| {
                    committed
                        .get(ix)
                        .is_some_and(|s| s.is_source_over_layerable())
                })
            {
                return project(cache);
            }
            self.raster.drag.take();
            return None;
        }

        let mut indices: Vec<usize> = self
            .moving
            .as_ref()?
            .before
            .iter()
            .map(|(ix, _)| *ix)
            .collect();
        indices.sort_unstable();
        indices.dedup();
        if indices.is_empty()
            || !indices.windows(2).all(|w| w[1] == w[0] + 1)
            || committed
                .iter()
                .any(|s| matches!(s.kind, ShapeKind::Spotlight | ShapeKind::Magnifier))
        {
            self.raster.drag.take();
            return None;
        }
        let first_drag = indices[0];
        let last_drag = *indices.last()?;
        if last_drag >= committed.len()
            || !indices
                .iter()
                .all(|&ix| committed[ix].is_source_over_layerable())
            || !committed[last_drag + 1..]
                .iter()
                .all(|s| s.is_source_over_layerable())
        {
            self.raster.drag.take();
            return None;
        }
        // Restrict to single-output selections so desktop gaps (`alpha == 0`)
        // never need per-frame gap masking against a translated sprite, and skip
        // tiny sub-256×256 crops with trivial strokes where direct CPU replay is
        // already < 0.1 ms (avoiding 2-pass matte setup on micro selections).
        let participating: Vec<_> = self
            .screens
            .iter()
            .filter(|screen| {
                let inter = selection.intersect(&screen.bounds());
                inter.size.width > px(0.) && inter.size.height > px(0.)
            })
            .collect();
        if participating.len() != 1 {
            self.raster.drag.take();
            return None;
        }
        let screen = participating[0];
        let approx_scale = screen.pixel_scale()?;
        let approx_pixels = f32::from(selection.size.width)
            * f32::from(selection.size.height)
            * approx_scale
            * approx_scale;
        let nontrivial_drag = approx_pixels >= 65_536.
            || indices.iter().any(|&ix| {
                let s = &committed[ix];
                s.points.len() >= 32 || matches!(s.kind, ShapeKind::Text | ShapeKind::Number)
            });
        if !nontrivial_drag {
            self.raster.drag.take();
            return None;
        }

        let cache_valid = self.raster.drag.as_ref().is_some_and(|cache| {
            cache.selection == Some(selection)
                && cache.indices == indices
                && committed.len() == cache.static_shapes.len() + cache.indices.len()
                && cache
                    .static_shapes
                    .iter()
                    .all(|(ix, shape)| committed.get(*ix) == Some(shape))
        });

        if !cache_valid {
            let original = self.original_selection(output)?;
            let scale = original.scale;
            let base_bounds = original.bounds;
            let mut base_rgba = original.rgba;
            if first_drag > 0 {
                Annotations::rasterize_shapes(
                    committed[..first_drag].iter(),
                    &mut base_rgba,
                    original.width,
                    original.height,
                    base_bounds.origin,
                    scale,
                );
            }
            let base_image = annotation::render_image::rgba_to_render_image(
                base_rgba,
                original.width,
                original.height,
            );
            let dragged_refs: Vec<_> = indices.iter().map(|&ix| &committed[ix]).collect();
            let baked_sprite = Annotations::bake_source_over_layer(&dragged_refs, scale)?;
            let sprite = (
                baked_sprite.bounds,
                annotation::render_image::rgba_to_render_image(
                    baked_sprite.rgba,
                    baked_sprite.width,
                    baked_sprite.height,
                ),
            );
            let above = if last_drag + 1 < committed.len() {
                let above_refs: Vec<_> = committed[last_drag + 1..].iter().collect();
                let baked_above = Annotations::bake_source_over_layer(&above_refs, scale)?;
                Some((
                    baked_above.bounds,
                    annotation::render_image::rgba_to_render_image(
                        baked_above.rgba,
                        baked_above.width,
                        baked_above.height,
                    ),
                ))
            } else {
                None
            };
            let static_shapes = committed
                .iter()
                .enumerate()
                .filter(|(ix, _)| !indices.contains(ix))
                .map(|(ix, s)| (ix, s.clone()))
                .collect();
            let anchor_ix = first_drag;
            self.raster.drag = Some(DragOverlayCache {
                selection: Some(selection),
                scale,
                indices,
                anchor_ix,
                baked_anchor_origin: committed[anchor_ix].bounds.origin,
                static_shapes,
                base_bounds,
                base_image,
                sprite,
                above,
            });
        }

        project(self.raster.drag.as_ref()?)
    }

    /// Publish edited text and lenses with their current selection geometry.
    /// Other heavy previews use one worker that snapshots the latest state on completion.
    pub fn request_filtered_preview(
        &mut self,
        output: &str,
    ) -> Option<(Bounds<Pixels>, Arc<RasterImage>)> {
        if !self.uses_raster_preview() {
            self.raster.cache.get_mut().take();
            self.raster.display = None;
            return None;
        }
        // Edited geometry and its selection frame must be published together.
        // A cached lens only recomposites its changing suffix on this path.
        if self.annotations.editing_text().is_some()
            || self.annotations.selected_indices().iter().any(|&ix| {
                self.annotations.committed().get(ix).is_some_and(|shape| {
                    matches!(
                        shape.kind,
                        annotation::ShapeKind::Text | annotation::ShapeKind::Magnifier
                    )
                })
            })
        {
            self.raster.display = None;
            return self.filtered_preview(output);
        }
        if self.raster.task.is_none() {
            if self.preview_is_current() {
                self.raster.display = None;
                return self.filtered_preview(output);
            }
            let max_scale = self
                .screens
                .iter()
                .filter_map(super::Screen::pixel_scale)
                .fold(1_f32, f32::max);
            // Freehand drafts no longer bake into the image (they ride
            // as a vector overlay), so a growing stroke must never spawn
            // the worker — nor respawn it on every landing while the
            // gesture continues. Only committed/selection changes and
            // pixel-filter (blur/mosaic) marks re-render off-thread.
            let ink_only = !self.annotations.composite_draft()
                && self
                    .annotations
                    .draft_shape()
                    .is_some_and(|shape| shape.is_freehand())
                && self.raster.cache.borrow().as_ref().is_some_and(|cache| {
                    cache.selection == self.selection.bounds()
                        && cache.committed == self.annotations.committed()
                });
            // A just-finished freehand stroke promotes incrementally on
            // the UI thread (its raster state is warm, so this is O(new
            // segments)); handing the append to the worker would blank
            // the fresh ink until the worker lands.
            let promotable = self.raster.cache.borrow().as_ref().is_some_and(|cache| {
                cache.stroke.is_some()
                    && !self
                        .annotations
                        .committed()
                        .iter()
                        .any(|s| s.kind == annotation::ShapeKind::Magnifier)
                    && self.annotations.draft_shape().is_none()
                    && self.annotations.committed().len() == cache.committed.len() + 1
                    && self.annotations.committed().starts_with(&cache.committed)
                    && self
                        .annotations
                        .committed()
                        .last()
                        .is_some_and(|shape| shape.is_freehand())
            });
            let heavy = self
                .annotations
                .visible()
                .any(|shape| shape.kind == annotation::ShapeKind::Spotlight)
                || self.annotations.committed().iter().any(|shape| {
                    shape.points.len() > 1024
                        || (matches!(
                            shape.kind,
                            annotation::ShapeKind::Blur
                                | annotation::ShapeKind::Mosaic
                                | annotation::ShapeKind::Magnifier
                        ) && f32::from(shape.ink_bounds().size.width)
                            * f32::from(shape.ink_bounds().size.height)
                            * max_scale
                            * max_scale
                            >= 262_144.)
                })
                || self.annotations.raster_draft_shape().is_some_and(|shape| {
                    matches!(
                        shape.kind,
                        annotation::ShapeKind::Blur
                            | annotation::ShapeKind::Mosaic
                            | annotation::ShapeKind::Magnifier
                    ) && f32::from(shape.ink_bounds().size.width)
                        * f32::from(shape.ink_bounds().size.height)
                        * max_scale
                        * max_scale
                        >= 262_144.
                });
            // A live move/handle drag replays synchronously over the
            // split plane (see filtered_preview); spawning the worker
            // per drag frame would queue full re-renders whose results
            // land after the next move already invalidated them.
            let editing = self.editing_shape_indices().is_some();
            if !heavy || ink_only || promotable || editing {
                self.raster.display = None;
                return self.filtered_preview(output);
            }
            let cache = self.raster.cache.get_mut().take();
            self.raster.display = cache.as_ref().map(|cache| DisplayPreview {
                selection: cache.selection,
                committed: cache.committed.clone(),
                draft_kind: cache.draft.as_ref().map(|shape| shape.kind),
                draft_generation: cache.draft_generation,
                bounds: cache.original.bounds,
                image: cache.image.clone(),
            });
            let selection = self.selection.bounds();
            let geometry_revision = self.raster.geometry_revision;
            // Reusing the frozen crop needs no output handles at all. A
            // cache miss snapshots only capture geometry and shared pixels.
            let cache = cache.filter(|cached| cached.selection == selection);
            let source = if cache.is_none() {
                let selected = selection.or_else(|| self.screen_bounds(output))?;
                Some((self.screens.clone(), selected))
            } else {
                None
            };
            let annotations = self.annotations.render_snapshot();
            let output = output.to_owned();
            let task = std::thread::Builder::new()
                .name("shotori-preview".into())
                .spawn(move || {
                    let mut cached = match cache {
                        Some(cached) => cached,
                        None => {
                            let (screens, selected) = source?;
                            FilterPreview::new(
                                selection,
                                crop_pixels(&screens, selected)?,
                                annotations.draft_generation(),
                            )
                        }
                    };
                    cached.render(&annotations, None)?;
                    Some(cached)
                });
            match task {
                Ok(task) => {
                    self.raster.task = Some(PendingPreview {
                        task,
                        output,
                        geometry_revision,
                        selection,
                    })
                }
                Err(error) => {
                    eprintln!("[shotori] cannot start preview worker: {error}");
                    self.raster.display = None;
                    return self.filtered_preview(&output);
                }
            }
        }
        let display = self.raster.display.as_ref()?;
        // A lagging draft may be displayed while it is being extended, but never
        // resurrect a cancelled stroke or undone history while the worker drains.
        let committed = self.annotations.committed();
        let same_history = display.committed == committed;
        // Editing selected objects must not hide every other annotation while
        // the worker replaces the composite. The old full frame remains valid
        // across single or multi-selection move/resize and release, never
        // across deletion or a new draft.
        let selected_edit = display.committed.len() == committed.len()
            && display
                .committed
                .iter()
                .zip(committed)
                .enumerate()
                .all(|(ix, (old, new))| {
                    old == new || (self.annotations.is_selected(ix) && old.kind == new.kind)
                });
        let same_gesture = display.draft_generation == self.annotations.draft_generation();
        let just_finished = same_gesture
            && self.annotations.draft_shape().is_none()
            && committed.len() == display.committed.len() + 1
            && committed.starts_with(&display.committed)
            && (committed.last().map(|shape| shape.kind) == display.draft_kind
                || (display.draft_kind.is_none()
                    && committed
                        .last()
                        .is_some_and(|s| s.kind == annotation::ShapeKind::Magnifier)));
        let valid_draft = display.draft_kind.is_none()
            || (same_gesture
                && display.draft_kind == self.annotations.draft_shape().map(|shape| shape.kind));
        if display.selection != self.selection.bounds()
            || !(just_finished || ((same_history || selected_edit) && valid_draft))
        {
            return None;
        }
        Some((
            self.local_preview_bounds(output, display.bounds),
            display.image.clone(),
        ))
    }

    /// Called by the host on its event loop. Only accept a result for the
    /// geometry that produced it. A stale edit queues one fresh snapshot.
    pub fn poll_preview(&mut self) -> bool {
        if !self
            .raster
            .task
            .as_ref()
            .is_some_and(|p| p.task.is_finished())
        {
            return false;
        }
        self.complete_preview();
        true
    }

    fn complete_preview(&mut self) {
        let Some(PendingPreview {
            task,
            output,
            geometry_revision,
            selection,
        }) = self.raster.task.take()
        else {
            return;
        };
        let cache = match task.join() {
            Ok(value) => value,
            Err(_) => {
                eprintln!("[shotori] raster worker stopped unexpectedly");
                None
            }
        };
        if !self.preview_is_current()
            && self.raster.geometry_revision == geometry_revision
            && self.selection.bounds() == selection
        {
            let Some(cache) = cache else {
                self.raster.display = None;
                return;
            };
            *self.raster.cache.get_mut() = Some(cache);
        }
        if self.preview_is_current() {
            self.raster.display = None;
        } else {
            self.request_filtered_preview(&output);
        }
    }

    #[cfg(test)]
    pub(super) fn drain_preview(&mut self) {
        while self.raster.task.is_some() {
            self.complete_preview();
        }
    }

    fn preview_is_current(&self) -> bool {
        self.raster.cache.borrow().as_ref().is_some_and(|cache| {
            cache.selection == self.selection.bounds()
                && cache.committed == self.annotations.committed()
                && cache.draft.as_ref() == self.annotations.raster_draft_shape()
                && cache.draft_generation == self.annotations.draft_generation()
        })
    }

    fn local_preview_bounds(&self, output: &str, mut bounds: Bounds<Pixels>) -> Bounds<Pixels> {
        bounds.origin -= self.screen_origin(output);
        bounds
    }

    pub fn uses_raster_preview(&self) -> bool {
        use annotation::{GeometryFill, ShapeKind};
        self.annotations.committed().len() >= 64
            || self.annotations.visible().any(|shape| {
                shape.geometry_fill_mode() == GeometryFill::Translucent
                    || matches!(
                        shape.kind,
                        ShapeKind::Pencil
                            | ShapeKind::Highlighter
                            | ShapeKind::Polyline
                            | ShapeKind::Spotlight
                            | ShapeKind::Magnifier
                            | ShapeKind::Mosaic
                            | ShapeKind::Blur
                            | ShapeKind::Text
                    )
            })
    }

    /// The committed indices being edited by a live drag (move or
    /// handle) or keyboard nudge, if any. `filtered_preview` uses this to
    /// repaint only the edited shapes per frame instead of the whole scene.
    fn editing_shape_indices(&self) -> Option<Vec<usize>> {
        let mut set: Vec<usize> = Vec::new();
        if let Some(drag) = &self.moving {
            set.extend(drag.before.iter().map(|(ix, _)| *ix));
        }
        if let Some(drag) = &self.handle_drag {
            set.push(drag.ix);
        }
        if let Some(super::editing::NudgeGesture::Shapes { before }) = &self.nudge {
            set.extend(before.iter().map(|(ix, _)| *ix));
        }
        if set.is_empty() {
            None
        } else {
            set.sort_unstable();
            set.dedup();
            Some(set)
        }
    }

    /// Reuse the exported composite for freehand strokes, pixel filters and text.
    /// Captures are immutable; selection, shapes and display geometry own invalidation.
    pub fn filtered_preview(&self, output: &str) -> Option<(Bounds<Pixels>, Arc<RasterImage>)> {
        let mut cache = self.raster.cache.borrow_mut();
        if !self.uses_raster_preview() {
            *cache = None;
            return None;
        }
        let selection = self.selection.bounds();
        if cache.as_ref().is_none_or(|c| c.selection != selection) {
            let original = self.original_selection(output)?;
            *cache = Some(FilterPreview::new(
                selection,
                original,
                self.annotations.draft_generation(),
            ));
        }
        let cached = cache.as_mut()?;
        let bounds = self.local_preview_bounds(output, cached.original.bounds);
        let image = cached.render(&self.annotations, self.editing_shape_indices())?;
        Some((bounds, image))
    }

    pub(super) fn cached_crop(&self) -> Option<impl FnOnce() -> RasterSelection + Send + use<>> {
        // Export shortcut: the preview cache holds exactly this composite
        // (full-selection crop + committed annotations) whenever the
        // selection and history are unchanged since the last render.
        // Reusing it makes copy/save/pin O(memcpy) instead of a full
        // re-rasterization — decisive for long pencil strokes. The cache
        // only exists while `uses_raster_preview()` is true (it is taken
        // when that flips off), so no extra predicate is needed.
        if let Some(cached) = self.raster.cache.borrow().as_ref()
            && let Some(selection) = self.selection.bounds()
            && cached.selection == Some(selection)
            && cached.draft.is_none()
            && self.annotations.draft_shape().is_none()
            && cached.committed == self.annotations.committed()
            && cached.draft_generation == self.annotations.draft_generation()
        {
            let RasterSelection {
                scale,
                width,
                height,
                bounds,
                ..
            } = cached.original;
            let pixels = cached.pixels.clone();
            return Some(move || RasterSelection {
                scale,
                width,
                height,
                bounds,
                rgba: Arc::unwrap_or_clone(pixels),
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::ScreenshotSession;
    use ::geometry::{Bounds, Pixels, Point, point, px, size};
    use ::platform::capture::Capture;
    use annotation::{Annotations, ShapeKind};
    use std::sync::Arc;

    fn patterned_capture(
        name: &str,
        logical_pos: (i32, i32),
        logical_w: u32,
        logical_h: u32,
        scale: f32,
    ) -> Arc<Capture> {
        let mut cap = Capture::for_test(logical_pos, scale);
        cap.output_name = name.into();
        cap.width = (logical_w as f32 * scale).round() as u32;
        cap.height = (logical_h as f32 * scale).round() as u32;
        let mut rgba = Vec::with_capacity((cap.width * cap.height * 4) as usize);
        for y in 0..cap.height {
            for x in 0..cap.width {
                rgba.extend_from_slice(&[
                    ((x * 13 + y * 7) % 251) as u8,
                    ((x * 5 + y * 19 + 40) % 251) as u8,
                    ((x * 23 + y * 3 + 90) % 251) as u8,
                    255,
                ]);
            }
        }
        cap.rgba = rgba;
        Arc::new(cap)
    }

    /// Reference composite built directly from the unmarked capture and
    /// `Annotations::rasterize_shapes`, bypassing the raster cache completely.
    fn fresh_reference_rgba(session: &ScreenshotSession, output: &str) -> Vec<u8> {
        let unmarked = session.original_selection(output).unwrap();
        let mut rgba = unmarked.rgba;
        Annotations::rasterize_shapes(
            session.annotations.committed().iter(),
            &mut rgba,
            unmarked.width,
            unmarked.height,
            unmarked.bounds.origin,
            unmarked.scale,
        );
        rgba
    }

    #[test]
    fn changing_output_scale_rebuilds_active_drag_planes() {
        let mut session = ScreenshotSession::new(
            vec![patterned_capture("primary", (0, 0), 400, 300, 2.)],
            Vec::new(),
        );
        session.select_all();
        let area = session.selection.bounds().unwrap();
        session.edit_annotations(|a| {
            a.toggle(ShapeKind::Pencil);
            a.set_tool_size(12.);
            a.begin(point(px(25.), px(30.)), area, false);
            a.drag_to(point(px(105.), px(30.)), area, false);
            a.end();
            a.toggle(ShapeKind::Select);
            a.select_index(0);
        });
        session.pointer_down("primary", point(px(65.), px(30.)), false, false);
        session.pointer_move("primary", point(px(85.), px(35.)), false);
        let before = session.request_drag_preview_planes("primary").unwrap();
        assert_eq!(before.base.1.width, 800);
        let same = session.request_drag_preview_planes("primary").unwrap();
        assert!(Arc::ptr_eq(&before.base.1, &same.base.1));
        assert!(session.set_size("primary", size(px(800.), px(600.))));
        let after = session.request_drag_preview_planes("primary").unwrap();
        assert_eq!(after.base.1.width, 400);
        assert_eq!(
            after.base.1.rgba,
            session.original_selection("primary").unwrap().rgba
        );
        assert!(!Arc::ptr_eq(&before.dragged.1, &after.dragged.1));
    }

    #[test]
    fn secondary_output_move_and_handle_drags_return_output_local_bounds() {
        for (secondary_pos, secondary_scale) in [((1920, 0), 2.), ((-720, -100), 1.)] {
            let mut s = ScreenshotSession::new(
                vec![
                    patterned_capture("primary", (0, 0), 300, 200, 1.),
                    patterned_capture("secondary", secondary_pos, 300, 220, secondary_scale),
                ],
                Vec::new(),
            );
            s.begin("secondary", point(px(20.), px(30.)));
            s.end("secondary", point(px(260.), px(190.)));
            let screen_origin = point(px(secondary_pos.0 as f32), px(secondary_pos.1 as f32));
            let area = s.selection.bounds().unwrap();

            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Pencil);
                a.set_color(0);
                a.set_tool_size(8.);
                a.begin(screen_origin + point(px(50.), px(60.)), area, false);
                a.drag_to(screen_origin + point(px(110.), px(60.)), area, false);
                a.end();

                a.toggle(ShapeKind::Rectangle);
                a.set_color(1);
                a.set_tool_size(4.);
                a.begin(screen_origin + point(px(130.), px(70.)), area, false);
                a.drag_to(screen_origin + point(px(210.), px(140.)), area, false);
                a.end();

                a.toggle(ShapeKind::Select);
                a.select_index(0);
            });

            let expected_local = Bounds::new(point(px(20.), px(30.)), size(px(240.), px(160.)));
            let (idle_bounds, _) = s.filtered_preview("secondary").unwrap();
            assert_eq!(idle_bounds, expected_local, "idle {secondary_pos:?}");

            // 1. Live move drag on secondary output: initial frame, idempotent
            // repeat call, subsequent step, and release frame.
            let move_press = point(px(80.), px(60.));
            s.pointer_down("secondary", move_press, false, false);
            s.pointer_move("secondary", move_press + point(px(18.), px(12.)), false);
            assert!(s.moving.is_some());

            let (drag_bounds_1, drag_img_1) = s.filtered_preview("secondary").unwrap();
            assert_eq!(drag_bounds_1, idle_bounds, "move initial {secondary_pos:?}");

            let (repeat_bounds, repeat_img) = s.filtered_preview("secondary").unwrap();
            assert_eq!(repeat_bounds, idle_bounds, "move repeat {secondary_pos:?}");
            assert!(Arc::ptr_eq(&drag_img_1, &repeat_img));

            s.pointer_move("secondary", move_press + point(px(32.), px(24.)), false);
            let (drag_bounds_2, _) = s.filtered_preview("secondary").unwrap();
            assert_eq!(drag_bounds_2, idle_bounds, "move step {secondary_pos:?}");

            s.pointer_up("secondary", move_press + point(px(32.), px(24.)), false);
            assert!(s.moving.is_none());
            let (release_bounds, _) = s.filtered_preview("secondary").unwrap();
            assert_eq!(
                release_bounds, idle_bounds,
                "move release {secondary_pos:?}"
            );

            // 2. Live handle drag on secondary output (bottom-right corner of Rectangle).
            s.edit_annotations(|a| {
                a.select_index(1);
            });
            let br_handle_global = s.annotations.committed()[1].handle_points()[2];
            let br_local = br_handle_global - screen_origin;
            s.pointer_down("secondary", br_local, false, false);
            s.pointer_move("secondary", br_local + point(px(16.), px(14.)), false);
            assert!(s.handle_drag.is_some());

            let (h_bounds_1, h_img_1) = s.filtered_preview("secondary").unwrap();
            assert_eq!(h_bounds_1, idle_bounds, "handle initial {secondary_pos:?}");

            let (h_repeat_bounds, h_repeat_img) = s.filtered_preview("secondary").unwrap();
            assert_eq!(
                h_repeat_bounds, idle_bounds,
                "handle repeat {secondary_pos:?}"
            );
            assert!(Arc::ptr_eq(&h_img_1, &h_repeat_img));

            s.pointer_move("secondary", br_local + point(px(26.), px(22.)), false);
            let (h_bounds_2, _) = s.filtered_preview("secondary").unwrap();
            assert_eq!(h_bounds_2, idle_bounds, "handle step {secondary_pos:?}");

            s.pointer_up("secondary", br_local + point(px(26.), px(22.)), false);
            assert!(s.handle_drag.is_none());
            let (h_release_bounds, _) = s.filtered_preview("secondary").unwrap();
            assert_eq!(
                h_release_bounds, idle_bounds,
                "handle release {secondary_pos:?}"
            );
            assert_eq!(
                s.crop("secondary").unwrap().2,
                fresh_reference_rgba(&s, "secondary")
            );
        }
    }

    #[test]
    fn drag_under_higher_z_ink_and_filters_preserves_z_order_and_export_parity() {
        for filter_kind in [ShapeKind::Blur, ShapeKind::Mosaic] {
            let mut s = ScreenshotSession::new(
                vec![patterned_capture("primary", (0, 0), 340, 180, 1.)],
                Vec::new(),
            );
            s.select_all();
            let area = s.selection.bounds().unwrap();

            s.edit_annotations(|a| {
                // ix = 0: lower-Z thick Pencil stroke starting on the left.
                a.toggle(ShapeKind::Pencil);
                a.set_color(0);
                a.set_tool_size(14.);
                a.begin(point(px(15.), px(70.)), area, false);
                a.drag_to(point(px(45.), px(95.)), area, false);
                a.end();

                // ix = 1: higher-Z thick stroke in the middle.
                if a.tool() != Some(ShapeKind::Pencil) {
                    a.toggle(ShapeKind::Pencil);
                }
                a.set_color(3);
                a.set_tool_size(16.);
                a.begin(point(px(135.), px(60.)), area, false);
                a.drag_to(point(px(165.), px(115.)), area, false);
                a.end();

                // ix = 2: higher-Z Blur/Mosaic overlapping shape 1 on its right.
                a.toggle(filter_kind);
                a.set_tool_size(16.);
                a.begin(point(px(155.), px(55.)), area, false);
                a.drag_to(point(px(215.), px(125.)), area, false);
                a.end();

                // ix = 3: far-away spatially disjoint Pencil stroke.
                a.toggle(ShapeKind::Pencil);
                a.set_color(2);
                a.set_tool_size(8.);
                a.begin(point(px(285.), px(135.)), area, false);
                a.drag_to(point(px(320.), px(165.)), area, false);
                a.end();

                a.toggle(ShapeKind::Select);
                a.select_index(0);
            });

            s.filtered_preview("primary").unwrap();

            let press = point(px(25.), px(80.));
            s.pointer_down("primary", press, false, false);

            // Step 1: small move, still disjoint from 1, 2 and 3.
            s.pointer_move("primary", press + point(px(8.), px(0.)), false);
            assert!(s.moving.is_some());
            s.filtered_preview("primary").unwrap();
            assert_eq!(
                s.raster
                    .cache
                    .borrow()
                    .as_ref()
                    .and_then(|c| c.moved.as_ref().map(|m| m.indices.clone())),
                Some(vec![0]),
                "{filter_kind:?} disjoint step"
            );
            assert_eq!(
                *s.raster.cache.borrow().as_ref().unwrap().pixels,
                fresh_reference_rgba(&s, "primary"),
                "{filter_kind:?} disjoint pixels"
            );

            // Step 2 (dx=50): overlaps shape 1 only, pulling shape 2 in transitively (0 -> 1 -> 2).
            // Steps 3 & 4 (dx=135, 143): directly underneath both shape 1's ink and shape 2's
            // filter box while staying disjoint from shape 3.
            for dx in [50., 135., 143.] {
                s.pointer_move("primary", press + point(px(dx), px(4.)), false);
                s.filtered_preview("primary").unwrap();
                let indices = s
                    .raster
                    .cache
                    .borrow()
                    .as_ref()
                    .and_then(|c| c.moved.as_ref().map(|m| m.indices.clone()))
                    .unwrap();
                assert_eq!(
                    indices,
                    vec![0, 1, 2],
                    "{filter_kind:?} at dx={dx}: must include overlapping 1,2 and exclude disjoint 3"
                );
                let expected = fresh_reference_rgba(&s, "primary");
                assert_eq!(
                    *s.raster.cache.borrow().as_ref().unwrap().pixels,
                    expected,
                    "{filter_kind:?} mid-drag cached.pixels mismatch at dx={dx}"
                );
                assert_eq!(
                    s.crop("primary").unwrap().2,
                    expected,
                    "{filter_kind:?} mid-drag crop() mismatch at dx={dx}"
                );
            }

            // Release while shape 0 remains underneath shapes 1 and 2:
            // cached.moved.take() retains cached.pixels, which crop() and
            // crop_for_pin() export directly via the cache shortcut.
            s.pointer_up("primary", press + point(px(143.), px(4.)), false);
            assert!(s.moving.is_none());
            s.filtered_preview("primary").unwrap();
            assert!(s.raster.cache.borrow().as_ref().unwrap().moved.is_none());
            let expected = fresh_reference_rgba(&s, "primary");
            assert_eq!(
                s.crop("primary").unwrap().2,
                expected,
                "{filter_kind:?} post-release crop() Z-order/filter corruption"
            );
            assert_eq!(
                s.crop_for_pin("primary").unwrap().rgba,
                expected,
                "{filter_kind:?} post-release crop_for_pin() Z-order/filter corruption"
            );
        }
    }

    #[test]
    fn dirty_rect_multi_step_drag_reuses_buffer_and_leaves_no_ghost_pixels() {
        for scale in [1., 1.5] {
            let mut s = ScreenshotSession::new(
                vec![patterned_capture("primary", (0, 0), 320, 220, scale)],
                Vec::new(),
            );
            s.select_all();
            let area = s.selection.bounds().unwrap();

            s.edit_annotations(|a| {
                // Stationary lower-Z stroke baked into MovedReplay::base.
                a.toggle(ShapeKind::Pencil);
                a.set_color(1);
                a.set_tool_size(10.);
                a.begin(point(px(20.), px(180.)), area, false);
                a.drag_to(point(px(290.), px(180.)), area, false);
                a.end();

                // Dragged Pencil stroke.
                if a.tool() != Some(ShapeKind::Pencil) {
                    a.toggle(ShapeKind::Pencil);
                }
                a.set_color(0);
                a.set_tool_size(12.);
                a.begin(point(px(25.), px(30.)), area, false);
                a.drag_to(point(px(55.), px(50.)), area, false);
                a.end();

                a.toggle(ShapeKind::Select);
                a.select_index(1);
            });

            s.filtered_preview("primary").unwrap();

            let before = fresh_reference_rgba(&s, "primary");
            let export = s.crop_job("primary", true);
            assert_eq!(
                std::sync::Arc::strong_count(&s.raster.cache.borrow().as_ref().unwrap().pixels),
                2
            );

            let press = point(px(40.), px(40.));
            s.pointer_down("primary", press, false, false);

            // Initial drag frame builds MovedReplay; capture the pixel Vec's
            // heap pointer so subsequent dirty-rect frames prove zero reallocation.
            s.pointer_move("primary", press + point(px(10.), px(0.)), false);
            s.filtered_preview("primary").unwrap();
            assert_eq!(export().unwrap().rgba, before);
            let initial_ptr = s.raster.cache.borrow().as_ref().unwrap().pixels.as_ptr();
            assert_eq!(
                *s.raster.cache.borrow().as_ref().unwrap().pixels,
                fresh_reference_rgba(&s, "primary")
            );

            // Six non-overlapping jump positions across the canvas (including
            // crossing over the lower-Z stroke at y=180 and leaving it again).
            let deltas: [Point<Pixels>; 6] = [
                point(px(75.), px(5.)),
                point(px(150.), px(10.)),
                point(px(225.), px(45.)),
                point(px(190.), px(135.)),
                point(px(105.), px(140.)),
                point(px(25.), px(95.)),
            ];
            for (step, delta) in deltas.into_iter().enumerate() {
                s.pointer_move("primary", press + delta, false);
                s.filtered_preview("primary").unwrap();
                let ptr = s.raster.cache.borrow().as_ref().unwrap().pixels.as_ptr();
                assert_eq!(
                    ptr, initial_ptr,
                    "scale={scale} step={step}: cached.pixels reallocated during drag"
                );
                assert_eq!(
                    *s.raster.cache.borrow().as_ref().unwrap().pixels,
                    fresh_reference_rgba(&s, "primary"),
                    "scale={scale} step={step}: ghost pixels left behind"
                );
            }

            s.pointer_up("primary", press + deltas[5], false);
            s.filtered_preview("primary").unwrap();
            assert_eq!(
                s.crop("primary").unwrap().2,
                fresh_reference_rgba(&s, "primary")
            );
        }
    }

    #[test]
    fn multi_selection_edit_keeps_display_preview_while_worker_drains() {
        let cap = patterned_capture("secondary", (1920, 0), 600, 600, 1.);
        let mut session = ScreenshotSession::new(vec![cap], Vec::new());
        let screen_origin = point(px(1920.), px(0.));

        {
            let s = &mut session;
            s.select_all();
            let area = s.selection.bounds().unwrap();
            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Pencil);
                a.set_color(0);
                a.begin(screen_origin + point(px(40.), px(40.)), area, false);
                a.drag_to(screen_origin + point(px(90.), px(60.)), area, false);
                a.end();

                if a.tool() != Some(ShapeKind::Pencil) {
                    a.toggle(ShapeKind::Pencil);
                }
                a.set_color(1);
                a.begin(screen_origin + point(px(120.), px(40.)), area, false);
                a.drag_to(screen_origin + point(px(170.), px(60.)), area, false);
                a.end();

                // Large Blur (>= 512x512 px) so non-drag edits spawn the worker.
                a.toggle(ShapeKind::Blur);
                a.begin(screen_origin + point(px(20.), px(80.)), area, false);
                a.drag_to(screen_origin + point(px(560.), px(595.)), area, false);
                a.end();
            });
            let (idle_bounds, _) = s.filtered_preview("secondary").unwrap();
            assert_eq!(
                idle_bounds,
                Bounds::new(point(px(0.), px(0.)), size(px(600.), px(600.)))
            );

            // Trigger a background worker render on the heavy Blur while keep-history len == 3.
            s.edit_annotations(|a| {
                a.select_index(2);
                a.apply_size(24.);
                a.end_size_drag();
            });
            assert!(s.request_filtered_preview("secondary").is_some());
            assert!(s.is_preview_busy());

            // Select BOTH Pencil strokes (multi-selection: [0, 1, 2]) and move
            // them while the worker is still in flight.
            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Select);
                a.select_indices([0, 1, 2]);
            });
            let press = point(px(60.), px(50.));
            s.pointer_down("secondary", press, false, false);
            s.pointer_move("secondary", press + point(px(15.), px(10.)), false);
            s.pointer_up("secondary", press + point(px(15.), px(10.)), false);
            assert!(s.is_preview_busy());

            let fallback = s.request_filtered_preview("secondary");
            assert!(
                fallback.is_some(),
                "multi-selection edit blanked DisplayPreview while worker drained"
            );
            assert_eq!(fallback.unwrap().0, idle_bounds);
        };
        session.drain_preview();
        {
            let s = &mut session;
            assert!(!s.is_preview_busy());
            let (bounds, _) = s.request_filtered_preview("secondary").unwrap();
            assert_eq!(
                bounds,
                Bounds::new(point(px(0.), px(0.)), size(px(600.), px(600.)))
            );
            assert_eq!(
                s.crop("secondary").unwrap().2,
                fresh_reference_rgba(s, "secondary")
            );
        };
    }

    #[test]
    fn arrow_key_nudge_uses_split_plane_dirty_rect_and_dynamic_replay_without_ghosts() {
        let mut s = ScreenshotSession::new(
            vec![patterned_capture("primary", (0, 0), 320, 200, 1.)],
            Vec::new(),
        );
        s.select_all();
        let area = s.selection.bounds().unwrap();

        s.edit_annotations(|a| {
            // ix = 0: lower-Z Pencil stroke to be nudged via keyboard.
            a.toggle(ShapeKind::Pencil);
            a.set_color(0);
            a.set_tool_size(12.);
            a.begin(point(px(20.), px(60.)), area, false);
            a.drag_to(point(px(50.), px(80.)), area, false);
            a.end();

            // ix = 1: higher-Z Pencil stroke in the middle (entered and exited during nudge).
            if a.tool() != Some(ShapeKind::Pencil) {
                a.toggle(ShapeKind::Pencil);
            }
            a.set_color(2);
            a.set_tool_size(14.);
            a.begin(point(px(110.), px(50.)), area, false);
            a.drag_to(point(px(130.), px(100.)), area, false);
            a.end();

            // ix = 2: stationary far-right stroke that stays in MovedReplay::base.
            if a.tool() != Some(ShapeKind::Pencil) {
                a.toggle(ShapeKind::Pencil);
            }
            a.set_color(1);
            a.set_tool_size(8.);
            a.begin(point(px(260.), px(140.)), area, false);
            a.drag_to(point(px(300.), px(170.)), area, false);
            a.end();

            a.toggle(ShapeKind::Select);
            a.select_index(0);
        });

        s.filtered_preview("primary").unwrap();

        // First nudge step initializes MovedReplay with only shape 0 in replay.
        assert!(s.nudge(point(px(10.), px(0.))));
        s.filtered_preview("primary").unwrap();
        let initial_ptr = s.raster.cache.borrow().as_ref().unwrap().pixels.as_ptr();
        assert_eq!(
            s.raster
                .cache
                .borrow()
                .as_ref()
                .and_then(|c| c.moved.as_ref().map(|m| m.indices.clone())),
            Some(vec![0])
        );
        assert_eq!(
            *s.raster.cache.borrow().as_ref().unwrap().pixels,
            fresh_reference_rgba(&s, "primary")
        );

        // Nudge into overlap with higher-Z shape 1 (replay transitions [0] -> [0, 1]),
        // then past shape 1 so it leaves overlap again (replay transitions [0, 1] -> [0]).
        for (step, dx) in [35., 35., 45., 45.].into_iter().enumerate() {
            assert!(s.nudge(point(px(dx), px(0.))));
            s.filtered_preview("primary").unwrap();
            let ptr = s.raster.cache.borrow().as_ref().unwrap().pixels.as_ptr();
            assert_eq!(
                ptr, initial_ptr,
                "step={step}: cached.pixels reallocated during keyboard nudge"
            );
            assert_eq!(
                *s.raster.cache.borrow().as_ref().unwrap().pixels,
                fresh_reference_rgba(&s, "primary"),
                "step={step}: pixel mismatch or ghost trail during keyboard nudge"
            );
        }
        assert_eq!(
            s.raster
                .cache
                .borrow()
                .as_ref()
                .and_then(|c| c.moved.as_ref().map(|m| m.indices.clone())),
            Some(vec![0]),
            "replay must shrink back to [0] after leaving overlap with shape 1"
        );

        // Finishing the nudge drops MovedReplay in O(1) while retaining the buffer.
        s.finish_nudge();
        s.filtered_preview("primary").unwrap();
        assert!(s.raster.cache.borrow().as_ref().unwrap().moved.is_none());
        assert_eq!(
            s.raster.cache.borrow().as_ref().unwrap().pixels.as_ptr(),
            initial_ptr
        );
        assert_eq!(
            s.crop("primary").unwrap().2,
            fresh_reference_rgba(&s, "primary")
        );
    }

    #[test]
    fn live_freehand_draft_with_committed_spotlight_or_magnifier_reuses_committed_pixels() {
        for lens_kind in [ShapeKind::Spotlight, ShapeKind::Magnifier] {
            let mut s = ScreenshotSession::new(
                vec![patterned_capture("primary", (0, 0), 260, 180, 1.)],
                Vec::new(),
            );
            s.select_all();
            let area = s.selection.bounds().unwrap();

            s.edit_annotations(|a| {
                a.toggle(lens_kind);
                a.begin(point(px(30.), px(30.)), area, false);
                a.drag_to(point(px(120.), px(110.)), area, false);
                a.end();
                a.finish_interaction();
            });
            s.filtered_preview("primary").unwrap();
            let committed_snapshot = s.raster.cache.borrow().as_ref().unwrap().pixels.to_vec();
            let pixels_ptr = s.raster.cache.borrow().as_ref().unwrap().pixels.as_ptr();
            let committed_vec_ptr = s.raster.cache.borrow().as_ref().unwrap().committed.as_ptr();

            // Begin a live freehand Pencil stroke and move across several points.
            s.edit_annotations(|a| {
                a.toggle(ShapeKind::Pencil);
                a.begin(point(px(140.), px(40.)), area, false);
            });
            for x in [155., 175., 195., 215.] {
                s.edit_annotations(|a| {
                    a.drag_to(point(px(x), px(75.)), area, false);
                });
                s.filtered_preview("primary").unwrap();
                let cache = s.raster.cache.borrow();
                let cached = cache.as_ref().unwrap();
                assert_eq!(
                    cached.pixels.as_ptr(),
                    pixels_ptr,
                    "{lens_kind:?}: cached.pixels reallocated during freehand draft"
                );
                assert_eq!(
                    cached.committed.as_ptr(),
                    committed_vec_ptr,
                    "{lens_kind:?}: cached.committed reallocated during freehand draft where history_changed is false"
                );
                assert_eq!(*cached.pixels, committed_snapshot);
            }

            s.edit_annotations(|a| a.end());
            s.filtered_preview("primary").unwrap();
            assert_eq!(
                s.crop("primary").unwrap().2,
                fresh_reference_rgba(&s, "primary"),
                "{lens_kind:?}: post-stroke export mismatch"
            );
        }
    }
}
