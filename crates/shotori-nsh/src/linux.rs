//! GTK owns native input and layer roles, NSH owns the window contents.
use super::{Input, Screen, Session};
use anyhow::{Context, Result, ensure};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use nsh_platform_linux::{
    App, AppView,
    gtk4::{self as gtk, gdk, glib, prelude::*},
};
use std::{cell::RefCell, rc::Rc};

fn pointer_input(e: &gdk::Event) -> Option<Input> {
    Some(match e.event_type() {
        gdk::EventType::ButtonPress
            if e.downcast_ref::<gdk::ButtonEvent>()
                .is_some_and(|b| b.button() == 3) =>
        {
            Input::Right
        }
        gdk::EventType::Scroll => {
            let scroll = e.downcast_ref::<gdk::ScrollEvent>()?;
            Input::Wheel(match scroll.direction() {
                gdk::ScrollDirection::Up => 1.,
                gdk::ScrollDirection::Down => -1.,
                _ => -scroll.deltas().1 as f32,
            })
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
    })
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
                .editing_key(&name, mods.contains(M::SHIFT_MASK))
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
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(move |_, e| {
            let Some(event) = pointer_input(e) else {
                return glib::Propagation::Proceed;
            };
            if let Some((x, y)) = e.position() {
                let mut state = state.borrow_mut();
                state.alt = e.modifier_state().contains(gdk::ModifierType::ALT_MASK);
                state.shift = e.modifier_state().contains(gdk::ModifierType::SHIFT_MASK);
                if state.route_control(index, &event, x as f32, y as f32) {
                    return glib::Propagation::Proceed;
                }
                match state.input(index, event, x as f32, y as f32) {
                    Ok(false) => {}
                    Ok(true) => quit.quit(),
                    Err(err) => {
                        failure.replace(Some(err));
                        quit.quit();
                    }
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
    win.set_namespace(Some("shotori-scroll-frame"));
    win.set_layer(Layer::Overlay);
    win.set_keyboard_mode(KeyboardMode::Exclusive);
    win.set_exclusive_zone(-1);
    win.set_anchor(Edge::Top, true);
    win.set_anchor(Edge::Left, true);
    let mut view = None;
    if let Some(hud) = hud {
        let monitor = gdk::Display::default()
            .context("no display")?
            .monitors()
            .iter::<gdk::Monitor>()
            .flatten()
            .find(|m| m.connector().as_deref() == Some(&hud.output))
            .context("scroll monitor disconnected")?;
        win.set_monitor(Some(&monitor));
        let (x, y, w, h) = hud.rect;
        win.set_margin(Edge::Left, x);
        win.set_margin(Edge::Top, y);
        win.set_default_size(w, h);
        let app = AppView::new(Default::default());
        win.set_child(Some(&app.widget()));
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
    win.present();
    let surface = win.surface().context("scroll input surface unavailable")?;
    if view.is_none() {
        surface.set_input_region(Some(&gtk::cairo::Region::create()));
    }
    let main = glib::MainLoop::new(None, false);
    let stop = main.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(25), move || {
        if state.borrow_mut().done() {
            stop.quit();
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    start();
    main.run();
    win.destroy();
    if let Some(app) = view {
        app.stop();
    }
    surface.display().sync();
    Ok(())
}

// A separate layer surface per pin leaves all other desktop pixels interactive.
pub struct Board {
    pins: Vec<(gtk::Window, Rc<AppView>)>,
    hidden: bool,
}
impl Board {
    pub fn new() -> Result<Self> {
        gtk::init()?;
        ensure!(gtk4_layer_shell::is_supported(), "pin requires layer shell");
        Ok(Self {
            pins: vec![],
            hidden: false,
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
        let (root, inbox) = pin.attach();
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
                    Ok(Close) => {
                        win.close();
                        break;
                    }
                    Ok(Reset) => win.set_default_size(
                        f32::from(state.rect.size.width).round() as i32,
                        f32::from(state.rect.size.height).round() as i32,
                    ),
                    Ok(Swap) => win.set_default_size(win.height(), win.width()),
                    Ok(super::pins::WindowChange::None) => {}
                    Err(e) => eprintln!("[shotori] pin: {e:#}"),
                }
                // Only subscribe while editing. Idle pins should never wake a frame timer.
                if matches!(cmd, super::pins::Command::Annotate(..))
                    && let Some(session) = state.editing.as_ref()
                {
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
        drag.connect_drag_update(move |_, dx, dy| {
            if state.borrow().menu || state.borrow().editing.is_some() {
                return;
            }
            // GTK reports offsets relative to the moving surface.
            if let Some(win) = window.upgrade() {
                win.set_margin(Edge::Left, win.margin(Edge::Left) + dx.round() as i32);
                win.set_margin(Edge::Top, win.margin(Edge::Top) + dy.round() as i32);
            }
        });
        win.add_controller(drag);
        let state = pin.clone();
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        pointer.connect_event(move |_, e| {
            let Some(event) = pointer_input(e) else {
                return glib::Propagation::Proceed;
            };
            let Some((x, y)) = e.position() else {
                return glib::Propagation::Proceed;
            };
            if state.borrow().editing.is_none() {
                return glib::Propagation::Proceed;
            }
            match state.borrow_mut().pointer(event, x as f32, y as f32) {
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
        let window = win.downgrade();
        let state = pin.clone();
        scroll.connect_scroll(move |ctrl, _, dy| {
            let pin = state.borrow();
            if pin.menu || pin.editing.is_some() {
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
                } else {
                    let factor = (1.
                        + f64::from(model::settings::current().pin().zoom_step) / 100.)
                        .powf(-dy);
                    let width = (f64::from(win.width()) * factor).clamp(16., 8192.);
                    win.set_default_size(
                        width.round() as i32,
                        (width * (f64::from(pin.frame.height) / f64::from(pin.frame.width))).round()
                            as i32,
                    );
                }
            }
            glib::Propagation::Stop
        });
        win.add_controller(scroll);
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let window = win.downgrade();
        keys.connect_key_pressed(move |_, key, _, mods| {
            if let Some(win) = window.upgrade() {
                let mut pin = pin.borrow_mut();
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
                if pin.menu {
                    return glib::Propagation::Proceed;
                }
                match key {
                    gdk::Key::Escape => win.close(),
                    gdk::Key::c if mods.contains(gdk::ModifierType::CONTROL_MASK) => {
                        if let Err(e) = pin.copy() {
                            eprintln!("[shotori] pin copy: {e:#}");
                        }
                    }
                    gdk::Key::s if mods.contains(gdk::ModifierType::CONTROL_MASK) => pin.save(),
                    _ => return glib::Propagation::Proceed,
                }
            }
            glib::Propagation::Stop
        });
        win.add_controller(keys);
        win.present();
        self.hidden = false;
        self.pins.push((win, app));
        Ok(())
    }
    pub fn control(&mut self, cmd: desktop::pin::ControlCommand) {
        use desktop::pin::ControlCommand::*;
        match cmd {
            CloseAll => {
                for (win, _) in &self.pins {
                    win.destroy();
                }
                self.pins.clear();
            }
            ToggleVisibility => {
                self.hidden = !self.hidden;
                for (win, _) in &self.pins {
                    win.set_visible(!self.hidden);
                }
            }
            UnlockAll | RestoreLast => {}
        }
    }
    pub fn run(mut self, mut receive: impl FnMut(&mut Self) + 'static) {
        let main = glib::MainLoop::new(None, false);
        let stop = main.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(40), move || {
            receive(&mut self);
            self.pins.retain(|(w, _)| self.hidden || w.is_visible());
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
