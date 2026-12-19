//! Translate Shotori's overlay quads into NSH views. Keep global selection
//! edges separate from the intersection used by each monitor's dim strips.
use geometry::{Bounds as Rect, Pixels, Point as Pt};
use nsh_core::prelude::*;
use ui::theme;

#[derive(Default, Clone, PartialEq)]
pub(crate) struct Chrome {
    crop: Option<Rect<Pixels>>,
    handles: bool,
    soft: bool,
    hover: Option<Rect<Pixels>>,
    polygons: Vec<[Pt<Pixels>; 4]>,
    nodes: Vec<(Pt<Pixels>, annotation::HandleRole)>,
    marquee: Option<Rect<Pixels>>,
}
impl Chrome {
    pub(crate) fn collect(editor: &model::session::ScreenshotSession, name: &str) -> Self {
        let sel = editor.selection();
        let mut result = Self {
            crop: sel.bounds().map(|mut b| {
                b.origin -= editor.screen_origin(name);
                b
            }),
            handles: sel.is_selected() || sel.is_editing(),
            soft: editor.annotations().selected_count() != 0,
            hover: editor.hover_bounds(name),
            marquee: editor.marquee_bounds_local(name),
            ..Default::default()
        };
        if let Some(corners) = editor.annotation_hover_bounds(name) {
            result.polygons.push(corners);
        }
        let shapes = editor.selected_shapes_local(name);
        for shape in &shapes {
            result.polygons.push(shape.frame_corners());
            if shapes.len() == 1 {
                result.nodes = shape.visible_handles(
                    editor.pointer_in(name),
                    editor.handle_drag_anchor().map(|(_, anchor)| anchor),
                );
            }
        }
        result
    }
    pub(super) fn render(&self) -> impl IntoElement {
        let t = theme::c();
        let mut layer = view().absolute().left_0().top_0().w_full().h_full();
        if let Some(b) = self.hover {
            layer = layer.child(
                box_at(b)
                    .rounded(px(6.))
                    .border_2()
                    .border_color(rgba(t.accent))
                    .bg(rgba(theme::alpha(t.accent, 0x1a))),
            );
        }
        if let Some(b) = self.marquee {
            layer = layer.child(
                box_at(b)
                    .border_1()
                    .border_dashed()
                    .border_color(rgba(t.accent))
                    .bg(rgba(theme::alpha(t.accent, 0x1e))),
            );
        }
        for corners in &self.polygons {
            let center = (corners[0] + corners[2]) / 2.;
            let u = corners[1] - corners[0];
            let v = corners[3] - corners[0];
            let w = f32::from(u.x).hypot(u.y.into());
            let h = f32::from(v.x).hypot(v.y.into());
            let angle = f32::from(u.y).atan2(u.x.into());
            for (width, color) in [(3., 0x00000080), (1., t.accent)] {
                layer = layer.child(
                    view()
                        .absolute()
                        .left(px(f32::from(center.x) - (w + width) / 2.))
                        .top(px(f32::from(center.y) - (h + width) / 2.))
                        .w(px(w + width))
                        .h(px(h + width))
                        .rotate(Radians(angle))
                        .border(px(width))
                        .border_dashed()
                        .border_color(rgba(color)),
                );
            }
        }
        for &(p, role) in &self.nodes {
            use annotation::HandleRole::*;
            let (diameter, ring, outer, inner) = match role {
                Primary => (8., 1.5, t.accent, 0xffffffff),
                Edge => (5.5, 1.25, t.accent, 0xffffffff),
                Modifier => (6., 1.5, 0xffffffff, t.accent),
            };
            layer = layer.child(dot(p, diameter / 2., outer, 0.)).child(dot(
                p,
                diameter / 2. - ring,
                inner,
                0.,
            ));
        }
        if let Some(b) = self.crop {
            layer = layer
                .child(box_at(b).border_1().border_color(rgba(t.accent)))
                .child(
                    box_at(b.dilate(geometry::px(1.)))
                        .border_1()
                        .border_color(rgba(0x00000040)),
                );
            if self.handles {
                let (l, r, top, bt) = (b.left(), b.right(), b.top(), b.bottom());
                let c = b.center();
                for (x, y) in [
                    (l, top),
                    (c.x, top),
                    (r, top),
                    (l, c.y),
                    (r, c.y),
                    (l, bt),
                    (c.x, bt),
                    (r, bt),
                ] {
                    let p = geometry::point(x, y);
                    let (shadow, outer, inner, shade, ring, core) = if self.soft {
                        (
                            4.,
                            3.25,
                            1.5,
                            0x00000024,
                            0xffffffa6,
                            theme::alpha(t.accent, 0x80),
                        )
                    } else {
                        (5.5, 4.5, 2.25, 0x00000042, 0xffffffff, t.accent)
                    };
                    layer = layer
                        .child(dot(p, shadow, shade, 0.75))
                        .child(dot(p, outer, ring, 0.))
                        .child(dot(p, inner, core, 0.));
                }
            }
        }
        layer
    }
}
fn dot(p: Pt<Pixels>, r: f32, color: u32, offset: f32) -> impl IntoElement {
    view()
        .absolute()
        .left(px(f32::from(p.x) - r))
        .top(px(f32::from(p.y) - r + offset))
        .size(px(2. * r))
        .rounded(px(r))
        .bg(rgba(color))
}
fn box_at(b: Rect<Pixels>) -> nsh_core::element::View {
    view()
        .absolute()
        .left(px(b.left().into()))
        .top(px(b.top().into()))
        .w(px(b.size.width.into()))
        .h(px(b.size.height.into()))
}

pub(super) fn selection_label(
    value: String,
    [l, top, r, bt]: [f32; 4],
    w: f32,
    h: f32,
) -> impl IntoElement {
    let b = Rect::from_corners(
        geometry::point(geometry::px(l), geometry::px(top)),
        geometry::point(geometry::px(r), geometry::px(bt)),
    );
    let (_, label_y) =
        model::placement::label_anchor(&b, geometry::size(geometry::px(w), geometry::px(h)));
    const WRAP_W: f32 = 240.;
    let t = theme::c();
    let mid_x = (l + r) * 0.5;
    let wrap_x = (mid_x - WRAP_W * 0.5).clamp(6., (w - WRAP_W - 6.).max(6.));
    let wrapper = view()
        .absolute()
        .left(px(wrap_x))
        .top(px(label_y))
        .w(px(WRAP_W.min((w - 12.).max(1.))))
        .flex_row();
    let wrapper = if mid_x < 84. {
        wrapper.justify_start()
    } else if mid_x > w - 84. {
        wrapper.justify_end()
    } else {
        wrapper.justify_center()
    };
    wrapper.child(
        view()
            .h(px(24.))
            .px(px(10.))
            .flex_row()
            .items_center()
            .rounded(px(12.))
            .bg(rgba(t.capsule_surface()))
            .border_1()
            .border_color(rgba(t.capsule_border()))
            .shadow([super::super::bar::render::shadow(2., 8., 0., 0x00000038)])
            .child(
                text(value)
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(t.toolbar_text)),
            ),
    )
}
