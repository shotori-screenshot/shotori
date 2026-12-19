//! Thin layered popups leave the captured client completely uncovered.
//! The four strokes pass pointer input through, only the grip takes capture.
use super::*;
use crate::scroll::{Controller, Frame};
use windows_sys::Win32::Graphics::Gdi::*;

const CLASS: *const u16 = windows_sys::w!("ShotoriScrollEdge");

unsafe extern "system" fn paint(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg != WM_PAINT {
            return DefWindowProcW(hwnd, msg, w, l);
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        if !dc.is_null() {
            let t = ui::theme::c();
            let brush = GetStockObject(DC_BRUSH).cast();
            let color = |c: u32| (c >> 8).swap_bytes() >> 8;
            SetDCBrushColor(dc, color(t.accent));
            FillRect(dc, &ps.rcPaint, brush);
            if GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TRANSPARENT == 0 {
                let mut r = RECT::default();
                if GetClientRect(hwnd, &mut r) != 0 {
                    SetDCBrushColor(dc, color(t.capsule_on_accent()));
                    for i in [2, 4] {
                        let y = r.bottom * i / 6;
                        let line = RECT {
                            left: r.right / 4,
                            right: r.right * 3 / 4,
                            top: y,
                            bottom: y + (r.bottom / 10).max(1),
                        };
                        FillRect(dc, &line, brush);
                    }
                }
            }
        }
        EndPaint(hwnd, &ps);
        0
    }
}

pub(super) struct Border {
    windows: Vec<HWND>,
    monitor: RECT,
    press: Option<i32>,
}

impl Border {
    pub fn open(owner: HWND, frame: &Frame) -> Result<Self> {
        let monitor = desktop::monitor_rects()?
            .remove(&frame.output)
            .context("scroll display disconnected")?;
        let mut border = Self {
            windows: Vec::new(),
            monitor,
            press: None,
        };
        unsafe {
            let instance = GetWindowLongPtrW(owner, GWLP_HINSTANCE) as HINSTANCE;
            let class = WNDCLASSW {
                lpfnWndProc: Some(paint),
                hInstance: instance,
                lpszClassName: CLASS,
                hCursor: LoadCursorW(null_mut(), IDC_SIZENS),
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(io::Error::last_os_error().into());
            }
            for i in 0..5 {
                let flags = WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | if i < 4 { WS_EX_TRANSPARENT } else { 0 };
                let hwnd = CreateWindowExW(
                    flags,
                    CLASS,
                    std::ptr::null(),
                    WS_POPUP,
                    0,
                    0,
                    1,
                    1,
                    owner,
                    null_mut(),
                    instance,
                    std::ptr::null(),
                );
                if hwnd.is_null() {
                    return Err(io::Error::last_os_error().into());
                }
                border.windows.push(hwnd);
                ensure!(
                    SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) != 0,
                    "cannot show scroll border"
                );
            }
        }
        border.place(frame, None)?;
        Ok(border)
    }
    pub fn place(&self, frame: &Frame, preview: Option<&Overlay>) -> Result<()> {
        let edge = |v: geometry::Pixels| (f32::from(v) * frame.scale).round() as i32;
        let pieces = frame.strokes().into_iter().map(Some).chain([frame.grip]);
        for (&hwnd, bounds) in self.windows.iter().zip(pieces) {
            unsafe {
                let Some(b) = bounds.filter(|b| {
                    b.size.width > geometry::px(0.) && b.size.height > geometry::px(0.)
                }) else {
                    ShowWindow(hwnd, SW_HIDE);
                    continue;
                };
                let (x, y) = (edge(b.left()), edge(b.top()));
                ensure!(
                    SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        self.monitor.left + x,
                        self.monitor.top + y,
                        edge(b.right()) - x,
                        edge(b.bottom()) - y,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW
                    ) != 0,
                    "cannot move scroll border"
                );
            }
        }
        if let (Some(p), Some(win)) = (frame.panel, preview) {
            let y = self.monitor.top + edge(geometry::px(p.y as f32));
            ensure!(
                unsafe {
                    SetWindowPos(
                        win.hwnd(),
                        HWND_TOPMOST,
                        win.bounds.left,
                        y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE,
                    )
                } != 0,
                "cannot move scroll deck"
            );
        }
        Ok(())
    }
    pub fn input(&mut self, msg: &MSG, state: &mut Controller) -> bool {
        if self.press.is_some() && self.windows.last() != Some(&unsafe { GetCapture() }) {
            self.press = None;
            state.frame.release();
        }
        if self.windows.last() != Some(&msg.hwnd) {
            return false;
        }
        match msg.message {
            WM_LBUTTONDOWN => {
                self.press = Some(msg.pt.y);
                state.begin_drag();
                unsafe {
                    SetCapture(msg.hwnd);
                }
            }
            WM_MOUSEMOVE | WM_LBUTTONUP if self.press.is_some() => {
                let released = msg.message == WM_LBUTTONUP;
                let dy = (msg.pt.y - self.press.unwrap_or(msg.pt.y)) as f32 / state.frame.scale;
                state.frame.motion(dy, released);
                if released {
                    self.press = None;
                    unsafe {
                        ReleaseCapture();
                    }
                }
            }
            _ => return false,
        }
        true
    }
}
impl Drop for Border {
    fn drop(&mut self) {
        for &hwnd in &self.windows {
            if unsafe { DestroyWindow(hwnd) } == 0 {
                eprintln!(
                    "[shotori] scroll border cleanup: {}",
                    io::Error::last_os_error()
                );
            }
        }
    }
}
