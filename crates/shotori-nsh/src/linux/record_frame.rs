//! Fully click-through recording region border painted strictly outside the
//! captured rectangle so it never appears inside the encoded video.
use super::*;
use crate::record::Controller;
use gtk::cairo::{Context as Paint, Region};

const COLOR_RECORDING: (f64, f64, f64, f64) = (0.898, 0.282, 0.302, 0.95); // #e5484d
const COLOR_PAUSED: (f64, f64, f64, f64) = (0.961, 0.651, 0.137, 0.95); // #f5a623

fn paint(ctx: &Paint, controller: &Controller, width: i32, height: i32) -> Result<()> {
    ctx.set_operator(gtk::cairo::Operator::Clear);
    ctx.paint()?;
    if controller.finalizing {
        return Ok(());
    }
    ctx.set_operator(gtk::cairo::Operator::Over);
    let (r, g, b, a) = if controller.paused {
        COLOR_PAUSED
    } else {
        COLOR_RECORDING
    };
    ctx.set_source_rgba(r, g, b, a);
    let screen = geometry::Bounds::new(
        geometry::point(geometry::px(0.), geometry::px(0.)),
        geometry::size(geometry::px(width as f32), geometry::px(height as f32)),
    );
    for edge in model::placement::frame_strokes(controller.rect) {
        let clipped = edge.intersect(&screen);
        ctx.rectangle(
            f32::from(clipped.left()) as f64,
            f32::from(clipped.top()) as f64,
            f32::from(clipped.size.width) as f64,
            f32::from(clipped.size.height) as f64,
        );
    }
    ctx.fill()?;
    Ok(())
}

pub(super) fn open(state: Rc<RefCell<Controller>>) -> Result<gtk::Window> {
    let win = gtk::Window::builder().decorated(false).build();
    win.init_layer_shell();
    win.set_namespace(Some("shotori-record-frame"));
    win.set_monitor(Some(&scroll_monitor(&state.borrow().output)?));
    win.set_layer(Layer::Overlay);
    win.set_keyboard_mode(KeyboardMode::None);
    win.set_exclusive_zone(-1);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        win.set_anchor(edge, true);
    }
    win.add_css_class("shotori-record");
    let area = gtk::DrawingArea::new();
    let session = state;
    area.set_draw_func(move |_, ctx, w, h| {
        if let Err(err) = paint(ctx, &session.borrow(), w, h) {
            eprintln!("[shotori] record frame: {err}");
        }
    });
    win.set_child(Some(&area));
    win.present();
    if let Some(surface) = win.surface() {
        surface.set_input_region(Some(&Region::create()));
    }
    Ok(win)
}
