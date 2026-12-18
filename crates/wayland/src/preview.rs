//! The press surface must survive the editor's first frame until release.
mod draw;
mod keys;
type Input = platform::preview::Input<Point<Pixels>, gpui_kit::Keystroke>;
use crate::wayland_wait;
use anyhow::{Context, ensure};
use async_channel::Sender;
use gpui_kit::{Pixels, Point, point, px};
use platform::capture::Capture;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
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

struct State {
    output: String,
    configured: Option<(u32, u32)>,
    seat_ready: bool,
    cursor: Option<cursor::WpCursorShapeDeviceV1>,
    pointer: Point<Pixels>,
    held: bool,
    events: Sender<Input>,
    keys: keys::Keys,

    cancelled: bool,
    limits: Point<Pixels>,
}

pub fn show(
    spec: platform::surface::SurfaceSpec<Point<Pixels>>,
    c: Arc<Capture>,
    dim: [u8; 4],
    events: Sender<Input>,
    mapped: Arc<AtomicBool>,
) -> anyhow::Result<()> {
    use platform::surface::{Keyboard, Level, Placement, Pointer};
    // This single-buffer path only handles interactive full-display surfaces.
    // Fall back to GPUI if the caller changes that contract.
    ensure!(
        spec.placement == Placement::FillDisplay && spec.pointer == Pointer::Interactive,
        "unsupported preview surface"
    );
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
        match spec.level {
            Level::Overlay => shell::Layer::Overlay,
            Level::Floating => shell::Layer::Top,
        },
        spec.name.into(),
        q,
        (),
    );
    role.set_anchor(layer::Anchor::all());
    role.set_exclusive_zone(-1);
    role.set_keyboard_interactivity(match spec.keyboard {
        Keyboard::Capture => layer::KeyboardInteractivity::Exclusive,
        Keyboard::None => layer::KeyboardInteractivity::None,
        Keyboard::OnDemand => anyhow::bail!("preview requires layer-shell v1 keyboard modes"),
    });
    surface.commit();
    conn.flush()?;
    draw::attach(&c, &surface, &globals, q, w, h, dim)?;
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
    platform::boot_mark("preview committed");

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
        state.emit(Input::Closed);
    } else {
        let keys = std::mem::take(&mut state.keys);
        match keys.strokes() {
            Ok(strokes) => state.emit(Input::Keys(strokes)),
            Err(err) => eprintln!("[shotori] preview shortcut: {err:#}"),
        }
    }
    platform::boot_mark("preview retired");
    Ok(())
}

impl State {
    fn emit(&self, input: Input) {
        // Closing the editor drops the receiver and ends the preview.
        drop(self.events.send_blocking(input));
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
            s.emit(Input::Escape);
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
                platform::boot_mark("preview press");
            }
            Button {
                button: 0x110,
                state: WEnum::Value(Released),
                ..
            } if s.held => {
                s.held = false;
                s.emit(Input::Up(s.pointer));
                platform::boot_mark("preview released");
            }
            Button {
                button: 0x111,
                state: WEnum::Value(Pressed),
                ..
            } => s.emit(Input::SecondaryDown),
            Axis {
                axis: WEnum::Value(wl_pointer::Axis::VerticalScroll),
                value,
                ..
            } => {
                // Match GPUI's Wayland axis units. The editor owns notch thresholds.
                s.emit(Input::Scroll {
                    position: s.pointer,
                    pixels: -value as f32 * 3.,
                });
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
