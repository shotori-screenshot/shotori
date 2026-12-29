//! Translate Shotori's overlay quads into NSH views. Keep global selection
//! edges separate from the intersection used by each monitor's dim strips.
use crate::capsule;
use geometry::{Bounds as Rect, Pixels, Point as Pt};
use nsh_core::prelude::*;
use ui::theme;

#[derive(Default, Clone, PartialEq)]
pub(crate) struct Chrome {
    pub(super) cursor: Cursor,
    pub(super) crop: CropChrome,
    polygons: Vec<[Pt<Pixels>; 4]>,
    nodes: Vec<(Pt<Pixels>, annotation::HandleRole)>,
    marquee: Option<Rect<Pixels>>,
}
impl Chrome {
    pub(crate) fn collect(editor: &model::session::ScreenshotSession, name: &str) -> Self {
        let sel = editor.selection();
        let mut result = Self {
            cursor: cursor(editor),
            crop: CropChrome {
                bounds: sel.bounds().map(|mut b| {
                    b.origin -= editor.screen_origin(name);
                    b
                }),
                handles: sel.is_selected() || sel.is_editing(),
                soft: editor.annotations().selected_count() != 0,
            },
            marquee: editor.marquee_bounds_local(name),
            ..Default::default()
        };
        if let Some(anchor) = editor.pin_anchor() {
            result.crop.bounds = Some(anchor);
            result.crop.handles = false;
        }
        if let Some(corners) = editor.annotation_hover_bounds(name) {
            result.polygons.push(corners);
        }
        let shapes = editor.selected_shapes_local(name);
        for shape in &shapes {
            // The cutout already shows the spotlight edge. Keep its resize
            // handles independent from the optional exported outline.
            if shape.kind != annotation::ShapeKind::Spotlight {
                result.polygons.push(shape.frame_corners());
            }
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
        let t = crate::appearance::current();
        let mut layer = view().absolute().left_0().top_0().w_full().h_full();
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
        layer
    }
}

// A moving annotation changes its own frame and handles, but the crop
// border and 24 handle circles usually stay unchanged for the whole drag.
#[derive(Default, Clone, Copy, PartialEq)]
pub(super) struct CropChrome {
    bounds: Option<Rect<Pixels>>,
    handles: bool,
    soft: bool,
}

impl CropChrome {
    pub(super) fn set_edges(&mut self, [l, t, r, b]: [f32; 4]) {
        use geometry::{point, px, size};
        self.bounds = Some(Rect::new(point(px(l), px(t)), size(px(r - l), px(b - t))));
    }

    pub(super) fn render(&self) -> impl IntoElement {
        let t = crate::appearance::current();
        let mut layer = view().absolute().left_0().top_0().w_full().h_full();
        if let Some(b) = self.bounds {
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

pub(super) fn hover_frame(rect: Signal<[f32; 4]>) -> impl IntoElement {
    let t = crate::appearance::current();
    view()
        .absolute()
        .left(move || px(rect.get()[0]))
        .top(move || px(rect.get()[1]))
        .w(move || px(rect.get()[2] - rect.get()[0]))
        .h(move || px(rect.get()[3] - rect.get()[1]))
        .border_2()
        .border_color(rgba(t.accent))
        .bg(rgba(theme::alpha(t.accent, 0x1a)))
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
    let t = crate::appearance::current();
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
            .shadow([capsule::shadow(2., 8., 0., 0x00000038)])
            .child(
                text(value)
                    .text_size(px(capsule::HINT))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgba(t.toolbar_text)),
            ),
    )
}

// Use the same global hit targets as the press path. A cross-output drag
// can finish over a surface that has never received a motion event.
pub(crate) fn cursor(session: &model::session::ScreenshotSession) -> Cursor {
    use model::selection::{Handle, PressTarget, Selection, press_target};
    let edge = |handle| match handle {
        Handle::Left | Handle::Right => Cursor::EwResize,
        Handle::Top | Handle::Bottom => Cursor::NsResize,
        Handle::TopLeft | Handle::BottomRight => Cursor::NwseResize,
        Handle::TopRight | Handle::BottomLeft => Cursor::NeswResize,
    };
    if session.blocked() {
        return Cursor::Default;
    }
    let selection = session.selection();
    if session.toolbar_drag_active()
        || matches!(selection, Selection::Moving { .. })
        || session.is_body_moving()
    {
        return Cursor::Grabbing;
    }
    if selection.is_dragging() {
        return Cursor::Crosshair;
    }
    if let Selection::Resizing { handle, .. } = selection {
        return edge(handle);
    }
    if let Some((kind, anchor)) = session
        .handle_drag_anchor()
        .or_else(|| session.annotation_handle_hover())
    {
        return if anchor == annotation::ROTATION_HANDLE || anchor >= 8 {
            Cursor::Crosshair
        } else if kind.is_region() {
            match anchor {
                0 | 2 => Cursor::NwseResize,
                4 | 6 => Cursor::NsResize,
                5 | 7 => Cursor::EwResize,
                _ => Cursor::NeswResize,
            }
        } else {
            Cursor::Default
        };
    }
    match session.annotation_hover() {
        Some(annotation::ShapeHover::Move) => return Cursor::Grab,
        Some(annotation::ShapeHover::Pick) => return Cursor::Pointer,
        None => {}
    }
    if session.annotations().enabled() {
        return Cursor::Crosshair;
    }
    if let (Some(bounds), Some(point)) = (selection.bounds(), session.pointer_global()) {
        match press_target(bounds, point) {
            PressTarget::Handle(h) => return edge(h),
            PressTarget::Interior
                if session.annotations().tool() != Some(annotation::ShapeKind::Select) =>
            {
                return Cursor::Grab;
            }
            _ => {}
        }
    }
    Cursor::Crosshair
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::{point, px, size};

    #[test]
    fn spotlight_keeps_handles_without_selected_or_hover_dashes() {
        let mut editor = model::session::ScreenshotSession::for_pin(
            160,
            120,
            vec![255; 160 * 120 * 4],
            size(px(160.), px(120.)),
            Default::default(),
        );
        let area = editor.selection().bounds().unwrap();
        editor.edit_annotations(|a| {
            a.toggle(annotation::ShapeKind::Spotlight);
            a.begin(point(px(20.), px(20.)), area, false);
            a.drag_to(point(px(100.), px(80.)), area, false);
            a.end();
            a.select_index(0);
        });
        let selected = Chrome::collect(&editor, "pin");
        assert!(selected.polygons.is_empty());
        assert_eq!(selected.nodes.len(), 4);
        editor.finish_or_exit_annotation();
        editor.pointer_move("pin", point(px(50.), px(50.)), false);
        assert_eq!(editor.hovered_annotation(), Some(0));
        assert!(Chrome::collect(&editor, "pin").polygons.is_empty());
    }
}
