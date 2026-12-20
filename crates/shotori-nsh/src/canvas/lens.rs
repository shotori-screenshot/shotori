//! During creation or translation a single smooth lens can reuse the already resident capture.
//! Keep sampled ink, monitor gaps and pin transparency on the export compositor.
use geometry::{Bounds, Pixels, Point};
use nsh_core::{element::ImageSrc, prelude::*};
type Area = Bounds<Pixels>;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Draft {
    clip: Area,
    source: Area,
    dest: Area,
    zoom: f32,
    color: u32,
    border: f32,
    radius: f32,
    connector: Option<Point<Pixels>>,
}

impl Draft {
    pub(crate) fn collect(editor: &model::session::ScreenshotSession, name: &str) -> Option<Self> {
        let marks = editor.annotations();
        let shape = match marks.committed() {
            [] => marks.draft_shape()?,
            [only] if editor.is_body_moving() => only,
            _ => return None,
        };
        if editor.pin_anchor().is_some() {
            return None;
        }
        let (border, radius, connector) = shape.simple_lens_geometry()?;
        let origin = editor.screen_origin(name);
        let mut source = shape.bounds;
        source.origin -= origin;
        let mut dest = shape.magnified_bounds()?;
        dest.origin -= origin;
        Some(Self {
            clip: editor.local_bounds(name)?,
            source,
            dest,
            zoom: shape.size(),
            color: shape.color,
            border,
            radius,
            connector: connector.map(|p| p - origin),
        })
    }

    pub(super) fn render(self, image_src: ImageSrc, w: f32, h: f32) -> impl IntoElement {
        let clip = self.clip;
        let pos = |b: Area| {
            view()
                .absolute()
                .left(px((b.left() - clip.left()).into()))
                .top(px((b.top() - clip.top()).into()))
                .w(px(b.size.width.into()))
                .h(px(b.size.height.into()))
        };
        let outline = |b| {
            pos(b)
                .rounded(px(self.radius))
                .border(px(self.border))
                .border_color(rgba(self.color))
        };
        let mut stack = view()
            .absolute()
            .left(px(clip.left().into()))
            .top(px(clip.top().into()))
            .w(px(clip.size.width.into()))
            .h(px(clip.size.height.into()))
            .overflow_hidden()
            .child(outline(self.source));
        if let Some(end) = self.connector {
            let start = self.source.center();
            let center = (start + end) / 2. - clip.origin;
            let delta = end - start;
            let len = f32::from(delta.x).hypot(delta.y.into());
            stack = stack.child(
                view()
                    .absolute()
                    .left(px(f32::from(center.x) - len / 2.))
                    .top(px(f32::from(center.y) - self.border / 2.))
                    .w(px(len))
                    .h(px(self.border))
                    .rotate(Radians(f32::from(delta.y).atan2(delta.x.into())))
                    .bg(rgba(self.color)),
            );
        }
        stack
            .child(
                pos(self.dest)
                    .rounded(px(self.radius))
                    .overflow_hidden()
                    .child(
                        image(image_src)
                            .absolute()
                            .left(px(-f32::from(self.source.left()) * self.zoom))
                            .top(px(-f32::from(self.source.top()) * self.zoom))
                            .w(px(w * self.zoom))
                            .h(px(h * self.zoom))
                            .object_fit(ResizeMode::Stretch),
                    ),
            )
            .child(outline(self.dest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, tests::selected_session};
    use anyhow::Result;

    #[test]
    fn reversed_drag_uses_texture_until_release_then_samples_committed_marks() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        let (tx, scenes) = async_channel::bounded(1);
        s.outputs[0].tx = tx;
        let original = s.editor.crop("display-0").unwrap();
        s.key("g", false, false, false)?;
        s.input(0, Input::Press, 200., 160.)?;
        s.input(0, Input::Motion, 100., 90.)?;
        let lens = scenes.try_recv()?.lens.unwrap();
        assert_eq!(lens.source.left(), geometry::px(100.));
        assert_eq!(lens.dest.size.width, lens.source.size.width * lens.zoom);
        s.input(0, Input::Release, 100., 90.)?;
        assert!(scenes.try_recv()?.lens.is_none());
        assert!(s.editor.crop("display-0").unwrap() != original);
        let area = s.editor.selection().bounds().unwrap();
        s.editor.edit_annotations(|a| {
            if a.tool() != Some(annotation::ShapeKind::Magnifier) {
                a.toggle(annotation::ShapeKind::Magnifier);
            }
            a.begin(
                geometry::point(geometry::px(400.), geometry::px(270.)),
                area,
                false,
            );
        });
        assert!(s.editor.annotations().draft_shape().is_some());
        assert!(Draft::collect(&s.editor, "display-0").is_none());
        Ok(())
    }

    #[test]
    fn translating_a_single_lens_reuses_capture_until_release() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        s.key("g", false, false, false)?;
        s.input(0, Input::Press, 100., 100.)?;
        s.input(0, Input::Motion, 180., 160.)?;
        s.input(0, Input::Release, 180., 160.)?;
        s.key("v", false, false, false)?;
        s.input(0, Input::Press, 140., 130.)?;
        s.input(0, Input::Motion, 170., 150.)?;
        let live = Draft::collect(&s.editor, "display-0").unwrap();
        assert_eq!(live.source.left(), geometry::px(130.));
        s.input(0, Input::Release, 170., 150.)?;
        assert!(Draft::collect(&s.editor, "display-0").is_none());
        Ok(())
    }

    #[test]
    #[ignore = "manual CPU comparison of scene preparation, excluding presentation"]
    fn benchmark_lens_scene() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        s.key("g", false, false, false)?;
        s.input(0, Input::Press, 90., 90.)?;
        let mut raster = crate::canvas::preview::Cache::default();
        let mut times = Vec::new();
        for x in 360..391 {
            s.input(0, Input::Motion, x as f32, 215.)?;
            let start = std::time::Instant::now();
            raster.update(&s.editor, "display-0", 1.);
            let old = start.elapsed();
            let start = std::time::Instant::now();
            std::hint::black_box(Draft::collect(&s.editor, "display-0").unwrap());
            times.push((old, start.elapsed()));
        }
        times.sort_unstable();
        let old = times[15].0;
        times.sort_unstable_by_key(|t| t.1);
        eprintln!(
            "Median CPU draft preparation: raster {old:?}, texture geometry {:?}",
            times[15].1
        );
        Ok(())
    }
}
