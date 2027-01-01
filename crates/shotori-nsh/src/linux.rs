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

pub(super) mod collage;
mod effects;
pub(super) use effects::Effects;
mod fps;
mod ime;
pub(super) use ime::InputMethod;

// GTK picks a token variant from the host window. Embedded editors can
// inherit the desktop appearance even when Shotori uses a fixed palette.
pub(super) fn menu_tokens(theme: ui::theme::Theme) -> nsh_core::element::Tokens {
    use nsh_core::element::AdaptiveColor;
    let mut tokens = nsh_base::Theme::default().into_tokens();
    let (light, dark) = ui::theme::installed_pair().unwrap_or((theme, theme));
    // Menus overlap labels and switches without backdrop blur.
    let roles = |t: ui::theme::Theme| {
        [
            ("popover", t.toolbar_bg),
            ("popover-foreground", t.toolbar_text),
            ("accent", t.capsule_hover()),
            ("accent-foreground", t.toolbar_text),
            ("muted-foreground", t.hint_text),
            ("border", t.capsule_border()),
        ]
    };
    for ((role, a), (_, b)) in roles(light).into_iter().zip(roles(dark)) {
        tokens.set_color(
            role,
            AdaptiveColor::new(nsh_core::prelude::rgba(a), nsh_core::prelude::rgba(b)),
        );
    }
    tokens
}

fn editor_root(root: nsh_core::element::Root) -> nsh_core::element::Root {
    root.appearance(crate::appearance::scheme())
        .tokens(menu_tokens(ui::theme::c()))
}

fn init_gtk() -> Result<()> {
    gtk::init()?;
    configure_text();
    Ok(())
}

// run_app owns the application and does pre-GTK setup. Its activate
// handlers create the first engine, which snapshots the font options.
// Intercept that one signal after GTK startup, before those handlers.
pub(super) fn prepare_panel_text() {
    use glib::{gobject_ffi, subclass::SignalId, translate::IntoGlib};

    unsafe extern "C" fn activate(
        _: *mut gobject_ffi::GSignalInvocationHint,
        _: u32,
        _: *const gobject_ffi::GValue,
        _: glib::ffi::gpointer,
    ) -> glib::ffi::gboolean {
        if gtk::is_initialized_main_thread() {
            configure_text();
        }
        glib::ffi::GFALSE
    }

    let ty = gtk::gio::Application::static_type();
    let _class = glib::Class::<gtk::gio::Application>::from_type(ty);
    if let Some(signal) = SignalId::lookup("activate", ty) {
        // SAFETY: no borrowed state or user data. The hook ignores the
        // signal arguments and GLib removes it on the first emission.
        unsafe {
            gobject_ffi::g_signal_add_emission_hook(
                signal.into_glib(),
                0,
                Some(activate),
                std::ptr::null_mut(),
                None,
            );
        }
    }
}

fn configure_text() {
    // NSH 0.11.1 measures unhinted but draws with slight hinting. GSK's
    // GPU renderers can drop the last row of ink (e.g. 通 at 14 px).
    // Match drawing to measurement without rounding fractional advances.
    const RENDERING: &str = "gtk-font-rendering";
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    // GTK 4.14 lacks this property. Respect explicit desktop overrides.
    if settings.find_property(RENDERING).is_none() {
        return;
    }
    let current = settings.property_value(RENDERING);
    if let Some((class, mode)) = glib::EnumValue::from_value(&current)
        && mode.nick() == "automatic"
        && let Some(manual) = class.to_value_by_nick("manual")
    {
        settings.set_gtk_xft_hintstyle(Some("hintnone"));
        settings.set_gtk_hint_font_metrics(false);
        settings.set_property_from_value(RENDERING, &manual);
    }
}

type Pointer = Rc<Cell<Option<(f64, f64)>>>;

fn track_pointer(win: &gtk::Window) -> (Pointer, gtk::EventControllerMotion) {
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
    win.add_controller(motion.clone());
    (position, motion)
}

fn editor_key(key: gdk::Key) -> String {
    match key {
        gdk::Key::Return | gdk::Key::KP_Enter => "enter".into(),
        gdk::Key::BackSpace => "backspace".into(),
        gdk::Key::space => "space".into(),
        _ => key
            .to_unicode()
            .filter(|ch| !ch.is_control())
            .map(|ch| ch.to_lowercase().collect())
            .or_else(|| key.name().map(|n| n.to_ascii_lowercase()))
            .unwrap_or_default(),
    }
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
    init_gtk()?;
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
    let mapping = Rc::new(Cell::new(screens.len()));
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
        let content = if state.borrow().outputs.len() == 1 {
            let (layer, content) = Effects::attach(&app.widget(), screen.frame.clone());
            state.borrow_mut().effects = Some(layer);
            content
        } else {
            app.widget()
        };
        if *ui::e2e::FPS {
            fps::attach(&win, &content, &state);
        } else {
            win.set_child(Some(&content));
        }
        app.load(App::Rust(editor_root(screen.root)));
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
            let name = editor_key(key);
            use gdk::ModifierType as M;
            if mods.intersects(M::SUPER_MASK | M::META_MASK)
                || keyboard.borrow().forward_key(
                    &name,
                    mods.intersects(M::SHIFT_MASK | M::ALT_MASK | M::CONTROL_MASK),
                )
            {
                return glib::Propagation::Proceed;
            }
            match keyboard.borrow_mut().key_on(
                index,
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
        state.borrow_mut().attach_ime(index, &win);
        win.add_controller(keys);
        let quit = main.clone();
        let state = state.clone();
        let failure = failure.clone();
        let (cursor, motion) = track_pointer(&win);
        // Mapping the last overlay can send a stationary pointer enter to
        // any of the others. Drain those events after the compositor has
        // placed every surface. Later a fast crossing can also be just an
        // enter, even on a monitor that never paints another frame.
        let pending = mapping.clone();
        win.connect_realize(move |win| {
            let Some(surface) = win.surface() else { return };
            let placed = Cell::new(false);
            let pending = pending.clone();
            surface.connect_enter_monitor(move |_, _| {
                if !placed.replace(true) {
                    let pending = pending.clone();
                    glib::idle_add_local_once(move || pending.set(pending.get().saturating_sub(1)));
                }
            });
        });
        let mapping = mapping.clone();
        let initial = state.clone();
        let errors = failure.clone();
        let stop = quit.clone();
        motion.connect_enter(move |_, x, y| {
            let mut session = initial.borrow_mut();
            let first_enter = mapping.get() != 0 && session.editor.pointer_global().is_none();
            if session.pressed.is_none()
                && matches!(
                    session.editor.selection(),
                    model::selection::Selection::Idle
                )
                && let Err(err) = session.hover(index, x as f32, y as f32, first_enter)
            {
                errors.replace(Some(err));
                stop.quit();
            }
        });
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
            let previous = state.last_drag;
            match state.input(index, event, x, y) {
                Ok(false) => {}
                Ok(true) => quit.quit(),
                Err(err) => {
                    failure.replace(Some(err));
                    quit.quit();
                }
            }
            // The NSH receiver runs after input dispatch. Invalidate now so GTK
            // schedules the next frame without waiting for the async scene.
            // Duplicate synthetic motion must not keep a stationary drag alive.
            if matches!(event, Input::Motion)
                && previous != state.last_drag
                && state.pressed == Some(index)
                && let Some(widget) = ctrl.widget()
            {
                widget.queue_draw();
            }
            // The session already moved the grip. Dispatching that motion
            // again through NSH cost two of every three frames at 100 Hz.
            // This full-output layer has zero margins. Keep the wheel anchor
            // current when bypassing track_pointer, ignoring layout replays.
            if matches!(event, Input::Motion) {
                if !state.editor.toolbar_drag_active() {
                    return glib::Propagation::Proceed;
                }
                if e.time() != gdk::CURRENT_TIME {
                    cursor.set(Some((x.into(), y.into())));
                }
            }
            glib::Propagation::Stop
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
    for (index, (win, _)) in windows.iter().enumerate() {
        win.present();
        prepare_toolbar(win, &state, index);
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

// On a cold NVIDIA Vulkan cache, compiling the first partially clipped
// backdrop and rounded fills blocked GTK for 81 ms at 125% scale. Wait
// until the toolbar has painted, then prime one variant per idle dispatch
// so input can preempt the rest. Never request extra onscreen frames.
fn prepare_toolbar(win: &gtk::Window, state: &Rc<RefCell<Session>>, index: usize) {
    let (Some(renderer), Some(clock)) = (win.renderer(), win.frame_clock()) else {
        return;
    };
    if renderer.type_().name() != "GskVulkanRenderer" {
        return;
    }
    let state = Rc::downgrade(state);
    let idle = move || {
        state.upgrade().is_some_and(|session| {
            session.try_borrow().is_ok_and(|s| {
                s.pressed.is_none()
                    && !s.editor.toolbar_drag_active()
                    && s.outputs.get(index).is_some_and(|o| o.bar.is_some())
            })
        })
    };
    let renderer = renderer.downgrade();
    // The first paint can be an empty window before NSH mounts the scene.
    let first = clock.frame_counter();
    let started = Cell::new(false);
    clock.connect_after_paint(move |clock| {
        if started.get() || clock.frame_counter() <= first + 1 || !idle() {
            return;
        }
        started.set(true);
        let renderer = renderer.clone();
        let idle = idle.clone();
        let mut samples = toolbar_samples().into_iter();
        glib::idle_add_local(move || {
            let Some(renderer) = renderer.upgrade().filter(|r| r.is_realized()) else {
                return glib::ControlFlow::Break;
            };
            if !idle() {
                return glib::ControlFlow::Break;
            }
            if let Some(node) = samples.next() {
                drop(renderer.render_texture(node, None));
            }
            glib::ControlFlow::from(samples.len() != 0)
        });
    });
}

fn toolbar_samples() -> Vec<gtk::gsk::RenderNode> {
    use gtk::{graphene::Rect, gsk::RoundedRect};
    let bounds = Rect::new(0., 0., 16., 16.);
    let bytes = glib::Bytes::from_static(&[127; 16 * 16 * 4]);
    let texture = |format| gdk::MemoryTexture::new(16, 16, format, &bytes, 16 * 4);
    // Drawing over a background selects the same source-over pipelines
    // as the overlay. A single isolated node can skip blending entirely.
    let sample = || {
        let snapshot = gtk::Snapshot::new();
        snapshot.append_color(&gdk::RGBA::WHITE, &bounds);
        snapshot
    };
    // A pixel-aligned clip uses a scissor and misses the fractional path.
    let clip = Rect::new(2.25, 2.25, 10., 10.);
    let backdrop = sample();
    backdrop.push_clip(&clip);
    backdrop.append_texture(&texture(gdk::MemoryFormat::R8g8b8a8), &bounds);
    backdrop.pop();

    let handle = sample();
    handle.push_clip(&clip);
    handle.push_rounded_clip(&RoundedRect::from_rect(Rect::new(1., 1., 12., 12.), 5.));
    handle.append_color(&gdk::RGBA::BLACK, &bounds);
    handle.pop();
    handle.pop();

    // A separator crosses a rounded edge. SVG icons are premultiplied.
    let separator = sample();
    separator.push_rounded_clip(&RoundedRect::from_rect(Rect::new(2., 2., 14., 14.), 2.));
    separator.append_color(&gdk::RGBA::BLACK, &Rect::new(0., 0., 12., 12.));
    separator.pop();
    let icon = sample();
    icon.append_texture(
        &texture(gdk::MemoryFormat::R8g8b8a8Premultiplied),
        &Rect::new(0., 0., 4., 4.),
    );
    [backdrop, handle, separator, icon]
        .into_iter()
        .filter_map(|s| s.to_node())
        .collect()
}

pub(crate) mod ocr_osd;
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
    install_floating_css()?;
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
    win.add_css_class("shotori-scroll");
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
        input.borrow_mut().key(
            &id,
            mods.contains(gdk::ModifierType::CONTROL_MASK),
            mods.contains(gdk::ModifierType::ALT_MASK),
        );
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
            if state.borrow().has_sheet() {
                keep_finished_panel_visible(&panel);
            }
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

pub(super) mod record_frame;

// A mode change can end sampling and strand the original controls beyond
// the new output edge. Once sampling stops it is safe to overlap the crop.
fn keep_finished_panel_visible(panel: &gtk::Window) {
    let Some(monitor) = panel.monitor() else {
        return;
    };
    let area = monitor.geometry();
    for (edge, available, extent) in [
        (Edge::Left, area.width(), panel.width()),
        (Edge::Top, area.height(), panel.height()),
    ] {
        let offset = panel.margin(edge);
        if offset > 0 && offset + extent > available {
            panel.set_margin(edge, (available - extent - 10).max(0));
        }
    }
}

fn install_floating_css() -> Result<()> {
    init_gtk()?;
    ensure!(
        gtk4_layer_shell::is_supported(),
        "Wayland layer shell unavailable"
    );
    thread_local! {
        static FLOATING_CSS_INSTALLED: Cell<bool> = const { Cell::new(false) };
    }
    if FLOATING_CSS_INSTALLED.with(|installed| installed.get()) {
        return Ok(());
    }
    let css = gtk::CssProvider::new();
    // Embedded AppViews paint a second theme background under transparent content.
    css.load_from_string(
        "window.shotori-record,
         window.shotori-record.background,
         window.shotori-record .nsh-dark,
         window.shotori-record .nsh-light,
         window.shotori-scroll,
         window.shotori-scroll.background,
         window.shotori-scroll .nsh-dark,
         window.shotori-scroll .nsh-light,
         window.shotori-collage,
         window.shotori-collage.background,
         window.shotori-collage .nsh-dark,
         window.shotori-collage .nsh-light {
             background: transparent;
             background-color: transparent;
             background-image: none;
             box-shadow: none;
         }",
    );
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().context("no display")?,
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_USER + 1,
    );
    FLOATING_CSS_INSTALLED.with(|installed| installed.set(true));
    Ok(())
}

fn open_record_hud(hud: super::record::RecordHud) -> Result<(gtk::Window, Rc<AppView>)> {
    let win = gtk::Window::builder()
        .decorated(false)
        .default_width(hud.rect.2)
        .default_height(hud.rect.3)
        .build();
    // Request the final HUD size before mapping so the layer surface avoids a
    // second configure roundtrip from the host's default 200x200 size.
    win.set_size_request(hud.rect.2, hud.rect.3);
    win.init_layer_shell();
    win.set_namespace(Some("shotori-record-hud"));
    win.set_monitor(Some(&scroll_monitor(&hud.output)?));
    win.set_layer(Layer::Overlay);
    // Never steal keyboard focus so the user can keep typing while recording.
    win.set_keyboard_mode(KeyboardMode::None);
    win.set_exclusive_zone(-1);
    win.set_anchor(Edge::Top, true);
    win.set_anchor(Edge::Left, true);
    win.set_margin(Edge::Left, hud.rect.0);
    win.set_margin(Edge::Top, hud.rect.1);
    win.add_css_class("shotori-record");
    let app = AppView::new(Default::default());
    win.set_child(Some(&app.widget()));
    app.load(App::Rust(editor_root(hud.root)));
    win.present();
    Ok((win, app))
}

// Mapping a transparent toplevel can leave its last NSH buffer visible.
// Unmap it entirely and use a separate, transparent edge target.
fn edge_target(hud: &gtk::Window, wake: Rc<Cell<bool>>) -> gtk::Window {
    let win = gtk::Window::builder()
        .decorated(false)
        .default_width(model::placement::RECORD_BAR_W as i32)
        .default_height(2)
        .build();
    win.init_layer_shell();
    win.set_namespace(Some("shotori-record-edge"));
    win.set_monitor(hud.monitor().as_ref());
    win.set_layer(Layer::Overlay);
    win.set_anchor(Edge::Bottom, true);
    win.set_keyboard_mode(KeyboardMode::None);
    win.set_exclusive_zone(-1);
    win.add_css_class("shotori-record");
    win.set_size_request(model::placement::RECORD_BAR_W as i32, 2);
    // An empty GTK snapshot never attaches a buffer, so Sway cannot hit it.
    let area = gtk::DrawingArea::new();
    area.set_draw_func(|_, ctx, _, _| {
        ctx.set_operator(gtk::cairo::Operator::Clear);
        if let Err(err) = ctx.paint() {
            eprintln!("[shotori] recording edge: {err}");
        }
    });
    win.set_child(Some(&area));
    let motion = gtk::EventControllerMotion::new();
    motion.connect_enter(move |_, _, _| wake.set(true));
    win.add_controller(motion);
    win
}

// NSH's pointer menu always requests Bottom. GTK resets an anchor outside
// the window to (0, 0), which covered the clock and leaked into a crop
// below the bar. Use an in-bounds anchor and choose the side explicitly.
fn record_format_menu(
    parent: &gtk::Widget,
    state: &Rc<RefCell<super::record::Controller>>,
) -> gtk::PopoverMenu {
    use gtk::gio;
    use model::placement::{
        RECORD_BAR_H, RECORD_FORMAT_W, RECORD_FORMAT_X, RecordMenuSide, record_menu_side,
    };
    use save_dialog::RecordingFormat::{Gif, Mp4};
    let items = gio::Menu::new();
    let actions = gio::SimpleActionGroup::new();
    let session = state.borrow();
    let current = session.format();
    let side = session.local_deck().map_or(RecordMenuSide::Below, |deck| {
        record_menu_side(session.rect, deck, session.screen.1)
    });
    drop(session);
    for (name, format) in [("mp4", Mp4), ("gif", Gif)] {
        // When only the bar fits, a one-row menu over the finish commands
        // offers the alternative. The trigger still shows the current value.
        let action = if side == RecordMenuSide::WithinBar {
            if format == current {
                continue;
            }
            gio::SimpleAction::new(name, None)
        } else {
            gio::SimpleAction::new_stateful(name, None, &(current == format).to_variant())
        };
        let state = state.clone();
        action.connect_activate(move |_, _| state.borrow_mut().select_format(format));
        actions.add_action(&action);
        items.append(
            Some(&super::record::format_label(format)),
            Some(&format!("record.{name}")),
        );
    }
    let menu = gtk::PopoverMenu::from_model(Some(&items));
    menu.insert_action_group("record", Some(&actions));
    menu.set_parent(parent);
    menu.set_has_arrow(false);
    menu.set_halign(gtk::Align::Start);
    menu.set_position(match side {
        RecordMenuSide::Above => gtk::PositionType::Top,
        RecordMenuSide::Below => gtk::PositionType::Bottom,
        RecordMenuSide::WithinBar => gtk::PositionType::Right,
    });
    menu.set_pointing_to(Some(&gdk::Rectangle::new(
        RECORD_FORMAT_X as i32,
        0,
        RECORD_FORMAT_W as i32,
        RECORD_BAR_H as i32,
    )));
    let state = state.clone();
    menu.connect_closed(move |_| state.borrow_mut().set_format_menu(false));
    menu
}

pub(super) fn record(
    state: Rc<RefCell<super::record::Controller>>,
    hud: Option<super::record::RecordHud>,
    start: impl FnOnce(),
) -> Result<()> {
    install_floating_css()?;
    let frame = record_frame::open(state.clone())?;
    let hud = hud.context("missing recording controls")?;
    let edge = !state.borrow().local_hud && state.borrow().output == hud.output;
    let (hud_win, hud_view) = open_record_hud(hud).inspect_err(|_| frame.destroy())?;
    let hover = Rc::new(Cell::new(false));
    if edge {
        let motion = gtk::EventControllerMotion::new();
        let inside = hover.clone();
        motion.connect_enter(move |_, _, _| inside.set(true));
        let inside = hover.clone();
        motion.connect_leave(move |_| inside.set(false));
        hud_win.add_controller(motion);
    }
    let mut last_hover = std::time::Instant::now();
    let wake = Rc::new(Cell::new(false));
    let strip = edge.then(|| edge_target(&hud_win, wake.clone()));
    let target = strip.clone();
    record_frame::attach_drag(&frame, Some(&hud_win), state.clone());
    // Start the recording worker immediately and enter the GTK main loop so the
    // red border renders right away while Vulkan encoder init runs in parallel.
    start();

    let main = glib::MainLoop::new(None, false);
    let stop = main.clone();
    let border = frame.clone();
    let deck = hud_win.clone();
    let parent = hud_view.widget();
    let mut menu: Option<gtk::PopoverMenu> = None;
    glib::timeout_add_local(std::time::Duration::from_millis(16), move || {
        let (done, changed) = state.borrow_mut().tick();
        let show_menu = !done && state.borrow().format_menu_open;
        if show_menu && menu.is_none() {
            let popup = record_format_menu(&parent, &state);
            popup.popup();
            menu = Some(popup);
        } else if !show_menu && let Some(popup) = menu.take() {
            popup.unparent();
        }
        if changed {
            record_frame::refresh(&border, Some(&deck), &state.borrow());
        }
        if state.borrow().finalizing {
            keep_finished_panel_visible(&deck);
        }
        if state.borrow_mut().laser.fade(std::time::Instant::now())
            && let Some(area) = border.child()
        {
            area.queue_draw();
        }
        if let Some(strip) = &target {
            if wake.replace(false)
                || hover.get()
                || state.borrow().finalizing
                || state.borrow().paused
                || state.borrow().format_menu_open
            {
                last_hover = std::time::Instant::now();
            }
            let hide = last_hover.elapsed() >= std::time::Duration::from_secs(2);
            if strip.is_visible() != hide {
                if !hide {
                    state.borrow_mut().reveal_hud();
                }
                deck.set_visible(!hide);
                strip.set_visible(hide);
            }
        }
        if done {
            stop.quit();
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    main.run();
    if let Some(strip) = strip {
        strip.destroy();
    }
    hud_win.destroy();
    hud_view.stop();
    let display = frame.surface().map(|s| s.display());
    frame.destroy();
    if let Some(display) = display {
        display.sync();
    }
    Ok(())
}

pub(super) fn record_progress(
    hud: super::record::RecordHud,
    mut on_tick: impl FnMut() -> bool + 'static,
) -> Result<()> {
    install_floating_css()?;
    let (hud_win, hud_view) = open_record_hud(hud)?;
    let main = glib::MainLoop::new(None, false);
    let stop = main.clone();
    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        if on_tick() {
            stop.quit();
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    main.run();
    let display = hud_win.surface().map(|s| s.display());
    hud_win.destroy();
    hud_view.stop();
    if let Some(display) = display {
        display.sync();
    }
    Ok(())
}

mod pin_edit;
mod pin_popup;
mod pin_surface;
pub use pin_surface::Board;

#[cfg(test)]
mod tests {
    use super::{gdk, gtk, wheel_lines};

    #[test]
    fn menu_colors_follow_the_palette_even_on_an_opposite_appearance_host() {
        use ui::theme::Theme;
        for theme in [Theme::dark(), Theme::light(), Theme::gruvbox_dark()] {
            let tokens = super::menu_tokens(theme);
            for (role, expected) in [
                ("popover", theme.toolbar_bg),
                ("popover-foreground", theme.toolbar_text),
                ("accent", theme.capsule_hover()),
                ("border", theme.capsule_border()),
            ] {
                let pair = tokens.color(role).unwrap();
                assert_eq!(pair.light, pair.dark);
                assert_eq!(pair.light, nsh_core::prelude::rgba(expected).into());
            }
        }
    }

    #[test]
    #[ignore = "requires private headless GTK 4.16+ with automatic font rendering"]
    fn panel_text_is_configured_before_activation_and_respects_manual_settings() {
        use gtk::prelude::*;
        use std::{cell::Cell, rc::Rc};

        super::prepare_panel_text();
        let app = gtk::Application::builder()
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build();
        let observed = Rc::new(Cell::new(false));
        let activated = observed.clone();
        app.connect_activate(move |_| {
            if let Some(settings) = gtk::Settings::default() {
                activated.set(
                    settings.gtk_xft_hintstyle().as_deref() == Some("hintnone")
                        && !settings.is_gtk_hint_font_metrics(),
                );
            }
        });
        assert_eq!(
            app.run_with_args(&["shotori"]),
            gtk::glib::ExitCode::SUCCESS
        );
        assert!(observed.get());
        let settings = gtk::Settings::default().unwrap();
        settings.set_gtk_xft_hintstyle(Some("hintfull"));
        super::configure_text();
        assert_eq!(settings.gtk_xft_hintstyle().as_deref(), Some("hintfull"));
    }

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
}
