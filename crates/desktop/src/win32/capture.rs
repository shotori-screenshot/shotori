//! GDI provides display-oriented pixels, including on portrait monitors.
use super::Windows;
use crate::windows_geometry::{Panel, display_uuid, layout, span};
use anyhow::{Context, Result, ensure};
use platform::{capture::*, driver::ScrollBackend, scroll::*};
use std::{
    io,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::HiDpi::*};

pub(super) struct Monitor {
    pub handle: HMONITOR,
    pub info: OutputInfo,
    pub bounds: RECT,
    pub work: RECT,
}

pub(super) fn monitor(handle: HMONITOR) -> Result<Monitor> {
    let mut raw = MONITORINFOEXW::default();
    raw.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let (mut dx, mut dy) = (0, 0);
    unsafe {
        if GetMonitorInfoW(handle, std::ptr::from_mut(&mut raw).cast()) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(
            GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) >= 0
                && dx > 0
                && dx == dy,
            "invalid monitor DPI"
        );
    }
    let end = raw
        .szDevice
        .iter()
        .position(|&c| c == 0)
        .context("unterminated display name")?;
    let name = String::from_utf16(&raw.szDevice[..end])?;
    let bounds = raw.monitorInfo.rcMonitor;
    let (w, h) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
    ensure!(w > 0 && h > 0, "empty monitor");
    let scale = dx as f32 / 96.;
    let logical = |n: i32| (n as f32 / scale).round() as i32;
    let info = OutputInfo {
        name,
        identity: OutputIdentity::Native,
        description: String::new(),
        make: String::new(),
        model: String::new(),
        logical_pos: (logical(bounds.left), logical(bounds.top)),
        physical_size: (w as u32, h as u32),
        logical_size: (logical(w), logical(h)),
        native_scale: scale,
        transform: Transform::Normal,
        refresh_mhz: None,
    };
    Ok(Monitor {
        handle,
        info,
        bounds,
        work: raw.monitorInfo.rcWork,
    })
}

pub(super) fn monitors() -> Result<Vec<Monitor>> {
    unsafe extern "system" fn collect(h: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
        // EnumDisplayMonitors invokes this synchronously on the caller.
        unsafe { &mut *(data as *mut Vec<HMONITOR>) }.push(h);
        1
    }
    let mut handles = Vec::<HMONITOR>::new();
    ensure!(
        unsafe {
            EnumDisplayMonitors(
                null_mut(),
                null(),
                Some(collect),
                (&mut handles as *mut Vec<HMONITOR>) as isize,
            )
        } != 0
            && !handles.is_empty(),
        "monitor enumeration failed"
    );
    let mut screens = handles
        .into_iter()
        .map(monitor)
        .collect::<Result<Vec<_>>>()?;
    let panels = screens
        .iter()
        .map(|m| Panel {
            x: m.bounds.left,
            y: m.bounds.top,
            width: m.info.physical_size.0 as i32,
            height: m.info.physical_size.1 as i32,
            logical: m.info.logical_size,
        })
        .collect::<Vec<_>>();
    for (m, origin) in screens.iter_mut().zip(layout(&panels)) {
        if let Some(origin) = origin {
            m.info.logical_pos = origin;
        }
    }
    Ok(screens)
}

impl DesktopBackend for Windows {
    fn outputs(&self) -> Result<Vec<OutputInfo>> {
        Ok(monitors()?.into_iter().map(|m| m.info).collect())
    }
    fn display_uuid(&self, name: &str) -> Option<uuid::Uuid> {
        display_uuid(name)
    }
    fn freeze(&self) -> Result<Vec<Capture>> {
        monitors()?
            .into_iter()
            .map(|m| {
                let mut frame = m.info.into_geometry_capture();
                frame.rgba = read(
                    m.bounds.left,
                    m.bounds.top,
                    frame.width as i32,
                    frame.height as i32,
                )?;
                Ok(frame)
            })
            .collect()
    }
}

struct Region(Monitor);
impl ScrollBackend for Windows {
    fn open_region(
        &self,
        output: String,
        rect: ScrollRect,
    ) -> Result<impl FrameSource + 'static, StartupError> {
        let screen = monitors()?
            .into_iter()
            .find(|m| m.info.name == output)
            .ok_or(StartupError::OutsideOutput)?;
        let (w, h) = screen.info.logical_size;
        if !rect.fits(w, h) {
            return Err(StartupError::OutsideOutput);
        }
        Ok(Region(screen))
    }
}
impl FrameSource for Region {
    fn capture_region(&mut self, rect: ScrollRect) -> Result<RegionFrame> {
        let m = monitor(self.0.handle)?;
        ensure!(
            m.info.name == self.0.info.name
                && m.info.native_scale == self.0.info.native_scale
                && m.info.physical_size == self.0.info.physical_size
                && m.bounds.left == self.0.bounds.left
                && m.bounds.top == self.0.bounds.top,
            "display changed during scroll"
        );
        let (lw, lh) = m.info.logical_size;
        ensure!(rect.fits(lw, lh), "scroll region outside monitor");
        let (pw, ph) = m.info.physical_size;
        let (x, w) = span(m.bounds.left, rect.x, rect.width, lw, pw as i32);
        let (y, h) = span(m.bounds.top, rect.y, rect.height, lh, ph as i32);
        RegionFrame::new(rect, w as u32, h as u32, read(x, y, w, h)?)
    }
}

struct CopyContext {
    screen: HDC,
    memory: HDC,
    bitmap: HBITMAP,
}
impl Drop for CopyContext {
    fn drop(&mut self) {
        unsafe {
            if !self.memory.is_null() {
                DeleteDC(self.memory);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.screen.is_null() {
                ReleaseDC(null_mut(), self.screen);
            }
        }
    }
}

fn read(x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>> {
    ensure!(w > 0 && h > 0, "empty capture");
    let len = (w as usize)
        .checked_mul(h as usize)
        .and_then(|n| n.checked_mul(4))
        .context("frame too large")?;
    let mut pixels = Vec::<u8>::new();
    pixels.try_reserve_exact(len)?;
    pixels.resize(len, 0);
    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..Default::default()
        },
        ..Default::default()
    };
    // A negative DIB height requests top-down rows. At 32 bpp each
    // scanline is already DWORD aligned. Deselect before GetDIBits.
    unsafe {
        let mut dc = CopyContext {
            screen: GetDC(null_mut()),
            memory: null_mut(),
            bitmap: null_mut(),
        };
        ensure!(!dc.screen.is_null(), "no screen DC");
        dc.memory = CreateCompatibleDC(dc.screen);
        ensure!(!dc.memory.is_null(), "no memory DC");
        dc.bitmap = CreateCompatibleBitmap(dc.screen, w, h);
        ensure!(!dc.bitmap.is_null(), "bitmap allocation failed");
        let old = SelectObject(dc.memory, dc.bitmap);
        ensure!(!old.is_null(), "cannot select bitmap");
        if BitBlt(dc.memory, 0, 0, w, h, dc.screen, x, y, SRCCOPY | CAPTUREBLT) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(
            !SelectObject(dc.memory, old).is_null(),
            "cannot deselect bitmap"
        );
        ensure!(
            GetDIBits(
                dc.memory,
                dc.bitmap,
                0,
                h as u32,
                pixels.as_mut_ptr().cast(),
                &mut info,
                DIB_RGB_COLORS
            ) == h,
            "incomplete screen bitmap"
        );
    }
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        pixel[3] = 255;
    }
    Ok(pixels)
}
