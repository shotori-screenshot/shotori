//! GTK 4.14 can blend a vector mask or scale a tile map without reading
//! rendered pixels back. Keep the authoritative export in annotation.
use super::{gdk, glib, gtk};
use annotation::{FilterArea, HighlightBlend, LineStyle, ShapeKind};
use gtk::{graphene, gsk, prelude::*};
use model::session::{RasterSelection, ScreenshotSession};
use platform::capture::Capture;
use std::sync::Arc;

pub(crate) struct Effects {
    picture: gtk::Picture,
    frame: Arc<Capture>,
    base: Option<Base>,
    pending: Option<Pending>,
    lens: bool,
}

struct Pending {
    marks: Vec<annotation::Shape>,
    area: geometry::Bounds<geometry::Pixels>,
    result: std::sync::mpsc::Receiver<Option<RasterSelection>>,
}

struct Base {
    marks: Vec<annotation::Shape>,
    crop: RasterSelection,
    source: Option<gdk::MemoryTexture>,
    mosaic: Option<(usize, gdk::MemoryTexture)>,
}

impl Effects {
    pub(super) fn attach(content: &gtk::Widget, frame: Arc<Capture>) -> (Self, gtk::Widget) {
        let stack = gtk::Overlay::new();
        stack.set_child(Some(content));
        let picture = gtk::Picture::new();
        picture.set_can_target(false);
        picture.set_content_fit(gtk::ContentFit::Fill);
        stack.add_overlay(&picture);
        (
            Self {
                picture,
                frame,
                base: None,
                pending: None,
                lens: false,
            },
            stack.upcast(),
        )
    }

    // Leave the last interactive scene mounted until an exact snapshot is
    // ready. An intervening scene invalidates this receiver, so an old
    // completion can never restore an undone mark or an obsolete crop.
    pub(crate) fn refine(
        &mut self,
        editor: &ScreenshotSession,
        dispatch: async_channel::Sender<crate::bar::Action>,
    ) -> bool {
        if self.pending.is_some() || (!self.lens && self.picture.paintable().is_none()) {
            return false;
        }
        let Some(area) = editor.selection().bounds() else {
            return false;
        };
        let a = editor.annotations();
        if a.draft_shape().is_some()
            || a.committed()
                .last()
                .is_none_or(|s| s.is_source_over_layerable())
        {
            return false;
        }
        let job = editor.crop_job(&self.frame.output_name, true);
        let (tx, result) = std::sync::mpsc::sync_channel(1);
        let task = gtk::gio::spawn_blocking(job);
        glib::MainContext::default().spawn_local(async move {
            let raster = match task.await {
                Ok(raster) => raster,
                Err(_) => {
                    eprintln!("[shotori] preview worker failed");
                    None
                }
            };
            if tx.send(raster).is_ok() {
                // A closed inbox means the editor has already exited.
                drop(dispatch.send(crate::bar::Action::PreviewReady).await);
            }
        });
        self.pending = Some(Pending {
            marks: a.committed().to_vec(),
            area,
            result,
        });
        true
    }

    pub(crate) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn finish(
        &mut self,
        editor: &ScreenshotSession,
        preview: &mut crate::canvas::preview::Cache,
        scale: f32,
    ) {
        if let Some(p) = self.pending.take()
            && editor.selection().bounds() == Some(p.area)
            && editor.annotations().draft_shape().is_none()
            && editor.annotations().committed() == p.marks
            && let Ok(Some(crop)) = p.result.try_recv()
        {
            preview.seed(p.marks, scale, p.area, crop);
        }
    }

    pub(crate) fn update(
        &mut self,
        editor: &ScreenshotSession,
        lens: bool,
        continuing: bool,
    ) -> bool {
        self.lens = lens;
        let next = self.paint(editor, continuing);
        let active = next.is_some();
        if active || self.picture.paintable().is_some() {
            self.picture.set_paintable(next.as_ref());
        }
        active
    }

    fn paint(&mut self, editor: &ScreenshotSession, continuing: bool) -> Option<gdk::Paintable> {
        let a = editor.annotations();
        if editor.pin_anchor().is_some() {
            return None;
        }
        // The GTK picture sits above the NSH stack. Only the last
        // committed mark can use it without changing z-order.
        let (shape, under) = if editor.is_body_moving() {
            let pair = a.committed().split_last()?;
            if a.selected_indices() != [pair.1.len()] {
                return None;
            }
            pair
        } else {
            (a.draft_shape()?, a.committed())
        };
        let name = &self.frame.output_name;
        let origin = editor.screen_origin(name);
        let (w, h) = self.frame.logical_size_f32();
        let supported = match shape.kind {
            ShapeKind::Highlighter => {
                shape.highlighter_options().blend == HighlightBlend::Multiply
                    && shape.line_style() == LineStyle::Solid
            }
            ShapeKind::Mosaic | ShapeKind::Blur => {
                shape.filter_area() == Some(FilterArea::Rectangle)
            }
            _ => false,
        };
        if !supported {
            return None;
        }
        let area = editor.selection().bounds()?;
        let reuse = continuing && self.picture.paintable().is_some();
        if !reuse && under.iter().any(|s| s.lens_samples_annotations()) {
            return None;
        }
        if !self
            .base
            .as_ref()
            .is_some_and(|b| b.crop.bounds == area && (reuse || b.marks == under))
        {
            self.base = Some(Base {
                marks: under.to_vec(),
                crop: editor.preview_backdrop(name, under.len())?,
                source: None,
                mosaic: None,
            });
        }
        let base = self.base.as_mut()?;
        let mut local = area;
        local.origin -= origin;
        let full = rect(local);
        let clip = editor.local_bounds(name)?;
        let snap = gtk::Snapshot::new();
        snap.push_clip(&rect(clip));
        let mut bounds = shape.bounds;
        bounds.origin -= origin;
        match shape.kind {
            ShapeKind::Highlighter => {
                let [r, g, b, a] = shape.color.to_be_bytes().map(|v| f32::from(v) / 255.);
                let color = gdk::RGBA::new(r, g, b, a);
                let mut dirty = shape
                    .points
                    .iter()
                    .fold(shape.bounds, |b, &p| {
                        b.union(&geometry::Bounds::new(p, Default::default()))
                    })
                    .dilate(geometry::px(shape.size() / 2. + 1.));
                dirty.origin -= origin;
                snap.push_clip(&rect(dirty));
                snap.push_blend(gsk::BlendMode::Multiply);
                snap.append_texture(base.source(), &full);
                snap.pop();
                if shape.highlighter_options().rectangle {
                    snap.append_color(&color, &rect(bounds));
                } else {
                    let path = gsk::PathBuilder::new();
                    for (i, p) in shape.points.iter().enumerate() {
                        let p = *p - origin;
                        if i == 0 {
                            path.move_to(p.x.into(), p.y.into());
                            if shape.points.len() == 1 {
                                path.line_to(f32::from(p.x) + 0.001, p.y.into());
                            }
                        } else {
                            path.line_to(p.x.into(), p.y.into());
                        }
                    }
                    let stroke = gsk::Stroke::new(shape.size());
                    stroke.set_line_cap(gsk::LineCap::Round);
                    stroke.set_line_join(gsk::LineJoin::Round);
                    snap.append_stroke(&path.to_path(), &stroke, &color);
                }
                snap.pop();
                snap.pop();
            }
            ShapeKind::Mosaic | ShapeKind::Blur => {
                snap.push_clip(&rect(bounds));
                if shape.kind == ShapeKind::Blur {
                    snap.push_blur(f64::from(shape.size()) / 2.);
                    snap.append_texture(base.source(), &full);
                    snap.pop();
                } else {
                    let scale = self.frame.width as f32 / w;
                    let step = (shape.size() * scale).round().max(1.) as usize;
                    if base.mosaic.as_ref().map(|m| m.0) != Some(step) {
                        let frame = &base.crop;
                        let (width, height) = (frame.width as usize, frame.height as usize);
                        let data = tiles(&frame.rgba, width, height, step);
                        base.mosaic = Some((
                            step,
                            texture(width.div_ceil(step), height.div_ceil(step), data),
                        ));
                    }
                    if let Some((_, map)) = &base.mosaic {
                        let side = step as f32 / scale;
                        snap.append_scaled_texture(
                            map,
                            gsk::ScalingFilter::Nearest,
                            &graphene::Rect::new(
                                full.x(),
                                full.y(),
                                map.width() as f32 * side,
                                map.height() as f32 * side,
                            ),
                        );
                    }
                }
                snap.pop();
            }
            _ => {
                snap.pop();
                return None;
            }
        }
        snap.pop();
        snap.to_paintable(Some(&graphene::Size::new(w, h)))
    }
}
impl Base {
    fn source(&mut self) -> &gdk::MemoryTexture {
        self.source.get_or_insert_with(|| {
            texture(
                self.crop.width as usize,
                self.crop.height as usize,
                self.crop.rgba.clone(),
            )
        })
    }
}

fn rect(b: geometry::Bounds<geometry::Pixels>) -> graphene::Rect {
    graphene::Rect::new(
        b.left().into(),
        b.top().into(),
        b.size.width.into(),
        b.size.height.into(),
    )
}

fn texture(w: usize, h: usize, data: Vec<u8>) -> gdk::MemoryTexture {
    gdk::MemoryTexture::new(
        w as i32,
        h as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(data),
        w * 4,
    )
}

// A stable selection-aligned grid lets a reversed drag reuse the same map.
// On release the export rasterizer aligns partial cells to the final mark.
fn tiles(src: &[u8], w: usize, h: usize, step: usize) -> Vec<u8> {
    let mut data = Vec::with_capacity(w.div_ceil(step) * h.div_ceil(step) * 4);
    for y in (0..h).step_by(step) {
        for x in (0..w).step_by(step) {
            let mut sum = [0u64; 3];
            let right = (x + step).min(w);
            let bottom = (y + step).min(h);
            for row in y..bottom {
                for pixel in src[4 * (row * w + x)..4 * (row * w + right)]
                    .as_chunks::<4>()
                    .0
                {
                    for i in 0..3 {
                        sum[i] += u64::from(pixel[i]);
                    }
                }
            }
            let n = ((right - x) * (bottom - y)) as u64;
            data.extend(sum.map(|v| ((v + n / 2) / n) as u8));
            data.push(255);
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mosaic_map_rounds_channels_and_retains_partial_cells() {
        let src = [0, 1, 3, 255, 1, 4, 6, 255, 20, 30, 40, 255];
        assert_eq!(tiles(&src, 3, 1, 2), [1, 3, 5, 255, 20, 30, 40, 255]);
        assert_eq!(tiles(&src, 3, 1, 1), src);
    }
}
