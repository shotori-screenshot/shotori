//! A fixed output-local coordinate space for all pins on one monitor.
//! GTK keeps the input union, NSH keeps keyed rasters in back-to-front order.
use super::*;
use crate::{
    canvas::pin_board::{self, Tile},
    pins::{CHIP, Command, Pin, WindowChange},
};
use desktop::pin::{ControlCommand, PinSpec};
use geometry::{Bounds, Pixels, Point, point, px, size};
use model::pin::{self, PinDrag};
use std::{collections::VecDeque, rc::Weak, sync::Arc};

type Rect = Bounds<Pixels>;
type Pos = Point<Pixels>;
type Hit = (i32, i32, i32, i32);

const MAX_CLOSED: usize = 24;
const MAX_CLOSED_BYTES: usize = 128 * 1024 * 1024;

// Shared by every output. Evict before cloning the frame and leave the
// existing stack intact if one oversize snapshot cannot fit at all.
fn reserve_closed(stack: &mut VecDeque<PinSpec>, bytes: usize) -> bool {
    let Some(remaining) = MAX_CLOSED_BYTES.checked_sub(bytes) else {
        return false;
    };
    let mut retained: usize = stack.iter().map(|p| p.rgba.len()).sum();
    while stack.len() >= MAX_CLOSED || retained > remaining {
        let Some(oldest) = stack.pop_front() else {
            break;
        };
        retained -= oldest.rgba.len();
    }
    true
}

#[derive(Default)]
struct Shared {
    editor: pin_edit::Slot,
    closed: RefCell<VecDeque<PinSpec>>,
    items: RefCell<Vec<Weak<Item>>>,
}

pub struct Board {
    shared: Rc<Shared>,
    outputs: Vec<Rc<Surface>>,
    hidden: bool,
    next: u64,
}

impl Board {
    pub fn new() -> Result<Self> {
        init_gtk()?;
        ensure!(gtk4_layer_shell::is_supported(), "pin requires layer shell");
        let css = gtk::CssProvider::new();
        // Embedded AppViews paint a second theme background under transparent content.
        css.load_from_string(
            "window.shotori-pin-popup,
             window.shotori-pin-popup .nsh-dark,
             window.shotori-pin-popup .nsh-light {background: transparent; box-shadow: none;}",
        );
        gtk::style_context_add_provider_for_display(
            &gdk::Display::default().context("no display")?,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        Ok(Self {
            shared: Default::default(),
            outputs: vec![],
            hidden: false,
            next: 0,
        })
    }

    pub fn restore(&self) -> Result<PinSpec> {
        if let Some(spec) = self.shared.closed.borrow_mut().pop_back() {
            return Ok(spec);
        }
        crate::pins::restore(|id| {
            self.shared
                .items
                .borrow()
                .iter()
                .filter_map(Weak::upgrade)
                .any(|item| item.state.borrow().history_id() == Some(id))
        })
    }

    pub fn add(&mut self, mut pin: Pin) -> Result<()> {
        let name = &pin.target.output_name;
        let output = if let Some(found) = self.outputs.iter().find(|o| o.name == *name) {
            found.clone()
        } else {
            let monitor = gdk::Display::default()
                .context("no display")?
                .monitors()
                .iter::<gdk::Monitor>()
                .flatten()
                .find(|m| m.connector().as_deref() == Some(name))
                .context("pin output disconnected")?;
            let output = Surface::new(&monitor, name.clone(), self.shared.clone());
            self.outputs.push(output.clone());
            output
        };
        pin.record_history();
        let mut local = pin.rect;
        local.origin -= point(
            px(pin.target.logical_pos.0 as f32),
            px(pin.target.logical_pos.1 as f32),
        );
        local = pin::native_rect(
            local,
            pin.target.display_scale,
            (pin.frame.width, pin.frame.height),
        );
        pin.rect.size = local.size;
        let rect = Rc::new(Cell::new(local));
        let (rx, tx) = pin.connect();
        let panels = pin_popup::Panels::attach(&output.win, rect.clone(), pin.subscribe());
        self.next += 1;
        let item = Rc::new(Item {
            id: self.next,
            rect,
            panels,
            tx,
            frame: RefCell::new(pin.frame.clone()),
            state: Rc::new(RefCell::new(pin)),
        });
        self.shared.items.borrow_mut().push(Rc::downgrade(&item));
        output.items.borrow_mut().push(item.clone());
        let weak = Rc::downgrade(&output);
        let target = Rc::downgrade(&item);
        glib::MainContext::default().spawn_local(async move {
            while let Ok(cmd) = rx.recv().await {
                let (Some(output), Some(item)) = (weak.upgrade(), target.upgrade()) else {
                    break;
                };
                if let Err(e) = output.command(&item, cmd) {
                    eprintln!("[shotori] pin: {e:#}");
                }
            }
        });
        if self.hidden {
            self.control(ControlCommand::ToggleVisibility);
        }
        output.publish();
        if !output.win.is_visible() {
            output.win.present();
        }
        Ok(())
    }

    pub fn control(&mut self, cmd: ControlCommand) {
        match cmd {
            ControlCommand::CloseAll => {
                pin_edit::cancel(&self.shared.editor);
                self.outputs.clear();
            }
            ControlCommand::ToggleVisibility => {
                pin_edit::cancel(&self.shared.editor);
                self.hidden = !self.hidden;
                for output in &self.outputs {
                    output.press.take();
                    for item in output.items.borrow().iter() {
                        item.panels.hide(&item.tx);
                    }
                    output.win.set_visible(!self.hidden);
                }
            }
            ControlCommand::UnlockAll => {
                for item in self.shared.items.borrow().iter().filter_map(Weak::upgrade) {
                    if item.state.borrow().ghost {
                        item.send(Command::UnlockOne);
                    }
                }
            }
            ControlCommand::RestoreLast => {}
        }
    }

    pub fn run(mut self, mut receive: impl FnMut(&mut Self) + 'static) {
        let main = glib::MainLoop::new(None, false);
        let stop = main.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(40), move || {
            receive(&mut self);
            self.shared
                .items
                .borrow_mut()
                .retain(|w| w.strong_count() > 0);
            self.outputs
                .retain(|o| !o.items.borrow().is_empty() && (self.hidden || o.win.is_visible()));
            if self.outputs.is_empty() {
                stop.quit();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        main.run();
    }
}

struct Item {
    id: u64,
    state: Rc<RefCell<Pin>>,
    frame: RefCell<Arc<platform::capture::Capture>>,
    rect: Rc<Cell<Rect>>,
    panels: Rc<pin_popup::Panels>,
    tx: async_channel::Sender<Command>,
}
impl Item {
    fn send(&self, cmd: Command) {
        if let Err(e) = self.tx.try_send(cmd) {
            eprintln!("[shotori] pin command: {e}");
        }
    }
    fn input(&self, screen: Rect) -> Option<Hit> {
        let pin = self.state.borrow();
        if pin.setting_up || pin.editing.is_some() {
            return None;
        }
        let (x, y, w, h) = pin::input_rect(self.rect.get());
        Some(if pin.ghost {
            let right = (f32::from(screen.right()) as i32 - CHIP).max(0);
            let bottom = (f32::from(screen.bottom()) as i32 - CHIP).max(0);
            (
                (x + w - CHIP).clamp(0, right),
                y.clamp(0, bottom),
                CHIP,
                CHIP,
            )
        } else {
            (x, y, w, h)
        })
    }
}

struct Surface {
    name: String,
    win: gtk::Window,
    app: Rc<AppView>,
    shared: Rc<Shared>,
    items: RefCell<Vec<Rc<Item>>>,
    updates: async_channel::Sender<Vec<Tile>>,
    press: Cell<Option<(u64, PinDrag)>>,
    click: Cell<Option<(u64, u32, Pos)>>,
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.items.get_mut().clear();
        self.win.destroy();
        self.app.stop();
    }
}

impl Surface {
    fn new(monitor: &gdk::Monitor, name: String, shared: Rc<Shared>) -> Rc<Self> {
        let win = gtk::Window::builder().decorated(false).build();
        win.init_layer_shell();
        win.set_monitor(Some(monitor));
        win.set_namespace(Some("shotori-pin"));
        win.add_css_class("shotori-pin-popup");
        win.set_layer(Layer::Top);
        win.set_exclusive_zone(-1);
        win.set_keyboard_mode(KeyboardMode::OnDemand);
        for edge in [Edge::Left, Edge::Top, Edge::Right, Edge::Bottom] {
            win.set_anchor(edge, true);
        }
        let bounds = monitor.geometry();
        win.set_default_size(bounds.width(), bounds.height());
        let app = AppView::new(Default::default());
        win.set_child(Some(&app.widget()));
        let (updates, rx) = async_channel::bounded(1);
        app.load(App::Rust(editor_root(pin_board::root(rx))));
        let output = Rc::new(Self {
            name,
            win,
            app,
            shared,
            updates,
            items: Default::default(),
            press: Cell::new(None),
            click: Cell::new(None),
        });
        let weak = Rc::downgrade(&output);
        output.win.connect_realize(move |_| {
            if let Some(output) = weak.upgrade() {
                output.publish()
            }
        });
        let weak = Rc::downgrade(&output);
        output.win.connect_is_active_notify(move |_| {
            if let Some(output) = weak.upgrade() {
                output.publish()
            }
        });
        output.listen();
        output
    }

    fn screen(&self) -> Rect {
        let (w, h) = if self.win.is_mapped() {
            (self.win.width(), self.win.height())
        } else {
            self.win.default_size()
        };
        Rect::new(point(px(0.), px(0.)), size(px(w as f32), px(h as f32)))
    }

    fn publish(&self) {
        let region = gtk::cairo::Region::create();
        let items = self.items.borrow();
        let mut tiles = Vec::with_capacity(items.len());
        for item in items.iter() {
            let Some((x, y, w, h)) = item.input(self.screen()) else {
                continue;
            };
            if let Err(e) = region.union_rectangle(&gtk::cairo::RectangleInt::new(x, y, w, h)) {
                eprintln!("[shotori] pin input region: {e}");
                return;
            }
            let pin = item.state.borrow();
            tiles.push(Tile {
                id: item.id,
                rect: item.rect.get(),
                frame: item.frame.borrow().clone(),
                opacity: pin.opacity,
                focus: self.win.is_active() && items.last().is_some_and(|last| last.id == item.id),
                unlock: pin.ghost.then_some((x, y)),
                actions: item.tx.clone(),
            });
        }
        if let Some(surface) = self.win.surface() {
            surface.set_input_region(Some(&region));
        }
        if let Err(e) = self.updates.force_send(tiles) {
            eprintln!("[shotori] pin scene: {e}");
        }
    }

    fn command(self: &Rc<Self>, item: &Rc<Item>, cmd: Command) -> Result<()> {
        let mut pin = item.state.borrow_mut();
        let mut rect = item.rect.get();
        let change = pin.apply_at(cmd, rect)?;
        match change {
            WindowChange::Close => {
                let mut stack = self.shared.closed.borrow_mut();
                let retain = reserve_closed(&mut stack, pin.frame.rgba.len());
                if let Some(spec) = pin.close_snapshot(rect, retain) {
                    stack.push_back(spec);
                }
                self.items.borrow_mut().retain(|p| p.id != item.id);
                self.press.take();
            }
            WindowChange::Menu(at) => {
                let unlock = self
                    .shared
                    .items
                    .borrow()
                    .iter()
                    .filter_map(Weak::upgrade)
                    .any(|other| other.id != item.id && other.state.borrow().ghost);
                if let Err(e) = item
                    .panels
                    .menu(&self.win, at, &pin, rect, &item.tx, unlock)
                {
                    pin.menu = false;
                    return Err(e);
                }
            }
            WindowChange::Edit => {
                drop(pin);
                let weak = Rc::downgrade(self);
                let target = Rc::downgrade(item);
                pin_edit::open(
                    &self.shared.editor,
                    &self.win,
                    &item.state,
                    rect,
                    move |placement| {
                        if let (Some(output), Some(item)) = (weak.upgrade(), target.upgrade()) {
                            if let Some(bounds) = placement {
                                item.rect.set(bounds);
                                item.frame.replace(item.state.borrow().display_frame());
                            }
                            output.publish();
                        }
                    },
                )?;
                self.publish();
                return Ok(());
            }
            WindowChange::Move(dx, dy) => rect.origin += point(px(dx as f32), px(dy as f32)),
            WindowChange::Resize(new) => {
                if let Some(saved) = pin.collapsed.as_mut() {
                    saved.expanded_size = rect.size;
                }
                rect.size = new;
            }
            WindowChange::Reset => {
                // A large zoom can leave the top-left corner far outside the output.
                let screen = self.screen();
                rect.size = pin.rect.size;
                rect.origin.x = rect
                    .origin
                    .x
                    .max(px(0.))
                    .min((screen.size.width - rect.size.width).max(px(0.)));
                rect.origin.y = rect
                    .origin
                    .y
                    .max(px(0.))
                    .min((screen.size.height - rect.size.height).max(px(0.)));
                pin.badge("100%".into());
            }
            WindowChange::Swap => std::mem::swap(&mut rect.size.width, &mut rect.size.height),
            WindowChange::Alpha
            | WindowChange::Input
            | WindowChange::Setup(_)
            | WindowChange::None => {}
        }
        if matches!(
            change,
            WindowChange::Move(..)
                | WindowChange::Resize(_)
                | WindowChange::Swap
                | WindowChange::Reset
        ) {
            rect.origin = pin::clamp_to_output(rect.origin, rect.size, self.screen());
            item.rect.set(rect);
        }
        if matches!(
            cmd,
            Command::Collapse
                | Command::Reset
                | Command::RotateLeft
                | Command::RotateRight
                | Command::FlipH
                | Command::FlipV
                | Command::Gray
                | Command::Invert
        ) {
            item.frame.replace(pin.display_frame());
        }
        drop(pin);
        self.publish();
        Ok(())
    }
}

impl Surface {
    fn listen(self: &Rc<Self>) {
        use gdk::ModifierType as M;
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, mods| {
            if let Some(output) = weak.upgrade()
                && let Some(item) = output.items.borrow().last()
                && let Some(name) = key.name()
                && let Some(cmd) = item.state.borrow().shortcut(
                    &name.to_ascii_lowercase(),
                    mods.contains(M::CONTROL_MASK),
                    mods.contains(M::SHIFT_MASK),
                    mods.contains(M::ALT_MASK),
                )
            {
                item.send(cmd);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        self.win.add_controller(keys);
        let (cursor, _) = track_pointer(&self.win);
        let events = gtk::EventControllerLegacy::new();
        events.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        events.connect_event(move |_, e| {
            if let Some(output) = weak.upgrade() {
                output.pointer(e, &cursor);
                // Forwarding board drags to NSH reduced presentation to one
                // frame in three at 100 Hz. The board owns these motions,
                // but press/release and idle hover still belong to GTK too.
                if e.event_type() == gdk::EventType::MotionNotify && output.press.get().is_some() {
                    // Stop also bypasses track_pointer. Keep the wheel anchor
                    // current without accepting GTK's synthetic layout replay.
                    if e.time() != gdk::CURRENT_TIME
                        && let Some(at) = e.position()
                    {
                        cursor.set(Some(at));
                    }
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        self.win.add_controller(events);
    }

    fn pointer(&self, e: &gdk::Event, cursor: &Pointer) {
        use gdk::{EventType::*, ModifierType as M};
        let mods = e.modifier_state();
        let alt = mods.contains(M::ALT_MASK);
        let pos = if e.event_type() == Scroll {
            cursor.get().or_else(|| e.position())
        } else {
            e.position()
        };
        let Some((x, y)) = pos else { return };
        let (x, y) = (x as f32, y as f32);
        let at = point(px(x), px(y));
        if matches!(e.event_type(), ButtonPress | ButtonRelease) {
            cursor.set(Some((x.into(), y.into())));
        }
        let button = e.downcast_ref::<gdk::ButtonEvent>().map(|b| b.button());
        let release = e.event_type() == ButtonRelease && button == Some(1);
        if release || e.event_type() == MotionNotify {
            if let Some((id, mut drag)) = self.press.take() {
                if let Some(item) = self.items.borrow().iter().find(|i| i.id == id) {
                    if let Some(origin) = drag.update(at) {
                        self.click.take();
                        self.move_pin(item, origin, release && !alt);
                    } else if release {
                        let pin = item.state.borrow();
                        if pin.collapsed.is_some() {
                            item.send(Command::Collapse);
                        } else if self.click.replace(Some((id, e.time(), at))).is_some_and(
                            |(last, time, p)| {
                                let d = p - at;
                                id == last
                                    && e.time().wrapping_sub(time)
                                        <= self.win.settings().gtk_double_click_time() as u32
                                    && f32::from(d.x).hypot(f32::from(d.y))
                                        <= self.win.settings().gtk_double_click_distance() as f32
                            },
                        ) {
                            self.click.take();
                            if let Some(cmd) = pin.double_click() {
                                item.send(cmd);
                            }
                        }
                    }
                }
                if !release {
                    self.press.set(Some((id, drag)));
                }
            }
            return;
        }
        if !matches!(e.event_type(), ButtonPress | Scroll) || self.press.get().is_some() {
            return;
        }
        let screen = self.screen();
        let mut items = self.items.borrow_mut();
        let Some(idx) = items.iter().rposition(|item| {
            item.input(screen).is_some_and(|(l, t, w, h)| {
                x >= l as f32 && x < (l + w) as f32 && y >= t as f32 && y < (t + h) as f32
            })
        }) else {
            return;
        };
        let item = items[idx].clone();
        let pin = item.state.borrow();
        // NSH owns the unlock button through release, including a drag away.
        if pin.ghost || pin.menu {
            return;
        }
        if let Some(scroll) = e.downcast_ref::<gdk::ScrollEvent>() {
            if pin.collapsed.is_some() {
                return;
            }
            let Some(lines) = wheel_lines(scroll.direction(), scroll.deltas().1 as f32) else {
                return;
            };
            use model::settings::PinWheelAction::*;
            match crate::pins::wheel(
                mods.contains(M::CONTROL_MASK),
                mods.contains(M::SHIFT_MASK),
                alt,
            ) {
                Some(Zoom) => {
                    let old = item.rect.get();
                    let rect = pin::zoom_at(
                        old,
                        at,
                        pin.rect.size,
                        lines,
                        model::settings::current().pin().zoom_step,
                    );
                    if rect == old {
                        return;
                    }
                    item.rect.set(rect);
                    pin.badge(format!(
                        "{:.0}%",
                        100. * f32::from(rect.size.width) / f32::from(pin.rect.size.width)
                    ));
                }
                Some(Opacity) => {
                    item.send(Command::Opacity(
                        (lines * 5.).round().clamp(-100., 100.) as i16
                    ));
                    return;
                }
                None => return,
            }
        } else {
            items.remove(idx);
            items.push(item.clone());
            match button {
                Some(1) => self.press.set(Some((
                    item.id,
                    PinDrag {
                        start: at,
                        origin: item.rect.get().origin,
                        moved: false,
                    },
                ))),
                Some(3) => item.send(Command::Menu(Some((x, y)))),
                _ => {}
            }
        }
        drop(pin);
        drop(items);
        self.publish();
    }

    fn move_pin(&self, item: &Item, mut origin: Pos, snap: bool) {
        let mut rect = item.rect.get();
        let screen = self.screen();
        if snap {
            let cfg = model::settings::current();
            let siblings: Vec<_> = self
                .items
                .borrow()
                .iter()
                .filter(|other| other.id != item.id)
                .map(|other| other.rect.get())
                .collect();
            origin = pin::snap_pin_origin(
                origin,
                rect.size,
                &[screen],
                &siblings,
                cfg.pin().snap_to_edge,
                cfg.pin().snap_to_pins,
            );
        }
        rect.origin = pin::clamp_to_output(origin, rect.size, screen);
        if rect != item.rect.replace(rect) {
            item.state.borrow().dismiss_badge();
            self.publish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_restore_stack_enforces_byte_and_count_limits_before_cloning() {
        let mut stack = VecDeque::new();
        for x in -12..=12 {
            let spec = PinSpec::new(
                1,
                1,
                vec![0; 4],
                Bounds::new(point(px(x as f32), px(0.)), size(px(1.), px(1.))),
            );
            assert!(reserve_closed(&mut stack, spec.rgba.len()));
            stack.push_back(spec);
        }
        assert_eq!(stack.len(), MAX_CLOSED);
        assert_eq!(stack.front().unwrap().rect.left(), px(-11.));
        assert!(!reserve_closed(&mut stack, MAX_CLOSED_BYTES + 1));
        assert_eq!(stack.len(), MAX_CLOSED);
        assert!(reserve_closed(&mut stack, MAX_CLOSED_BYTES - 8));
        assert_eq!(stack.len(), 2);
        assert_eq!(stack.pop_back().unwrap().rect.left(), px(12.));
        assert_eq!(stack.pop_back().unwrap().rect.left(), px(11.));
        assert!(reserve_closed(&mut stack, MAX_CLOSED_BYTES));
    }
}
