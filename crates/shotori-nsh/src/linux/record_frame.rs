//! Route drags to either the external grip or the live annotation surface.
use super::scroll_frame::{color, grip_input};
use super::*;
use crate::record::Controller;
use ::record::CropUpdate;
use gtk::cairo::Context as Paint;
use std::time::{Duration, Instant};

fn paint(ctx: &Paint, controller: &mut Controller, width: i32, height: i32) -> Result<()> {
    ctx.set_operator(gtk::cairo::Operator::Clear);
    ctx.paint()?;
    if controller.finalizing {
        return Ok(());
    }
    ctx.set_operator(gtk::cairo::Operator::Over);
    controller.ink.paint(ctx, controller.rect)?;
    color(ctx, controller.border_color());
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
    if !controller.ink.drawing()
        && let Some(b) = controller.grip()
    {
        paint_grip(ctx, b)?;
    }
    Ok(())
}

fn paint_grip(ctx: &Paint, b: geometry::Bounds<geometry::Pixels>) -> Result<()> {
    ctx.save()?;
    let x = f64::from(f32::from(b.center().x));
    let y = f64::from(f32::from(b.center().y));
    let h = f64::from(f32::from(b.size.height));
    let dx = (f64::from(f32::from(b.size.width)) - h) / 2.;
    ctx.set_line_cap(gtk::cairo::LineCap::Round);
    ctx.move_to(x - dx, y);
    ctx.line_to(x + dx, y);
    let theme = ui::theme::c();
    ctx.set_line_width(h);
    color(ctx, theme.toolbar_border);
    ctx.stroke_preserve()?;
    ctx.set_line_width(h - 2.);
    color(ctx, theme.toolbar_bg);
    ctx.stroke()?;
    color(ctx, theme.toolbar_text);
    for i in -3..=3 {
        for dy in [-2.5, 2.5] {
            ctx.new_sub_path();
            ctx.arc(
                x + f64::from(i) * 5.,
                y + dy,
                1.25,
                0.,
                std::f64::consts::TAU,
            );
        }
    }
    ctx.fill()?;
    ctx.restore()?;
    Ok(())
}

pub(super) fn refresh(win: &gtk::Window, hud: Option<&gtk::Window>, state: &Controller) {
    if let Some(surface) = win.surface() {
        let drawing = state.ink.drawing() && !state.finalizing;
        win.set_cursor_from_name(Some(if drawing { "crosshair" } else { "move" }));
        let input = if drawing {
            grip_input(Some(super::record_ink::bounds(state.rect)))
        } else {
            grip_input(state.grip())
        };
        surface.set_input_region(Some(&input));
    }
    if let Some(area) = win.child() {
        area.queue_draw();
    }
    if let Some(hud) = hud
        && let Some(deck) = state.local_deck()
    {
        hud.set_margin(Edge::Left, deck.x);
        hud.set_margin(Edge::Top, deck.y);
    }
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
    let session = state.clone();
    area.set_draw_func(move |_, ctx, w, h| {
        let mut controller = session.borrow_mut();
        if let Err(err) = paint(ctx, &mut controller, w, h) {
            eprintln!("[shotori] record frame: {err}");
        }
    });
    win.set_child(Some(&area));
    win.present();
    refresh(&win, None, &state.borrow());
    Ok(win)
}

pub(super) fn attach_drag(
    win: &gtk::Window,
    hud: Option<&gtk::Window>,
    state: Rc<RefCell<Controller>>,
) {
    let drag = gtk::GestureDrag::new();
    let session = state.clone();
    let start = Rc::new(Cell::new((0., 0.)));
    let origin = start.clone();
    drag.connect_drag_begin(move |g, x, y| {
        origin.set((x, y));
        let mut s = session.borrow_mut();
        let r = s.rect;
        if s.ink.drawing() && !s.finalizing {
            s.ink.press(r, x, y);
            if let Some(widget) = g.widget().and_then(|w| w.first_child()) {
                widget.queue_draw();
            }
        }
    });
    let active = Rc::new(Cell::new(false));
    let window = win.downgrade();
    let deck = hud.filter(|_| state.borrow().local_hud).cloned();
    let motion = move |g: &gtk::GestureDrag, x, y, released| {
        if state.borrow().ink.drawing() {
            let mut s = state.borrow_mut();
            let r = s.rect;
            if !s.finalizing {
                let (sx, sy) = start.get();
                s.ink.motion(r, sx + x, sy + y, released);
                if let Some(widget) = g.widget().and_then(|w| w.first_child()) {
                    widget.queue_draw();
                }
            }
            return;
        }
        if !state.borrow_mut().drag_motion((x, y), released) || active.replace(true) {
            return;
        }
        if let Some(win) = window.upgrade() {
            drive_drag(&win, deck.clone(), state.clone(), active.clone());
        }
    };
    let update = motion.clone();
    drag.connect_drag_update(move |g, x, y| update(g, x, y, false));
    let end = motion.clone();
    drag.connect_drag_end(move |g, x, y| end(g, x, y, true));
    drag.connect_cancel(move |g, _| motion(g, 0., 0., true));
    win.add_controller(drag);
}

// The old IPC timer and capture acknowledgement limited the outline to
// 17 moves/s at 60 Hz. Coalesce motion on the GTK frame clock instead.
fn drive_drag(
    win: &gtk::Window,
    deck: Option<gtk::Window>,
    session: Rc<RefCell<Controller>>,
    active: Rc<Cell<bool>>,
) {
    let pending = RefCell::new(std::collections::VecDeque::<(i64, (i32, i32))>::new());
    let last = Cell::new(None::<Instant>);
    win.add_tick_callback(move |win, clock| {
        let mut state = session.borrow_mut();
        let mut pending = pending.borrow_mut();
        while let Some(&(id, origin)) = pending.front() {
            if let Some(timing) = clock.timings(id) {
                if !timing.is_complete() {
                    break;
                }
                let time = timing.presentation_time();
                if time > 0 {
                    state.publish_crop(CropUpdate::Presented {
                        origin,
                        pts_ns: time as u64 * 1000,
                    });
                }
            }
            pending.pop_front();
        }
        if state.advance_drag() {
            if last.get().is_none() {
                state.publish_crop(CropUpdate::Moving);
                // Layer-shell cannot atomically reposition the independent HUD
                // with the outline. A one-frame lag can burn it into the crop.
                if let Some(hud) = &deck {
                    hud.set_visible(false);
                }
            }
            refresh(win, None, &state);
            pending.push_back((clock.frame_counter(), (state.rect.x, state.rect.y)));
            last.set(Some(Instant::now()));
        } else if last
            .get()
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(65))
        {
            if last.get().is_some() {
                state.publish_crop(CropUpdate::Positioned((state.rect.x, state.rect.y)));
                refresh(win, deck.as_ref(), &state);
                if let Some(hud) = &deck {
                    hud.present();
                }
            }
            active.set(false);
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_grip_receives_pointer_events() {
        let rect = model::session::ScrollRect {
            x: 20,
            y: 40,
            width: 80,
            height: 60,
        };
        let input = super::grip_input(model::placement::record_grab_chip(rect, (800, 600), None));
        assert!(input.contains_point(60, 25));
        assert!(!super::grip_input(None).contains_point(60, 25));
        for (x, y) in [
            (19, 30),
            (50, 39),
            (100, 40),
            (30, 90),
            (101, 91),
            (60, 37),
            (50, 50),
            (0, 0),
        ] {
            assert!(!input.contains_point(x, y));
        }
    }
}
