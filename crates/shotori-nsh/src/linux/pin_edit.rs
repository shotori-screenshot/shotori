//! One temporary exclusive keyboard grab for the entire board. The owner
//! remains mapped so the board never mistakes an edit for a closed pin.
use super::*;
use crate::pins::Pin;
use geometry::{Bounds, point, px, size};

pub(super) type Slot = Rc<RefCell<Option<Rc<Layer>>>>;
pub(super) struct Layer {
    owner: gtk::Window,
    window: gtk::Window,
    app: Rc<AppView>,
    pin: Rc<RefCell<Pin>>,
    slot: std::rc::Weak<RefCell<Option<Rc<Layer>>>>,
}

impl Drop for Layer {
    fn drop(&mut self) {
        self.window.destroy();
        self.app.stop();
        let mut pin = self.pin.borrow_mut();
        let finished = pin.editing.take().is_none();
        if let Some(b) = pin.placement.take() {
            self.owner
                .set_margin(Edge::Left, f32::from(b.left()).round() as i32);
            self.owner
                .set_margin(Edge::Top, f32::from(b.top()).round() as i32);
            self.owner.set_default_size(
                ((f32::from(b.right()).round() - f32::from(b.left()).round()) as i32).max(1),
                ((f32::from(b.bottom()).round() - f32::from(b.top()).round()) as i32).max(1),
            );
        }
        self.owner.set_opacity(f64::from(pin.opacity) / 100.);
        // Layer-shell does not restore keyboard focus after an exclusive
        // surface closes. Return it briefly for immediate save or re-edit.
        if finished && self.owner.is_visible() {
            self.owner.set_keyboard_mode(KeyboardMode::Exclusive);
            let owner = self.owner.downgrade();
            glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
                if let Some(win) = owner.upgrade() {
                    win.set_keyboard_mode(KeyboardMode::OnDemand);
                }
            });
        }
    }
}
impl Layer {
    fn route(&self, action: impl FnOnce(&mut Pin) -> Result<bool>) -> glib::Propagation {
        let mut pin = self.pin.borrow_mut();
        let result = action(&mut pin);
        if pin.editing.is_none()
            && let Some(slot) = self.slot.upgrade()
        {
            slot.take();
        }
        match result {
            Ok(false) => glib::Propagation::Proceed,
            Ok(true) => glib::Propagation::Stop,
            Err(e) => {
                eprintln!("[shotori] pin edit: {e:#}");
                glib::Propagation::Stop
            }
        }
    }
}

pub(super) fn cancel(slot: &Slot) {
    slot.take();
}

pub(super) fn open(slot: &Slot, owner: &gtk::Window, state: &Rc<RefCell<Pin>>) -> Result<()> {
    ensure!(
        slot.borrow().is_none() && owner.is_visible(),
        "pin editor unavailable"
    );
    let monitor = owner.monitor().context("pin monitor disconnected")?;
    let bounds = monitor.geometry();
    let anchor = Bounds::new(
        point(
            px(owner.margin(Edge::Left) as f32),
            px(owner.margin(Edge::Top) as f32),
        ),
        size(px(owner.width() as f32), px(owner.height() as f32)),
    );
    let mut pin = state.borrow_mut();
    let density = pin.target.display_scale;
    let root = pin.begin_edit(
        anchor,
        size(px(bounds.width() as f32), px(bounds.height() as f32)),
        density,
    )?;
    let edits = pin
        .editing
        .as_ref()
        .context("missing editor")?
        .inbox
        .clone();
    drop(pin);
    let win = gtk::Window::builder().decorated(false).build();
    win.init_layer_shell();
    win.set_monitor(Some(&monitor));
    win.set_namespace(Some("shotori-pin-editor"));
    win.add_css_class("shotori-pin-popup");
    win.set_layer(gtk4_layer_shell::Layer::Overlay);
    win.set_exclusive_zone(-1);
    win.set_keyboard_mode(KeyboardMode::Exclusive);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        win.set_anchor(edge, true);
    }
    win.set_default_size(bounds.width(), bounds.height());
    let app = AppView::new(Default::default());
    win.set_child(Some(&app.widget()));
    let layer = Rc::new(Layer {
        owner: owner.clone(),
        window: win.clone(),
        app,
        pin: state.clone(),
        slot: Rc::downgrade(slot),
    });
    let weak = Rc::downgrade(&layer);
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    keys.connect_key_pressed(move |_, key, _, mods| {
        use gdk::ModifierType as M;
        let Some(layer) = weak.upgrade() else {
            return glib::Propagation::Stop;
        };
        let name = match key {
            gdk::Key::Return | gdk::Key::KP_Enter => "enter".to_owned(),
            _ => key
                .name()
                .map(|n| n.to_ascii_lowercase())
                .unwrap_or_default(),
        };
        layer.route(|pin| {
            pin.edit_key(
                &name,
                mods.contains(M::CONTROL_MASK),
                mods.contains(M::SHIFT_MASK),
                mods.contains(M::ALT_MASK),
            )
        })
    });
    win.add_controller(keys);
    let (cursor, _) = track_pointer(&win);
    let weak = Rc::downgrade(&layer);
    let pointer = gtk::EventControllerLegacy::new();
    pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
    pointer.connect_event(move |ctrl, e| {
        let Some((event, x, y)) = pointer_input(ctrl, e, &cursor) else {
            return glib::Propagation::Proceed;
        };
        let Some(layer) = weak.upgrade() else {
            return glib::Propagation::Stop;
        };
        layer.route(|pin| {
            if let Some(session) = pin.editing.as_mut() {
                modifiers(session, e)
            }
            pin.pointer(event, x, y)
        })
    });
    win.add_controller(pointer);
    let weak = Rc::downgrade(&layer);
    win.connect_unmap(move |_| {
        if let Some(layer) = weak.upgrade()
            && let Some(slot) = layer.slot.upgrade()
        {
            cancel(&slot);
        }
    });
    let weak = Rc::downgrade(&layer);
    glib::MainContext::default().spawn_local(async move {
        while let Ok(action) = edits.recv().await {
            let Some(layer) = weak.upgrade() else { break };
            layer.route(|pin| {
                pin.edit_action(action)?;
                Ok(true)
            });
        }
    });
    layer.app.load(App::Rust(root));
    slot.replace(Some(layer));
    owner.set_opacity(0.);
    win.present();
    Ok(())
}
