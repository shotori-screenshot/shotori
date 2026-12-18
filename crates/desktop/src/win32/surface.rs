//! GPUI popups provide topmost tool windows. Position them in the native
//! monitor coordinate space, independently of the editor's logical layout.
use super::{Windows, capture::monitor};
use anyhow::{Result, ensure};
use gpui_kit::{Bounds, Pixels, Point, Window, WindowBounds, WindowKind, WindowOptions, point, px};
use platform::{driver::SurfaceBackend, surface::*};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{cell::RefCell, collections::HashMap, io};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{HiDpi::*, Input::KeyboardAndMouse::GetCapture, Shell::*, WindowsAndMessaging::*},
};

type Rect = Bounds<Pixels>;

fn hwnd(window: &Window) -> Result<HWND> {
    let RawWindowHandle::Win32(raw) = HasWindowHandle::window_handle(window)?.as_raw() else {
        anyhow::bail!("expected Win32 window")
    };
    Ok(raw.hwnd.get() as HWND)
}

impl SurfaceBackend for Windows {
    type Window = Window;
    type Options = WindowOptions;
    type Point = Point<Pixels>;
    type Bounds = Rect;
    fn configure(&self, spec: SurfaceSpec<Self::Point>, options: &mut WindowOptions) -> Result<()> {
        options.kind = WindowKind::PopUp;
        options.is_resizable = false;
        options.is_movable = false;
        options.is_minimizable = false;
        let handle = options
            .display_id
            .map(|id| u64::from(id) as HMONITOR)
            .unwrap_or_else(|| unsafe {
                MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
            });
        let m = monitor(handle)?;
        let scale = m.info.native_scale;
        let Some(WindowBounds::Windowed(bounds)) = &mut options.window_bounds else {
            anyhow::bail!("missing popup bounds")
        };
        let origin = point(
            px(m.bounds.left as f32 / scale),
            px(m.bounds.top as f32 / scale),
        );
        bounds.origin = match spec.placement {
            Placement::FillDisplay => {
                bounds.size = gpui_kit::size(
                    px(m.info.physical_size.0 as f32 / scale),
                    px(m.info.physical_size.1 as f32 / scale),
                );
                origin
            }
            Placement::At(offset) => origin + offset,
            Placement::WorkAreaTopCenter { offset } => point(
                px((m.work.left + m.work.right) as f32 / (2. * scale)) - bounds.size.width / 2.,
                px(m.work.top as f32 / scale + offset),
            ),
        };
        Ok(())
    }
    fn apply(&self, window: &Window, spec: &SurfaceSpec<Self::Point>) -> Result<()> {
        let h = hwnd(window)?;
        unsafe {
            if spec.keyboard == Keyboard::None {
                style(h, WS_EX_NOACTIVATE, true)?
            }
            if spec.placement == Placement::FillDisplay {
                let m = monitor(MonitorFromWindow(h, MONITOR_DEFAULTTONULL))?;
                let r = m.bounds;
                if SetWindowPos(
                    h,
                    HWND_TOPMOST,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOACTIVATE,
                ) == 0
                {
                    return Err(io::Error::last_os_error().into());
                }
            }
            if spec.pointer == Pointer::Passthrough && spec.level == Level::Overlay {
                // Keep the scroll HUD out of subsequent screen copies.
                if SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE) == 0 {
                    eprintln!(
                        "[shotori] cannot exclude HUD: {}",
                        io::Error::last_os_error()
                    );
                }
            }
        }
        Ok(())
    }

    fn restrict_input(&self, window: &Window, regions: &[Rect]) -> Result<()> {
        let h = hwnd(window)?;
        let key = h as usize;
        if !REGIONS.with_borrow(|map| map.contains_key(&key)) {
            style(h, WS_EX_LAYERED, true)?;
            if unsafe { SetLayeredWindowAttributes(h, 0, 255, LWA_ALPHA) } == 0 {
                return Err(io::Error::last_os_error().into());
            }
            ensure!(
                unsafe { SetWindowSubclass(h, Some(messages), TIMER, 0) } != 0,
                "cannot track popup destruction"
            );
        }
        REGIONS.with_borrow_mut(|map| map.insert(key, regions.to_vec()));
        if regions.is_empty() {
            unsafe {
                KillTimer(h, TIMER);
            }
            return style(h, WS_EX_TRANSPARENT, true);
        }
        ensure!(
            unsafe { SetTimer(h, TIMER, 16, None) } != 0,
            "cannot track popup cursor"
        );
        update(h)
    }
}

fn style(h: HWND, flags: u32, enable: bool) -> Result<()> {
    unsafe {
        let old = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let new = if enable { old | flags } else { old & !flags };
        if new != old {
            SetLastError(0);
            if SetWindowLongW(h, GWL_EXSTYLE, new as i32) == 0 && GetLastError() != 0 {
                return Err(io::Error::last_os_error().into());
            }
        }
    }
    Ok(())
}

// A window region would also clip visible ghost pins. HTTRANSPARENT alone
// only forwards within the same thread. Track the cursor even while the
// popup receives no mouse messages and preserve active pointer grabs.
thread_local! {
    static REGIONS: RefCell<HashMap<usize, Vec<Rect>>> = RefCell::new(HashMap::new());
}
const TIMER: usize = 0x5348;
fn update(h: HWND) -> Result<()> {
    let mut cursor = POINT::default();
    let dpi = unsafe {
        if GetCapture() == h {
            return Ok(());
        }
        if GetCursorPos(&mut cursor) == 0 || ScreenToClient(h, &mut cursor) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        GetDpiForWindow(h)
    };
    ensure!(dpi != 0, "missing popup DPI");
    let p = point(
        px(cursor.x as f32 * 96. / dpi as f32),
        px(cursor.y as f32 * 96. / dpi as f32),
    );
    let hit = REGIONS.with_borrow(|map| {
        map.get(&(h as usize))
            .is_some_and(|rects| rects.iter().any(|r| r.contains(&p)))
    });
    style(h, WS_EX_TRANSPARENT, !hit)
}

unsafe extern "system" fn messages(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if msg == WM_TIMER && w == TIMER {
        if let Err(err) = update(h) {
            eprintln!("[shotori] popup input: {err}")
        }
        return 0;
    }
    if msg == WM_NCDESTROY {
        REGIONS.with_borrow_mut(|map| map.remove(&(h as usize)));
        unsafe {
            KillTimer(h, TIMER);
            RemoveWindowSubclass(h, Some(messages), TIMER);
        }
    }
    unsafe { DefSubclassProc(h, msg, w, l) }
}
