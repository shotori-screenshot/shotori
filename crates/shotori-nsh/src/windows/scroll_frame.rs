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
            let tint = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32;
            SetDCBrushColor(dc, color(if tint == 0 { t.accent } else { tint }));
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
    press: Option<POINT>,
}

impl Border {
    pub fn open(owner: HWND, frame: &Frame) -> Result<Self> {
        let border = Self::create(owner, &frame.output, false)?;
        border.place(frame, None)?;
        Ok(border)
    }
    pub fn create(owner: HWND, output: &str, recording: bool) -> Result<Self> {
        let monitor = desktop::monitor_rects()?
            .remove(output)
            .context("border display disconnected")?;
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
                if recording {
                    recording::exclude(hwnd)?;
                }
                ensure!(
                    SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) != 0,
                    "cannot show scroll border"
                );
            }
        }

        Ok(border)
    }
    pub fn place(&self, frame: &Frame, preview: Option<&Overlay>) -> Result<()> {
        let edge = |v: geometry::Pixels| (f32::from(v) * frame.scale).round() as i32;
        self.place_pieces(frame.strokes(), frame.grip, frame.scale, 0)?;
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
    pub fn place_pieces(
        &self,
        strokes: [geometry::Bounds<geometry::Pixels>; 4],
        grip: Option<geometry::Bounds<geometry::Pixels>>,
        scale: f32,
        tint: u32,
    ) -> Result<()> {
        let edge = |v: geometry::Pixels| (f32::from(v) * scale).round() as i32;
        let pieces = strokes.into_iter().map(Some).chain([grip]);
        for (&hwnd, bounds) in self.windows.iter().zip(pieces) {
            unsafe {
                let Some(b) = bounds.filter(|b| {
                    b.size.width > geometry::px(0.) && b.size.height > geometry::px(0.)
                }) else {
                    ShowWindow(hwnd, SW_HIDE);
                    continue;
                };
                if GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32 != tint {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, tint as isize);
                    InvalidateRect(hwnd, std::ptr::null(), 0);
                }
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
                    "cannot move border"
                );
            }
        }
        Ok(())
    }
    pub fn input(&mut self, msg: &MSG, state: &mut Controller) -> bool {
        match self.gesture(msg) {
            Some(Gesture::Begin) => state.begin_drag(),
            Some(Gesture::Motion(_, y, released)) => {
                state.frame.motion(y as f32 / state.frame.scale, released);
            }
            Some(Gesture::Cancel) => {
                state.frame.release();
                return false;
            }
            None => return false,
        }
        true
    }

    pub fn gesture(&mut self, msg: &MSG) -> Option<Gesture> {
        if self.press.is_some() && self.windows.last() != Some(&unsafe { GetCapture() }) {
            self.press = None;
            return Some(Gesture::Cancel);
        }
        if self.windows.last() != Some(&msg.hwnd) {
            return None;
        }
        match msg.message {
            WM_LBUTTONDOWN => {
                self.press = Some(msg.pt);
                unsafe {
                    SetCapture(msg.hwnd);
                }
                Some(Gesture::Begin)
            }
            WM_MOUSEMOVE | WM_LBUTTONUP => {
                let press = self.press?;
                let released = msg.message == WM_LBUTTONUP;
                if released {
                    self.press = None;
                    unsafe {
                        ReleaseCapture();
                    }
                }
                Some(Gesture::Motion(
                    msg.pt.x - press.x,
                    msg.pt.y - press.y,
                    released,
                ))
            }
            _ => None,
        }
    }
}

pub(super) enum Gesture {
    Begin,
    Motion(i32, i32, bool),
    Cancel,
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
