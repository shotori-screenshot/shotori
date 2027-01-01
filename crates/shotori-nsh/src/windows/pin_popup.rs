//! Owned topmost popups. The badge never activates or takes pointer input.
use super::*;
use crate::pins::{
    self,
    popup::{self, Badge, Panel},
};
use windows_sys::Win32::{
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::HiDpi::GetDpiForWindow,
};

struct Anchor {
    work: RECT,
    pin: (i32, i32, i32, i32),
    scale: f32,
}
impl Anchor {
    fn read(hwnd: HWND) -> Result<Self> {
        let mut r = RECT::default();
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            ensure!(GetWindowRect(hwnd, &mut r) != 0, "pin bounds unavailable");
            ensure!(
                GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info) != 0,
                "pin display unavailable"
            );
            let work = info.rcWork;
            let dpi = GetDpiForWindow(hwnd);
            ensure!(dpi > 0, "pin DPI unavailable");
            let scale = dpi as f32 / 96.;
            let logical = |x: i32| (x as f32 / scale).round() as i32;
            Ok(Self {
                work,
                pin: (
                    logical(r.left - work.left),
                    logical(r.top - work.top),
                    logical(r.right - r.left),
                    logical(r.bottom - r.top),
                ),
                scale,
            })
        }
    }
    fn bounds(&self, at: Option<(f32, f32)>, size: (i32, i32)) -> RECT {
        let r = self.work;
        let s = self.scale;
        let screen = (
            ((r.right - r.left) as f32 / s) as i32,
            ((r.bottom - r.top) as f32 / s) as i32,
        );
        let (x, y) = model::pin::popup_origin(screen, self.pin, at, size);
        let edge = |v: i32| (v as f32 * s).round() as i32;
        RECT {
            left: r.left + edge(x),
            top: r.top + edge(y),
            right: r.left + edge(x + size.0.min(screen.0)),
            bottom: r.top + edge(y + size.1.min(screen.1)),
        }
    }
    fn open(&self, owner: HWND, at: Option<(f32, f32)>, panel: Panel) -> Result<Overlay> {
        open_panel(
            owner,
            self.bounds(at, panel.size),
            self.scale,
            at.is_some(),
            panel,
        )
    }
}

fn open_panel(
    owner: HWND,
    bounds: RECT,
    scale: f32,
    interactive: bool,
    panel: Panel,
) -> Result<Overlay> {
    let popup = Overlay {
        view: AppView::new(
            None,
            AppOptions {
                skip_taskbar: true,
                transparent: interactive,
                ..Default::default()
            },
        )?,
        bounds,
        origin: (0, 0),
        scale,
    };
    let hwnd = popup.hwnd();
    unsafe {
        SetLastError(0);
        if !owner.is_null()
            && SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, owner as isize) == 0
            && GetLastError() != 0
        {
            return Err(io::Error::last_os_error().into());
        }
        if !interactive {
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32
                | WS_EX_NOACTIVATE
                | WS_EX_LAYERED
                | WS_EX_TRANSPARENT;
            SetLastError(0);
            if SetWindowLongW(hwnd, GWL_EXSTYLE, style as i32) == 0 && GetLastError() != 0 {
                return Err(io::Error::last_os_error().into());
            }
            ensure!(
                SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA) != 0,
                "cannot show pin badge"
            );
        }
        popup.place()?;
        let corners = DWMWCP_ROUND;
        let hr = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as _,
            (&raw const corners).cast(),
            size_of_val(&corners) as u32,
        );
        if hr < 0 && hr != E_INVALIDARG {
            eprintln!("[shotori] popup corners: {hr:#x}");
        }
        popup.view.load(App::Rust(panel.root));
        if interactive {
            popup.view.show();
        } else {
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    }
    Ok(popup)
}

pub(super) fn recognizing(output: &str) -> Result<Overlay> {
    use windows_sys::Win32::{
        Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect},
        UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
    };
    let bounds = desktop::monitor_rects()?
        .remove(output)
        .context("OCR display disconnected")?;
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut dx, mut dy) = (0, 0);
    unsafe {
        let monitor = MonitorFromRect(&bounds, MONITOR_DEFAULTTONULL);
        ensure!(
            GetMonitorInfoW(monitor, &mut info) != 0,
            "OCR work area unavailable"
        );
        ensure!(
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) >= 0 && dx > 0,
            "OCR display DPI unavailable"
        );
    }
    let panel = popup::recognizing();
    let scale = dx as f32 / 96.;
    let work = info.rcWork;
    let edge = |v: i32| (v as f32 * scale).round() as i32;
    let width = edge(panel.size.0).min(work.right - work.left);
    let left = work.left + (work.right - work.left - width) / 2;
    let top = work.top + edge(14);
    let rect = RECT {
        left,
        top,
        right: left + width,
        bottom: top + edge(panel.size.1),
    };
    open_panel(null_mut(), rect, scale, false, panel)
}

#[derive(Default)]
pub(super) struct Panels {
    menu: Option<Overlay>,
    badge: Option<Badge<Overlay>>,
    recognition: Option<Overlay>,
}
impl Panels {
    pub fn dismiss_badge(&mut self) {
        self.badge = None;
    }
    pub fn menu(
        &mut self,
        owner: HWND,
        at: Option<(f32, f32)>,
        pin: &pins::Pin,
        tx: &async_channel::Sender<pins::Command>,
    ) -> Result<()> {
        self.menu = None;
        self.badge = None;
        if at.is_some() {
            let anchor = Anchor::read(owner)?;
            let panel = popup::menu(pin, (anchor.pin.2 as f32, anchor.pin.3 as f32), tx, false);
            self.menu = Some(anchor.open(owner, at, panel)?);
        }
        Ok(())
    }
    pub fn update(
        &mut self,
        owner: HWND,
        rx: &async_channel::Receiver<Option<String>>,
        msg: &MSG,
        pin: &mut pins::Pin,
    ) -> Result<bool> {
        pin.recognition.update(
            &mut self.recognition,
            pin.setting_up || self.menu.is_some() || pin.editing.is_some(),
            || Anchor::read(owner)?.open(owner, None, popup::recognizing()),
        );
        if self.recognition.is_some() {
            self.badge = None;
        }
        if let Some(menu) = &self.menu {
            let escape = msg.message == WM_KEYDOWN && msg.wParam as u16 == VK_ESCAPE;
            let outside =
                msg.hwnd == owner && matches!(msg.message, WM_LBUTTONDOWN | WM_RBUTTONDOWN);
            if escape || outside || unsafe { GetForegroundWindow() } != menu.hwnd() {
                pin.menu = false;
                self.menu = None;
                return Ok(escape || outside);
            }
        } else if let Ok(label) = rx.try_recv() {
            let Some(label) = label else {
                self.badge = None;
                return Ok(false);
            };
            if self.recognition.is_some() {
                return Ok(false);
            }
            let anchor = Anchor::read(owner)?;
            Badge::show(
                &mut self.badge,
                label,
                |panel| anchor.open(owner, None, panel),
                |win, size| {
                    let b = anchor.bounds(None, size);
                    ensure!(
                        unsafe {
                            SetWindowPos(
                                win.hwnd(),
                                HWND_TOPMOST,
                                b.left,
                                b.top,
                                b.right - b.left,
                                b.bottom - b.top,
                                SWP_NOACTIVATE,
                            )
                        } != 0,
                        "cannot move pin badge"
                    );
                    Ok(())
                },
            )?;
        } else if self.badge.as_ref().is_some_and(Badge::expired) {
            self.badge = None;
        }
        Ok(false)
    }
}
