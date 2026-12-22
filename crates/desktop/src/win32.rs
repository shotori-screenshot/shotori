//! Win32 session integration. Clipboard ownership transfers to the system,
//! so there is no clipboard daemon or resident selection source.
mod capture;
pub(crate) mod record;
mod record_ipc;
mod windowsnap;

use anyhow::{Result, ensure};
use platform::{clipboard::*, diagnostics::Session, driver::*, windowsnap::CompositorSnapshot};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::UI::HiDpi::*;

pub struct Windows;

pub(super) fn initialize() {
    if unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } == 0
        && unsafe { GetAwarenessFromDpiAwarenessContext(GetThreadDpiAwarenessContext()) }
            != DPI_AWARENESS_PER_MONITOR_AWARE
    {
        eprintln!(
            "[shotori] per-monitor DPI setup failed: {}",
            std::io::Error::last_os_error()
        );
    }
}

impl Platform for Windows {
    fn connect(
        &self,
        name: &str,
        timeout: Duration,
    ) -> Result<Option<Box<dyn platform::ipc::Stream>>> {
        if name == "record" {
            record_ipc::connect(timeout)
        } else {
            Ok(None)
        }
    }
    fn connect_or_bind(&self, name: &str, timeout: Duration) -> Result<platform::ipc::Channel> {
        if name == "record" {
            record_ipc::bind(timeout)
        } else {
            Ok(platform::ipc::Channel::LocalOnly)
        }
    }
    fn session(&self) -> Session {
        Session {
            protocol: "Win32",
            display: "GDI".into(),
            desktop: "Windows".into(),
            snap_backend: Some("DWM"),
        }
    }
    fn snapshot(&self, deadline: Instant) -> Result<CompositorSnapshot> {
        windowsnap::snapshot(deadline)
    }
    fn clipboard(&self, _: Decoder) -> impl ClipboardBackend {
        Windows
    }
    fn capabilities(&self) -> DesktopCapabilities {
        DesktopCapabilities {
            floating_covers_dialogs: true,
            overlay_settle: Duration::from_millis(100),
            ..Default::default()
        }
    }
}
impl NotificationBackend for Windows {
    fn notify(&self, request: Notification<'_>) -> Result<bool> {
        notify_rust::Notification::new()
            .summary(request.summary)
            .body(request.body)
            .show()?;
        Ok(false)
    }
}
impl ClipboardBackend for Windows {
    fn copy_file(&self, path: &std::path::Path) -> Result<()> {
        arboard::Clipboard::new()?
            .set()
            .file_list(&[std::path::absolute(path)?])?;
        Ok(())
    }
    fn copy_image(&self, w: u32, h: u32, rgba: &[u8], _: &[u8], _: bool) -> Result<()> {
        ensure!(
            !rgba.is_empty() && pixels::frame_matches(rgba, (w, h)),
            "invalid clipboard image"
        );
        arboard::Clipboard::new()?.set_image(arboard::ImageData {
            width: w as usize,
            height: h as usize,
            bytes: rgba.into(),
        })?;
        Ok(())
    }
    fn copy_text(&self, text: &str) -> Result<()> {
        arboard::Clipboard::new()?.set_text(text)?;
        Ok(())
    }
    fn read(&self, preferences: &[Format]) -> Result<ClipboardData> {
        let mut clipboard = arboard::Clipboard::new()?;
        let mut attempted = false;
        for format in preferences {
            if *format == Format::Text {
                match clipboard.get_text() {
                    Ok(text) => return Ok(ClipboardData::Text(text)),
                    Err(arboard::Error::ContentNotAvailable) => continue,
                    Err(e) => return Err(e.into()),
                }
            }
            if !attempted && matches!(format, Format::Png | Format::Bmp) {
                attempted = true;
                match clipboard.get_image() {
                    Ok(image) => {
                        return Ok(ClipboardData::Image {
                            w: image.width.try_into()?,
                            h: image.height.try_into()?,
                            rgba: image.bytes.into_owned(),
                        });
                    }
                    Err(arboard::Error::ContentNotAvailable) => continue,
                    Err(e) => return Err(e.into()),
                }
            }
        }
        anyhow::bail!("no compatible clipboard format")
    }
}

/// Resolve captured names against one fresh monitor snapshot. Dividing an
/// absolute desktop origin by the local DPI loses mixed-scale seams.
pub fn monitor_rects() -> Result<HashMap<String, RECT>> {
    Ok(capture::monitors()?
        .into_iter()
        .map(|m| (m.info.name, m.bounds))
        .collect())
}
