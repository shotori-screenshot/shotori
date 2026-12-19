//! Anchor to the live HWND, including after a cross-DPI drag.
use super::*;
use crate::pins::Pin;
use geometry::{Bounds, point, px, size};
use windows_sys::Win32::{
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::HiDpi::GetDpiForWindow,
};

pub(super) fn open(owner: HWND, r: RECT, pin: &mut Pin) -> Result<Overlay> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let dpi = unsafe {
        ensure!(
            GetMonitorInfoW(
                MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST),
                &mut info
            ) != 0,
            "pin display unavailable"
        );
        GetDpiForWindow(owner)
    };
    ensure!(dpi > 0, "pin DPI unavailable");
    let scale = dpi as f32 / 96.;
    let m = info.rcMonitor;
    let logical = |v: i32| px(v as f32 / scale);
    let extent = |b: RECT| size(logical(b.right - b.left), logical(b.bottom - b.top));
    let anchor = Bounds::new(
        point(logical(r.left - m.left), logical(r.top - m.top)),
        extent(r),
    );
    let layer = Overlay {
        view: AppView::new(
            None,
            AppOptions {
                skip_taskbar: true,
                transparent: true,
                ..Default::default()
            },
        )?,
        bounds: m,
        origin: (0, 0),
        scale,
    };
    layer.place()?;
    let root = pin.begin_edit(anchor, extent(m), scale)?;
    layer.view.load(App::Rust(root));
    unsafe {
        ShowWindow(owner, SW_HIDE);
    }
    layer.view.show();
    Ok(layer)
}

pub(super) fn restore(owner: &mut Overlay, layer: Overlay, pin: &mut Pin) -> Result<()> {
    if let Some(b) = pin.placement.take() {
        let edge = |v: geometry::Pixels| (f32::from(v) * layer.scale).round() as i32;
        owner.bounds = RECT {
            left: layer.bounds.left + edge(b.left()),
            top: layer.bounds.top + edge(b.top()),
            right: layer.bounds.left + edge(b.right()),
            bottom: layer.bounds.top + edge(b.bottom()),
        };
        owner.place()?;
    }
    unsafe {
        ShowWindow(owner.hwnd(), SW_SHOW);
    }
    Ok(())
}
