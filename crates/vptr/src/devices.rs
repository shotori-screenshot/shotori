//! Bind one seat per connection. Commands that only move the pointer
//! do not require virtual-keyboard support and vice versa.

use anyhow::{Context, Result};
use std::{
    io::{Seek, Write},
    os::fd::AsFd,
};
use wayland::diagnostics::roundtrip;

use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

/// Generated bindings for `zwp_virtual_keyboard_unstable_v1` (see
/// protocols/virtual-keyboard-unstable-v1.xml — no crates.io protocol
/// crate packages this one). Module shape mirrors wayland-protocols'
/// own `wayland_protocol!` macro: glob the core protocol in, generate
/// interface tables against ITS `__interfaces` re-exports, then the
/// client API.
mod vkbd {
    #![allow(dead_code, non_camel_case_types, non_snake_case, unused_variables)]
    #![allow(non_upper_case_globals, unused_imports, missing_docs, clippy::all)]
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/virtual-keyboard-unstable-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/virtual-keyboard-unstable-v1.xml");

    pub use zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1;
    pub use zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1;
}

pub(super) use vkbd::ZwpVirtualKeyboardV1 as Keyboard;
pub(super) type Pointer = ZwlrVirtualPointerV1;

#[derive(Default)]
struct App {
    seat: Option<WlSeat>,
    pointer: Option<ZwlrVirtualPointerManagerV1>,
    keyboard: Option<vkbd::ZwpVirtualKeyboardManagerV1>,
}

macro_rules! noop_dispatch {
    ($($t:ty),* $(,)?) => { $(
        impl Dispatch<$t, ()> for App {
            fn event(
                _: &mut Self,
                _: &$t,
                _: <$t as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )* };
}
noop_dispatch!(WlSeat, ZwlrVirtualPointerManagerV1, ZwlrVirtualPointerV1);
noop_dispatch!(
    vkbd::ZwpVirtualKeyboardManagerV1,
    vkbd::ZwpVirtualKeyboardV1
);

impl Dispatch<WlRegistry, ()> for App {
    fn event(
        app: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_seat" if app.seat.is_none() => app.seat = Some(registry.bind(name, 1, qh, ())),
            "zwlr_virtual_pointer_manager_v1" => {
                app.pointer = Some(registry.bind(name, version.min(2), qh, ()))
            }
            "zwp_virtual_keyboard_manager_v1" => {
                app.keyboard = Some(registry.bind(name, 1, qh, ()))
            }
            _ => {}
        }
    }
}

pub(super) struct Devices {
    conn: Connection,
    queue: wayland_client::EventQueue<App>,
    app: App,
}

impl Devices {
    pub fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env().context("connecting to Wayland")?;
        let queue = conn.new_event_queue();
        conn.display().get_registry(&queue.handle(), ());
        let mut devices = Self {
            conn,
            queue,
            app: App::default(),
        };
        devices.sync().context("reading the Wayland registry")?;
        Ok(devices)
    }

    pub fn sync(&mut self) -> Result<()> {
        roundtrip(&self.conn, &mut self.queue, &mut self.app)
    }

    pub fn pointer(&self) -> Result<Pointer> {
        let seat = self.app.seat.as_ref().context("missing wl_seat")?;
        let mgr = self
            .app
            .pointer
            .as_ref()
            .context("missing zwlr_virtual_pointer_manager_v1")?;
        Ok(mgr.create_virtual_pointer(Some(seat), &self.queue.handle(), ()))
    }

    pub fn keyboard(&self) -> Result<Keyboard> {
        let seat = self.app.seat.as_ref().context("missing wl_seat")?;
        let mgr = self
            .app
            .keyboard
            .as_ref()
            .context("missing zwp_virtual_keyboard_manager_v1")?;
        let kb = mgr.create_virtual_keyboard(seat, &self.queue.handle(), ());
        // The compositor resolves system XKB includes. Use a private
        // anonymous file so separate injectors never share a keymap path.
        let keymap = "xkb_keymap {\n\
                  \x20 xkb_keycodes { include \"evdev\" };\n\
                  \x20 xkb_types { include \"complete\" };\n\
                  \x20 xkb_compatibility { include \"complete\" };\n\
                  \x20 xkb_symbols { include \"pc+us\" };\n\
                  };";
        let mut file = tempfile::tempfile().context("creating anonymous XKB keymap")?;
        file.write_all(keymap.as_bytes())
            .context("writing XKB keymap")?;
        file.rewind()?;
        kb.keymap(
            wayland_client::protocol::wl_keyboard::KeymapFormat::XkbV1,
            file.as_fd(),
            keymap.len() as u32,
        );
        Ok(kb)
    }
}
