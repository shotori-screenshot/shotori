//! Single-output drag preview. The connection that acquires the
//! implicit grab keeps dispatching while gpui creates its first GPU device.
mod badge;
mod draw;
mod keys;

use crate::model::session::ScreenshotSession;
use crate::platform::{capture::Capture, wayland_wait};
use anyhow::{Context, ensure};
use gpui_kit::{App, Entity, Pixels, Point, Window, point, px};
use std::{thread, time::Duration};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_compositor, wl_keyboard, wl_output, wl_pointer, wl_region, wl_registry,
        wl_seat, wl_shm, wl_shm_pool, wl_subcompositor, wl_subsurface, wl_surface,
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

struct State {
    output: String,
    configured: Option<(u32, u32)>,
    seat_ready: bool,
    cursor: Option<cursor::WpCursorShapeDeviceV1>,
    scene: Option<draw::Scene>,
    pointer: Point<Pixels>,
    start: Option<Point<Pixels>>,
    session: ScreenshotSession,
    keys: keys::Keys,
    scroll: f64,
    released: bool,
    cancelled: bool,
    limits: Point<Pixels>,
}

pub enum Start {
    Cancelled,
    Drag(Drag),
}

type Completed = (State, Connection, wayland_client::EventQueue<State>);
pub struct Drag(thread::JoinHandle<anyhow::Result<Completed>>);

pub fn eligible() -> bool {
    let settings = crate::model::settings::current();
    let cfg = settings.capture();
    !super::e2e::needs_editor() && !cfg.crosshair && !(cfg.loupe && cfg.loupe_on_select)
}

/// Only plain interactive sessions can delegate their first press.
pub fn start(
    c: &Capture,
    snaps: Vec<crate::platform::windowsnap::SnapRect>,
) -> anyhow::Result<Start> {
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
        scene: None,
        pointer: Point::default(),
        start: None,
        session: ScreenshotSession::new(vec![std::sync::Arc::new(c.geometry_only())], snaps),
        keys: keys::Keys::default(),
        scroll: 0.,
        released: false,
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
    let scene = draw::Scene::new(c, surface, &globals, q, w, h)?;
    ensure!(
        wayland_wait::dispatch_until(&conn, &mut queue, &mut state, Duration::from_secs(3), |s| s
            .configured
            .is_some()
            || s.cancelled)?
            && state.configured == Some((w as u32, h as u32))
            && !state.cancelled,
        "unexpected layer geometry"
    );
    scene.paint(None, None, q);
    state.scene = Some(scene);
    conn.flush()?;
    crate::boot_mark("preview committed");
    if crate::model::settings::current().smart_region() && c.width >= 3 && c.height >= 3 {
        let detector =
            crate::model::regiondetect::RegionDetector::analyze(&c.rgba, c.width, c.height);
        state.session.set_region_detector(&c.output_name, detector);
    }
    while !wayland_wait::dispatch_until(
        &conn,
        &mut queue,
        &mut state,
        Duration::from_secs(60),
        |s| s.start.is_some() || s.released || s.cancelled,
    )? {}
    if state.cancelled {
        return Ok(Start::Cancelled);
    }
    if state.start.is_some() {
        crate::boot_mark("preview press");
    } else {
        crate::boot_mark("preview shortcut");
    }
    let worker = thread::Builder::new()
        .name("shotori-drag".into())
        .spawn(move || {
            while !wayland_wait::dispatch_until(
                &conn,
                &mut queue,
                &mut state,
                Duration::from_secs(60),
                |s| s.released || s.cancelled,
            )? {}
            Ok((state, conn, queue))
        })?;
    Ok(Start::Drag(Drag(worker)))
}

impl Drag {
    /// This runs inside the first open_window callback, after GPU setup
    /// but before gpui can map a frame that would obscure the native drag.
    pub fn handoff(
        self,
        name: &str,
        session: &Entity<ScreenshotSession>,
        window: &mut Window,
        cx: &mut App,
    ) -> anyhow::Result<()> {
        crate::boot_mark("preview editor ready");
        let (mut state, conn, mut queue) = self
            .0
            .join()
            .map_err(|_| anyhow::anyhow!("preview worker failed"))??;
        // A short drag may finish before Vulkan is ready. Drain keyboard
        // events queued since the release before transferring focus.
        wayland_wait::roundtrip(&conn, &mut queue, &mut state)?;
        if state.cancelled {
            window.remove_window();
            cx.quit();
            return Ok(());
        }
        let keys = state.keys;
        session.update(cx, |s, cx| {
            s.adopt_preview(state.session);
            if let Some(start) = state.start {
                s.pointer_down(name, start, false, false);
                s.pointer_up(name, state.pointer, false);
            }
            cx.notify();
        });
        crate::boot_mark("preview selection transferred");
        // The initial layout callback may precede the first buffer attach.
        // Keep the native frame until the subsequent redraw cycle.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |window, cx| {
                drop(conn);
                match keys.strokes() {
                    Ok(strokes) => {
                        for stroke in strokes {
                            window.dispatch_keystroke(stroke, cx);
                        }
                    }
                    Err(err) => eprintln!("[shotori] preview shortcut: {err:#}"),
                }
                crate::boot_mark("preview retired");
            })
        });
        Ok(())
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
            if !s.seat_ready && s.scene.is_some() {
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
        match s.keys.event(e) {
            Some(true) => s.cancelled = true,
            Some(false) if s.start.is_none() => s.released = true,
            _ => {}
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
        q: &QueueHandle<Self>,
    ) {
        use wl_pointer::{ButtonState::*, Event::*};
        if s.cancelled || s.released {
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
                s.session.pointer_move(&s.output, s.pointer, false);
                s.session.hover_at(&s.output, s.pointer);
            }
            Button {
                button: 0x110,
                state: WEnum::Value(Pressed),
                ..
            } => {
                s.start = Some(s.pointer);
                s.session.begin(&s.output, s.pointer);
            }
            Button {
                button: 0x110,
                state: WEnum::Value(Released),
                ..
            } if s.start.is_some() => {
                s.session.end(&s.output, s.pointer);
                s.released = true;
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
            } if s.start.is_none() => {
                s.scroll += (-value * 3. / 40.).clamp(-1., 1.);
                if s.scroll.abs() >= 1. {
                    let step = s.scroll.signum();
                    s.scroll -= step;
                    s.session.smart_step(step as i32);
                }
            }
            Frame => {}
            _ => return,
        }
        if matches!(e, Frame | Button { .. })
            && let Some(scene) = &s.scene
        {
            scene.paint(
                s.session.local_bounds(&s.output),
                s.session.hover_bounds(&s.output),
                q,
            );
        }
    }
}

delegate_noop!(State: ignore wl_buffer::WlBuffer);
delegate_noop!(State: ignore wl_compositor::WlCompositor);
delegate_noop!(State: ignore wl_region::WlRegion);
delegate_noop!(State: ignore wl_shm::WlShm);
delegate_noop!(State: ignore wl_shm_pool::WlShmPool);
delegate_noop!(State: ignore wl_subcompositor::WlSubcompositor);
delegate_noop!(State: ignore wl_subsurface::WlSubsurface);
delegate_noop!(State: ignore wl_surface::WlSurface);
delegate_noop!(State: ignore wp_viewporter::WpViewporter);
delegate_noop!(State: ignore wp_viewport::WpViewport);
delegate_noop!(State: ignore cursor::WpCursorShapeDeviceV1);
delegate_noop!(State: ignore cursors::WpCursorShapeManagerV1);
delegate_noop!(State: ignore shell::ZwlrLayerShellV1);
