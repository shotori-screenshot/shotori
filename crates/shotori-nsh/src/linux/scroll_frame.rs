//! A transparent layer on the sampled output. Only the grip receives
//! pointer input. The independent NSH deck may live on another monitor.
use super::*;
use crate::scroll::{Controller, Frame};
use gtk::cairo::{Context as Paint, RectangleInt, Region};

pub(super) fn color(ctx: &Paint, value: u32) {
    let channel = |shift: u32| f64::from((value >> shift) & 255) / 255.;
    ctx.set_source_rgba(channel(24), channel(16), channel(8), channel(0));
}

fn paint(ctx: &Paint, frame: &Frame) -> Result<()> {
    let t = ui::theme::c();
    ctx.set_operator(gtk::cairo::Operator::Clear);
    ctx.paint()?;
    ctx.set_operator(gtk::cairo::Operator::Over);
    color(ctx, t.accent);
    for edge in frame.strokes() {
        ctx.rectangle(
            f32::from(edge.left()) as f64,
            f32::from(edge.top()) as f64,
            f32::from(edge.size.width) as f64,
            f32::from(edge.size.height) as f64,
        );
    }
    ctx.fill()?;
    if let Some(b) = frame.grip {
        let x = f32::from(b.center().x) as f64;
        let y = f32::from(b.center().y) as f64;
        let r = f32::from(b.size.height) as f64 / 2.;
        let dx = f32::from(b.size.width) as f64 / 2. - r;
        ctx.set_line_cap(gtk::cairo::LineCap::Round);
        ctx.set_line_width(2. * r);
        ctx.move_to(x - dx, y);
        ctx.line_to(x + dx, y);
        ctx.stroke()?;
        color(ctx, t.capsule_on_accent());
        ctx.set_line_width(1.7);
        for sign in [-1., 1.] {
            ctx.move_to(x - 4., y + sign);
            ctx.line_to(x, y + 5. * sign);
            ctx.line_to(x + 4., y + sign);
        }
        ctx.stroke()?;
    }
    Ok(())
}

pub(super) fn grip_input(grip: Option<geometry::Bounds<geometry::Pixels>>) -> Region {
    grip.map(|b| {
        Region::create_rectangle(&RectangleInt::new(
            f32::from(b.left()).floor() as i32,
            f32::from(b.top()) as i32,
            f32::from(b.size.width).ceil() as i32,
            f32::from(b.size.height) as i32,
        ))
    })
    .unwrap_or_else(Region::create)
}

pub(super) fn update(window: &gtk::Window, frame: &Frame) {
    if let Some(surface) = window.surface() {
        let input = grip_input(frame.grip);
        surface.set_input_region(Some(&input));
    }
    if let Some(area) = window.child() {
        area.queue_draw();
    }
}

pub(super) fn open(state: Rc<RefCell<Controller>>) -> Result<gtk::Window> {
    let win = gtk::Window::builder().decorated(false).build();
    win.init_layer_shell();
    win.set_namespace(Some("shotori-scroll-frame"));
    win.set_monitor(Some(&scroll_monitor(&state.borrow().frame.output)?));
    win.set_layer(Layer::Overlay);
    win.set_keyboard_mode(KeyboardMode::None);
    win.set_exclusive_zone(-1);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        win.set_anchor(edge, true);
    }
    win.add_css_class("shotori-scroll");
    let area = gtk::DrawingArea::new();
    let session = state.clone();
    area.set_draw_func(move |_, ctx, _, _| {
        if let Err(e) = paint(ctx, &session.borrow().frame) {
            eprintln!("[shotori] scroll frame: {e}");
        }
    });
    win.set_child(Some(&area));
    win.set_cursor_from_name(Some("ns-resize"));
    let drag = gtk::GestureDrag::new();
    let session = state.clone();
    drag.connect_drag_begin(move |_, _, _| session.borrow_mut().begin_drag());
    let session = state.clone();
    drag.connect_drag_update(move |_, _, dy| session.borrow_mut().frame.motion(dy as f32, false));
    let session = state.clone();
    drag.connect_drag_end(move |_, _, dy| session.borrow_mut().frame.motion(dy as f32, true));
    let session = state.clone();
    drag.connect_cancel(move |_, _| session.borrow_mut().frame.release());
    win.add_controller(drag);
    state.borrow_mut().frame_changed();
    win.present();
    update(&win, &state.borrow().frame);
    Ok(win)
}
