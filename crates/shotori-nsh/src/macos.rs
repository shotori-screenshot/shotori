//! NSH owns the view tree. AppKit owns screen placement and event delivery.
//! The C ABI is implemented in macos/src/native.m alongside display identity.
use super::*;
use nsh_platform_macos::{
    App, AppView,
    objc2::{MainThreadMarker, rc::Retained},
};
use std::ffi::{CString, c_char, c_void};

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl From<Bounds<Pixels>> for Rect {
    fn from(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: bounds.left().into(),
            y: bounds.top().into(),
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct Event {
    slot: i32,
    kind: i32,
    modifiers: i32,
    x: f32,
    y: f32,
    delta: f32,
    key: u32,
    typed: u32,
}

unsafe extern "C" {
    fn shotori_begin();
    fn shotori_edit_display(owner: *mut c_void, pin: *mut Rect, scale: *mut f32) -> Rect;
    fn shotori_edit_open(owner: *mut c_void, view: *mut c_void, screen: Rect) -> *mut c_void;
    fn shotori_edit_restore(owner: *mut c_void, screen: Rect, pin: Rect);
    fn shotori_panel_colors(colors: *mut u32) -> bool;
    fn shotori_panel_anchor(owner: *mut c_void, pin: *mut Rect) -> Rect;
    fn shotori_panel_open(
        owner: *mut c_void,
        view: *mut c_void,
        r: Rect,
        badge: bool,
    ) -> *mut c_void;
    fn shotori_panel_active(handle: *mut c_void) -> bool;
    fn shotori_panel_move(handle: *mut c_void, r: Rect);
    fn shotori_open(
        view: *mut c_void,
        name: *const c_char,
        local: Rect,
        slot: i32,
        mode: i32,
    ) -> *mut c_void;
    fn shotori_frame(
        base: *mut c_void,
        grip: *mut c_void,
        edges: *const Rect,
        chip: Rect,
        accent: u32,
        foreground: u32,
        background: u32,
        border: u32,
    );
    fn shotori_close(window: *mut c_void);
    fn shotori_pin_state(handle: *mut c_void, w: *mut f32, h: *mut f32, ghost: bool, side: f32);
    fn shotori_nudge(handle: *mut c_void, dx: i32, dy: i32);
    fn shotori_resize(handle: *mut c_void, width: f32, height: f32);
    fn shotori_adjust(window: *mut c_void, opacity: f32, zoom: f32);
    fn shotori_forward();
    fn shotori_pin_drag(handle: *mut c_void);
    fn shotori_next(event: *mut Event);
}

struct Window {
    handle: *mut c_void,
    view: Option<Rc<AppView>>,
}
impl Window {
    fn open(
        name: Option<&str>,
        rect: Rect,
        slot: usize,
        mode: i32,
        root: Option<nsh_core::element::Root>,
    ) -> Result<Self> {
        let mtm = MainThreadMarker::new().context("AppKit requires the main thread")?;
        let name = name.map(CString::new).transpose()?;
        unsafe { shotori_begin() };
        let view = root.as_ref().map(|_| AppView::new(mtm, Default::default()));
        let native = view.as_ref().map(|v| v.view());
        let handle = unsafe {
            shotori_open(
                native.as_ref().map_or(std::ptr::null_mut(), |v| {
                    Retained::as_ptr(v).cast_mut().cast()
                }),
                name.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()),
                rect,
                slot as i32,
                mode,
            )
        };
        ensure!(!handle.is_null(), "cannot open window on captured display");
        if let (Some(view), Some(root)) = (&view, root) {
            view.load(App::Rust(root));
        }
        Ok(Self { handle, view })
    }
}
impl Drop for Window {
    fn drop(&mut self) {
        if let Some(view) = &self.view {
            view.stop();
        }
        unsafe { shotori_close(self.handle) }
    }
}

impl Event {
    fn next() -> Self {
        let mut e = Self::default();
        unsafe { shotori_next(&mut e) };
        e
    }
    fn ctrl(&self) -> bool {
        self.modifiers & 1 != 0
    }
    fn shift(&self) -> bool {
        self.modifiers & 2 != 0
    }
    fn alt(&self) -> bool {
        self.modifiers & 4 != 0
    }
    fn key(&self) -> String {
        match self.key {
            27 => "escape",
            13 | 3 => "enter",
            32 => "space",
            9 | 25 => "tab",
            0xf727 => "insert",
            0xf729 => "home",
            0xf72b => "end",
            0xf72c => "pageup",
            0xf72d => "pagedown",
            127 | 8 => "backspace",
            0xf728 => "delete",
            0xf700 => "up",
            0xf701 => "down",
            0xf702 => "left",
            0xf703 => "right",
            0xf704..=0xf71b => return format!("f{}", self.key - 0xf703),
            _ => {
                return char::from_u32(self.key)
                    .map(|c| c.to_ascii_lowercase().to_string())
                    .unwrap_or_default();
            }
        }
        .into()
    }
}

pub fn run(mut session: Session, screens: Vec<Screen>) -> Result<()> {
    let mut windows = Vec::new();
    for screen in screens {
        windows.push(Window::open(
            Some(&screen.frame.output_name),
            Rect::default(),
            windows.len(),
            0,
            Some(screen.root),
        )?);
    }
    let mut debug = ui::e2e::SCENE.action.is_some();
    let since = std::time::Instant::now();
    loop {
        if debug && since.elapsed().as_millis() >= 1500 {
            debug = false;
            if session.scripted_action()? {
                return Ok(());
            }
        }
        let e = Event::next();
        if session.drain_actions()? {
            return Ok(());
        }
        if e.kind == 0 {
            continue;
        }
        session.ctrl = e.ctrl();
        session.shift = e.shift();
        session.alt = e.alt();
        let input = match e.kind {
            1 => {
                if session.forward_key(&e.key(), e.ctrl() || e.shift() || e.alt()) {
                    unsafe { shotori_forward() };
                    continue;
                }
                if session.key_on(e.slot as usize, &e.key(), e.ctrl(), e.shift(), e.alt())? {
                    return Ok(());
                }
                continue;
            }
            2 => Input::Press,
            3 => Input::Motion,
            4 => Input::Release,
            5 => Input::Right,
            6 => Input::Wheel(e.delta),
            _ => continue,
        };
        if session.route_control(e.slot as usize, &input, e.x, e.y) {
            unsafe { shotori_forward() };
            continue;
        }
        if session.input(e.slot as usize, input, e.x, e.y)? {
            return Ok(());
        }
    }
}

pub(super) fn refresh_appearance() {
    use ui::theme::{self, WindowAppearance};
    let Some(_main) = MainThreadMarker::new() else {
        return;
    };
    let mut colors = [0; 5];
    let dark = unsafe { shotori_panel_colors(colors.as_mut_ptr()) };
    theme::native::refresh(
        if dark {
            WindowAppearance::Dark
        } else {
            WindowAppearance::Light
        },
        colors,
    );
}

impl Window {
    fn panel_bounds(&self, at: Option<(f32, f32)>, size: (i32, i32)) -> Rect {
        let mut pin = Rect::default();
        let work = unsafe { shotori_panel_anchor(self.handle, &mut pin) };
        let screen = (work.width as i32, work.height as i32);
        let pin = (
            pin.x.round() as i32,
            pin.y.round() as i32,
            pin.width.round() as i32,
            pin.height.round() as i32,
        );
        let (x, y) = model::pin::popup_origin(screen, pin, at, size);
        let height = size.1.min(screen.1) as f32;
        Rect {
            x: work.x + x as f32,
            y: work.y - y as f32 - height,
            width: size.0.min(screen.0) as f32,
            height,
        }
    }
    fn editor(&self, pin: &mut pins::Pin) -> Result<(Self, Rect)> {
        use geometry::{Bounds, point, px, size};
        let mtm = MainThreadMarker::new().context("AppKit requires the main thread")?;
        let mut local = Rect::default();
        let mut scale = 0.;
        let screen = unsafe { shotori_edit_display(self.handle, &mut local, &mut scale) };
        let anchor = Bounds::new(
            point(px(local.x), px(local.y)),
            size(px(local.width), px(local.height)),
        );
        let root = pin.begin_edit(anchor, size(px(screen.width), px(screen.height)), scale)?;
        let view = AppView::new(mtm, Default::default());
        let native = view.view();
        let handle = unsafe {
            shotori_edit_open(
                self.handle,
                Retained::as_ptr(&native).cast_mut().cast(),
                screen,
            )
        };
        if handle.is_null() {
            pin.editing = None;
            anyhow::bail!("cannot open pin editor");
        }
        view.load(App::Rust(root));
        Ok((
            Self {
                handle,
                view: Some(view),
            },
            screen,
        ))
    }
    fn panel(&self, at: Option<(f32, f32)>, panel: pins::popup::Panel) -> Result<Self> {
        let mtm = MainThreadMarker::new().context("AppKit requires the main thread")?;
        let view = AppView::new(mtm, Default::default());
        let native = view.view();
        let rect = self.panel_bounds(at, panel.size);
        let handle = unsafe {
            shotori_panel_open(
                self.handle,
                Retained::as_ptr(&native).cast_mut().cast(),
                rect,
                at.is_none(),
            )
        };
        ensure!(!handle.is_null(), "cannot open pin panel");
        view.load(App::Rust(panel.root));
        Ok(Self {
            handle,
            view: Some(view),
        })
    }
}

pub(super) fn recognizing(output: &str, finished: impl Fn() -> bool) -> Result<()> {
    let panel = pins::popup::recognizing();
    let rect = Rect {
        width: panel.size.0 as f32,
        height: panel.size.1 as f32,
        ..Default::default()
    };
    let _indicator = Window::open(Some(output), rect, 0, 9, Some(panel.root))?;
    while !finished() {
        Event::next();
    }
    Ok(())
}

pub fn pin(mut pin: pins::Pin, ready: impl FnOnce()) -> Result<()> {
    use pins::popup::{self, Badge};
    let (root, inbox, commands) = pin.attach();
    let notices = pin.subscribe();
    let mut editor = None;
    let mut menu: Option<Window> = None;
    let mut badge: Option<Badge<Window>> = None;
    let mut recognition = None;
    let (x, y) = pin.target.logical_pos;
    let rect = Rect {
        x: f32::from(pin.rect.left()) - x as f32,
        y: f32::from(pin.rect.top()) - y as f32,
        width: pin.rect.size.width.into(),
        height: pin.rect.size.height.into(),
    };
    let window = Window::open(Some(&pin.target.output_name), rect, 0, 1, Some(root))?;
    let mut opacity = f32::from(pin.opacity) / 100.;
    unsafe { shotori_adjust(window.handle, opacity, 1.) };
    pin.record_history();
    ready();
    loop {
        let e = Event::next();
        let (mut w, mut h) = (0., 0.);
        unsafe { shotori_pin_state(window.handle, &mut w, &mut h, pin.ghost, pins::CHIP as f32) };
        while let Ok(cmd) = inbox.try_recv() {
            use pins::WindowChange;
            match pin.apply(cmd)? {
                WindowChange::Menu(at) => {
                    badge = None;
                    menu = None;
                    if at.is_some() {
                        match window.panel(at, popup::menu(&pin, (w, h), &commands, false)) {
                            Ok(view) => menu = Some(view),
                            Err(e) => {
                                pin.menu = false;
                                eprintln!("[shotori] pin menu: {e}");
                            }
                        }
                    }
                }
                WindowChange::Edit => {
                    badge = None;
                    menu = None;
                    match window.editor(&mut pin) {
                        Ok(layer) => editor = Some(layer),
                        Err(err) => eprintln!("[shotori] pin editor: {err:#}"),
                    }
                }
                WindowChange::Setup(active) => unsafe {
                    shotori_adjust(window.handle, if active { 0. } else { opacity }, 1.);
                },
                WindowChange::Input => {}
                WindowChange::Alpha => {
                    opacity = f32::from(pin.opacity) / 100.;
                    unsafe { shotori_adjust(window.handle, opacity, 1.) };
                }
                WindowChange::Move(dx, dy) => unsafe { shotori_nudge(window.handle, dx, dy) },
                WindowChange::Resize(size) => {
                    if let Some(saved) = pin.collapsed.as_mut() {
                        saved.expanded_size = geometry::size(geometry::px(w), geometry::px(h));
                    }
                    unsafe { shotori_resize(window.handle, size.width.into(), size.height.into()) }
                }
                WindowChange::Close => return Ok(()),
                WindowChange::Reset => unsafe {
                    shotori_resize(
                        window.handle,
                        pin.rect.size.width.into(),
                        pin.rect.size.height.into(),
                    )
                },
                WindowChange::Swap => unsafe { shotori_resize(window.handle, 0., 0.) },
                WindowChange::None => {}
            }
        }
        pin.recognition.update(
            &mut recognition,
            pin.setting_up || menu.is_some() || pin.editing.is_some(),
            || window.panel(None, popup::recognizing()),
        );
        if let Some(panel) = &menu {
            if (e.kind == 1 && e.key == 27)
                || matches!(e.kind, 2 | 5)
                || !unsafe { shotori_panel_active(panel.handle) }
            {
                menu = None;
                pin.menu = false;
                continue;
            }
        } else if recognition.is_some() {
            badge = None;
            let _ = notices.try_recv();
        } else if let Ok(label) = notices.try_recv() {
            if label.is_none() {
                badge = None;
            } else if let Some(label) = label
                && let Err(err) = Badge::show(
                    &mut badge,
                    label,
                    |panel| window.panel(None, panel),
                    |win, size| {
                        unsafe { shotori_panel_move(win.handle, window.panel_bounds(None, size)) };
                        Ok(())
                    },
                )
            {
                eprintln!("[shotori] pin badge: {err}");
            }
        } else if badge.as_ref().is_some_and(Badge::expired) {
            badge = None;
        }
        pin.pump_edit()?;
        if pin.editing.is_none()
            && let Some((layer, screen)) = editor.take()
        {
            let local = pin
                .placement
                .take()
                .map(|b| Rect {
                    x: b.left().into(),
                    y: b.top().into(),
                    width: b.size.width.into(),
                    height: b.size.height.into(),
                })
                .unwrap_or_default();
            unsafe { shotori_edit_restore(window.handle, screen, local) };
            drop(layer);
            continue;
        }
        if (e.slot == 1) != pin.editing.is_some() && e.kind != 0 {
            continue;
        }
        if pin.editing.is_some()
            && e.kind == 1
            && pin.edit_key(&e.key(), e.ctrl(), e.shift(), e.alt())?
        {
            continue;
        }
        if let Some(session) = pin.editing.as_mut() {
            session.ctrl = e.ctrl();
            session.shift = e.shift();
            session.alt = e.alt();
            let pointer = match e.kind {
                2 => Some(Input::Press),
                3 => Some(Input::Motion),
                4 => Some(Input::Release),
                5 => Some(Input::Right),
                6 => Some(Input::Wheel(e.delta)),
                _ => None,
            };
            if let Some(event) = pointer
                && pin.pointer(event, e.x, e.y)?
            {
                continue;
            }
        }
        if pin.ghost || pin.menu || pin.editing.is_some() || e.kind == 5 {
            if e.kind != 0 {
                unsafe { shotori_forward() }
            }
            continue;
        }
        match e.kind {
            1 => {
                if let Some(cmd) = pin.shortcut(&e.key(), e.ctrl(), e.shift(), e.alt()) {
                    commands.try_send(cmd)?;
                }
            }
            2 if pin.collapsed.is_some() => commands.try_send(pins::Command::Collapse)?,
            2 if e.delta == 2. => {
                if let Some(cmd) = pin.double_click() {
                    commands.try_send(cmd)?;
                }
            }
            2 => {
                badge = None;
                unsafe { shotori_pin_drag(window.handle) }
            }
            6 => {
                let Some(action) = pins::wheel(e.ctrl(), e.shift(), e.alt()) else {
                    continue;
                };
                let zoom = if matches!(action, settings::PinWheelAction::Opacity) {
                    opacity = (opacity + e.delta * 0.05).clamp(0.2, 1.);
                    pin.opacity = (opacity * 100.).round() as u8;
                    pin.opacity_badge();
                    1.
                } else {
                    if pin.collapsed.is_some() {
                        continue;
                    }
                    pin.zoom(w, e.delta)
                };
                unsafe { shotori_adjust(window.handle, opacity, zoom) };
            }
            _ => {}
        }
    }
}

pub fn scroll(
    state: Rc<RefCell<scroll::Controller>>,
    hud: Option<scroll::Hud>,
    start: impl FnOnce(),
) -> Result<()> {
    let (base, grip) = {
        let session = state.borrow();
        let f = &session.frame;
        let open = |slot, mode, width, height| {
            Window::open(
                Some(&f.output),
                Rect {
                    width,
                    height,
                    ..Default::default()
                },
                slot,
                mode,
                None,
            )
        };
        (
            open(1, 2, f.size.0 as f32, f.size.1 as f32)?,
            open(2, 4, 1., 1.)?,
        )
    };
    let draw = |f: &scroll::Frame| {
        let strokes = f.strokes().map(Rect::from);
        let t = ui::theme::c();
        unsafe {
            shotori_frame(
                base.handle,
                grip.handle,
                strokes.as_ptr(),
                f.grip.map(Rect::from).unwrap_or_default(),
                t.accent,
                t.capsule_on_accent(),
                0,
                0,
            )
        };
    };
    state.borrow_mut().frame_changed();
    draw(&state.borrow().frame);
    let mut press = None;
    let window = if let Some(hud) = hud {
        let (x, y, w, h) = hud.rect;
        Window::open(
            Some(&hud.output),
            Rect {
                x: x as f32,
                y: y as f32,
                width: w as f32,
                height: h as f32,
            },
            0,
            3,
            Some(hud.root),
        )?
    } else {
        Window::open(
            None,
            Rect {
                width: 1.,
                height: 1.,
                ..Default::default()
            },
            0,
            2,
            None,
        )?
    };
    start();
    while !state.borrow_mut().done() {
        {
            let mut session = state.borrow_mut();
            let previous = session.frame.panel;
            if session.frame_changed() {
                draw(&session.frame);
                if let (Some(old), Some(new)) = (previous, session.frame.panel)
                    && old.y != new.y
                {
                    unsafe { shotori_nudge(window.handle, 0, new.y - old.y) };
                }
            }
        }
        let e = Event::next();
        if e.slot == 2 && e.kind == 2 {
            press = Some(e.y);
            state.borrow_mut().begin_drag();
        } else if e.slot == 2
            && matches!(e.kind, 3 | 4)
            && let Some(y) = press
        {
            state.borrow_mut().frame.motion(e.y - y, e.kind == 4);
            if e.kind == 4 {
                press = None;
            }
        } else if e.kind == 1 {
            state.borrow_mut().key(&e.key(), e.ctrl(), e.alt());
        } else if e.kind != 0 {
            unsafe { shotori_forward() };
        }
    }
    Ok(())
}

fn record_hud(hud: super::record::RecordHud) -> Result<Window> {
    let (x, y, w, h) = hud.rect;
    Window::open(
        Some(&hud.output),
        Rect {
            x: x as f32,
            y: y as f32,
            width: w as f32,
            height: h as f32,
        },
        0,
        6,
        Some(hud.root),
    )
}

pub(super) fn record(
    state: Rc<RefCell<super::record::Controller>>,
    hud: Option<super::record::RecordHud>,
    start: impl FnOnce(),
) -> Result<()> {
    let frame = {
        let session = state.borrow();
        Window::open(
            Some(&session.output),
            Rect {
                width: session.screen.0 as f32,
                height: session.screen.1 as f32,
                ..Default::default()
            },
            1,
            7,
            None,
        )?
    };
    let grip = if state.borrow().moves.is_some() {
        Some(Window::open(
            Some(&state.borrow().output),
            Rect {
                width: 1.,
                height: 1.,
                ..Default::default()
            },
            2,
            8,
            None,
        )?)
    } else {
        None
    };
    let hud = record_hud(hud.context("missing macOS recording controls")?)?;
    let redraw = || {
        let session = state.borrow();
        let edges = if session.finalizing {
            [Rect::default(); 4]
        } else {
            model::placement::frame_strokes(session.rect).map(Rect::from)
        };
        let t = ui::theme::c();
        unsafe {
            shotori_frame(
                frame.handle,
                grip.as_ref().map_or(std::ptr::null_mut(), |w| w.handle),
                edges.as_ptr(),
                session.grip().map(Rect::from).unwrap_or_default(),
                session.border_color(),
                t.toolbar_text,
                t.toolbar_bg,
                t.toolbar_border,
            )
        };
    };
    redraw();
    start();
    let mut press = None;
    loop {
        let (done, changed) = state.borrow_mut().tick();
        if done {
            break;
        }
        if changed {
            redraw();
        }
        let e = Event::next();
        if e.slot == 2 && e.kind == 2 {
            press = Some((e.x, e.y));
        } else if e.slot == 2
            && matches!(e.kind, 3 | 4)
            && let Some((x, y)) = press
        {
            let moved = {
                let mut session = state.borrow_mut();
                let previous = session.local_deck();
                session.drag_motion((f64::from(e.x - x), f64::from(e.y - y)), e.kind == 4);
                let moved = session.advance_drag();
                if moved {
                    if let (Some(old), Some(new)) = (previous, session.local_deck()) {
                        unsafe { shotori_nudge(hud.handle, new.x - old.x, new.y - old.y) };
                    }
                    session.publish_crop(::record::CropUpdate::Positioned((
                        session.rect.x,
                        session.rect.y,
                    )));
                }
                moved
            };
            if moved {
                redraw();
            }
            if e.kind == 4 {
                press = None;
            }
        } else if e.kind != 0 {
            unsafe { shotori_forward() };
        }
    }
    Ok(())
}

pub(super) fn record_progress(
    hud: super::record::RecordHud,
    mut on_tick: impl FnMut() -> bool,
) -> Result<()> {
    let _hud = record_hud(hud)?;
    while !on_tick() {
        if Event::next().kind != 0 {
            unsafe { shotori_forward() };
        }
    }
    Ok(())
}
