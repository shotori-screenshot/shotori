//! A static layer covers startup only. It never renders a selection.
//! Wayland keeps delivering motion and release to the press surface, so
//! an early press keeps this connection alive behind the editor until up.
mod draw;
mod keys;

use crate::model::session::ScreenshotSession;
use crate::platform::{capture::Capture, wayland_wait};
use anyhow::{Context, ensure};
use async_channel::{Receiver, Sender};
use gpui_kit::{App, Entity, Pixels, Point, Window, point, px};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm,
        wl_shm_pool, wl_surface,
    },
};
use wayland_protocols::wp::{
    cursor_shape::v1::client::{
        wp_cursor_shape_device_v1 as cursor, wp_cursor_shape_manager_v1 as cursors,
    },
    viewporter::client::{wp_viewport, wp_viewporter},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1 as shell, zwlr_layer_surface_v1 as layer,
};

fn shm_file() -> std::io::Result<std::fs::File> {
    use rustix::fs::{MemfdFlags, memfd_create};
    Ok(memfd_create("shotori-preview", MemfdFlags::CLOEXEC)?.into())
}

enum Input {
    Move(Point<Pixels>),
    Down(Point<Pixels>),
    Up(Point<Pixels>),
    Scroll(i32),
    Cancel,
    Escape,
    Keys(keys::Keys),
}

struct State {
    output: String,
    configured: Option<(u32, u32)>,
    seat_ready: bool,
    cursor: Option<cursor::WpCursorShapeDeviceV1>,
    pointer: Point<Pixels>,
    held: bool,
    events: Sender<Input>,
    keys: keys::Keys,
    scroll: f64,
    cancelled: bool,
    limits: Point<Pixels>,
}

pub struct Preview {
    output: String,
    events: Receiver<Input>,
    mapped: Arc<AtomicBool>,
}

pub fn start(c: Arc<Capture>) -> Option<Preview> {
    if super::e2e::needs_editor() {
        return None;
    }
    // The window never waits on the producer. Bound queued input during
    // slow driver startup without dropping the press or release.
    let (tx, events) = async_channel::bounded(256);
    let mapped = Arc::new(AtomicBool::new(false));
    let ready = mapped.clone();
    let output = c.output_name.clone();
    let worker = thread::Builder::new()
        .name("shotori-preview".into())
        .spawn(move || {
            if let Err(err) = show(c, tx, ready) {
                eprintln!("[shotori] preview unavailable: {err:#}");
            }
        });
    if let Err(err) = worker {
        eprintln!("[shotori] preview thread: {err}");
        return None;
    }
    Some(Preview {
        output,
        events,
        mapped,
    })
}

fn show(c: Arc<Capture>, events: Sender<Input>, mapped: Arc<AtomicBool>) -> anyhow::Result<()> {
    let (w, h) = c.logical_size.context("missing logical output geometry")?;
    ensure!(
        w > 0 && h > 0 && c.width >= w as u32 && c.height >= h as u32,
        "unsupported output geometry"
    );
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
    let q = &queue.handle();
    let mut state = State {
        output: String::new(),
        configured: None,
        seat_ready: false,
        cursor: None,
        events,
        pointer: Point::default(),
        held: false,
        keys: keys::Keys::default(),
        scroll: 0.,
        cancelled: false,
        limits: point(px(w as f32), px(h as f32)),
    };
    let output: wl_output::WlOutput = globals.bind(q, 4..=4, ())?;
    let seat: wl_seat::WlSeat = globals.bind(q, 5..=5, ())?;
    let comp: wl_compositor::WlCompositor = globals.bind(q, 1..=1, ())?;
    let manager: shell::ZwlrLayerShellV1 = globals.bind(q, 1..=1, ())?;
    wayland_wait::roundtrip(&conn, &mut queue, &mut state)?;
    ensure!(
        state.output == c.output_name && state.seat_ready,
        "output or seat unavailable"
    );
    let pointer = seat.get_pointer(q, ());
    seat.get_keyboard(q, ());
    let shapes: cursors::WpCursorShapeManagerV1 = globals.bind(q, 1..=1, ())?;
    state.cursor = Some(shapes.get_pointer(&pointer, q, ()));
    let surface = comp.create_surface(q, ());
    let role = manager.get_layer_surface(
        &surface,
        Some(&output),
        shell::Layer::Overlay,
        "shotori-overlay".into(),
        q,
        (),
    );
    role.set_anchor(layer::Anchor::all());
    role.set_exclusive_zone(-1);
    role.set_keyboard_interactivity(layer::KeyboardInteractivity::Exclusive);
    surface.commit();
    conn.flush()?;
    draw::attach(&c, &surface, &globals, q, w, h)?;
    drop(c);
    ensure!(
        wayland_wait::dispatch_until(&conn, &mut queue, &mut state, Duration::from_secs(3), |s| s
            .configured
            .is_some()
            || s.cancelled)?
            && state.configured == Some((w as u32, h as u32))
            && !state.cancelled,
        "unexpected layer geometry"
    );
    if mapped.load(Ordering::Acquire) || state.events.is_closed() {
        return Ok(());
    }
    surface.commit();
    conn.flush()?;
    crate::boot_mark("preview committed");

    // A quiet seat produces no Wayland wakeup when the editor maps.
    // Check the retirement flag on this worker, never block the gpui loop.
    while !state.cancelled && !state.events.is_closed() {
        if mapped.load(Ordering::Acquire) && !state.held {
            // Catch a press queued just before focus moved to the editor.
            wayland_wait::roundtrip(&conn, &mut queue, &mut state)?;
            if !state.held {
                break;
            }
        }
        wayland_wait::dispatch_until(
            &conn,
            &mut queue,
            &mut state,
            Duration::from_millis(5),
            |s| s.cancelled || s.events.is_closed() || (mapped.load(Ordering::Acquire) && !s.held),
        )?;
    }
    if state.cancelled {
        state.emit(Input::Cancel);
    } else {
        let keys = std::mem::take(&mut state.keys);
        state.emit(Input::Keys(keys));
    }
    crate::boot_mark("preview retired");
    Ok(())
}

impl State {
    fn emit(&self, input: Input) {
        // Closing the editor drops the receiver and ends the preview.
        drop(self.events.send_blocking(input));
    }
}

impl Input {
    fn apply(self, output: &str, session: &mut ScreenshotSession) {
        match self {
            Self::Down(p) => session.pointer_down(output, p, false, false),
            Self::Move(p) => {
                session.pointer_move(output, p, false);
                session.hover_at(output, p);
            }
            Self::Up(p) => session.pointer_up(output, p, false),
            Self::Scroll(step) => {
                session.smart_step(step);
            }
            Self::Escape => {
                session.escape_interaction();
            }
            Self::Cancel | Self::Keys(_) => {}
        }
    }

    fn deliver(
        self,
        output: &str,
        session: &Entity<ScreenshotSession>,
        window: &mut Window,
        cx: &mut App,
    ) {
        match self {
            Input::Cancel => {
                window.remove_window();
                cx.quit();
            }
            Input::Keys(keys) => match keys.strokes() {
                Ok(strokes) => {
                    for stroke in strokes {
                        window.dispatch_keystroke(stroke, cx);
                    }
                }
                Err(err) => eprintln!("[shotori] preview shortcut: {err:#}"),
            },
            event => session.update(cx, |s, cx| {
                event.apply(output, s);
                cx.notify();
            }),
        }
    }
}

impl Preview {
    pub fn handoff(self, session: Entity<ScreenshotSession>, window: &mut Window, cx: &mut App) {
        let Self {
            output,
            events,
            mapped,
        } = self;
        crate::boot_mark("preview editor ready");
        // Apply the queued pointer prefix before the first layout. A fast
        // drag can already have ended, so the first frame needs the toolbar.
        for _ in 0..events.len() {
            let Ok(input) = events.try_recv() else {
                break;
            };
            input.deliver(&output, &session, window, cx);
        }
        // The first callback can precede gpui's first buffer attach.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, _| {
                mapped.store(true, Ordering::Release);
                crate::boot_mark("editor frame callback");
            })
        });
        window
            .spawn(cx, async move |cx| {
                while let Ok(input) = events.recv().await {
                    if cx
                        .update(|window, cx| input.deliver(&output, &session, window, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        s: &mut Self,
        _: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        data: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if matches!(e, wl_registry::Event::GlobalRemove { .. })
            && !data.with_list(|list| list.iter().any(|g| g.interface == "wl_output"))
        {
            s.cancelled = true;
        }
    }
}
impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_output::WlOutput,
        e: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = e {
            s.output = name;
        }
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_seat::WlSeat,
        e: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = e
        {
            s.seat_ready = c.contains(wl_seat::Capability::Keyboard | wl_seat::Capability::Pointer);
            if !s.seat_ready && s.configured.is_some() {
                s.cancelled = true;
            }
        }
    }
}
impl Dispatch<layer::ZwlrLayerSurfaceV1, ()> for State {
    fn event(
        s: &mut Self,
        l: &layer::ZwlrLayerSurfaceV1,
        e: layer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            layer::Event::Configure {
                serial,
                width,
                height,
            } => {
                l.ack_configure(serial);
                if s.configured
                    .replace((width, height))
                    .is_some_and(|old| old != (width, height))
                {
                    s.cancelled = true;
                }
            }
            layer::Event::Closed => s.cancelled = true,
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        e: wl_keyboard::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if s.keys.event(e) == Some(true) {
            if s.held {
                s.emit(Input::Escape);
            } else {
                s.cancelled = true;
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        s: &mut Self,
        _: &wl_pointer::WlPointer,
        e: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_pointer::{ButtonState::*, Event::*};
        if s.cancelled {
            return;
        }
        match e {
            Enter {
                surface_x,
                surface_y,
                ..
            }
            | Motion {
                surface_x,
                surface_y,
                ..
            } => {
                if let Enter { serial, .. } = e
                    && let Some(cursor) = &s.cursor
                {
                    cursor.set_shape(serial, cursor::Shape::Crosshair);
                }
                s.pointer = point(
                    px(surface_x as f32).clamp(px(0.), s.limits.x),
                    px(surface_y as f32).clamp(px(0.), s.limits.y),
                );
                s.emit(Input::Move(s.pointer));
            }
            Button {
                button: 0x110,
                state: WEnum::Value(Pressed),
                ..
            } => {
                s.held = true;
                s.emit(Input::Down(s.pointer));
                crate::boot_mark("preview press");
            }
            Button {
                button: 0x110,
                state: WEnum::Value(Released),
                ..
            } if s.held => {
                s.held = false;
                s.emit(Input::Up(s.pointer));
                crate::boot_mark("preview released");
            }
            Button {
                button: 0x111,
                state: WEnum::Value(Pressed),
                ..
            } => s.cancelled = true,
            Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } if !s.held => {
                s.scroll += (-value * 3. / 40.).clamp(-1., 1.);
                if s.scroll.abs() >= 1. {
                    let step = s.scroll.signum();
                    s.scroll -= step;
                    s.emit(Input::Scroll(step as i32));
                }
            }
            _ => {}
        }
    }
}

delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wp_viewporter::WpViewporter);
delegate_noop!(State: ignore wp_viewport::WpViewport);
delegate_noop!(State: ignore cursor::WpCursorShapeDeviceV1);
delegate_noop!(State: ignore cursors::WpCursorShapeManagerV1);
delegate_noop!(State: ignore shell::ZwlrLayerShellV1);

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> ScreenshotSession {
        ScreenshotSession::new(
            vec![Arc::new(Capture::for_test((-100, 20), 1.25))],
            Vec::new(),
        )
    }

    #[test]
    fn early_reverse_drag_can_finish_before_or_after_handoff() {
        let mut s = session();
        let start = point(px(1080.), px(760.));
        let end = point(px(280.), px(200.));
        Input::Down(start).apply("test-output", &mut s);
        Input::Move(point(px(800.), px(400.))).apply("test-output", &mut s);
        assert!(s.selection().is_dragging());
        Input::Up(end).apply("test-output", &mut s);
        let b = s.local_bounds("test-output").unwrap();
        assert_eq!(b.origin, end);
        assert_eq!(b.size, gpui_kit::size(px(800.), px(560.)));
        assert_eq!(s.active_output_name(), Some("test-output"));
    }

    #[test]
    fn escape_during_preview_grab_ignores_late_release() {
        let mut s = session();
        Input::Down(point(px(10.), px(20.))).apply("test-output", &mut s);
        Input::Escape.apply("test-output", &mut s);
        Input::Up(point(px(90.), px(120.))).apply("test-output", &mut s);
        assert!(s.selection().bounds().is_none());
    }
}
