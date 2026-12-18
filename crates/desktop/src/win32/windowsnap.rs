//! DWM frame bounds exclude the invisible resize margins of GetWindowRect.
use super::capture::monitors;
use anyhow::{Result, ensure};
use platform::windowsnap::{CompositorSnapshot, SnapRect};
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    UI::WindowsAndMessaging::*,
};

pub(super) fn snapshot(deadline: Instant) -> Result<CompositorSnapshot> {
    unsafe extern "system" fn collect(h: HWND, data: LPARAM) -> i32 {
        // Store handles only. All fallible metadata queries happen after
        // EnumWindows returns, and a closed window can simply disappear.
        unsafe { &mut *(data as *mut Vec<HWND>) }.push(h);
        1
    }
    let screens = monitors()?;
    let mut windows = Vec::<HWND>::new();
    let focused = unsafe { GetForegroundWindow() };
    let screen = unsafe { MonitorFromWindow(focused, MONITOR_DEFAULTTONULL) };
    let focused_output = screens
        .iter()
        .find(|m| m.handle == screen)
        .map(|m| m.info.name.clone());
    ensure!(
        unsafe { EnumWindows(Some(collect), (&mut windows as *mut Vec<HWND>) as isize) } != 0,
        "window enumeration failed"
    );
    let mut rects = Vec::new();
    for (index, h) in windows.into_iter().enumerate() {
        ensure!(Instant::now() < deadline, "window enumeration timed out");
        let mut bounds = RECT::default();
        let mut class = [0u16; 256];
        let mut cloaked = 0u32;
        let (handle, len) = unsafe {
            if IsWindowVisible(h) == 0
                || IsIconic(h) != 0
                || h == GetShellWindow()
                || GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
            {
                continue;
            }
            if DwmGetWindowAttribute(
                h,
                DWMWA_CLOAKED as u32,
                (&mut cloaked as *mut u32).cast(),
                4,
            ) >= 0
                && cloaked != 0
            {
                continue;
            }
            if DwmGetWindowAttribute(
                h,
                DWMWA_EXTENDED_FRAME_BOUNDS as u32,
                (&mut bounds as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            ) < 0
                && GetWindowRect(h, &mut bounds) == 0
            {
                continue;
            }
            (
                MonitorFromWindow(h, MONITOR_DEFAULTTONULL),
                GetClassNameW(h, class.as_mut_ptr(), class.len() as i32),
            )
        };
        let Some(m) = screens.iter().find(|m| m.handle == handle) else {
            continue;
        };
        if bounds.right <= bounds.left || bounds.bottom <= bounds.top {
            continue;
        }
        let scale = m.info.native_scale;
        rects.push(SnapRect::from_xywh(
            m.info.logical_pos.0 as f32 + (bounds.left - m.bounds.left) as f32 / scale,
            m.info.logical_pos.1 as f32 + (bounds.top - m.bounds.top) as f32 / scale,
            (bounds.right - bounds.left) as f32 / scale,
            (bounds.bottom - bounds.top) as f32 / scale,
            String::from_utf16_lossy(&class[..len as usize]),
            h == focused,
            u64::MAX - index as u64,
        ));
    }
    Ok(CompositorSnapshot {
        rects,
        focused_output,
    })
}
