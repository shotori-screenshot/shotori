//! GTK owns native input and layer roles, NSH owns the window contents.
use super::{Input, Screen, Session};
use anyhow::{Context, Result, ensure};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use nsh_platform_linux::{
    App, AppView,
    gtk4::{self as gtk, gdk, glib, prelude::*},
};
use std::{cell::RefCell, rc::Rc};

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
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                quit.quit();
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
            let event = match e.event_type() {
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
                _ => return glib::Propagation::Proceed,
            };
            if let Some((x, y)) = e.position() {
                match state.borrow_mut().input(index, event, x as f32, y as f32) {
                    Ok(false) => {}
                    Ok(true) => quit.quit(),
                    Err(err) => {
                        failure.replace(Some(err));
                        quit.quit();
                    }
                }
            }
            glib::Propagation::Stop
        });
        win.add_controller(pointer);
        windows.push((win, app));
    }
    for (win, _) in &windows {
        win.present();
    }
    main.run();
    for (win, app) in windows {
        win.destroy();
        app.stop();
    }
    match failure.take() {
        Some(err) => Err(err),
        None => Ok(()),
    }
}
