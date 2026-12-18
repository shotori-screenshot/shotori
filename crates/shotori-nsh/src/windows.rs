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
            SetLastError(0);
            if SetWindowLongW(h, GWL_STYLE, (WS_POPUP | WS_CLIPCHILDREN) as i32) == 0
                && GetLastError() != 0
            {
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
    let status = unsafe { OleInitialize(null_mut()) };
    ensure!(status >= 0, "OLE initialization failed: {status:#x}");
    let result = host(session, screens);
    unsafe {
        OleUninitialize();
    }
    result
}

fn host(mut session: Session, screens: Vec<Screen>) -> Result<()> {
    let mut monitors = desktop::monitor_rects()?;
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
        if let Some(i) = overlays.iter().position(|o| o.hwnd() == msg.hwnd) {
            match msg.message {
                WM_KEYDOWN if msg.wParam == VK_ESCAPE as usize => return Ok(()),
                WM_CLOSE => return Ok(()),
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                    let event = match msg.message {
                        WM_LBUTTONDOWN => {
                            unsafe {
                                SetCapture(msg.hwnd);
                            }
                            ensure!(
                                unsafe { GetCapture() } == msg.hwnd,
                                "pointer capture failed"
                            );
                            Input::Press
                        }
                        WM_LBUTTONUP => {
                            if unsafe { GetCapture() } == msg.hwnd
                                && unsafe { ReleaseCapture() } == 0
                            {
                                return Err(io::Error::last_os_error().into());
                            }
                            Input::Release
                        }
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
