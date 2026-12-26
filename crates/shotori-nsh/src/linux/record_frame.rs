//! Route drags to either the external grip or the laser pointer.
use super::scroll_frame::{color, grip_input};
use super::*;
use crate::record::Controller;
use ::record::CropUpdate;
use gtk::cairo::Context as Paint;
use std::time::{Duration, Instant};

use geometry::{Bounds, Pixels, point, px, size};
use model::laser::Laser;
use model::session::ScrollRect;

fn paint_laser(ctx: &Paint, r: ScrollRect, laser: &Laser, now: Instant) -> Result<()> {
    let Some((head, alpha)) = laser.dot(now) else {
        return Ok(());
    };
    ctx.save()?;
    ctx.rectangle(r.x.into(), r.y.into(), r.width.into(), r.height.into());
    ctx.clip();

    // The frame is still transparent here. Replace coverage within each
    // band so overlapping round caps never accumulate into bright beads.
    ctx.set_operator(gtk::cairo::Operator::Source);
    ctx.set_line_cap(gtk::cairo::LineCap::Round);
    for (width, green, blue, strength) in [
        (14., 0., 0., 0.10),
        (8., 0., 0., 0.32),
        (4., 0., 0., 0.95),
        (1.5, 0.65, 0.55, 1.),
    ] {
        for (from, to, intensity) in laser.segments(now) {
            ctx.set_line_width(width * (0.35 + 0.65 * intensity));
            ctx.set_source_rgba(1., green, blue, strength * intensity);
            ctx.move_to(from.x, from.y);
            ctx.line_to(to.x, to.y);
            ctx.stroke()?;
        }
    }

    ctx.set_operator(gtk::cairo::Operator::Over);
    let (x, y) = (head.x, head.y);
    const RADIUS: f64 = 22.;
    let glow = gtk::cairo::RadialGradient::new(x, y, 0., x, y, RADIUS);
    for (radius, g, b, a) in [
        (0., 1., 1., 1.),
        (0.12, 1., 1., 1.),
        (0.21, 0., 0., 1.),
        (0.45, 0., 0., 0.45),
        (1., 0., 0., 0.),
    ] {
        glow.add_color_stop_rgba(radius, 1., g, b, a * alpha);
    }
    ctx.set_source(&glow)?;
    ctx.rectangle(x - RADIUS, y - RADIUS, RADIUS * 2., RADIUS * 2.);
    ctx.fill()?;
    ctx.restore()?;
    Ok(())
}

fn bounds(r: ScrollRect) -> Bounds<Pixels> {
    Bounds::new(
        point(px(r.x as f32), px(r.y as f32)),
        size(px(r.width as f32), px(r.height as f32)),
    )
}

fn paint(ctx: &Paint, controller: &Controller, width: i32, height: i32) -> Result<()> {
    ctx.set_operator(gtk::cairo::Operator::Clear);
    ctx.paint()?;
    if controller.finalizing {
        return Ok(());
    }
    ctx.set_operator(gtk::cairo::Operator::Over);
    paint_laser(ctx, controller.rect, &controller.laser, Instant::now())?;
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
    if !controller.laser.enabled()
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
    color(ctx, theme.capsule_border());
    ctx.stroke_preserve()?;
    ctx.set_line_width(h - 2.);
    color(ctx, theme.capsule_sheet_surface());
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
        let drawing = state.laser.enabled() && !state.finalizing;
        win.set_cursor_from_name(Some(if drawing { "crosshair" } else { "move" }));
        let input = if drawing {
            grip_input(Some(bounds(state.rect)))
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
        let controller = session.borrow();
        if let Err(err) = paint(ctx, &controller, w, h) {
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
        if s.laser.enabled() && !s.finalizing {
            s.laser.begin(point(x, y));
            if let Some(widget) = g.widget().and_then(|w| w.first_child()) {
                widget.queue_draw();
            }
        }
    });
    let active = Rc::new(Cell::new(false));
    let window = win.downgrade();
    let deck = hud.filter(|_| state.borrow().local_hud).cloned();
    let motion = move |g: &gtk::GestureDrag, offset: Option<(f64, f64)>, released| {
        if state.borrow().laser.enabled() {
            let mut s = state.borrow_mut();
            if !s.finalizing {
                let now = Instant::now();
                // Cancellation has no final coordinates. Returning to the
                // press origin would draw a stray line across the recording.
                if let Some((x, y)) = offset {
                    let (sx, sy) = start.get();
                    s.laser.move_to(point(sx + x, sy + y), now);
                }
                if released {
                    s.laser.release(now);
                }
                if let Some(widget) = g.widget().and_then(|w| w.first_child()) {
                    widget.queue_draw();
                }
            }
            return;
        }
        if !state
            .borrow_mut()
            .drag_motion(offset.unwrap_or_default(), released)
            || active.replace(true)
        {
            return;
        }
        if let Some(win) = window.upgrade() {
            drive_drag(&win, deck.clone(), state.clone(), active.clone());
        }
    };
    let update = motion.clone();
    drag.connect_drag_update(move |g, x, y| update(g, Some((x, y)), false));
    let end = motion.clone();
    drag.connect_drag_end(move |g, x, y| end(g, Some((x, y)), true));
    drag.connect_cancel(move |g, _| motion(g, None, true));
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
                    state.reveal_hud();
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
    use super::gtk::cairo::{Format, ImageSurface};
    use super::{Instant, Laser, Paint, ScrollRect, paint_laser, point};
    use std::time::Duration;

    #[test]
    fn laser_paints_a_continuous_fading_trail_clipped_to_the_crop() -> super::Result<()> {
        let mut laser = Laser::default();
        let now = Instant::now();
        laser.toggle();
        laser.begin(point(40., 40.));
        laser.move_to(point(160., 40.), now);
        laser.release(now);
        let rect = ScrollRect {
            x: 32,
            y: 36,
            width: 112,
            height: 8,
        };
        let mut samples = Vec::new();
        for elapsed in [0, 425, 850] {
            let mut surface = ImageSurface::create(Format::A8, 240, 100)?;
            let ctx = Paint::new(&surface)?;
            ctx.scale(1.25, 1.25);
            paint_laser(&ctx, rect, &laser, now + Duration::from_millis(elapsed))?;
            drop(ctx);
            let stride = surface.stride() as usize;
            let data = surface.data()?;
            let alpha = |x: usize, y: usize| data[y * stride + x];
            assert_eq!(alpha(100, 44), 0);
            assert_eq!(alpha(180, 50), 0);
            if elapsed == 0 {
                assert!((50..180).all(|x| alpha(x, 50) > 200));
            }
            samples.push(alpha(100, 50));
        }
        assert!(samples[0] > samples[1] && samples[1] > 0);
        assert_eq!(samples[2], 0);
        Ok(())
    }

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
