//! Layer-shell has no owner-window dismissal. While a menu is up, a
//! transparent surface below it catches the first outside press.
use super::*;
use crate::pins::{
    Command,
    popup::{self, Badge, Panel},
};
use async_channel::{Receiver, Sender};

struct Floating {
    window: gtk::Window,
    app: Rc<AppView>,
    outside: Option<gtk::Window>,
}
impl Drop for Floating {
    fn drop(&mut self) {
        self.window.destroy();
        self.app.stop();
        if let Some(surface) = self.outside.take() {
            surface.destroy();
        }
    }
}

fn layer(monitor: &gdk::Monitor) -> gtk::Window {
    let win = gtk::Window::builder().decorated(false).build();
    win.init_layer_shell();
    win.set_monitor(Some(monitor));
    win.set_namespace(Some("shotori-pin-popup"));
    win.set_layer(Layer::Overlay);
    win.set_keyboard_mode(KeyboardMode::None);
    win.set_exclusive_zone(-1);
    win.set_anchor(Edge::Top, true);
    win.set_anchor(Edge::Left, true);
    win.add_css_class("shotori-pin-popup");
    win
}

fn outside(monitor: &gdk::Monitor, tx: &Sender<Command>) -> gtk::Window {
    let win = layer(monitor);
    win.set_anchor(Edge::Right, true);
    win.set_anchor(Edge::Bottom, true);
    let area = gtk::DrawingArea::new();
    area.set_draw_func(|_, ctx, _, _| {
        ctx.set_operator(gtk::cairo::Operator::Clear);
        if let Err(e) = ctx.paint() {
            eprintln!("[shotori] pin menu backing: {e}");
        }
    });
    win.set_child(Some(&area));
    let click = gtk::GestureClick::new();
    click.set_propagation_phase(gtk::PropagationPhase::Capture);
    click.set_button(0);
    let tx = tx.clone();
    click.connect_pressed(move |_, _, _, _| popup::dismiss(&tx));
    win.add_controller(click);
    win.present();
    win
}

impl Floating {
    fn place(&self, owner: &gtk::Window, at: Option<(f32, f32)>, size: (i32, i32)) {
        let Some(monitor) = self.window.monitor() else {
            return;
        };
        let bounds = monitor.geometry();
        let (w, h) = owner.default_size();
        let pos = (owner.margin(Edge::Left), owner.margin(Edge::Top), w, h);
        let (x, y) = model::pin::popup_origin((bounds.width(), bounds.height()), pos, at, size);
        self.window.set_margin(Edge::Left, x);
        self.window.set_margin(Edge::Top, y);
        self.window
            .set_default_size(size.0.min(bounds.width()), size.1.min(bounds.height()));
    }
    fn open(
        owner: &gtk::Window,
        panel: Panel,
        menu: Option<((f32, f32), &Sender<Command>)>,
    ) -> Result<Self> {
        let monitor = owner.monitor().context("pin monitor disconnected")?;
        let window = layer(&monitor);
        let app = AppView::new(Default::default());
        window.set_child(Some(&app.widget()));
        let outside = menu.map(|(_, tx)| outside(&monitor, tx));
        if let Some((_, tx)) = menu {
            window.set_keyboard_mode(KeyboardMode::Exclusive);
            let key = gtk::EventControllerKey::new();
            key.set_propagation_phase(gtk::PropagationPhase::Capture);
            let tx = tx.clone();
            key.connect_key_pressed(move |_, k, _, _| {
                if k == gdk::Key::Escape {
                    popup::dismiss(&tx);
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            });
            window.add_controller(key);
        } else {
            window.connect_realize(|win| {
                if let Some(surface) = win.surface() {
                    surface.set_input_region(Some(&gtk::cairo::Region::create()));
                }
            });
        }
        let overlay = Self {
            window,
            app,
            outside,
        };
        overlay.place(owner, menu.map(|m| m.0), panel.size);
        overlay.app.load(App::Rust(panel.root));
        overlay.window.present();
        Ok(overlay)
    }
}

#[derive(Default)]
pub(super) struct Panels {
    menu: RefCell<Option<Floating>>,
    badge: RefCell<Option<Badge<Floating>>>,
}
impl Panels {
    pub fn attach(
        owner: &gtk::Window,
        rx: Receiver<Option<String>>,
        tx: &Sender<Command>,
    ) -> Rc<Self> {
        let panels = Rc::new(Self::default());
        let weak = Rc::downgrade(&panels);
        let close = tx.clone();
        owner.connect_unmap(move |_| {
            if let Some(active) = weak.upgrade() {
                active.badge.take();
                if active.menu.take().is_some() {
                    popup::dismiss(&close);
                }
            }
        });
        let window = owner.downgrade();
        let weak = Rc::downgrade(&panels);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(label) = rx.recv().await {
                let (Some(owner), Some(active)) = (window.upgrade(), weak.upgrade()) else {
                    break;
                };
                let Some(label) = label else {
                    active.badge.take();
                    continue;
                };
                if !owner.is_visible() || active.menu.borrow().is_some() {
                    continue;
                }
                let first = active.badge.borrow().is_none();
                if let Err(e) = Badge::show(
                    &mut active.badge.borrow_mut(),
                    label,
                    |panel| Floating::open(&owner, panel, None),
                    |win, sz| {
                        win.place(&owner, None, sz);
                        Ok(())
                    },
                ) {
                    eprintln!("[shotori] pin badge: {e}");
                    continue;
                }
                if first {
                    let weak = weak.clone();
                    glib::timeout_add_local(std::time::Duration::from_millis(80), move || {
                        if let Some(active) = weak.upgrade() {
                            if active.badge.borrow().as_ref().is_some_and(|b| !b.expired()) {
                                return glib::ControlFlow::Continue;
                            }
                            active.badge.take();
                        }
                        glib::ControlFlow::Break
                    });
                }
            }
        });
        panels
    }
    pub fn menu(
        &self,
        owner: &gtk::Window,
        at: Option<(f32, f32)>,
        pin: &crate::pins::Pin,
        tx: &Sender<Command>,
        unlock: bool,
    ) -> Result<()> {
        self.badge.take();
        self.menu.take();
        if let Some(pos) = at {
            let image = pin.insets.image(0, 0, owner.width(), owner.height());
            let panel = popup::menu(
                pin,
                (image.size.width.into(), image.size.height.into()),
                tx,
                unlock,
            );
            self.menu
                .replace(Some(Floating::open(owner, panel, Some((pos, tx)))?));
        }
        Ok(())
    }
}
