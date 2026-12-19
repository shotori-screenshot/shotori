//! GTK owns native input and layer roles, NSH owns the window contents.
use super::{Input, Screen, Session};
use anyhow::{Context, Result, ensure};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use nsh_platform_linux::{
    App, AppView,
    gtk4::{self as gtk, gdk, glib, prelude::*},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

type Pointer = Rc<Cell<Option<(f64, f64)>>>;

fn track_pointer(win: &gtk::Window) -> Pointer {
    let position = Rc::new(Cell::new(None));
    // Wayland axis events carry no coordinates. Keep the pointer in output
    // space so moving the surface during zoom cannot move the anchor.
    let motion = gtk::EventControllerMotion::new();
    motion.set_propagation_phase(gtk::PropagationPhase::Capture);
    let cursor = position.clone();
    let window = win.downgrade();
    let remember = move |_: &gtk::EventControllerMotion, x, y| {
        if let Some(win) = window.upgrade() {
            cursor.set(Some((
                x + f64::from(win.margin(Edge::Left)),
                y + f64::from(win.margin(Edge::Top)),
            )));
        }
    };
    motion.connect_enter(remember.clone());
    motion.connect_motion(move |ctrl, x, y| {
        // GTK replays the previous local coordinates on layout changes.
        if ctrl.current_event_time() != gdk::CURRENT_TIME {
            remember(ctrl, x, y);
        }
    });
    let cursor = position.clone();
    motion.connect_leave(move |_| cursor.set(None));
    win.add_controller(motion);
    position
}

fn modifiers(session: &mut Session, e: &gdk::Event) {
    use gdk::ModifierType as M;
    let mods = e.modifier_state();
    session.alt = mods.contains(M::ALT_MASK);
    session.ctrl = mods.contains(M::CONTROL_MASK);
    session.shift = mods.contains(M::SHIFT_MASK);
}

fn wheel_lines(direction: gdk::ScrollDirection, dy: f32) -> Option<f32> {
    use gdk::ScrollDirection::*;
    // A discrete frame can contain several detents. Older backends may
    // supply only the direction. Bound smooth surface-pixel deltas.
    let lines = match direction {
        Up if dy == 0. => 1.,
        Down if dy == 0. => -1.,
        Up | Down => -dy,
        Smooth => -dy.clamp(-1., 1.),
        _ => return None,
    };
    (lines != 0. && dy.is_finite()).then_some(lines)
}

fn pointer_input(
    ctrl: &gtk::EventControllerLegacy,
    e: &gdk::Event,
    cursor: &Pointer,
) -> Option<(Input, f32, f32)> {
    let input = match e.event_type() {
        gdk::EventType::ButtonPress
            if e.downcast_ref::<gdk::ButtonEvent>()
                .is_some_and(|b| b.button() == 3) =>
        {
            Input::Right
        }
        gdk::EventType::Scroll => {
            let scroll = e.downcast_ref::<gdk::ScrollEvent>()?;
            Input::Wheel(wheel_lines(scroll.direction(), scroll.deltas().1 as f32)?)
        }
        gdk::EventType::MotionNotify => Input::Motion,
        gdk::EventType::ButtonPress | gdk::EventType::ButtonRelease
            if e.downcast_ref::<gdk::ButtonEvent>()
                .is_some_and(|b| b.button() == 1) =>
        {
            if e.event_type() == gdk::EventType::ButtonPress {
                Input::Press
            } else {
                Input::Release
            }
        }
        _ => return None,
    };
    let (x, y) = e.position().or_else(|| {
        if !matches!(input, Input::Wheel(_)) {
            return None;
        }
        let win = ctrl.widget()?.downcast::<gtk::Window>().ok()?;
        let (x, y) = cursor.get()?;
        Some((
            x - f64::from(win.margin(Edge::Left)),
            y - f64::from(win.margin(Edge::Top)),
        ))
    })?;
    Some((input, x as f32, y as f32))
}

pub fn run(session: Session, screens: Vec<Screen>) -> Result<()> {
    gtk::init()?;
    ensure!(
        gtk4_layer_shell::is_supported(),
        "Wayland layer shell unavailable"
    );
    let monitors = gdk::Display::default()
        .context("missing GDK display")?
        .monitors();
    let targets = screens
        .iter()
        .map(|s| {
            monitors
                .iter::<gdk::Monitor>()
                .flatten()
                .find(|m| m.connector().as_deref() == Some(&s.frame.output_name))
                .with_context(|| format!("missing monitor {}", s.frame.output_name))
        })
        .collect::<Result<Vec<_>>>()?;
    platform::boot_mark("displays matched");
    let main = glib::MainLoop::new(None, false);
    let state = Rc::new(RefCell::new(session));
    let failure = Rc::new(RefCell::new(None));
    let mut windows = vec![];
    for (index, (screen, monitor)) in screens.into_iter().zip(targets).enumerate() {
        let win = gtk::Window::builder().decorated(false).build();
        win.init_layer_shell();
        win.set_namespace(Some("shotori-overlay"));
        win.set_monitor(Some(&monitor));
        win.set_layer(Layer::Overlay);
        win.set_keyboard_mode(KeyboardMode::Exclusive);
        win.set_exclusive_zone(-1);
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            win.set_anchor(edge, true);
        }
        let (w, h) = screen.frame.logical_size_f32();
        win.set_default_size(w as i32, h as i32);
        win.set_cursor_from_name(Some("crosshair"));
        let app = AppView::new(Default::default());
        win.set_child(Some(&app.widget()));
        app.load(App::Rust(screen.root));
        let quit = main.clone();
        win.connect_close_request(move |_| {
            quit.quit();
            glib::Propagation::Stop
        });
        let quit = main.clone();
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let keyboard = state.clone();
        let errors = failure.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let name = match key {
                gdk::Key::Return | gdk::Key::KP_Enter => "enter".into(),
                gdk::Key::BackSpace => "backspace".into(),
                gdk::Key::bracketleft | gdk::Key::braceleft => "[".into(),
                gdk::Key::bracketright | gdk::Key::braceright => "]".into(),
                gdk::Key::comma => ",".into(),
                gdk::Key::Page_Up => "pageup".into(),
                gdk::Key::Page_Down => "pagedown".into(),
                gdk::Key::minus => "-".into(),
                gdk::Key::equal => "=".into(),
                _ => key
                    .name()
                    .map(|n| n.to_ascii_lowercase())
                    .unwrap_or_default(),
            };
            use gdk::ModifierType as M;
            if keyboard
                .borrow()
                .forward_key(&name, mods.contains(M::SHIFT_MASK))
            {
                return glib::Propagation::Proceed;
            }
            match keyboard.borrow_mut().key(
                &name,
                mods.contains(M::CONTROL_MASK),
                mods.contains(M::SHIFT_MASK),
                mods.contains(M::ALT_MASK),
            ) {
                Ok(true) => quit.quit(),
                Ok(false) => {}
                Err(err) => {
                    errors.replace(Some(err));
                    quit.quit();
                }
            }
            glib::Propagation::Stop
        });
        win.add_controller(keys);
        let quit = main.clone();
        let state = state.clone();
        let failure = failure.clone();
        let cursor = track_pointer(&win);
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(move |ctrl, e| {
            let Some((event, x, y)) = pointer_input(ctrl, e, &cursor) else {
                return glib::Propagation::Proceed;
            };
            let mut state = state.borrow_mut();
            modifiers(&mut state, e);
            if state.route_control(index, &event, x, y) {
                return glib::Propagation::Proceed;
            }
            match state.input(index, event, x, y) {
                Ok(false) => {}
                Ok(true) => quit.quit(),
                Err(err) => {
                    failure.replace(Some(err));
                    quit.quit();
                }
            }
            if e.event_type() == gdk::EventType::MotionNotify {
                glib::Propagation::Proceed
            } else {
                glib::Propagation::Stop
            }
        });
        win.add_controller(pointer);
        windows.push((win, app));
    }
    platform::boot_mark("overlay constructed");
    if ui::e2e::SCENE.action.is_some() {
        let session = Rc::downgrade(&state);
        let quit = main.clone();
        let errors = failure.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
            if let Some(session) = session.upgrade() {
                match session.borrow_mut().scripted_action() {
                    Ok(true) => quit.quit(),
                    Ok(false) => {}
                    Err(err) => {
                        errors.replace(Some(err));
                        quit.quit();
                    }
                }
            }
        });
    }
    let events = state.borrow().inbox.clone();
    let session = Rc::downgrade(&state);
    let quit = main.clone();
    let errors = failure.clone();
    let watcher = glib::MainContext::default().spawn_local(async move {
        while let Ok(action) = events.recv().await {
            let Some(session) = session.upgrade() else {
                break;
            };
            let mut session = session.borrow_mut();
            match session.execute(action) {
                Ok(true) => {
                    quit.quit();
                    break;
                }
                Ok(false) => {}
                Err(e) => {
                    errors.replace(Some(e));
                    quit.quit();
                    break;
                }
            }
        }
    });
    for (win, _) in &windows {
        win.present();
    }
    main.run();
    watcher.abort();
    for (win, app) in windows {
        win.destroy();
        app.stop();
    }
    if let Some(display) = gdk::Display::default() {
        display.sync();
    }
    match failure.take() {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

mod scroll_frame;
fn scroll_monitor(output: &str) -> Result<gdk::Monitor> {
    gdk::Display::default()
        .context("no display")?
        .monitors()
        .iter::<gdk::Monitor>()
        .flatten()
        .find(|m| m.connector().as_deref() == Some(output))
        .context("scroll monitor disconnected")
}

pub fn scroll(
    state: Rc<RefCell<super::scroll::Controller>>,
    hud: Option<super::scroll::Hud>,
    start: impl FnOnce(),
) -> Result<()> {
    let win = gtk::Window::builder()
        .decorated(false)
        .default_width(1)
        .default_height(1)
        .build();
    win.init_layer_shell();
    win.set_namespace(Some("shotori-scroll-preview"));
    win.set_layer(Layer::Overlay);
    win.set_keyboard_mode(KeyboardMode::Exclusive);
    win.set_exclusive_zone(-1);
    win.set_anchor(Edge::Top, true);
    win.set_anchor(Edge::Left, true);
    let mut view = None;
    if let Some(hud) = hud {
        let monitor = scroll_monitor(&hud.output)?;
        win.set_monitor(Some(&monitor));
        let (x, y, w, h) = hud.rect;
        win.set_margin(Edge::Left, x);
        win.set_margin(Edge::Top, y);
        win.set_default_size(w, h);
        let app = AppView::new(Default::default());
        win.set_child(Some(&app.widget()));
        // Some Wayland axis frames have no position. The deck is a
        // separate surface, so no pointer lookup or canvas grab is needed.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        wheel.set_propagation_phase(gtk::PropagationPhase::Capture);
        let session = state.clone();
        wheel.connect_scroll(move |_, dx, dy| {
            let d = if dy.abs() >= dx.abs() { dy } else { dx };
            session.borrow().preview_wheel((-d * 18.).round() as i32);
            glib::Propagation::Stop
        });
        win.add_controller(wheel);
        app.load(App::Rust(hud.root));
        view = Some(app);
    } else {
        let area = gtk::DrawingArea::new();
        area.set_draw_func(|_, ctx, _, _| {
            ctx.set_operator(gtk::cairo::Operator::Clear);
            if let Err(err) = ctx.paint() {
                eprintln!("[shotori] scroll surface: {err}");
            }
        });
        win.set_child(Some(&area));
    }
    // Opacity zero skips the GTK buffer commit, leaving the layer unmapped
    // and unable to receive Escape. Paint a transparent buffer instead.
    let css = gtk::CssProvider::new();
    css.load_from_string("window.shotori-scroll {background: transparent; box-shadow: none;}");
    win.add_css_class("shotori-scroll");
    gtk::style_context_add_provider_for_display(
        &gtk::prelude::WidgetExt::display(&win),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let keys = gtk::EventControllerKey::new();
    let input = state.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        let id = match key {
            gdk::Key::Return | gdk::Key::KP_Enter => "enter".into(),
            _ => key
                .name()
                .map(|n| n.to_ascii_lowercase())
                .unwrap_or_default(),
        };
        input
            .borrow_mut()
            .key(&id, mods.contains(gdk::ModifierType::CONTROL_MASK));
        glib::Propagation::Stop
    });
    win.add_controller(keys);
    let frame = scroll_frame::open(state.clone())?;
    win.present();
    let surface = win.surface().context("scroll input surface unavailable")?;
    if view.is_none() {
        surface.set_input_region(Some(&gtk::cairo::Region::create()));
    }
    let main = glib::MainLoop::new(None, false);
    let stop = main.clone();
    let border = frame.clone();
    let panel = win.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        if state.borrow_mut().frame_changed() {
            let state = state.borrow();
            scroll_frame::update(&border, &state.frame);
            if let Some(p) = state.frame.panel {
                panel.set_margin(Edge::Top, p.y);
            }
        }
        if state.borrow_mut().done() {
            stop.quit();
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    start();
    main.run();
    frame.destroy();
    win.destroy();
    if let Some(app) = view {
        app.stop();
    }
    surface.display().sync();
    Ok(())
}

// A separate layer surface per pin leaves all other desktop pixels interactive.
fn resize_pin(win: &gtk::Window, pin: &super::pins::Pin, w: i32, h: i32) {
    let (width, height) = pin.target.logical_size;
    for (edge, limit, size) in [(Edge::Left, width, w), (Edge::Top, height, h)] {
        let remaining = limit.round() as i32 - size;
        win.set_margin(
            edge,
            win.margin(edge).clamp(remaining.min(0), remaining.max(0)),
        );
    }
    win.set_default_size(w.max(1), h.max(1));
}
fn ghost_region(win: &gtk::Window, enabled: bool) {
    if enabled {
        win.add_css_class("shotori-ghost")
    } else {
        win.remove_css_class("shotori-ghost")
    }
    use super::pins::CHIP;
    use gtk::cairo::{RectangleInt, Region};
    if let Some(surface) = win.surface() {
        let chip = enabled.then(|| {
            Region::create_rectangle(&RectangleInt::new(
                (win.width() - CHIP).max(0),
                0,
                CHIP,
                CHIP,
            ))
        });
        surface.set_input_region(chip.as_ref());
    }
}
// GestureDrag reports the total offset from the press, in logical units.
// Reading the moving margins again would integrate that offset once per event.
#[derive(Clone, Copy)]
struct PinDrag {
    left: i32,
    top: i32,
    moved: bool,
}

impl PinDrag {
    fn track(&mut self, dx: f64, dy: f64) -> bool {
        // A deliberate short move must still work on a 56-point thumbnail.
        self.moved |= dx.hypot(dy) >= 3.;
        self.moved
    }

    fn position(self, dx: f64, dy: f64) -> (i32, i32) {
        (
            self.left.saturating_add(dx.round() as i32),
            self.top.saturating_add(dy.round() as i32),
        )
    }

    fn apply(self, win: &gtk::Window, dx: f64, dy: f64) {
        let (x, y) = self.position(dx, dy);
        win.set_margin(Edge::Left, x);
        win.set_margin(Edge::Top, y);
    }
}

mod pin_popup;
type MountedPin = (
    gtk::Window,
    Rc<AppView>,
    async_channel::Sender<super::pins::Command>,
    Rc<RefCell<super::pins::Pin>>,
);
pub struct Board {
    closed: Rc<RefCell<std::collections::VecDeque<desktop::pin::PinSpec>>>,
    pins: Vec<MountedPin>,
    windows: Rc<RefCell<Vec<glib::WeakRef<gtk::Window>>>>,
    hidden: bool,
}
impl Board {
    pub fn new() -> Result<Self> {
        gtk::init()?;
        ensure!(gtk4_layer_shell::is_supported(), "pin requires layer shell");
        let css = gtk::CssProvider::new();
        css.load_from_string(
            // Embedded AppViews paint a second theme background under rounded content.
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
            closed: Default::default(),
            pins: vec![],
            windows: Default::default(),
            hidden: false,
        })
    }
    pub fn restore(&self) -> Result<desktop::pin::PinSpec> {
        if let Some(spec) = self.closed.borrow_mut().pop_back() {
            return Ok(spec);
        }
        super::pins::restore(|id| {
            self.pins
                .iter()
                .any(|(_, _, _, state)| state.borrow().history_id() == Some(id))
        })
    }
    pub fn add(&mut self, pin: super::pins::Pin) -> Result<()> {
        let monitor = gdk::Display::default()
            .context("missing display")?
            .monitors()
            .iter::<gdk::Monitor>()
            .flatten()
            .find(|m| m.connector().as_deref() == Some(&pin.target.output_name))
            .context("pin output disconnected")?;
        let w = f32::from(pin.rect.size.width);
        let h = f32::from(pin.rect.size.height);
        let win = gtk::Window::builder()
            .decorated(false)
            .default_width(w.round() as i32)
            .default_height(h.round() as i32)
            .build();
        win.init_layer_shell();
        win.set_monitor(Some(&monitor));
        win.set_namespace(Some("shotori-pin"));
        win.set_layer(Layer::Top);
        win.set_exclusive_zone(-1);
        win.set_keyboard_mode(KeyboardMode::OnDemand);
        win.set_anchor(Edge::Left, true);
        win.set_anchor(Edge::Top, true);
        win.set_margin(
            Edge::Left,
            f32::from(pin.rect.left()).round() as i32 - pin.target.logical_pos.0,
        );
        win.set_margin(
            Edge::Top,
            f32::from(pin.rect.top()).round() as i32 - pin.target.logical_pos.1,
        );
        win.set_opacity(f64::from(pin.opacity) / 100.);
        let app = AppView::new(Default::default());
        win.set_child(Some(&app.widget()));
        let mut pin = pin;
        let closed = self.closed.clone();
        let (root, inbox, commands) = pin.attach();
        let panels = pin_popup::Panels::attach(&win, pin.subscribe(), &commands);
        let menu_tx = commands.downgrade();
        let menu_peers = self.windows.clone();
        let pin = Rc::new(RefCell::new(pin));
        let window = win.downgrade();
        let state = pin.clone();
        glib::MainContext::default().spawn_local(async move {
            while let Ok(cmd) = inbox.recv().await {
                let Some(win) = window.upgrade() else {
                    break;
                };
                use super::pins::WindowChange::{Close, Reset, Swap};
                let weak = Rc::downgrade(&state);
                let mut state = state.borrow_mut();
                match state.apply(cmd) {
                    Ok(super::pins::WindowChange::Menu(at)) => {
                        let Some(tx) = menu_tx.upgrade() else { break };
                        let unlock = menu_peers
                            .borrow()
                            .iter()
                            .filter_map(|w| w.upgrade())
                            .any(|w| w.has_css_class("shotori-ghost"));
                        if let Err(e) = panels.menu(&win, at, &state, &tx, unlock) {
                            state.menu = false;
                            eprintln!("[shotori] pin menu: {e}");
                        }
                    }
                    Ok(Close) => {
                        let mut stack = closed.borrow_mut();
                        if stack.len() >= 24 {
                            stack.pop_front();
                        }
                        stack.push_back(state.snapshot(
                            win.margin(Edge::Left),
                            win.margin(Edge::Top),
                            win.width(),
                            win.height(),
                        ));
                        win.close();
                        break;
                    }
                    Ok(super::pins::WindowChange::Resize(size)) => {
                        if let Some(saved) = state.collapsed.as_mut() {
                            saved.expanded_size = geometry::size(
                                geometry::px(win.width() as f32),
                                geometry::px(win.height() as f32),
                            );
                        }
                        resize_pin(
                            &win,
                            &state,
                            f32::from(size.width).round() as i32,
                            f32::from(size.height).round() as i32,
                        )
                    }
                    Ok(super::pins::WindowChange::Move(dx, dy)) => {
                        win.set_margin(Edge::Left, win.margin(Edge::Left) + dx);
                        win.set_margin(Edge::Top, win.margin(Edge::Top) + dy);
                    }
                    Ok(super::pins::WindowChange::Alpha) => {
                        win.set_opacity(f64::from(state.opacity) / 100.)
                    }
                    Ok(super::pins::WindowChange::Input) => ghost_region(&win, state.ghost),
                    Ok(Reset) => resize_pin(
                        &win,
                        &state,
                        f32::from(state.rect.size.width).round() as i32,
                        f32::from(state.rect.size.height).round() as i32,
                    ),
                    Ok(Swap) => resize_pin(&win, &state, win.height(), win.width()),
                    Ok(super::pins::WindowChange::None) => {}
                    Err(e) => eprintln!("[shotori] pin: {e:#}"),
                }
                // Only subscribe while editing. Idle pins should never wake a frame timer.
                if matches!(cmd, super::pins::Command::Annotate(..))
                    && let Some(session) = state.editing.as_ref()
                {
                    // A dismissed layer-shell popup does not restore focus to
                    // its owner. Request it for one round trip so the first
                    // editing shortcut works before a click on the image.
                    if !win.is_active() {
                        win.set_keyboard_mode(KeyboardMode::Exclusive);
                        let owner = win.downgrade();
                        glib::timeout_add_local_once(
                            std::time::Duration::from_millis(60),
                            move || {
                                if let Some(owner) = owner.upgrade() {
                                    owner.set_keyboard_mode(KeyboardMode::OnDemand);
                                }
                            },
                        );
                    }
                    let edits = session.inbox.clone();
                    glib::MainContext::default().spawn_local(async move {
                        while let Ok(action) = edits.recv().await {
                            let Some(pin) = weak.upgrade() else { break };
                            let mut pin = pin.borrow_mut();
                            if pin
                                .editing
                                .as_ref()
                                .is_none_or(|s| !s.inbox.same_channel(&edits))
                            {
                                break;
                            }
                            if let Err(e) = pin.edit_action(action) {
                                eprintln!("[shotori] pin toolbar: {e:#}");
                            }
                        }
                    });
                }
            }
        });
        app.load(App::Rust(root));
        let drag = gtk::GestureDrag::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let window = win.downgrade();
        let state = pin.clone();
        let start = Rc::new(Cell::new(None));
        let anchor = start.clone();
        drag.connect_drag_begin(move |_, _, _| {
            let pin = state.borrow();
            anchor.set(
                window
                    .upgrade()
                    .filter(|_| !pin.ghost && !pin.menu && pin.editing.is_none())
                    .map(|win| PinDrag {
                        left: win.margin(Edge::Left),
                        top: win.margin(Edge::Top),
                        moved: false,
                    }),
            );
        });
        let window = win.downgrade();
        let anchor = start.clone();
        let state = pin.clone();
        drag.connect_drag_update(move |gesture, dx, dy| {
            let pin = state.borrow();
            if pin.ghost || pin.menu || pin.editing.is_some() {
                anchor.set(None);
                return;
            }
            if let (Some(mut origin), Some(win)) = (anchor.get(), window.upgrade()) {
                // GestureClick still emits released after motion. Claim the
                // sequence so a dragged thumbnail cannot also expand.
                if !origin.moved {
                    if !origin.track(dx, dy) {
                        return;
                    }
                    pin.dismiss_badge();
                    anchor.set(Some(origin));
                    gesture.set_state(gtk::EventSequenceState::Claimed);
                }
                origin.apply(&win, dx, dy);
            }
        });
        let state = pin.clone();
        let peers = self.windows.clone();
        self.windows.borrow_mut().push(win.downgrade());
        let window = win.downgrade();
        let zoom_pointer = track_pointer(&win);
        let cursor = zoom_pointer.clone();
        drag.connect_drag_end(move |gesture, dx, dy| {
            let (Some(mut origin), Some(win)) = (start.take(), window.upgrade()) else {
                return;
            };
            let state = state.borrow();
            if state.ghost || state.menu || state.editing.is_some() {
                return;
            }
            if let Some((x, y)) = gesture.start_point() {
                cursor.set(Some((
                    f64::from(origin.left) + x + dx,
                    f64::from(origin.top) + y + dy,
                )));
            }
            if !origin.track(dx, dy) {
                return;
            }
            // The release can carry a final offset after coalesced motion.
            origin.apply(&win, dx, dy);
            if (dx == 0. && dy == 0.)
                || gesture
                    .current_event_state()
                    .contains(gdk::ModifierType::ALT_MASK)
            {
                return;
            }
            use geometry::{Bounds, point, px, size};
            let rect = |w: &gtk::Window| {
                Bounds::new(
                    point(
                        px(w.margin(Edge::Left) as f32),
                        px(w.margin(Edge::Top) as f32),
                    ),
                    size(px(w.width() as f32), px(w.height() as f32)),
                )
            };
            let siblings = peers
                .borrow()
                .iter()
                .filter_map(|p| p.upgrade())
                .filter(|w| *w != win && w.is_visible() && w.monitor() == win.monitor())
                .map(|w| rect(&w))
                .collect::<Vec<_>>();
            let (w, h) = state.target.logical_size;
            let output = Bounds::new(point(px(0.), px(0.)), size(px(w), px(h)));
            let r = rect(&win);
            let cfg = model::settings::current();
            let pos = model::pin::snap_pin_origin(
                r.origin,
                r.size,
                &[output],
                &siblings,
                cfg.pin().snap_to_edge,
                cfg.pin().snap_to_pins,
            );
            let pos = model::pin::clamp_to_output(pos, r.size, output);
            win.set_margin(Edge::Left, f32::from(pos.x).round() as i32);
            win.set_margin(Edge::Top, f32::from(pos.y).round() as i32);
        });
        win.add_controller(drag);
        let click = gtk::GestureClick::new();
        click.set_propagation_phase(gtk::PropagationPhase::Capture);
        click.set_button(1);
        let state = pin.clone();
        let tx = commands.clone();
        click.connect_released(move |_, count, _, _| {
            let state = state.borrow();
            if state.ghost || state.menu || state.editing.is_some() {
                return;
            }
            let cmd = if state.collapsed.is_some() && count == 1 {
                Some(super::pins::Command::Collapse)
            } else if count == 2 {
                state.double_click()
            } else {
                None
            };
            if let Some(cmd) = cmd
                && let Err(e) = tx.try_send(cmd)
            {
                eprintln!("[shotori] pin click: {e}");
            }
        });
        win.add_controller(click);
        let state = pin.clone();
        let cursor = zoom_pointer.clone();
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(move |ctrl, e| {
            let Some((event, x, y)) = pointer_input(ctrl, e, &cursor) else {
                return glib::Propagation::Proceed;
            };
            let mut pin = state.borrow_mut();
            let Some(session) = pin.editing.as_mut() else {
                return glib::Propagation::Proceed;
            };
            modifiers(session, e);
            match pin.pointer(event, x, y) {
                Ok(false) => glib::Propagation::Proceed,
                Ok(true) => glib::Propagation::Stop,
                Err(err) => {
                    eprintln!("[shotori] pin pointer: {err:#}");
                    glib::Propagation::Stop
                }
            }
        });
        win.add_controller(pointer);
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let axes = RefCell::new((
            model::pin::ZoomAxis::default(),
            model::pin::ZoomAxis::default(),
        ));
        let window = win.downgrade();
        let state = pin.clone();
        scroll.connect_scroll(move |ctrl, _, dy| {
            let mut pin = state.borrow_mut();
            if pin.ghost || pin.collapsed.is_some() || pin.menu || pin.editing.is_some() {
                return glib::Propagation::Proceed;
            }
            if let Some(win) = window.upgrade() {
                use gdk::ModifierType as M;
                let mods = ctrl.current_event_state();
                let Some(action) = super::pins::wheel(
                    mods.contains(M::CONTROL_MASK),
                    mods.contains(M::SHIFT_MASK),
                    mods.contains(M::ALT_MASK),
                ) else {
                    return glib::Propagation::Proceed;
                };
                if matches!(action, model::settings::PinWheelAction::Opacity) {
                    win.set_opacity((win.opacity() - dy * 0.05).clamp(0.2, 1.));
                    pin.opacity = (win.opacity() * 100.).round() as u8;
                    pin.opacity_badge();
                } else {
                    let (horizontal, vertical) = &mut *axes.borrow_mut();
                    // Several wheel ticks can arrive before GTK allocates the
                    // requested size. Margins already reflect that request.
                    let (w, h) = win.default_size();
                    if w <= 0 || h <= 0 {
                        return glib::Propagation::Proceed;
                    }
                    let width = f64::from(w) * f64::from(pin.zoom(w as f32, -dy as f32));
                    let height = width * f64::from(pin.frame.height) / f64::from(pin.frame.width);
                    let width = width.round().max(1.) as i32;
                    let height = height.round().max(1.) as i32;
                    let left = win.margin(Edge::Left);
                    let top = win.margin(Edge::Top);
                    let (x, y) = zoom_pointer.get().unwrap_or_else(|| {
                        (
                            f64::from(left) + f64::from(w) / 2.,
                            f64::from(top) + f64::from(h) / 2.,
                        )
                    });
                    win.set_margin(Edge::Left, horizontal.origin(left, x, w, width));
                    win.set_margin(Edge::Top, vertical.origin(top, y, h, height));
                    win.set_default_size(width, height);
                }
            }
            glib::Propagation::Stop
        });
        win.add_controller(scroll);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let window = win.downgrade();
        let state = pin.clone();
        let tx = commands.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if let Some(win) = window.upgrade() {
                let mut pin = state.borrow_mut();
                if pin.editing.is_some() {
                    use gdk::ModifierType as M;
                    let name = match key {
                        gdk::Key::Return | gdk::Key::KP_Enter => "enter".to_owned(),
                        _ => key
                            .name()
                            .map(|n| n.to_ascii_lowercase())
                            .unwrap_or_default(),
                    };
                    return match pin.edit_key(
                        &name,
                        mods.contains(M::CONTROL_MASK),
                        mods.contains(M::SHIFT_MASK),
                        mods.contains(M::ALT_MASK),
                    ) {
                        Ok(false) => glib::Propagation::Proceed,
                        Ok(true) => glib::Propagation::Stop,
                        Err(e) => {
                            eprintln!("[shotori] pin key: {e:#}");
                            glib::Propagation::Stop
                        }
                    };
                }
                use gdk::ModifierType as M;
                let name = key
                    .name()
                    .map(|n| n.to_ascii_lowercase())
                    .unwrap_or_default();
                let Some(cmd) = pin.shortcut(
                    &name,
                    mods.contains(M::CONTROL_MASK),
                    mods.contains(M::SHIFT_MASK),
                    mods.contains(M::ALT_MASK),
                    (win.width() as f32, win.height() as f32),
                ) else {
                    return glib::Propagation::Proceed;
                };
                if let Err(e) = tx.try_send(cmd) {
                    eprintln!("[shotori] pin key: {e}");
                }
            }
            glib::Propagation::Stop
        });
        win.add_controller(keys);
        win.present();
        if self.hidden {
            self.control(desktop::pin::ControlCommand::ToggleVisibility);
        }
        self.pins.push((win, app, commands, pin));
        Ok(())
    }
    pub fn control(&mut self, cmd: desktop::pin::ControlCommand) {
        use desktop::pin::ControlCommand::*;
        match cmd {
            CloseAll => {
                for (win, ..) in &self.pins {
                    win.destroy();
                }
                self.pins.clear();
            }
            ToggleVisibility => {
                self.hidden = !self.hidden;
                for (win, ..) in &self.pins {
                    win.set_visible(!self.hidden);
                }
            }
            UnlockAll => {
                for (_, _, tx, state) in &self.pins {
                    if state.borrow().ghost
                        && let Err(e) = tx.try_send(super::pins::Command::Ghost)
                    {
                        eprintln!("[shotori] unlock: {e}");
                    }
                }
            }
            RestoreLast => {}
        }
    }
    pub fn run(mut self, mut receive: impl FnMut(&mut Self) + 'static) {
        let main = glib::MainLoop::new(None, false);
        let stop = main.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(40), move || {
            receive(&mut self);
            self.windows.borrow_mut().retain(|w| w.upgrade().is_some());
            self.pins.retain(|(w, ..)| self.hidden || w.is_visible());
            if self.pins.is_empty() {
                stop.quit();
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        main.run();
    }
}

#[cfg(test)]
mod tests {
    use super::{PinDrag, gdk, wheel_lines};

    #[test]
    fn wheel_frames_preserve_detents_and_ignore_horizontal_and_stop_events() {
        use gdk::ScrollDirection::*;
        assert_eq!(wheel_lines(Up, -3.), Some(3.));
        assert_eq!(wheel_lines(Down, 0.), Some(-1.));
        assert_eq!(wheel_lines(Smooth, 0.25), Some(-0.25));
        assert_eq!(wheel_lines(Smooth, -80.), Some(1.));
        assert_eq!(wheel_lines(Smooth, 0.), None);
        assert_eq!(wheel_lines(Smooth, f32::NAN), None);
        assert_eq!(wheel_lines(Left, 0.), None);
    }

    #[test]
    fn pin_drag_ignores_jitter_and_stays_claimed_after_returning_to_origin() {
        let mut drag = PinDrag {
            left: 0,
            top: 0,
            moved: false,
        };
        assert!(!drag.track(1., -2.));
        assert!(drag.track(-3., 0.));
        assert!(drag.track(0., 0.));
    }

    #[test]
    fn pin_offsets_are_absolute_from_the_press_even_after_repeated_motion() {
        let drag = PinDrag {
            left: 185,
            top: 203,
            moved: false,
        };
        for (dx, dy, x, y) in [
            (45., 20., 230, 223),
            (90., 40., 275, 243),
            (135., 60., 320, 263),
            (135., 60., 320, 263),
            (-4.6, 1.4, 180, 204),
            (0., 0., 185, 203),
        ] {
            assert_eq!(drag.position(dx, dy), (x, y));
        }
    }
}
