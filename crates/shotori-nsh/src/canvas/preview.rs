//! Keep the capture immutable. NSH replays paths in logical coordinates,
//! with separate lifetimes for sampled pixels, committed ink and the draft.
use crate::editing::Paint;
use annotation::{Annotations, GeometryFill, LineStyle, Shape, ShapeKind};
use geometry::{Bounds as Rect, Pixels, Point as Pt};
use model::session::ScreenshotSession;
use nsh_core::{
    canvas::{FillRule, LineCap, LineJoin, Num::Const, Path, PathOp},
    element::ImageSrc,
    geometry::{DevicePixels, Size},
    prelude::*,
};
use std::sync::Arc;

type Area = Rect<Pixels>;

#[derive(Clone)]
struct Fill {
    color: u32,
    path: Path,
    rule: FillRule,
}

impl Fill {
    fn polygons(color: u32, polygons: Vec<Vec<Pt<Pixels>>>) -> Self {
        let mut ops = Vec::new();
        for mut polygon in polygons {
            if polygon.len() < 3 {
                continue;
            }
            // The raster engine unions coverage before blending. Normalize
            // winding so reversed segments cannot punch holes in the same coat.
            let twice_area: f64 = polygon
                .iter()
                .zip(polygon.iter().cycle().skip(1))
                .map(|(a, b)| {
                    f64::from(f32::from(a.x)) * f64::from(f32::from(b.y))
                        - f64::from(f32::from(a.y)) * f64::from(f32::from(b.x))
                })
                .sum();
            if twice_area < 0. {
                polygon.reverse();
            }
            ops.push(PathOp::MoveTo(
                Const(polygon[0].x.into()),
                Const(polygon[0].y.into()),
            ));
            ops.extend(
                polygon[1..]
                    .iter()
                    .map(|p| PathOp::LineTo(Const(p.x.into()), Const(p.y.into()))),
            );
            ops.push(PathOp::Close);
        }
        Self {
            color,
            path: ops.into(),
            rule: FillRule::NonZero,
        }
    }
}

fn ink(shape: &Shape) -> Vec<Fill> {
    let color = shape.color;
    let b = shape.bounds;
    if !shape.has_custom_geometry() && shape.kind == ShapeKind::Ellipse {
        let (x, y) = (f32::from(b.center().x), f32::from(b.center().y));
        let mut ops = Vec::new();
        for inset in [0., shape.size()] {
            let rx = f32::from(b.size.width) * 0.5 - inset;
            let ry = f32::from(b.size.height) * 0.5 - inset;
            if rx <= 0. || ry <= 0. {
                break;
            }
            ops.push(PathOp::MoveTo(Const(x + rx), Const(y)));
            ops.push(PathOp::Ellipse {
                geometry: [x, y, rx, ry, 0.].map(Const),
                start: Const(0.),
                end: Const(std::f32::consts::TAU),
                ccw: false,
            });
            ops.push(PathOp::Close);
        }
        return vec![Fill {
            color,
            path: ops.into(),
            rule: FillRule::EvenOdd,
        }];
    }
    let tint = |opacity: u32| (color & !255) | (((color & 255) * opacity + 127) / 255);
    let mut fills = Vec::new();
    if shape.geometry_fill_mode() == GeometryFill::Translucent {
        fills.push(Fill::polygons(tint(52), shape.wash_polygons()));
    }
    let color = if shape.kind == ShapeKind::Highlighter {
        tint(96)
    } else {
        color
    };
    fills.push(Fill::polygons(color, shape.ink_polygons()));
    fills
}

#[derive(Clone)]
enum Content {
    Rectangle {
        width: f32,
        color: u32,
    },
    Ink(Vec<Fill>),
    Stroke {
        color: u32,
        width: f32,
        path: Path,
    },
    Pixels {
        source: ImageSrc,
        #[cfg(test)]
        rgba: Arc<Vec<u8>>,
    },
}

struct Layer {
    bounds: Area,
    content: Content,
}

impl Layer {
    fn pixels(bounds: Area, width: u32, height: u32, rgba: Vec<u8>) -> Arc<Self> {
        // Each rgba() call allocates a fresh NSH image key. Recreating it
        // on every motion can drop the image before its load completes.
        Self::shared_pixels(bounds, width, height, Arc::new(rgba))
    }

    fn shared_pixels(bounds: Area, width: u32, height: u32, rgba: Arc<Vec<u8>>) -> Arc<Self> {
        Arc::new(Self {
            bounds,
            content: Content::Pixels {
                source: ImageSrc::rgba(width, height, Buffer(rgba.clone())),
                #[cfg(test)]
                rgba,
            },
        })
    }

    fn draw(&self, origin: Pt<Pixels>) -> Painter {
        let mut painter = Painter::new().translate(-f32::from(origin.x), -f32::from(origin.y));
        if let Content::Stroke { color, width, path } = &self.content {
            return painter
                .stroke_color(rgba(*color))
                .line_width(*width)
                .line_cap(LineCap::Round)
                .line_join(LineJoin::Round)
                .stroke_path(path);
        }
        if let Content::Ink(fills) = &self.content {
            for fill in fills {
                painter = painter
                    .fill_color(rgba(fill.color))
                    .fill_path(&fill.path, fill.rule);
            }
        }
        painter
    }
}

pub(super) struct Buffer(pub(super) Arc<Vec<u8>>);
impl AsRef<[u8]> for Buffer {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

#[derive(Default)]
struct Cached {
    shapes: Vec<Shape>,
    scale: f32,
    area: Option<Area>,
    layers: Arc<Vec<Arc<Layer>>>,
}

impl Cached {
    fn update(
        &mut self,
        shapes: &[&Shape],
        scale: f32,
        area: Option<Area>,
        make: impl FnOnce(&Self) -> Vec<Arc<Layer>>,
    ) {
        if self.scale == scale && self.area == area && self.shapes.iter().eq(shapes.iter().copied())
        {
            return;
        }
        self.layers = Arc::new(make(self));
        self.shapes = shapes.iter().copied().cloned().collect();
        self.scale = scale;
        self.area = area;
    }
}

// Bound the raster surface even when the drag spans a whole monitor.
// Adjacent chunks share a round cap. Translucent ink needs a single
// coverage union to avoid dark seams, so it stays on one path.
const SEGMENTS: usize = 96;

fn stroke(points: &[Pt<Pixels>], color: u32, width: f32) -> Arc<Layer> {
    let first = points[0];
    let mut ops = Vec::with_capacity(points.len());
    ops.push(PathOp::MoveTo(Const(first.x.into()), Const(first.y.into())));
    let mut bounds = Area::new(first, Default::default());
    for &p in &points[1..] {
        bounds = bounds.union(&Area::new(p, Default::default()));
        ops.push(PathOp::LineTo(Const(p.x.into()), Const(p.y.into())));
    }
    Arc::new(Layer {
        bounds: bounds.dilate(geometry::px(width / 2. + 1.)),
        content: Content::Stroke {
            color,
            width,
            path: ops.into(),
        },
    })
}

fn build(previous: &Cached, shapes: &[&Shape], scale: f32) -> Vec<Arc<Layer>> {
    let mut layers = Vec::new();
    for (index, &shape) in shapes.iter().enumerate() {
        if previous.scale == scale
            && previous.layers.len() == previous.shapes.len()
            && let Some(old) = previous.shapes.get(index)
        {
            let layer = &previous.layers[index];
            if old == shape {
                layers.push(layer.clone());
                continue;
            }
            if matches!(layer.content, Content::Pixels { .. }) {
                let delta = shape.bounds.origin - old.bounds.origin;
                let mut translated = old.clone();
                translated.translate(delta);
                if &translated == shape {
                    let mut bounds = layer.bounds;
                    bounds.origin += delta;
                    layers.push(Arc::new(Layer {
                        bounds,
                        content: layer.content.clone(),
                    }));
                    continue;
                }
            }
        }
        // A native border avoids replaying a selection-sized transparent
        // canvas just to change the four sides of an outline.
        if shape.kind == ShapeKind::Rectangle && !shape.has_custom_geometry() {
            layers.push(Arc::new(Layer {
                bounds: shape.bounds,
                content: Content::Rectangle {
                    width: shape.strokes()[0].size.height.into(),
                    color: shape.color,
                },
            }));
            continue;
        }
        // Cairo and Direct2D can stroke the sampled centerline directly.
        // Keep single dots and patterned lines on the shared outline path.
        if shape.kind == ShapeKind::Pencil
            && shape.line_style() == LineStyle::Solid
            && shape.points.windows(2).any(|pair| pair[0] != pair[1])
        {
            if shapes.len() == 1 && shape.color & 255 == 255 {
                for start in (0..shape.points.len() - 1).step_by(SEGMENTS) {
                    let end = (start + SEGMENTS + 1).min(shape.points.len());
                    let points = &shape.points[start..end];
                    if let [old] = previous.shapes.as_slice()
                        && old.points.get(start..end) == Some(points)
                        && (end == start + SEGMENTS + 1 || old.points.len() == end)
                        && let Some(layer) = previous.layers.get(start / SEGMENTS)
                        && matches!(layer.content, Content::Stroke { color, width, .. } if color == shape.color && width == shape.size())
                    {
                        layers.push(layer.clone());
                    } else {
                        layers.push(stroke(points, shape.color, shape.size()));
                    }
                }
            } else {
                layers.push(stroke(&shape.points, shape.color, shape.size()));
            }
            continue;
        }
        // Preserve the export engine's font shaping, outlines and badge
        // shadows without allocating a selection-sized image for them.
        if matches!(shape.kind, ShapeKind::Number | ShapeKind::Text) {
            if let Some(sprite) = Annotations::bake_source_over_layer(&[shape], scale) {
                layers.push(Layer::pixels(
                    sprite.bounds,
                    sprite.width,
                    sprite.height,
                    sprite.rgba,
                ));
            }
        } else {
            layers.push(Arc::new(Layer {
                bounds: shape.raster_dirty_bounds(),
                content: Content::Ink(ink(shape)),
            }));
        }
    }
    layers
}

// Valid only across consecutive body-motion events. Moving ordinary ink
// over a sampled prefix is safe until its bounds touch any skipped layer.
struct MovePlane {
    index: usize,
    native: bool,
    obstacle: Option<Area>,
    offset: Pt<Pixels>,
}

impl MovePlane {
    fn prepare(
        visible: &mut [&Shape],
        split: &mut usize,
        index: usize,
        native: bool,
    ) -> Option<Self> {
        let mut obstacle = None;
        if !native {
            let active = *visible.get(index)?;
            if !active.is_source_over_layerable() {
                return None;
            }
            if index < *split {
                // Only local filters can commute with disjoint ink. Also
                // include intervening ink to preserve its stacking order.
                for shape in &visible[index + 1..*split] {
                    if matches!(shape.kind, ShapeKind::Spotlight | ShapeKind::Magnifier) {
                        return None;
                    }
                    let bounds = shape.raster_dirty_bounds();
                    obstacle = Some(obstacle.map_or(bounds, |old: Area| old.union(&bounds)));
                }
                if !Self::clear_of(obstacle, active) {
                    return None;
                }
                // Only reorder preview references. Export and hit testing
                // keep the original model indices.
                visible[index..*split].rotate_left(1);
                *split -= 1;
            }
        }
        Some(Self {
            index,
            native,
            obstacle,
            offset: Default::default(),
        })
    }

    fn clear_of(obstacle: Option<Area>, shape: &Shape) -> bool {
        obstacle.is_none_or(|b| {
            let hit = b.intersect(&shape.raster_dirty_bounds());
            f32::from(hit.size.width) <= 0. || f32::from(hit.size.height) <= 0.
        })
    }
}

#[derive(Default)]
pub(crate) struct Cache {
    backdrop: Cached,
    fixed: Cached,
    draft: Cached,
    badge: Cached,
    above: Cached,
    text_index: Option<usize>,
    moving: Option<MovePlane>,
    mirror: Option<(Area, f32)>,
}

impl Cache {
    fn clear_extra_planes(&mut self) {
        if !self.badge.shapes.is_empty() {
            self.badge = Cached::default();
        }
        if !self.above.shapes.is_empty() {
            self.above = Cached::default();
        }
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn seed(
        &mut self,
        shapes: Vec<Shape>,
        scale: f32,
        area: Area,
        crop: model::session::RasterSelection,
    ) {
        self.backdrop = Cached {
            shapes,
            scale,
            area: Some(area),
            layers: Arc::new(vec![Layer::pixels(
                crop.bounds,
                crop.width,
                crop.height,
                crop.rgba,
            )]),
        };
    }

    #[cfg(test)]
    pub(crate) fn update(&mut self, editor: &ScreenshotSession, output: &str, scale: f32) {
        self.update_stack(editor, output, scale, false);
    }

    fn update_arrow(&mut self, shape: &Shape, scale: f32) {
        let arrow = shape.number_arrow();
        let refs = arrow.as_ref();
        self.draft.update(refs.as_slice(), scale, None, |old| {
            build(old, refs.as_slice(), scale)
        });
    }

    /// Only the pointer changes between adjacent samples. A sampled
    /// badge has no independent sprite and must use the ordered stack.
    pub(crate) fn update_number_pointer(&mut self, editor: &ScreenshotSession, scale: f32) -> bool {
        let [cached] = self.badge.shapes.as_slice() else {
            return false;
        };
        let marks = editor.annotations();
        let shape = match editor.handle_drag_anchor() {
            Some((ShapeKind::Number, _)) => marks.selected(),
            None => marks.draft_shape(),
            _ => None,
        };
        let Some(shape) = shape else { return false };
        if self.badge.scale != scale
            || self.backdrop.area != editor.selection().bounds()
            || shape.number_badge().as_ref() != Some(cached)
        {
            return false;
        }
        self.update_arrow(shape, scale);
        true
    }

    pub(crate) fn translate_move(
        &mut self,
        editor: &ScreenshotSession,
        scale: f32,
        native: bool,
    ) -> bool {
        let Some(plane) = &mut self.moving else {
            return false;
        };
        let a = editor.annotations();
        if native != plane.native
            || a.selected_indices() != [plane.index]
            || self.backdrop.scale != scale
            || self.backdrop.area != editor.selection().bounds()
        {
            return false;
        }
        if native {
            return true;
        }
        let Some(shape) = a.committed().get(plane.index) else {
            return false;
        };
        if !MovePlane::clear_of(plane.obstacle, shape) {
            return false;
        }
        let [original] = self.draft.shapes.as_slice() else {
            return false;
        };
        plane.offset = shape.bounds.origin - original.bounds.origin;
        true
    }

    pub(crate) fn update_stack(
        &mut self,
        editor: &ScreenshotSession,
        output: &str,
        scale: f32,
        native_draft: bool,
    ) {
        let a = editor.annotations();
        self.moving = None;
        let previous_text = self.text_index.take();
        // Crop edits hide the toolbar but still have a live clipping rectangle.
        let selection = editor.selection();
        if !(selection.is_selected() || selection.is_editing()) || a.visible().next().is_none() {
            if !self.fixed.shapes.is_empty()
                || !self.draft.shapes.is_empty()
                || !self.backdrop.shapes.is_empty()
                || !self.badge.shapes.is_empty()
                || !self.above.shapes.is_empty()
            {
                *self = Self::default();
            }
            return;
        }
        let moving = match a.selected_indices() {
            &[index] if editor.is_body_moving() && a.draft_shape().is_none() => Some(index),
            _ => None,
        };
        let mut visible: Vec<_> = if native_draft {
            a.committed()
                .iter()
                .take(moving.unwrap_or(a.committed().len()))
                .collect()
        } else {
            a.visible().collect()
        };
        self.mirror = None;
        // Only a leading lens followed by solid ink can be decomposed
        // without changing the order of backdrop-dependent operations.
        if let [lens, strokes @ ..] = visible.as_slice()
            && lens.lens_samples_annotations()
            && !strokes.is_empty()
            && strokes
                .iter()
                .all(|s| s.kind == ShapeKind::Pencil && s.line_style() == LineStyle::Solid)
            && editor.pin_anchor().is_none()
            && editor.output_names().len() == 1
            && let Some((border, radius, _)) = lens.simple_lens_geometry()
            && let Some(dest) = lens.magnified_bounds()
            && f32::from(dest.size.width.min(dest.size.height)) > 2. * border
            && let Some(area) = selection.bounds()
            && area.intersect(&lens.bounds) == lens.bounds
        {
            self.clear_extra_planes();
            self.backdrop.update(&[*lens], scale, Some(area), |_| {
                editor
                    .preview_backdrop(output, 1)
                    .map(|r| Layer::pixels(r.bounds, r.width, r.height, r.rgba))
                    .into_iter()
                    .collect()
            });
            let zoom = lens.size();
            let offset = dest.origin - lens.bounds.origin * zoom;
            let projected: Vec<_> = strokes
                .iter()
                .map(|s| s.scaled_for_display(zoom, offset))
                .collect();
            let refs: Vec<_> = projected.iter().collect();
            self.fixed
                .update(&refs, scale, None, |old| build(old, &refs, scale));
            self.draft
                .update(strokes, scale, None, |old| build(old, strokes, scale));
            self.mirror = Some((
                dest.dilate(geometry::px(-border)),
                (radius - border).max(0.),
            ));
            return;
        }
        // A lens may sample even marks created after it. Other effects
        // read only the preceding layers, so ink above them remains live.
        let sampling_lens = visible.iter().any(|s| s.lens_samples_annotations());
        let mut split = if sampling_lens {
            visible.len()
        } else {
            visible
                .iter()
                .rposition(|s| !s.is_source_over_layerable())
                .map_or(0, |i| i + 1)
        };
        if let Some(index) = moving
            && !sampling_lens
        {
            self.moving = MovePlane::prepare(&mut visible, &mut split, index, native_draft);
        }
        let (sampled, rest) = visible.split_at(split);
        self.backdrop
            .update(sampled, scale, editor.selection().bounds(), |_| {
                if sampled.is_empty() {
                    return vec![];
                }
                editor
                    .preview_layers(output, sampled.iter().copied())
                    .map(|r| Layer::pixels(r.bounds, r.width, r.height, r.rgba))
                    .into_iter()
                    .collect()
            });
        // The pointer changes on every sample. Replacing a combined RGBA
        // image can cancel every load until release. Keep the badge mounted
        // above a vector arrow, just as the export paints the badge last.
        let tip = editor
            .handle_drag_anchor()
            .filter(|(kind, _)| *kind == ShapeKind::Number)
            .and_then(|_| a.selected_index());
        let active = tip.or_else(|| a.draft_shape().map(|_| a.committed().len()));
        if let Some(index) = active.and_then(|i| i.checked_sub(split))
            && let Some(shape) = rest.get(index)
            && let Some(badge) = shape.number_badge()
        {
            let lower = &rest[..index];
            let upper = &rest[index + 1..];
            self.fixed
                .update(lower, scale, None, |old| build(old, lower, scale));
            self.above
                .update(upper, scale, None, |old| build(old, upper, scale));
            self.badge
                .update(&[&badge], scale, None, |old| build(old, &[&badge], scale));
            self.update_arrow(shape, scale);
            return;
        }
        // Keep exactly one editable sprite between the marks below and
        // above it. Reopening a label must preserve its original z-order.
        // Keep the loaded sprite mounted across an unchanged commit too.
        self.text_index = match a.editing_text() {
            Some(text) => rest.iter().position(|s| std::ptr::eq(*s, text)),
            None if moving.is_none() && a.draft_shape().is_none() => {
                previous_text.filter(|&index| {
                    rest.get(index)
                        .is_some_and(|s| self.draft.shapes.first() == Some(*s))
                })
            }
            None => None,
        };
        if !self.badge.shapes.is_empty() {
            self.badge = Cached::default();
        }
        let live = self.text_index.or_else(|| {
            self.moving
                .as_ref()
                .map(|plane| plane.index.saturating_sub(split))
        });
        let (fixed, draft, upper) = if native_draft {
            (rest, &[][..], &[][..])
        } else if let Some(index) = live {
            let (lower, live) = rest.split_at(index);
            let (active, upper) = live.split_at(1);
            (lower, active, upper)
        } else {
            let (fixed, draft) = rest.split_at(a.committed().len().saturating_sub(split));
            (fixed, draft, &[][..])
        };
        self.above
            .update(upper, scale, None, |old| build(old, upper, scale));
        // Moving a lone sprite between planes must preserve its loaded
        // image key on both pickup and release. build checks translation
        // and content before it reuses the source.
        if (fixed.is_empty()
            && draft.len() == 1
            && self.fixed.shapes.len() == 1
            && self.draft.shapes.is_empty())
            || (draft.is_empty()
                && fixed.len() == 1
                && self.draft.shapes.len() == 1
                && self.fixed.shapes.is_empty())
        {
            std::mem::swap(&mut self.fixed, &mut self.draft);
        }
        self.fixed
            .update(fixed, scale, None, |old| build(old, fixed, scale));
        self.draft
            .update(draft, scale, None, |old| build(old, draft, scale));
    }
    pub(crate) fn project(&self, clip: Option<Area>, origin: Pt<Pixels>) -> Layers {
        let group = |cache: &Cached, mask| {
            clip.filter(|_| !cache.layers.is_empty()).map(|clip| Group {
                clip,
                origin,
                layers: cache.layers.clone(),
                mask,
            })
        };
        let mut draft = group(&self.draft, None);
        if let (Some(plane), Some(group)) = (&self.moving, &mut draft) {
            // Move the viewport through the original paths and sprites.
            group.origin -= plane.offset;
        }
        let text = self.text_index.and_then(|_| draft.take());
        Layers {
            backdrop: group(&self.backdrop, None),
            fixed: group(&self.fixed, self.mirror),
            text,
            draft,
            badge: group(&self.badge, None),
            above: group(&self.above, None),
        }
    }
}

#[derive(Default, Clone)]
pub(crate) struct Layers {
    backdrop: Option<Group>,
    fixed: Option<Group>,
    text: Option<Group>,
    draft: Option<Group>,
    badge: Option<Group>,
    above: Option<Group>,
}

impl Layers {
    // Keep the well fixed while the fitted bitmap grows. Changing the clip
    // would discard the visible slot before NSH finishes the next load.
    pub(super) fn scroll(
        well: (f32, f32),
        width: u32,
        height: u32,
        rgba: Arc<Vec<u8>>,
    ) -> (Self, (f32, f32, f32)) {
        use geometry::{point, px, size};
        let (w, h) = well;
        let scale = (w / width as f32).min(h / height as f32);
        let (sw, sh) = (width as f32 * scale, height as f32 * scale);
        let bounds = Area::new(point(px((w - sw) / 2.), px(0.)), size(px(sw), px(sh)));
        let backdrop = Some(Group {
            mask: None,
            clip: Area::new(Default::default(), size(px(w), px(h))),
            origin: Default::default(),
            layers: Arc::new(vec![Layer::shared_pixels(bounds, width, height, rgba)]),
        });
        (
            Self {
                backdrop,
                ..Self::default()
            },
            (sw, sh, scale),
        )
    }
}

#[derive(Clone)]
struct Group {
    mask: Option<(Area, f32)>,
    clip: Area,
    origin: Pt<Pixels>,
    layers: Arc<Vec<Arc<Layer>>>,
}

impl PartialEq for Group {
    fn eq(&self, other: &Self) -> bool {
        self.mask == other.mask
            && self.clip == other.clip
            && self.origin == other.origin
            && Arc::ptr_eq(&self.layers, &other.layers)
    }
}

impl Group {
    fn render(&self, loading: Option<(Buffered, usize)>) -> impl IntoElement {
        let mut clip = self.clip;
        clip.origin += self.origin;
        let outer = clip;
        let (clip, radius) = self.mask.unwrap_or((outer, 0.));
        let mut plane = view()
            .absolute()
            .left(px((clip.left() - outer.left()).into()))
            .top(px((clip.top() - outer.top()).into()))
            .w(px(clip.size.width.into()))
            .h(px(clip.size.height.into()))
            .rounded(px(radius))
            .overflow_hidden();
        for layer in self.layers.iter() {
            let b = layer.bounds;
            let hit = b.intersect(&clip).intersect(&outer);
            if f32::from(hit.size.width) <= 0. || f32::from(hit.size.height) <= 0. {
                continue;
            }
            match &layer.content {
                Content::Rectangle { width, color } => {
                    plane = plane.child(
                        view()
                            .absolute()
                            .left(px((b.left() - clip.left()).into()))
                            .top(px((b.top() - clip.top()).into()))
                            .w(px(b.size.width.into()))
                            .h(px(b.size.height.into()))
                            .border(px(*width))
                            .border_color(rgba(*color)),
                    );
                }
                Content::Ink(_) | Content::Stroke { .. } => {
                    // Bound the native canvas to the dirty extent on this
                    // monitor. A full-screen Cairo surface is costly to replay.
                    plane = plane.child(
                        canvas(layer.draw(hit.origin))
                            .absolute()
                            .left(px((hit.left() - clip.left()).into()))
                            .top(px((hit.top() - clip.top()).into()))
                            .w(px(hit.size.width.into()))
                            .h(px(hit.size.height.into())),
                    );
                }
                Content::Pixels { source, .. } => {
                    let mut pixels = image(source.clone());
                    if let Some((mounted, index)) = loading {
                        let frame = self.clone();
                        let failed = self.clone();
                        pixels = pixels
                            .opacity(move || {
                                if mounted.front.get() == index {
                                    1_f32
                                } else {
                                    0.
                                }
                            })
                            .on_load(move |_: &Size<DevicePixels>| {
                                mounted.loaded(index, &frame, true);
                            })
                            .on_error(move |message: &str| {
                                eprintln!("[shotori] preview load failed: {message}");
                                mounted.loaded(index, &failed, false);
                            });
                    }
                    plane = plane.child(
                        pixels
                            .absolute()
                            .left(px((b.left() - clip.left()).into()))
                            .top(px((b.top() - clip.top()).into()))
                            .w(px(b.size.width.into()))
                            .h(px(b.size.height.into()))
                            .object_fit(ResizeMode::Stretch),
                    );
                }
            }
        }
        view()
            .absolute()
            .left(px(self.clip.left().into()))
            .top(px(self.clip.top().into()))
            .w(px(outer.size.width.into()))
            .h(px(outer.size.height.into()))
            .overflow_hidden()
            .child(plane)
    }
}

// Sampled backdrops and inline text each have one raster per frame.
// Keep its visible node alive while the second node loads. Coalesce input
// behind that load so new keystrokes cannot starve presentation (#110).
struct DoubleBuffer<T> {
    slots: [Option<Group>; 2],
    front: usize,
    pending: Option<T>,
    queued: Option<(Group, Option<T>)>,
}

impl<T> Default for DoubleBuffer<T> {
    fn default() -> Self {
        Self {
            slots: [None, None],
            front: 0,
            pending: None,
            queued: None,
        }
    }
}

impl<T> DoubleBuffer<T> {
    // Return the matching decorations only when the pixels are visible.
    fn request(&mut self, next: Option<Group>, paint: Option<T>) -> Option<T> {
        let Some(next) = next else {
            *self = Self::default();
            return paint;
        };
        if self
            .slots
            .iter()
            .flatten()
            .any(|g| g.clip != next.clip || g.origin != next.origin)
        {
            *self = Self::default();
        }
        let back = 1 - self.front;
        self.queued = None;
        if self.slots[self.front].as_ref() == Some(&next) {
            self.slots[back] = None;
            self.pending = None;
            return paint;
        }
        // A cursor move reuses the image. NSH won't send another on_load.
        if self.slots[back].is_none() || self.slots[back].as_ref() == Some(&next) {
            self.slots[back] = Some(next);
            self.pending = paint;
        } else {
            self.queued = Some((next, paint));
        }
        None
    }

    fn loaded(&mut self, index: usize, frame: &Group, success: bool) -> Option<T> {
        if index == self.front || self.slots[index].as_ref() != Some(frame) {
            return None;
        }
        let paint = self.pending.take();
        if success {
            self.front = index;
        }
        self.slots[1 - self.front] = self.queued.take().map(|(next, paint)| {
            self.pending = paint;
            next
        });
        paint.filter(|_| success)
    }
}

#[derive(Clone, Copy)]
struct Buffered {
    state: Stored<DoubleBuffer<Paint>>,
    front: Signal<usize>,
    slots: [Signal<Option<Group>>; 2],
}

impl Buffered {
    fn new() -> Self {
        Self {
            state: stored(DoubleBuffer::default()),
            front: signal(0),
            slots: std::array::from_fn(|_| signal(None)),
        }
    }

    // Separate signals keep the loaded image mounted when opacity changes.
    fn publish(self, change: impl FnOnce(&mut DoubleBuffer<Paint>) -> Option<Paint>) {
        let (slots, front, paint) = self.state.with(|state| {
            let paint = change(state);
            (state.slots.clone(), state.front, paint)
        });
        for (slot, frame) in self.slots.iter().zip(slots) {
            slot.set(frame);
        }
        self.front.set(front);
        if let Some(paint) = paint {
            paint.show();
        }
    }

    fn loaded(self, index: usize, frame: &Group, success: bool) {
        self.publish(|state| state.loaded(index, frame, success));
    }

    fn request(self, group: Option<Group>, paint: Option<Paint>) {
        // Group::render skips pixels outside this output. Waiting for a
        // load callback there would stall a cross-screen selection.
        let group = group.filter(|g| {
            let mut clip = g.clip;
            clip.origin += g.origin;
            g.layers.iter().any(|l| {
                let size = l.bounds.intersect(&clip).size;
                size.width > Pixels::ZERO && size.height > Pixels::ZERO
            })
        });
        self.publish(|state| state.request(group, paint));
    }

    fn render(self) -> impl IntoElement {
        let mut stack = view().absolute().top_0().left_0().w_full().h_full();
        for (index, slot) in self.slots.into_iter().enumerate() {
            stack = stack.child(dynamic(move || {
                slot.get()
                    .map(|group| group.render(Some((self, index))).into_element())
            }));
        }
        stack
    }
}

#[derive(Clone, Copy)]
pub(super) struct Mounted {
    backdrop: Buffered,
    text: Buffered,
    slots: [Signal<Option<Group>>; 4],
}

impl Mounted {
    pub(super) fn new() -> Self {
        Self {
            backdrop: Buffered::new(),
            text: Buffered::new(),
            slots: std::array::from_fn(|_| signal(None)),
        }
    }

    pub(super) fn update(self, layers: Layers) {
        self.update_editor(layers, None);
    }

    pub(super) fn update_editor(self, layers: Layers, mut paint: Option<Paint>) {
        let Layers {
            backdrop,
            fixed,
            text,
            draft,
            badge,
            above,
        } = layers;
        // A lens or filter can bake the edited text into the backdrop.
        let sampled = if text.is_none() { paint.take() } else { None };
        self.backdrop.request(backdrop, sampled);
        self.text.request(text, paint);
        for (slot, group) in self.slots.iter().zip([fixed, draft, badge, above]) {
            slot.set(group);
        }
    }

    pub(super) fn loading(self) -> bool {
        let buffer = self.backdrop;
        buffer.slots[1 - buffer.front.get()].with(Option::is_some)
    }

    pub(super) fn render(self) -> impl IntoElement {
        let [fixed, draft, badge, above] = self.slots;
        let plane = |slot: Signal<Option<Group>>| {
            dynamic(move || slot.get().map(|group| group.render(None).into_element()))
        };
        view()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h_full()
            .child(self.backdrop.render())
            .child(plane(fixed))
            .child(self.text.render())
            .child(plane(draft))
            .child(plane(badge))
            .child(plane(above))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::{point, px, size};

    fn session() -> ScreenshotSession {
        ScreenshotSession::for_pin(
            120,
            90,
            vec![255; 120 * 90 * 4],
            size(px(96.), px(72.)),
            Default::default(),
        )
    }

    fn draw(editor: &mut ScreenshotSession, kind: ShapeKind, commit: bool) {
        let area = editor.selection().bounds().unwrap();
        editor.edit_annotations(|a| {
            a.toggle(kind);
            a.begin(point(px(8.), px(12.)), area, false);
            a.drag_to(point(px(56.), px(48.)), area, false);
            if commit {
                a.end();
            }
        });
    }

    #[test]
    fn long_strokes_reuse_only_unchanged_opaque_chunks() {
        let mut editor = session();
        draw(&mut editor, ShapeKind::Pencil, false);
        let mut s = editor.annotations().draft_shape().unwrap().clone();
        s.color |= 255;
        s.points = (0..=SEGMENTS + 4)
            .map(|x| point(px(x as f32), px(20.)))
            .collect();
        let mut cache = Cached::default();
        let update =
            |c: &mut Cached, s: &Shape| c.update(&[s], 1.25, None, |old| build(old, &[s], 1.25));
        update(&mut cache, &s);
        let prev = cache.layers.clone();
        assert_eq!(prev.len(), 2);
        s.points.push(point(px(105.), px(30.)));
        update(&mut cache, &s);
        assert!(Arc::ptr_eq(&prev[0], &cache.layers[0]));
        assert!(!Arc::ptr_eq(&prev[1], &cache.layers[1]));
        s.points[3].y = px(24.);
        update(&mut cache, &s);
        assert!(!Arc::ptr_eq(&prev[0], &cache.layers[0]));
        s.color -= 1;
        update(&mut cache, &s);
        assert_eq!(cache.layers.len(), 1);
    }

    #[test]
    fn lens_mirror_reuses_backdrop_and_exits_on_mixed_ink() -> anyhow::Result<()> {
        use crate::{Input, tests::selected_session};
        let (mut s, _screens) = selected_session()?;
        s.key("g", false, false, false)?;
        s.input(0, Input::Press, 100., 90.)?;
        s.input(0, Input::Motion, 200., 160.)?;
        s.input(0, Input::Release, 200., 160.)?;
        let base = s.preview.backdrop.layers.clone();
        s.key("b", false, false, false)?;
        s.input(0, Input::Press, 110., 100.)?;
        s.input(0, Input::Motion, 180., 140.)?;
        assert!(s.preview.mirror.is_some());
        assert!(Arc::ptr_eq(&base, &s.preview.backdrop.layers));
        s.input(0, Input::Release, 180., 140.)?;
        assert!(Arc::ptr_eq(&base, &s.preview.backdrop.layers));
        s.key("h", false, false, false)?;
        s.input(0, Input::Press, 130., 130.)?;
        assert!(s.preview.mirror.is_none());
        assert!(!Arc::ptr_eq(&base, &s.preview.backdrop.layers));
        Ok(())
    }

    #[test]
    fn number_pointer_keeps_badge_mounted_until_release_and_cancel() -> anyhow::Result<()> {
        use crate::{Input, tests::selected_session};
        let (mut s, _screens) = selected_session()?;
        s.act("number")?;
        s.input(0, Input::Press, 125., 120.)?;
        let badge = s.preview.badge.layers.clone();
        assert!(matches!(badge[0].content, Content::Pixels { .. }));
        for x in [180., 245., 126., 260.] {
            s.input(0, Input::Motion, x, 120.)?;
            assert!(Arc::ptr_eq(&badge, &s.preview.badge.layers));
            assert_eq!(s.preview.draft.layers.is_empty(), x == 126.);
            if let Some(layer) = s.preview.draft.layers.first() {
                assert!(matches!(layer.content, Content::Ink(_)));
            }
        }
        s.input(0, Input::Release, 260., 120.)?;
        assert!(s.preview.badge.layers.is_empty());
        assert!(
            s.editor.annotations().committed()[0]
                .number_arrow()
                .is_some()
        );
        let committed = s.editor.crop("display-0").unwrap();
        s.act("select")?;
        s.editor.edit_annotations(|a| {
            a.select_index(0);
        });
        s.input(0, Input::Press, 260., 120.)?;
        s.input(0, Input::Motion, 275., 155.)?;
        let editing = s.preview.badge.layers.clone();
        assert_eq!(editing.len(), 1);
        let frame = crate::canvas::hud::Chrome::collect(&s.editor, "display-0");
        assert!(!s.preview.update_number_pointer(&s.editor, 1.25));
        assert!(s.preview.update_number_pointer(&s.editor, 1.));
        let arrow = s.preview.draft.layers.clone();
        s.input(0, Input::Motion, 290., 190.)?;
        let moved = crate::canvas::hud::Chrome::collect(&s.editor, "display-0");
        assert!(frame.crop == moved.crop && frame != moved);
        assert!(!Arc::ptr_eq(&arrow, &s.preview.draft.layers));
        assert_eq!(
            s.preview.draft.shapes[0],
            s.editor.annotations().committed()[0]
                .number_arrow()
                .unwrap()
        );
        assert!(Arc::ptr_eq(&editing, &s.preview.badge.layers));
        s.key("escape", false, false, false)?;
        assert!(!s.preview.update_number_pointer(&s.editor, 1.));
        assert!(s.preview.badge.layers.is_empty());
        assert_eq!(committed, s.editor.crop("display-0").unwrap());
        Ok(())
    }

    #[test]
    fn moving_middle_ink_translates_only_its_plane() -> anyhow::Result<()> {
        use crate::{Input, tests::selected_session};
        let (mut s, _screens) = selected_session()?;
        s.key("r", false, false, false)?;
        for x in [90., 210., 330.] {
            s.input(0, Input::Press, x, 100.)?;
            s.input(0, Input::Motion, x + 80., 180.)?;
            s.input(0, Input::Release, x + 80., 180.)?;
        }
        s.key("v", false, false, false)?;
        let original = s.editor.crop("display-0").unwrap();
        s.input(0, Input::Press, 211., 140.)?;
        s.input(0, Input::Motion, 231., 145.)?;
        let project = |s: &crate::Session| {
            s.preview
                .project(s.editor.selection().bounds(), Default::default())
        };
        let before = project(&s);
        s.input(0, Input::Motion, 301., 165.)?;
        let after = project(&s);
        assert!(before.fixed.is_some() && before.fixed == after.fixed);
        assert!(before.above.is_some() && before.above == after.above);
        let (start, end) = (before.draft.unwrap(), after.draft.unwrap());
        assert!(Arc::ptr_eq(&start.layers, &end.layers));
        assert!(start != end);
        assert_eq!(end.origin, point(px(-70.), px(-20.)));
        s.input(0, Input::Release, 301., 165.)?;
        assert!(s.preview.moving.is_none() && s.preview.above.layers.is_empty());
        assert_eq!(s.preview.fixed.shapes, s.editor.annotations().committed());
        assert_ne!(original, s.editor.crop("display-0").unwrap());
        s.act("undo")?;
        assert_eq!(original, s.editor.crop("display-0").unwrap());
        Ok(())
    }

    #[test]
    fn moving_under_mosaic_rejoins_sampled_stack_on_contact() -> anyhow::Result<()> {
        use crate::{Input, tests::selected_session};
        let (mut s, _screens) = selected_session()?;
        for (key, y) in [("r", 90.), ("m", 220.)] {
            s.key(key, false, false, false)?;
            s.input(0, Input::Press, 120., y)?;
            s.input(0, Input::Motion, 260., y + 60.)?;
            s.input(0, Input::Release, 260., y + 60.)?;
        }
        s.key("v", false, false, false)?;
        s.input(0, Input::Press, 121., 120.)?;
        s.input(0, Input::Motion, 135., 120.)?;
        let pixels = s.preview.backdrop.layers.clone();
        assert_eq!(s.preview.backdrop.shapes.len(), 1);
        s.input(0, Input::Motion, 160., 120.)?;
        assert!(Arc::ptr_eq(&pixels, &s.preview.backdrop.layers));
        let mut frozen = None;
        for x in [160., 172., 149.] {
            s.input(0, Input::Motion, x, 240.)?;
            assert!(s.preview.moving.is_none() && s.preview.draft.layers.is_empty());
            let Content::Pixels { rgba, .. } = &s.preview.backdrop.layers[0].content else {
                panic!("expected ordered composite");
            };
            assert_eq!(rgba.as_slice(), s.editor.crop("display-0").unwrap().2);
            assert!(!s.editor.is_preview_busy());
            // Dispatch a copy while the mosaic reads the moving shape.
            // Later drag samples and cancellation cannot change that snapshot.
            frozen.get_or_insert_with(|| (s.editor.crop_job("display-0", true), rgba.clone()));
        }
        s.input(0, Input::Motion, 175., 120.)?;
        assert!(s.preview.moving.is_some());
        s.key("escape", false, false, false)?;
        assert!(s.preview.moving.is_none());
        let (copy, expected) = frozen.unwrap();
        assert_eq!(copy().unwrap().rgba, *expected);
        assert_ne!(s.editor.crop("display-0").unwrap().2, *expected);
        assert_eq!(
            s.preview.backdrop.shapes,
            s.editor.annotations().committed()
        );
        Ok(())
    }

    #[test]
    fn native_move_excludes_only_the_active_filter() -> anyhow::Result<()> {
        use crate::{Input, tests::selected_session};
        let (mut s, _screens) = selected_session()?;
        for key in ["r", "m"] {
            s.key(key, false, false, false)?;
            s.input(0, Input::Press, 120., 100.)?;
            s.input(0, Input::Motion, 260., 180.)?;
            s.input(0, Input::Release, 260., 180.)?;
        }
        s.key("v", false, false, false)?;
        s.input(0, Input::Press, 180., 140.)?;
        s.input(0, Input::Motion, 210., 150.)?;
        let mut cache = Cache::default();
        cache.update_stack(&s.editor, "display-0", 1., true);
        assert_eq!(cache.fixed.shapes, &s.editor.annotations().committed()[..1]);
        assert!(cache.draft.layers.is_empty() && cache.backdrop.layers.is_empty());
        assert!(cache.translate_move(&s.editor, 1., true));
        assert!(!cache.translate_move(&s.editor, 1.25, true));
        assert!(!cache.translate_move(&s.editor, 1., false));
        Ok(())
    }

    #[test]
    fn simple_rectangle_preserves_stroke_and_clip_at_fractional_scale() {
        let mut editor = session();
        draw(&mut editor, ShapeKind::Rectangle, false);
        let mut cache = Cache::default();
        cache.update(&editor, "pin", 1.25);
        let layer = &cache.draft.layers[0];
        let shape = editor.annotations().draft_shape().unwrap();
        assert_eq!(layer.bounds, shape.bounds);
        assert!(
            matches!(layer.content, Content::Rectangle {width,color} if width == shape.size() && color == shape.color)
        );
    }

    #[test]
    fn text_and_caret_swap_together_even_when_inputs_outpace_image_loads() {
        let mut editor = session();
        let mut cache = Cache::default();
        let area = Area::new(point(px(8.), px(8.)), size(px(72.), px(40.)));
        let [one, two, three, four] = ["f", "ff", "fff", "ffff"].map(|value| {
            editor.preview_text(area, value.to_owned());
            cache.update(&editor, "pin", 1.25);
            let scene = cache.project(editor.selection().bounds(), Default::default());
            assert!(scene.draft.is_none() && scene.fixed.is_none());
            scene.text.unwrap()
        });
        let mut buffer = DoubleBuffer::default();
        assert_eq!(buffer.request(Some(one.clone()), Some(1)), None);
        assert_eq!(buffer.loaded(1, &one, true), Some(1));
        // Cursor-only changes have no image load of their own.
        assert_eq!(buffer.request(Some(one.clone()), Some(0)), Some(0));
        assert_eq!(buffer.request(Some(two.clone()), Some(2)), None);
        assert_eq!(buffer.request(Some(two.clone()), Some(1)), None);
        assert_eq!(buffer.request(Some(three.clone()), Some(3)), None);
        assert_eq!(buffer.request(Some(four.clone()), Some(4)), None);
        assert!(buffer.slots[buffer.front].as_ref() == Some(&one));
        assert_eq!(buffer.loaded(0, &two, true), Some(1));
        assert!(buffer.slots[buffer.front].as_ref() == Some(&two));
        assert_eq!(buffer.loaded(1, &three, true), None);
        assert_eq!(buffer.loaded(1, &four, true), Some(4));
        assert!(buffer.slots[buffer.front].as_ref() == Some(&four));
        editor.finish_text_edit(true);
        cache.update(&editor, "pin", 1.25);
        let committed = cache.project(editor.selection().bounds(), Default::default());
        assert!(committed.text.as_ref() == Some(&four));
    }

    #[test]
    fn reediting_text_preserves_layers_above_and_below_and_respects_filters() {
        let mut editor = session();
        let mut cache = Cache::default();
        let area = Area::new(point(px(10.), px(10.)), size(px(60.), px(36.)));
        draw(&mut editor, ShapeKind::Rectangle, true);
        editor.preview_text(area, "a".into());
        editor.finish_text_edit(true);
        draw(&mut editor, ShapeKind::Ellipse, true);
        assert!(editor.begin_text_edit(1));
        cache.update(&editor, "pin", 1.25);
        assert_eq!(cache.fixed.shapes[0].kind, ShapeKind::Rectangle);
        assert_eq!(cache.draft.shapes[0].kind, ShapeKind::Text);
        assert_eq!(cache.above.shapes[0].kind, ShapeKind::Ellipse);
        let lower = cache.fixed.layers.clone();
        let upper = cache.above.layers.clone();
        editor.preview_text(area, "abc".into());
        cache.update(&editor, "pin", 1.25);
        assert!(Arc::ptr_eq(&lower, &cache.fixed.layers));
        assert!(Arc::ptr_eq(&upper, &cache.above.layers));
        editor.finish_text_edit(true);
        draw(&mut editor, ShapeKind::Mosaic, true);
        assert!(editor.begin_text_edit(1));
        editor.preview_text(area, "abcd".into());
        cache.update(&editor, "pin", 1.25);
        let scene = cache.project(editor.selection().bounds(), Default::default());
        assert!(scene.text.is_none() && scene.draft.is_none());
        assert!(scene.backdrop.is_some());
        assert_eq!(cache.backdrop.shapes[1].text.as_deref(), Some("abcd"));
    }

    #[test]
    fn growing_scroll_image_keeps_the_visible_frame_until_loaded() {
        let [first, next] = [10, 30].map(|height| {
            let pixels = Arc::new(vec![255; 20 * height * 4]);
            let (layers, _) = Layers::scroll((100., 100.), 20, height as u32, pixels);
            layers.backdrop.unwrap()
        });
        let mut state = DoubleBuffer::<()>::default();
        state.request(Some(first.clone()), None);
        state.loaded(1, &first, true);
        state.request(Some(next.clone()), None);
        assert!(state.slots[state.front].as_ref() == Some(&first));
        state.loaded(0, &next, false);
        assert!(state.slots[state.front].as_ref() == Some(&first));
        state.request(Some(next.clone()), None);
        state.loaded(0, &next, true);
        assert!(state.slots[state.front].as_ref() == Some(&next));
    }

    #[test]
    fn spotlight_drag_keeps_loaded_frame_and_coalesces_motion() {
        let mut editor = session();
        let area = editor.selection().bounds().unwrap();
        draw(&mut editor, ShapeKind::Spotlight, false);
        let mut cache = Cache::default();
        let [first, second, skipped, last] = [40., 50., 60., 70.].map(|x| {
            editor.edit_annotations(|a| {
                a.drag_to(point(px(x), px(45.)), area, false);
            });
            cache.update(&editor, "pin", 1.25);
            cache.project(Some(area), area.origin).backdrop.unwrap()
        });
        let mut state = DoubleBuffer::<()>::default();
        state.request(Some(first.clone()), None);
        state.request(Some(second.clone()), None);
        state.loaded(1, &first, true);
        state.request(Some(skipped), None);
        state.request(Some(last.clone()), None);
        assert!(state.slots[state.front].as_ref() == Some(&first));
        assert!(state.slots[0].as_ref() == Some(&second));
        state.loaded(0, &second, true);
        assert!(state.slots[state.front].as_ref() == Some(&second));
        assert!(state.slots[1].as_ref() == Some(&last));
        state.loaded(1, &first, true);
        assert_eq!(state.front, 0);
        state.loaded(1, &last, true);
        assert!(state.slots[state.front].as_ref() == Some(&last));
        assert!(state.slots[0].is_none());
        let Content::Pixels { rgba, .. } = &last.layers[0].content else {
            panic!("expected a sampled spotlight");
        };
        assert_eq!(rgba.as_slice(), editor.crop("pin").unwrap().2);
    }

    #[test]
    fn failed_or_stale_load_cannot_replace_or_resurrect_a_backdrop() {
        let mut editor = session();
        draw(&mut editor, ShapeKind::Spotlight, true);
        let mut cache = Cache::default();
        cache.update(&editor, "pin", 1.25);
        let first = cache
            .project(editor.selection().bounds(), Default::default())
            .backdrop
            .unwrap();
        let mut other = first.clone();
        other.layers = Arc::new(first.layers.as_ref().clone());
        let mut state = DoubleBuffer::<()>::default();
        state.request(Some(first.clone()), None);
        state.loaded(1, &first, true);
        state.request(Some(other.clone()), None);
        state.loaded(0, &other, false);
        assert!(state.slots[state.front].as_ref() == Some(&first));
        state.request(Some(other.clone()), None);
        state.request(Some(first.clone()), None);
        state.loaded(0, &other, true);
        assert!(state.slots[state.front].as_ref() == Some(&first));
        state.request(Some(other.clone()), None);
        state.request(None, None);
        state.loaded(0, &other, true);
        assert!(state.slots.iter().all(Option::is_none));
    }

    #[test]
    fn crop_resize_and_move_keep_ink_clipped_to_live_bounds() {
        let mut editor = session();
        let mut cache = Cache::default();
        draw(&mut editor, ShapeKind::Rectangle, true);
        editor.edit_annotations(|a| {
            a.toggle(ShapeKind::Rectangle);
            a.deselect();
        });
        cache.update(&editor, "pin", 1.25);
        let ink = cache.fixed.layers.clone();
        for (start, end) in [((96., 72.), (78., 60.)), ((65., 30.), (73., 34.))] {
            let p = point(px(end.0), px(end.1));
            editor.pointer_down("pin", point(px(start.0), px(start.1)), false, false);
            editor.pointer_move("pin", p, false);
            assert!(editor.selection().is_editing());
            cache.update(&editor, "pin", 1.25);
            let clip = editor.local_bounds("pin");
            let layers = cache.project(clip, editor.screen_origin("pin"));
            let fixed = layers.fixed.as_ref().unwrap();
            assert_eq!(Some(fixed.clip), clip);
            assert!(Arc::ptr_eq(&fixed.layers, &ink));
            editor.pointer_up("pin", p, false);
        }
    }

    #[test]
    fn text_drag_moves_the_same_image_until_content_changes() {
        let mut editor = session();
        let mut cache = Cache::default();
        let area = Area::new(point(px(10.), px(12.)), size(px(52.), px(34.)));
        editor.edit_annotations(|a| {
            a.preview_text(area, "Hi".into());
            a.finish_text_edit(true);
            a.select_index(0);
        });
        cache.update(&editor, "pin", 1.25);
        let layer = cache.fixed.layers[0].clone();
        let Content::Pixels { source, .. } = &layer.content else {
            panic!()
        };
        let start = area.center();
        editor.pointer_down("pin", start, false, false);
        let delta = point(px(11.), px(7.));
        editor.pointer_move("pin", start + delta, false);
        assert!(editor.is_body_moving());
        cache.update(&editor, "pin", 1.25);
        let moved = &cache.draft.layers[0];
        assert_eq!(moved.bounds.origin, layer.bounds.origin + delta);
        assert!(matches!(&moved.content, Content::Pixels { source: next, .. } if next == source));
        editor.pointer_up("pin", start + delta, false);
        cache.update(&editor, "pin", 1.25);
        assert!(
            matches!(&cache.fixed.layers[0].content, Content::Pixels { source: next, .. } if next == source)
        );
        assert!(editor.begin_text_edit(0));
        editor.preview_text(editor.annotations().committed()[0].bounds, "Bye".into());
        cache.update(&editor, "pin", 1.25);
        assert!(
            matches!(&cache.draft.layers[0].content, Content::Pixels { source: next, .. } if next != source)
        );
    }

    #[test]
    fn changing_draft_reuses_fixed_paths_and_leaves_export_intact() {
        let mut editor = session();
        let mut cache = Cache::default();
        draw(&mut editor, ShapeKind::Ellipse, true);
        cache.update(&editor, "pin", 1.25);
        let fixed = cache.fixed.layers.clone();
        let Content::Ink(fills) = &fixed[0].content else {
            panic!("expected a vector ellipse")
        };
        assert_eq!(fills[0].rule, FillRule::EvenOdd);
        draw(&mut editor, ShapeKind::Pencil, false);
        let area = editor.selection().bounds().unwrap();
        for x in [60., 70.] {
            editor.edit_annotations(|a| {
                a.drag_to(point(px(x), px(30.)), area, false);
            });
            let export = editor.crop("pin").unwrap();
            cache.update(&editor, "pin", 1.25);
            assert!(cache.backdrop.layers.is_empty());
            assert!(Arc::ptr_eq(&fixed, &cache.fixed.layers));
            assert!(matches!(
                cache.draft.layers[0].content,
                Content::Stroke { .. }
            ));
            assert_eq!(editor.crop("pin").unwrap(), export);
        }
        editor.edit_annotations(|a| a.end());
        cache.update(&editor, "pin", 1.25);
        assert!(cache.draft.layers.is_empty());
        assert_eq!(cache.fixed.layers.len(), 2);
        assert!(Arc::ptr_eq(&fixed[0], &cache.fixed.layers[0]));
    }

    #[test]
    fn mosaic_samples_lower_marks_and_reuses_pixels_under_new_ink() {
        let mut editor = session();
        let mut cache = Cache::default();
        draw(&mut editor, ShapeKind::Rectangle, true);
        draw(&mut editor, ShapeKind::Mosaic, true);
        cache.update(&editor, "pin", 1.25);
        let backdrop = cache.backdrop.layers.clone();
        let Content::Pixels { rgba, .. } = &backdrop[0].content else {
            panic!("expected sampled pixels")
        };
        assert_eq!(rgba.as_slice(), editor.crop("pin").unwrap().2);
        assert!(cache.fixed.layers.is_empty());
        draw(&mut editor, ShapeKind::Arrow, true);
        cache.update(&editor, "pin", 1.25);
        assert!(Arc::ptr_eq(&backdrop, &cache.backdrop.layers));
        assert_eq!(cache.fixed.layers.len(), 1);
        editor.edit_annotations(|a| {
            a.undo();
            a.undo();
        });
        cache.update(&editor, "pin", 1.25);
        assert!(cache.backdrop.layers.is_empty());
        assert_eq!(cache.fixed.shapes[0].kind, ShapeKind::Rectangle);
        editor.edit_annotations(|a| {
            a.undo();
        });
        cache.update(&editor, "pin", 1.25);
        assert!(cache.fixed.layers.is_empty());
    }
}
