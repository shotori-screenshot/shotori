//! Reuse the stable pixels below an edit and repaint affected higher layers.

use super::{FilterPreview, MovedReplay, RasterSelection};
use ::geometry::*;
use annotation::render_image::RasterImage;
use std::sync::Arc;

/// Conservative logical bounding box enclosing every pixel a shape can
/// paint or filter, including antialiased stroke/badge fringes, rotated
/// corners, magnifier destination rects, blur kernels, and mosaic tile
/// edges. Used both to detect higher-Z shapes whose ink overlaps the drag
/// replay plane and to bound the dirty rectangle restored from
/// `MovedReplay::base` on the next frame.
fn padded_shape_bounds(shape: &annotation::Shape) -> Bounds<Pixels> {
    let ink = shape.ink_bounds();
    let pad = px(shape.size().max(4.) + 4.);
    Bounds::new(
        point(ink.origin.x - pad, ink.origin.y - pad),
        size(ink.size.width + pad * 2., ink.size.height + pad * 2.),
    )
}

fn bounds_overlap(a: &Bounds<Pixels>, b: &Bounds<Pixels>) -> bool {
    a.left() <= b.right() && a.right() >= b.left() && a.top() <= b.bottom() && a.bottom() >= b.top()
}

impl FilterPreview {
    /// The synchronous drag path and the background worker share the
    /// same replay rules. Only the former can have an active gesture.
    pub(super) fn render(
        &mut self,
        annotations: &annotation::Annotations,
        editing: Option<Vec<usize>>,
    ) -> Option<Arc<RasterImage>> {
        use annotation::ShapeKind;
        let committed = annotations.committed();
        let draft = annotations.raster_draft_shape();
        // Live move/handle drag: replaying the whole scene per pointer
        // move (full-frame base copy + every committed shape
        // re-rasterized) cost ~20 ms/frame at 1080p and ~65 ms with a
        // magnifier on screen — the dragged shape visibly trailed the
        // pointer. Instead, composite the scene WITHOUT the replay set
        // once (split plane), then repaint only the replay set over that
        // stable base each frame.
        if let Some(editing) = editing {
            let single_lens = matches!(editing.as_slice(), [ix] if committed.get(*ix).is_some_and(|s| s.kind == ShapeKind::Magnifier));
            if single_lens {
                // Single-lens drags route through MagnifierPreview instead of
                // MovedReplay so annotations=false never samples un-dragged marks
                // and later marks keep their display order over the lens.
                self.moved = None;
            } else if let Some(image) =
                self.update_moved_replay(&editing, committed, annotations.draft_generation())
            {
                return Some(image);
            }
        } else if self.moved.take().is_some() && draft.is_none() && self.committed == committed {
            // A drag or keyboard nudge just ended: the split composite already
            // equals the full replay (base + replay shapes at their final
            // positions), so keep the frame and just drop the split state.
            self.draft = None;
            self.draft_generation = annotations.draft_generation();
            return Some(self.image.clone());
        }
        if self.committed != committed
            || self.draft.as_ref() != draft
            || self.draft_generation != annotations.draft_generation()
        {
            if self.draft_generation != annotations.draft_generation() {
                self.stroke = None;
            }
            let history_changed = self.committed != committed;
            let has_lens = committed.iter().any(|s| s.kind == ShapeKind::Magnifier);
            let image_was_committed = self.draft.as_ref().is_none_or(|shape| {
                shape.is_freehand() && !shape.needs_composited_ink() && !has_lens
            });
            if history_changed {
                if has_lens {
                    self.update_lens_history(committed, annotations.selected_index())?;
                } else {
                    self.update_standard_history(committed);
                }
                self.stroke = None;
                self.committed.clear();
                self.committed.extend_from_slice(committed);
            }
            self.update_draft_image(
                committed,
                draft,
                annotations.composite_draft(),
                history_changed,
                image_was_committed,
            );
            self.draft = draft.cloned();
            self.draft_generation = annotations.draft_generation();
        }
        Some(self.image.clone())
    }

    pub(super) fn new(
        selection: Option<Bounds<Pixels>>,
        original: RasterSelection,
        draft_generation: u64,
    ) -> Self {
        let pixels = original.rgba.clone();
        let image = annotation::render_image::render_image_from_rgba_slice(
            &pixels,
            original.width,
            original.height,
        );
        Self {
            selection,
            committed: Vec::new(),
            draft: None,
            draft_generation,
            original,
            pixels: Arc::new(pixels),
            image,
            stroke: None,
            moved: None,
            magnifier: None,
        }
    }

    /// Composite a non-lens drag or nudge over a cached split plane of un-dragged shapes.
    /// Returns `None` if an un-dragged mark would pollute an `annotations: false` lens.
    fn update_moved_replay(
        &mut self,
        editing: &[usize],
        committed: &[annotation::Shape],
        draft_generation: u64,
    ) -> Option<Arc<RasterImage>> {
        use annotation::ShapeKind;
        // Single forward Z-order pass: include the edited shapes,
        // Spotlight/Magnifier passes, and every higher-Z shape whose padded
        // footprint overlaps any shape already in `replay` (including
        // transitive overlaps `0 -> 1 -> 2`). Keeping `replay` in ascending
        // `ix` order preserves committed Z-order and re-runs higher-Z
        // Blur/Mosaic filters over dragged ink, while spatially disjoint
        // higher-Z strokes remain baked in `MovedReplay::base`. A Spotlight
        // dims the unmarked capture before `committed[0]`, so when one is
        // present every shape rides with `replay`.
        let has_spotlight = committed.iter().any(|s| s.kind == ShapeKind::Spotlight);
        let mut replay: Vec<usize> = Vec::new();
        let mut replay_bounds: Vec<Bounds<Pixels>> = Vec::new();
        for (ix, shape) in committed.iter().enumerate() {
            let shape_bounds = padded_shape_bounds(shape);
            let include = has_spotlight
                || editing.binary_search(&ix).is_ok()
                || shape.kind == ShapeKind::Magnifier
                || replay_bounds
                    .iter()
                    .any(|b| bounds_overlap(b, &shape_bounds));
            if include {
                replay.push(ix);
                replay_bounds.push(shape_bounds);
            }
        }
        if replay.len() < committed.len()
            && committed
                .iter()
                .any(|s| s.kind == ShapeKind::Magnifier && !s.lens_samples_annotations())
        {
            self.moved = None;
            return None;
        }
        let base_stale = self.moved.as_ref().is_some_and(|_| {
            self.committed.len() != committed.len()
                || committed
                    .iter()
                    .zip(&self.committed)
                    .enumerate()
                    .any(|(ix, (now, prev))| replay.binary_search(&ix).is_err() && now != prev)
        });
        // Idempotence: the renderer may call this twice for one frame
        // (element paint + the next frame before the move lands). Each call
        // would otherwise mint a fresh image that never reaches the atlas —
        // only a NEW committed state rebuilds.
        if !base_stale
            && self
                .moved
                .as_ref()
                .is_some_and(|m| m.indices.as_slice() == replay.as_slice())
            && self.committed == committed
        {
            return Some(self.image.clone());
        }
        let dims = (self.original.width, self.original.height);
        let origin = self.original.bounds.origin;
        let scale = self.original.scale;
        let rebuilt_base = base_stale
            || self
                .moved
                .as_ref()
                .is_none_or(|m| m.indices.as_slice() != replay.as_slice());
        let prior_dirty = self.moved.as_ref().and_then(|m| m.prev_dirty);
        if rebuilt_base {
            let mut base = self
                .moved
                .take()
                .map(|m| m.base)
                .unwrap_or_else(|| Vec::with_capacity(self.original.rgba.len()));
            base.clone_from(&self.original.rgba);
            annotation::Annotations::rasterize_shapes(
                committed
                    .iter()
                    .enumerate()
                    .filter(|(ix, _)| replay.binary_search(ix).is_err())
                    .map(|(_, shape)| shape),
                &mut base,
                dims.0,
                dims.1,
                origin,
                scale,
            );
            self.moved = Some(MovedReplay {
                base,
                indices: replay.clone(),
                prev_dirty: prior_dirty,
            });
        }
        let curr_dirty = replay_dirty_rect(committed, &replay, dims, origin, scale);
        let has_full_canvas_effect = replay.iter().any(|&ix| {
            matches!(
                committed[ix].kind,
                ShapeKind::Spotlight | ShapeKind::Magnifier
            )
        });
        let moved = self.moved.as_mut()?;
        let pixels = Arc::make_mut(&mut self.pixels);
        if !base_stale
            && !has_full_canvas_effect
            && self.committed.len() == committed.len()
            && pixels.len() == moved.base.len()
            && let Some(old_dirty) = moved.prev_dirty
        {
            // Restore only the physical pixel bounding box dirtied by the
            // previous frame's replay set (and any newly joined replay shapes
            // when the split base rebuilt) instead of cloning the full capture
            // buffer per step (#32).
            let dirty = if rebuilt_base {
                union_dirty_rects(old_dirty, curr_dirty)
            } else {
                old_dirty
            };
            restore_rgba_rect(pixels, &moved.base, dims.0 as usize, dirty);
        } else {
            pixels.clone_from(&moved.base);
        }
        annotation::Annotations::rasterize_shapes(
            replay.iter().map(|&ix| &committed[ix]),
            pixels,
            dims.0,
            dims.1,
            origin,
            scale,
        );
        moved.prev_dirty = Some(curr_dirty);
        self.image =
            annotation::render_image::render_image_from_rgba_slice(&self.pixels, dims.0, dims.1);
        self.committed.clear();
        self.committed.extend_from_slice(committed);
        self.draft = None;
        self.draft_generation = draft_generation;
        self.stroke = None;
        self.magnifier = None;
        Some(self.image.clone())
    }

    fn update_lens_history(
        &mut self,
        committed: &[annotation::Shape],
        preferred_index: Option<usize>,
    ) -> Option<()> {
        use annotation::ShapeKind;
        if self
            .magnifier
            .as_ref()
            .is_none_or(|preview| !preview.matches(committed))
        {
            let index = preferred_index
                .filter(|&index| committed[index].kind == ShapeKind::Magnifier)
                .or_else(|| {
                    committed
                        .iter()
                        .rposition(|s| s.kind == ShapeKind::Magnifier)
                })?;
            self.magnifier = Some(annotation::MagnifierPreview::new(
                committed,
                index,
                &self.original.rgba,
                (self.original.width, self.original.height),
                self.original.bounds.origin,
                self.original.scale,
            ));
        }
        self.magnifier.as_ref()?.render(
            committed,
            &self.original.rgba,
            Arc::make_mut(&mut self.pixels),
        );
        Some(())
    }

    fn update_standard_history(&mut self, committed: &[annotation::Shape]) {
        use annotation::ShapeKind;
        self.magnifier = None;
        let appended_one =
            committed.len() == self.committed.len() + 1 && committed.starts_with(&self.committed);
        let suffix = if appended_one {
            self.stroke.as_mut().zip(committed.last())
        } else {
            None
        }
        .filter(|(_, shape)| shape.is_freehand());
        if let Some((stroke, last)) = suffix {
            self.pixels = Arc::new(
                stroke
                    .render(
                        last,
                        &self.pixels,
                        (self.original.width, self.original.height),
                        self.original.bounds.origin,
                        self.original.scale,
                    )
                    .to_vec(),
            );
            return;
        }
        // Spotlight masks need the entire union without repeated dimming.
        if committed.iter().any(|s| s.kind == ShapeKind::Spotlight)
            || !committed.starts_with(&self.committed)
        {
            Arc::make_mut(&mut self.pixels).clone_from(&self.original.rgba);
            self.committed.clear();
        }
        annotation::Annotations::rasterize_shapes(
            committed[self.committed.len()..].iter(),
            Arc::make_mut(&mut self.pixels).as_mut_slice(),
            self.original.width,
            self.original.height,
            self.original.bounds.origin,
            self.original.scale,
        );
    }

    fn update_draft_image(
        &mut self,
        committed: &[annotation::Shape],
        draft: Option<&annotation::Shape>,
        composite_draft: bool,
        history_changed: bool,
        image_was_committed: bool,
    ) {
        use annotation::ShapeKind;
        if let Some(shape) = draft.filter(|s| s.is_freehand() && !composite_draft) {
            // Live freehand stroke: advance the incremental raster so release
            // promotion stays O(new segments), while the stroke paints as a
            // vector overlay. Refresh `image` only when switching from vector-only
            // marks or a previous raster draft so committed marks stay visible.
            self.stroke.get_or_insert_with(Default::default).render(
                shape,
                &self.pixels,
                (self.original.width, self.original.height),
                self.original.bounds.origin,
                self.original.scale,
            );
            if history_changed || !image_was_committed {
                self.image = annotation::render_image::render_image_from_rgba_slice(
                    &self.pixels,
                    self.original.width,
                    self.original.height,
                );
            }
            return;
        }
        self.stroke = None;
        let mut pixels = (*self.pixels).clone();
        let has_lens = committed.iter().any(|s| s.kind == ShapeKind::Magnifier);
        if draft.is_some_and(|s| matches!(s.kind, ShapeKind::Magnifier | ShapeKind::Spotlight))
            || (draft.is_some() && has_lens)
        {
            pixels.clone_from(&self.original.rgba);
            annotation::Annotations::rasterize_shapes(
                committed.iter().chain(draft),
                &mut pixels,
                self.original.width,
                self.original.height,
                self.original.bounds.origin,
                self.original.scale,
            );
        } else {
            annotation::Annotations::rasterize_shapes(
                draft.into_iter(),
                &mut pixels,
                self.original.width,
                self.original.height,
                self.original.bounds.origin,
                self.original.scale,
            );
        }
        self.image = annotation::render_image::rgba_to_render_image(
            pixels,
            self.original.width,
            self.original.height,
        );
    }
}

fn restore_rgba_rect(
    dst: &mut [u8],
    src: &[u8],
    stride_px: usize,
    (x0, y0, x1, y1): (usize, usize, usize, usize),
) {
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    if x0 == 0 && x1 == stride_px {
        let start = y0 * stride_px * 4;
        let end = y1 * stride_px * 4;
        dst[start..end].copy_from_slice(&src[start..end]);
        return;
    }
    for row in y0..y1 {
        let start = (row * stride_px + x0) * 4;
        let end = (row * stride_px + x1) * 4;
        dst[start..end].copy_from_slice(&src[start..end]);
    }
}

fn union_dirty_rects(
    a: (usize, usize, usize, usize),
    b: (usize, usize, usize, usize),
) -> (usize, usize, usize, usize) {
    if a.0 >= a.2 || a.1 >= a.3 {
        return b;
    }
    if b.0 >= b.2 || b.1 >= b.3 {
        return a;
    }
    (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3))
}

fn replay_dirty_rect(
    committed: &[annotation::Shape],
    replay: &[usize],
    dims: (u32, u32),
    origin: Point<Pixels>,
    scale: f32,
) -> (usize, usize, usize, usize) {
    use annotation::ShapeKind;
    let (w, h) = (dims.0 as usize, dims.1 as usize);
    if replay.iter().any(|&ix| {
        committed
            .get(ix)
            .is_some_and(|s| s.kind == ShapeKind::Spotlight)
    }) {
        return (0, 0, w, h);
    }
    let Some(union) = replay
        .iter()
        .filter_map(|&ix| committed.get(ix).map(padded_shape_bounds))
        .reduce(|a, b| a.union(&b))
    else {
        return (0, 0, 0, 0);
    };
    let x0 =
        ((f32::from(union.left() - origin.x) * scale).floor() - 2.).clamp(0., w as f32) as usize;
    let y0 =
        ((f32::from(union.top() - origin.y) * scale).floor() - 2.).clamp(0., h as f32) as usize;
    let x1 =
        ((f32::from(union.right() - origin.x) * scale).ceil() + 2.).clamp(0., w as f32) as usize;
    let y1 =
        ((f32::from(union.bottom() - origin.y) * scale).ceil() + 2.).clamp(0., h as f32) as usize;
    (x0, y0, x1, y1)
}
