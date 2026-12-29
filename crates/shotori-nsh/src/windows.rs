//! Native Shell top-level views on the physical rectangles captured by GDI.
use super::{Input, Screen, Session};
use anyhow::{Context, Result, ensure};
use nsh_platform_windows::{App, AppOptions, AppView};
use std::{io, ptr::null_mut, rc::Rc};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::ClientToScreen},
    System::Ole::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

struct Overlay {
    view: Rc<AppView>,
    bounds: RECT,
    origin: (i32, i32),
    scale: f32,
}

// Placement also runs on live pins after zoom, rotation and keyboard nudges.
// Only ShowWindow should change visibility, including while the editor is open.
fn popup_style(current: u32) -> u32 {
    WS_POPUP | WS_CLIPCHILDREN | (current & WS_VISIBLE)
}

impl Overlay {
    fn hwnd(&self) -> HWND {
        self.view.hwnd().0
    }
    fn place(&self) -> Result<()> {
        let h = self.hwnd();
        let r = self.bounds;
        // NSH may accept WM_DPICHANGED's suggested rectangle on the first
        // move. Reassert the captured rectangle after the DPI transition.
        unsafe {
            let style = popup_style(GetWindowLongW(h, GWL_STYLE) as u32);
            SetLastError(0);
            if SetWindowLongW(h, GWL_STYLE, style as i32) == 0 && GetLastError() != 0 {
                return Err(io::Error::last_os_error().into());
            }
            let corner = DWMWCP_DONOTROUND;
            // Optional on Windows 10, where corners are square already.
            let status = DwmSetWindowAttribute(
                h,
                DWMWA_WINDOW_CORNER_PREFERENCE as _,
                (&raw const corner).cast(),
                size_of_val(&corner) as u32,
            );
            if status < 0 && status != E_INVALIDARG {
                eprintln!("[shotori] cannot disable rounded corners: {status:#x}");
            }
            for _ in 0..2 {
                if SetWindowPos(
                    h,
                    HWND_TOPMOST,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_FRAMECHANGED | SWP_NOACTIVATE,
                ) == 0
                {
                    return Err(io::Error::last_os_error().into());
                }
                if self.covers()? {
                    return Ok(());
                }
            }
        }
        anyhow::bail!("capture client area does not cover its monitor")
    }
    fn covers(&self) -> Result<bool> {
        let mut p = POINT::default();
        let mut client = RECT::default();
        if unsafe {
            GetClientRect(self.hwnd(), &mut client) == 0 || ClientToScreen(self.hwnd(), &mut p) == 0
        } {
            return Err(io::Error::last_os_error().into());
        }
        let r = self.bounds;
        Ok((p.x, p.y, p.x + client.right, p.y + client.bottom)
            == (r.left, r.top, r.right, r.bottom))
    }
}
impl Drop for Overlay {
    fn drop(&mut self) {
        self.view.stop();
        unsafe {
            if IsWindow(self.hwnd()) != 0 && DestroyWindow(self.hwnd()) == 0 {
                eprintln!(
                    "[shotori] cannot destroy overlay: {}",
                    io::Error::last_os_error()
                );
            }
        }
    }
}

pub fn run(session: Session, screens: Vec<Screen>) -> Result<()> {
    with_ole(|| host(session, screens))
}

fn with_ole(f: impl FnOnce() -> Result<()>) -> Result<()> {
    let status = unsafe { OleInitialize(null_mut()) };
    ensure!(status >= 0, "OLE initialization failed: {status:#x}");
    let result = f();
    finish_message_loop();
    unsafe { OleUninitialize() };
    result
}

fn finish_message_loop() {
    // NSH calls PostQuitMessage when its last top-level is destroyed.
    // Windows synthesizes WM_QUIT only after earlier posted work drains.
    // A filtered peek can miss it and terminate the next pin or scroll loop.
    // Never block here: startup failures may have created no window at all.
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            if msg.message == WM_QUIT {
                break;
            }
            DispatchMessageW(&msg);
        }
    }
}

// GetMessageW sleeps even when the Rust action queue has new work. Create
// the thread queue before the worker starts so early completions can wake it.
pub(super) fn detector_waker() -> impl Fn() + Send {
    let id = unsafe {
        PeekMessageW(&mut MSG::default(), null_mut(), 0, 0, PM_NOREMOVE);
        windows_sys::Win32::System::Threading::GetCurrentThreadId()
    };
    move || {
        if unsafe { PostThreadMessageW(id, WM_NULL, 0, 0) } == 0 {
            eprintln!(
                "[shotori] detector wake failed: {}",
                io::Error::last_os_error()
            );
        }
    }
}

fn host(mut session: Session, screens: Vec<Screen>) -> Result<()> {
    let mut monitors = desktop::monitor_rects()?;
    platform::boot_mark("displays matched");
    // Showing a window beneath a stationary cursor can post WM_MOUSEMOVE.
    // Keep the pre-overlay keyboard focus until the cursor actually moves.
    let mut cursor = POINT::default();
    let initial_cursor =
        (unsafe { GetCursorPos(&mut cursor) } != 0).then_some((cursor.x, cursor.y));
    let mut overlays = vec![];
    for screen in screens {
        let frame = screen.frame;
        let bounds = monitors
            .remove(&frame.output_name)
            .context("captured monitor disconnected")?;
        ensure!(
            (bounds.right - bounds.left, bounds.bottom - bounds.top)
                == (frame.width as i32, frame.height as i32),
            "monitor resolution changed during capture"
        );
        let view = AppView::new(
            None,
            AppOptions {
                skip_taskbar: true,
                ..Default::default()
            },
        )?;
        let overlay = Overlay {
            view,
            bounds,
            origin: frame.logical_pos,
            scale: frame.scale,
        };
        overlay.place()?;
        overlay.view.load(App::Rust(screen.root));
        overlays.push(overlay);
    }
    platform::boot_mark("overlay constructed");
    let timer = if ui::e2e::SCENE.action.is_some() {
        let id = unsafe { SetTimer(null_mut(), 0, 1500, None) };
        ensure!(id != 0, "failed to start debug timer");
        Some(id)
    } else {
        None
    };
    for o in &overlays {
        o.view.show();
        ensure!(o.covers()?, "overlay resized during startup");
    }
    // Consume capture gestures before NSH dispatch. Keep pumping all other
    // messages, including the engine's paint commits, on this same thread.
    let mut msg = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } {
            -1 => return Err(io::Error::last_os_error().into()),
            0 => return Ok(()),
            _ => {}
        }
        if session.drain_actions()? {
            return Ok(());
        }
        if msg.hwnd.is_null() && msg.message == WM_TIMER && Some(msg.wParam) == timer {
            ensure!(
                unsafe { KillTimer(null_mut(), msg.wParam) } != 0,
                "cannot stop debug timer"
            );
            if session.scripted_action()? {
                return Ok(());
            }
            continue;
        }
        if let Some(i) = overlays.iter().position(|o| o.hwnd() == msg.hwnd) {
            session.ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
            session.shift = unsafe { GetKeyState(VK_SHIFT as i32) } < 0;
            session.alt = unsafe { GetKeyState(VK_MENU as i32) } < 0;
            match msg.message {
                WM_KEYDOWN => {
                    let vk = msg.wParam as u16;
                    let key = match vk {
                        VK_ESCAPE => "escape".into(),
                        VK_RETURN => "enter".into(),
                        VK_BACK => "backspace".into(),
                        VK_DELETE => "delete".into(),
                        VK_UP => "up".into(),
                        VK_DOWN => "down".into(),
                        VK_LEFT => "left".into(),
                        VK_RIGHT => "right".into(),
                        VK_F1..=VK_F24 => format!("f{}", vk - VK_F1 + 1),
                        VK_HOME => "home".into(),
                        VK_END => "end".into(),
                        VK_PRIOR => "pageup".into(),
                        VK_NEXT => "pagedown".into(),
                        VK_TAB => "tab".into(),
                        VK_SPACE => "space".into(),
                        VK_INSERT => "insert".into(),
                        VK_OEM_MINUS => "-".into(),
                        VK_OEM_PLUS => "=".into(),
                        VK_OEM_4 => "[".into(),
                        VK_OEM_6 => "]".into(),
                        VK_OEM_COMMA => ",".into(),
                        48..=57 | 65..=90 => (vk as u8 as char).to_ascii_lowercase().to_string(),
                        _ => String::new(),
                    };
                    let ctrl = unsafe { GetKeyState(VK_CONTROL as i32) } < 0;
                    if session.forward_key(&key, session.shift) {
                        unsafe {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    } else if session.key_on(i, &key, ctrl, session.shift, session.alt)? {
                        return Ok(());
                    }
                    continue;
                }
                WM_CLOSE => return Ok(()),
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP | WM_MOUSEWHEEL
                | WM_RBUTTONDOWN => {
                    let event = match msg.message {
                        WM_RBUTTONDOWN => Input::Right,
                        WM_MOUSEWHEEL => Input::Wheel((msg.wParam >> 16) as i16 as f32 / 120.),
                        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => Input::Press,
                        WM_LBUTTONUP => Input::Release,
                        _ => Input::Motion,
                    };
                    let press = &overlays[i];
                    // MSG.pt stays in physical desktop coordinates under a grab.
                    // Convert on the monitor under the cursor, then subtract
                    // the press origin in the editor's logical desktop.
                    let at = overlays
                        .iter()
                        .find(|o| {
                            let r = o.bounds;
                            (r.left..r.right).contains(&msg.pt.x)
                                && (r.top..r.bottom).contains(&msg.pt.y)
                        })
                        .unwrap_or(press);
                    let x = (msg.pt.x - at.bounds.left) as f32 / at.scale
                        + (at.origin.0 - press.origin.0) as f32;
                    let y = (msg.pt.y - at.bounds.top) as f32 / at.scale
                        + (at.origin.1 - press.origin.1) as f32;
                    if session.route_control(i, &event, x, y) {
                        unsafe {
                            DispatchMessageW(&msg);
                        }
                        continue;
                    }
                    if matches!(event, Input::Motion)
                        && session.pressed.is_none()
                        && session.editor.pointer_global().is_none()
                        && initial_cursor == Some((msg.pt.x, msg.pt.y))
                    {
                        session.hover(i, x, y, true)?;
                        continue;
                    }
                    if matches!(event, Input::Press) {
                        unsafe {
                            SetCapture(msg.hwnd);
                        }
                        ensure!(
                            unsafe { GetCapture() } == msg.hwnd,
                            "pointer capture failed"
                        );
                    } else if matches!(event, Input::Release)
                        && unsafe { GetCapture() } == msg.hwnd
                        && unsafe { ReleaseCapture() } == 0
                    {
                        return Err(io::Error::last_os_error().into());
                    }
                    if session.input(i, event, x, y)? {
                        return Ok(());
                    }
                    continue;
                }
                _ => {}
            }
        }
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

mod recording;
mod scroll_frame;
pub(super) use recording::{record, record_progress};

pub fn scroll(
    state: Rc<std::cell::RefCell<super::scroll::Controller>>,
    hud: Option<super::scroll::Hud>,
    start: impl FnOnce(),
) -> Result<()> {
    with_ole(|| {
        let preview = hud
            .map(|hud| -> Result<Overlay> {
                let monitor = desktop::monitor_rects()?
                    .remove(&hud.output)
                    .context("scroll monitor disconnected")?;
                let (x, y, w, h) = hud.rect;
                let edge = |v: i32| (v as f32 * hud.scale).round() as i32;
                let surface = Overlay {
                    view: AppView::new(
                        None,
                        AppOptions {
                            // Only this independent HUD should sample the desktop behind it.
                            transparent: true,
                            skip_taskbar: true,
                            ..Default::default()
                        },
                    )?,
                    bounds: RECT {
                        left: monitor.left + edge(x),
                        right: monitor.left + edge(x + w),
                        top: monitor.top + edge(y),
                        bottom: monitor.top + edge(y + h),
                    },
                    origin: hud.origin,
                    scale: hud.scale,
                };
                surface.place()?;
                surface.view.load(App::Rust(hud.root));
                surface.view.show();
                Ok(surface)
            })
            .transpose()?;
        scroll_input(state, start, preview.as_ref())
    })
}

fn scroll_input(
    state: Rc<std::cell::RefCell<super::scroll::Controller>>,
    start: impl FnOnce(),
    preview: Option<&Overlay>,
) -> Result<()> {
    // Reuse the Win32 STATIC window class for a keyboard-only popup. It has no
    // client content and never enters the pixels sampled by the worker.
    unsafe {
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            windows_sys::w!("STATIC"),
            std::ptr::null(),
            WS_POPUP,
            0,
            0,
            1,
            1,
            null_mut(),
            null_mut(),
            null_mut(),
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        let result = (|| {
            ensure!(
                SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA) != 0,
                "could not hide scroll input surface"
            );
            ensure!(
                SetTimer(hwnd, 1, 25, None) != 0,
                "could not start scroll event timer"
            );
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            // The preview still offers Finish and Cancel if Windows
            // declines foreground activation after the overlay closes.
            ensure!(
                preview.is_some() || GetForegroundWindow() == hwnd,
                "keyboard focus unavailable for scrolling"
            );
            state.borrow_mut().frame_changed();
            let mut border = scroll_frame::Border::open(hwnd, &state.borrow().frame)?;
            start();
            let mut msg = MSG::default();
            while !state.borrow_mut().done() {
                if state.borrow_mut().frame_changed() {
                    border.place(&state.borrow().frame, preview)?;
                }
                ensure!(
                    GetMessageW(&mut msg, null_mut(), 0, 0) > 0,
                    "scroll message loop ended"
                );
                if border.input(&msg, &mut state.borrow_mut()) {
                    continue;
                }
                if msg.message == WM_KEYDOWN {
                    let key = match msg.wParam as u16 {
                        VK_ESCAPE => "escape",
                        VK_SPACE => "space",
                        VK_RETURN => "enter",
                        67 => "c",
                        83 => "s",
                        80 => "p",
                        _ => "",
                    };
                    state.borrow_mut().key(
                        key,
                        GetKeyState(VK_CONTROL as i32) < 0,
                        GetKeyState(VK_MENU as i32) < 0,
                    );
                } else {
                    DispatchMessageW(&msg);
                }
            }
            Ok(())
        })();
        if DestroyWindow(hwnd) == 0 {
            eprintln!("[shotori] scroll cleanup: {}", io::Error::last_os_error());
        }
        result
    }
}

mod pin_edit;
mod pin_popup;

// NSH already composites transparent pixels with DirectComposition. An
// additional Win32 layer starts invisible until its global alpha is set.
fn pin_style(current: u32, opacity: u8, pass: bool) -> u32 {
    let base = current & !(WS_EX_LAYERED | WS_EX_TRANSPARENT);
    if pass {
        base | WS_EX_LAYERED | WS_EX_TRANSPARENT
    } else if opacity < 100 {
        base | WS_EX_LAYERED
    } else {
        base
    }
}

fn present_pin(hwnd: HWND, pin: &super::pins::Pin, pass: bool) -> Result<()> {
    let opacity = if pin.setting_up { 0 } else { pin.opacity };
    unsafe {
        let current = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let style = pin_style(current, opacity, pass);
        if current != style {
            SetLastError(0);
            if SetWindowLongW(hwnd, GWL_EXSTYLE, style as i32) == 0 && GetLastError() != 0 {
                return Err(io::Error::last_os_error()).context("set pin window style");
            }
        }
        if style & WS_EX_LAYERED != 0 {
            let alpha = (u16::from(opacity) * 255 / 100) as u8;
            if SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA) == 0 {
                return Err(io::Error::last_os_error()).context("set pin opacity");
            }
        }
    }
    Ok(())
}

pub fn pin(mut pin: super::pins::Pin, ready: impl FnOnce()) -> Result<()> {
    with_ole(|| {
        let monitor = desktop::monitor_rects()?
            .remove(&pin.target.output_name)
            .context("pin monitor disconnected")?;
        let origin = pin.target.logical_pos;
        let scale = pin.target.display_scale;
        let x = |v: geometry::Pixels| {
            monitor.left + ((f32::from(v) - origin.0 as f32) * scale).round() as i32
        };
        let y = |v: geometry::Pixels| {
            monitor.top + ((f32::from(v) - origin.1 as f32) * scale).round() as i32
        };
        let mut surface = Overlay {
            view: AppView::new(
                None,
                AppOptions {
                    transparent: true,
                    skip_taskbar: true,
                    ..Default::default()
                },
            )?,
            bounds: RECT {
                left: x(pin.rect.left()),
                top: y(pin.rect.top()),
                right: x(pin.rect.right()),
                bottom: y(pin.rect.bottom()),
            },
            scale,
            origin,
        };
        surface.place()?;
        let (root, inbox, commands) = pin.attach();
        let notices = pin.subscribe();
        let mut panels = pin_popup::Panels::default();
        let mut editor = None;
        surface.view.load(App::Rust(root));
        let hwnd = surface.hwnd();
        let mut pass = false;
        present_pin(hwnd, &pin, pass)?;
        unsafe {
            surface.view.show();
            ensure!(SetTimer(hwnd, 0x107, 30, None) != 0, "pin timer failed");
            pin.record_history();
            ready();
            let mut msg = MSG::default();
            loop {
                match GetMessageW(&mut msg, null_mut(), 0, 0) {
                    -1 => return Err(io::Error::last_os_error().into()),
                    0 => return Ok(()),
                    _ => {}
                }
                while let Ok(cmd) = inbox.try_recv() {
                    use super::pins::WindowChange;
                    let r = &mut surface.bounds;
                    ensure!(GetWindowRect(hwnd, r) != 0, "pin bounds unavailable");
                    let size = geometry::size(
                        geometry::px((r.right - r.left) as f32 / scale),
                        geometry::px((r.bottom - r.top) as f32 / scale),
                    );
                    let change = pin.apply(cmd)?;
                    match change {
                        WindowChange::Menu(at) => {
                            if let Err(e) = panels.menu(hwnd, at, &pin, &commands) {
                                pin.menu = false;
                                eprintln!("[shotori] pin menu: {e}");
                            }
                        }
                        WindowChange::Edit => {
                            panels = pin_popup::Panels::default();
                            match pin_edit::open(hwnd, *r, &mut pin) {
                                Ok(layer) => editor = Some(layer),
                                Err(e) => eprintln!("[shotori] pin editor: {e:#}"),
                            }
                        }
                        WindowChange::Setup(_) | WindowChange::Alpha => {
                            present_pin(hwnd, &pin, pass)?;
                        }
                        WindowChange::Input => {}
                        WindowChange::Move(dx, dy) => {
                            let x = (dx as f32 * scale).round() as i32;
                            let y = (dy as f32 * scale).round() as i32;
                            r.left += x;
                            r.right += x;
                            r.top += y;
                            r.bottom += y;
                            surface.place()?;
                        }
                        WindowChange::Resize(target) => {
                            if let Some(saved) = pin.collapsed.as_mut() {
                                saved.expanded_size = size;
                            }

                            r.right = r.left + (f32::from(target.width) * scale).round() as i32;
                            r.bottom = r.top + (f32::from(target.height) * scale).round() as i32;
                            surface.place()?;
                        }
                        WindowChange::Close => return Ok(()),
                        change @ (WindowChange::Swap | WindowChange::Reset) => {
                            let r = &mut surface.bounds;
                            ensure!(GetWindowRect(hwnd, r) != 0, "pin bounds unavailable");
                            let (w, h) = if change == WindowChange::Swap {
                                (r.bottom - r.top, r.right - r.left)
                            } else {
                                (
                                    (f32::from(pin.rect.size.width) * scale).round() as i32,
                                    (f32::from(pin.rect.size.height) * scale).round() as i32,
                                )
                            };
                            r.right = r.left + w;
                            r.bottom = r.top + h;
                            surface.place()?;
                        }
                        WindowChange::None => {}
                    }
                }
                match panels.update(hwnd, &notices, &msg, &mut pin) {
                    Ok(true) => continue,
                    Err(e) => eprintln!("[shotori] pin badge: {e}"),
                    Ok(false) => {}
                }
                // WS_EX_TRANSPARENT applies to the entire layered window. Keep
                // the unlock button interactive even when mouse messages bypass us.
                if pin.ghost || pass {
                    let mut pt = POINT::default();
                    let mut r = RECT::default();
                    let chip = (super::pins::CHIP as f32 * scale).ceil() as i32;
                    let next = pin.ghost
                        && GetCursorPos(&mut pt) != 0
                        && GetWindowRect(hwnd, &mut r) != 0
                        && !(pt.x >= r.right - chip
                            && pt.x < r.right
                            && pt.y >= r.top
                            && pt.y < r.top + chip);
                    if next != pass {
                        pass = next;
                        present_pin(hwnd, &pin, pass)?;
                    }
                }
                pin.pump_edit()?;
                if pin.editing.is_none()
                    && let Some(layer) = editor.take()
                {
                    let stale = msg.hwnd == layer.hwnd();
                    pin_edit::restore(&mut surface, layer, &mut pin)?;
                    if stale {
                        continue;
                    }
                }
                if let Some(layer) = editor.as_ref()
                    && msg.hwnd == layer.hwnd()
                {
                    let hwnd = layer.hwnd();
                    let scale = layer.scale;
                    if msg.message == WM_CLOSE {
                        pin.finish_edit(false)?;
                        continue;
                    }
                    if let Some(session) = pin.editing.as_mut() {
                        session.shift = GetKeyState(VK_SHIFT as i32) < 0;
                        session.alt = GetKeyState(VK_MENU as i32) < 0;
                        session.ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                    }
                    let input = match msg.message {
                        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => Some(Input::Press),
                        WM_LBUTTONUP => Some(Input::Release),
                        WM_MOUSEMOVE => Some(Input::Motion),
                        WM_MOUSEWHEEL => {
                            Some(Input::Wheel((msg.wParam >> 16) as i16 as f32 / 120.))
                        }
                        WM_RBUTTONDOWN => Some(Input::Right),
                        _ => None,
                    };
                    if let Some(input) = input {
                        // Wheel lParam is screen-local, button lParam is client-local.
                        // MSG.pt is consistently in physical desktop coordinates.
                        let x = (msg.pt.x - layer.bounds.left) as f32 / scale;
                        let y = (msg.pt.y - layer.bounds.top) as f32 / scale;
                        if pin.pointer(input, x, y)? {
                            if matches!(input, Input::Press) {
                                SetCapture(hwnd);
                                ensure!(GetCapture() == hwnd, "pin pointer capture failed");
                            }
                            if matches!(input, Input::Release)
                                && GetCapture() == hwnd
                                && ReleaseCapture() == 0
                            {
                                return Err(io::Error::last_os_error().into());
                            }
                            continue;
                        }
                    }
                }
                if pin.editing.is_some() && msg.message == WM_KEYDOWN {
                    let key = match msg.wParam as u16 {
                        VK_RETURN => "enter".into(),
                        VK_ESCAPE => "escape".into(),
                        VK_DELETE => "delete".into(),
                        VK_BACK => "backspace".into(),
                        65..=90 => (msg.wParam as u8 as char).to_ascii_lowercase().to_string(),
                        _ => String::new(),
                    };
                    if pin.edit_key(
                        &key,
                        GetKeyState(VK_CONTROL as i32) < 0,
                        GetKeyState(VK_SHIFT as i32) < 0,
                        GetKeyState(VK_MENU as i32) < 0,
                    )? {
                        continue;
                    }
                }
                if msg.hwnd == hwnd && !pin.ghost && !pin.menu && pin.editing.is_none() {
                    let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
                    match msg.message {
                        WM_CLOSE => return Ok(()),
                        WM_KEYDOWN => {
                            let key = match msg.wParam as u16 {
                                VK_ESCAPE => "escape".into(),
                                VK_DELETE => "delete".into(),
                                VK_BACK => "backspace".into(),
                                VK_SPACE => "space".into(),
                                VK_LEFT => "left".into(),
                                VK_RIGHT => "right".into(),
                                VK_UP => "up".into(),
                                VK_DOWN => "down".into(),
                                VK_OEM_4 => "[".into(),
                                VK_OEM_6 => "]".into(),
                                48..=57 | 65..=90 => {
                                    (msg.wParam as u8 as char).to_ascii_lowercase().to_string()
                                }
                                _ => String::new(),
                            };
                            if let Some(cmd) = pin.shortcut(
                                &key,
                                ctrl,
                                GetKeyState(VK_SHIFT as i32) < 0,
                                GetKeyState(VK_MENU as i32) < 0,
                            ) {
                                commands.try_send(cmd)?;
                                continue;
                            }
                        }
                        WM_LBUTTONDBLCLK => {
                            if let Some(cmd) = pin.double_click() {
                                commands.try_send(cmd)?;
                            }
                            continue;
                        }
                        WM_LBUTTONDOWN => {
                            let pt =
                                (msg.pt.x as u16 as usize) | ((msg.pt.y as u16 as usize) << 16);
                            let mut before = RECT::default();
                            let located = GetWindowRect(hwnd, &mut before) != 0;
                            panels.dismiss_badge();
                            SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, pt as isize);
                            let mut after = RECT::default();
                            if pin.collapsed.is_some()
                                && located
                                && GetWindowRect(hwnd, &mut after) != 0
                                && before.left == after.left
                                && before.top == after.top
                            {
                                commands.try_send(super::pins::Command::Collapse)?;
                            }
                            continue;
                        }
                        WM_MOUSEWHEEL => {
                            let steps = (msg.wParam >> 16) as i16 as f32 / 120.;
                            let Some(action) = super::pins::wheel(
                                ctrl,
                                GetKeyState(VK_SHIFT as i32) < 0,
                                GetKeyState(VK_MENU as i32) < 0,
                            ) else {
                                continue;
                            };
                            if matches!(action, model::settings::PinWheelAction::Opacity) {
                                pin.opacity = (i32::from(pin.opacity) + (steps * 5.).round() as i32)
                                    .clamp(20, 100)
                                    as u8;
                                pin.opacity_badge();
                                present_pin(hwnd, &pin, pass)?;
                            } else {
                                let r = &mut surface.bounds;
                                ensure!(GetWindowRect(hwnd, r) != 0, "cannot locate pin");
                                if pin.collapsed.is_some() {
                                    continue;
                                }
                                let factor = pin.zoom((r.right - r.left) as f32 / scale, steps);
                                let w = (r.right - r.left) as f32 * factor;
                                r.left +=
                                    ((msg.pt.x - r.left) as f32 * (1. - factor)).round() as i32;
                                r.top += ((msg.pt.y - r.top) as f32 * (1. - factor)).round() as i32;
                                r.right = r.left + w.round() as i32;
                                r.bottom = r.top
                                    + (w * pin.frame.height as f32 / pin.frame.width as f32)
                                        .round()
                                        .max(1.) as i32;
                                surface.place()?;
                            }
                            continue;
                        }
                        _ => {}
                    }
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follow_up_loop_does_not_inherit_quit_behind_posted_work() {
        // Use a private thread queue without opening any desktop windows.
        std::thread::spawn(|| unsafe {
            let mut msg = MSG::default();
            PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
            let id = windows_sys::Win32::System::Threading::GetCurrentThreadId();
            assert_ne!(PostThreadMessageW(id, WM_NULL, 0, 0), 0);
            PostQuitMessage(0);
            finish_message_loop();
            assert_eq!(PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE), 0);
            // Early failure before any view was created posts no quit.
            finish_message_loop();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn placement_preserves_visible_and_hidden_popups() {
        let popup = WS_POPUP | WS_CLIPCHILDREN;
        assert_eq!(popup_style(WS_OVERLAPPEDWINDOW), popup);
        assert_eq!(popup_style(popup | WS_VISIBLE), popup | WS_VISIBLE);
    }

    #[test]
    fn opaque_pins_leave_the_layer_after_unlock_or_opacity_reset() {
        let base = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP;
        assert_eq!(pin_style(base, 100, false), base);
        let ghost = pin_style(base, 100, true);
        assert_eq!(ghost, base | WS_EX_LAYERED | WS_EX_TRANSPARENT);
        assert_eq!(pin_style(ghost, 100, false), base);
        let dim = pin_style(ghost, 70, false);
        assert_eq!(dim, base | WS_EX_LAYERED);
        assert_eq!(pin_style(dim, 0, false), dim);
        assert_eq!(pin_style(dim, 100, false), base);
    }
}
