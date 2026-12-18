//! GPUI identifies NSScreens by the CoreGraphics display UUID. Numeric IDs
//! only live long enough to address one ScreenCaptureKit request.
#![cfg(any(target_os = "macos", test))]
use anyhow::{Context, ensure};
use gpui_kit::{Bounds, Keystroke, Pixels, Point, Window, WindowKind, WindowOptions};
use platform::{
    BackendError,
    capture::{Capture, DesktopBackend, OutputIdentity, OutputInfo, Transform},
    clipboard::{ClipboardBackend, ClipboardData, Format},
    diagnostics::Session,
    driver::{
        Decoder, DesktopCapabilities, Notification, NotificationBackend, Platform, PreviewBackend,
        ScrollBackend, SurfaceBackend,
    },
    scroll::{FrameSource, RegionFrame, ScrollRect, StartupError},
    surface::{Level, Placement, SurfaceSpec},
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{ffi::c_void, time::Duration};
use uuid::Uuid;

pub struct Mac;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Screen {
    uuid: [u8; 16],
    id: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    pixels_w: u32,
    pixels_h: u32,
}

#[repr(C)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

// All slices are borrowed synchronously. Native completion handlers own
// their results and never access a Rust allocation after a timeout.
unsafe extern "C" {
    fn shotori_screens(screens: *mut Screen, capacity: usize) -> usize;
    fn shotori_capture(screen: Screen, rect: Rect, width: u32, height: u32, rgba: *mut u8) -> i32;
    fn shotori_surface(view: *mut c_void, overlay: bool, placement: i32, x: f32, y: f32) -> bool;
    fn shotori_regions(view: *mut c_void, rects: *const Rect, count: usize) -> bool;
    fn shotori_copy(bytes: *const u8, len: usize, image: bool) -> bool;
    fn shotori_paste(kind: i32, data: *mut *const u8, len: *mut usize) -> *mut c_void;
    fn shotori_release(owner: *mut c_void);
}

fn screens() -> anyhow::Result<Vec<Screen>> {
    let mut screens = vec![Screen::default(); 32];
    let count = unsafe { shotori_screens(screens.as_mut_ptr(), screens.len()) };
    ensure!(
        (1..=screens.len()).contains(&count),
        "CoreGraphics display enumeration failed"
    );
    screens.truncate(count);
    Ok(screens)
}

impl Screen {
    fn info(self) -> OutputInfo {
        OutputInfo {
            name: Uuid::from_bytes(self.uuid).to_string(),
            identity: OutputIdentity::Native,
            description: format!("Display {}", self.id),
            make: String::new(),
            model: String::new(),
            logical_pos: (self.x, self.y),
            logical_size: (self.width, self.height),
            physical_size: (self.pixels_w, self.pixels_h),
            native_scale: self.pixels_w as f32 / self.width as f32,
            transform: Transform::Normal,
            refresh_mhz: None,
        }
    }

    fn capture(self, rect: ScrollRect) -> anyhow::Result<Capture> {
        ensure!(rect.fits(self.width, self.height), "region outside display");
        let mut frame = self.info().into_geometry_capture();
        frame.width = span(rect.x, rect.width, self.width, self.pixels_w);
        frame.height = span(rect.y, rect.height, self.height, self.pixels_h);
        frame.logical_pos = (self.x + rect.x, self.y + rect.y);
        frame.logical_size = Some((rect.width, rect.height));
        let len = u64::from(frame.width) * u64::from(frame.height);
        ensure!(
            (1..=134_217_728).contains(&len),
            "invalid capture dimensions"
        );
        frame.rgba = vec![0; len as usize * 4];
        let area = Rect {
            x: rect.x as f32,
            y: rect.y as f32,
            width: rect.width as f32,
            height: rect.height as f32,
        };
        match unsafe {
            shotori_capture(
                self,
                area,
                frame.width,
                frame.height,
                frame.rgba.as_mut_ptr(),
            )
        } {
            0 => Ok(frame),
            1 => Err(BackendError::PermissionDenied("macOS Screen Recording").into()),
            2 => Err(BackendError::Unsupported("ScreenCaptureKit requires macOS 14").into()),
            3 => anyhow::bail!("ScreenCaptureKit timed out"),
            code => anyhow::bail!("ScreenCaptureKit failed on {} ({code})", frame.output_name),
        }
    }
}

fn span(start: i32, length: i32, logical: i32, physical: u32) -> u32 {
    let edge = |v: i32| (v as f64 * physical as f64 / logical as f64).round() as u32;
    edge(start + length) - edge(start)
}

impl DesktopBackend for Mac {
    fn outputs(&self) -> anyhow::Result<Vec<OutputInfo>> {
        Ok(screens()?.into_iter().map(Screen::info).collect())
    }
    fn display_uuid(&self, name: &str) -> Option<Uuid> {
        Uuid::parse_str(name).ok()
    }
    fn freeze(&self) -> anyhow::Result<Vec<Capture>> {
        let mut frames = Vec::new();
        let mut failure = None;
        for screen in screens()? {
            match screen.capture(ScrollRect {
                x: 0,
                y: 0,
                width: screen.width,
                height: screen.height,
            }) {
                Ok(frame) => frames.push(frame),
                Err(err) if err.is::<BackendError>() => return Err(err),
                Err(err) => {
                    eprintln!("[shotori] {err:#}");
                    failure = Some(err);
                }
            }
        }
        if frames.is_empty()
            && let Some(error) = failure
        {
            return Err(error);
        }
        Ok(frames)
    }
}

impl ScrollBackend for Mac {
    fn open_region(
        &self,
        output: String,
        rect: ScrollRect,
    ) -> Result<impl FrameSource + 'static, StartupError> {
        let screen = screens()?
            .into_iter()
            .find(|s| s.info().name == output)
            .context("display disconnected")?;
        if !rect.fits(screen.width, screen.height) {
            return Err(StartupError::OutsideOutput);
        }
        Ok(screen)
    }
}
impl FrameSource for Screen {
    fn capture_region(&mut self, rect: ScrollRect) -> anyhow::Result<RegionFrame> {
        let frame = self.capture(rect)?;
        RegionFrame::new(rect, frame.width, frame.height, frame.rgba)
    }
}

fn view(window: &Window) -> anyhow::Result<*mut c_void> {
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(window)?.as_raw() else {
        anyhow::bail!("expected NSView")
    };
    Ok(handle.ns_view.as_ptr())
}

impl SurfaceBackend for Mac {
    type Window = Window;
    type Options = WindowOptions;
    type Point = Point<Pixels>;
    type Bounds = Bounds<Pixels>;
    fn configure(
        &self,
        _: SurfaceSpec<Self::Point>,
        options: &mut WindowOptions,
    ) -> anyhow::Result<()> {
        options.kind = WindowKind::Floating;
        options.is_movable = false;
        options.is_resizable = false;
        Ok(())
    }
    fn apply(&self, window: &Window, spec: &SurfaceSpec<Self::Point>) -> anyhow::Result<()> {
        let (mode, x, y) = match spec.placement {
            Placement::FillDisplay => (0, 0., 0.),
            Placement::At(p) => (1, p.x.as_f32(), p.y.as_f32()),
            Placement::WorkAreaTopCenter { offset } => (2, 0., offset),
        };
        ensure!(
            unsafe { shotori_surface(view(window)?, spec.level == Level::Overlay, mode, x, y) },
            "missing AppKit screen"
        );
        Ok(())
    }
    fn restrict_input(&self, window: &Window, regions: &[Self::Bounds]) -> anyhow::Result<()> {
        let rects: Vec<_> = regions
            .iter()
            .map(|r| Rect {
                x: r.origin.x.as_f32(),
                y: r.origin.y.as_f32(),
                width: r.size.width.as_f32(),
                height: r.size.height.as_f32(),
            })
            .collect();
        ensure!(
            unsafe { shotori_regions(view(window)?, rects.as_ptr(), rects.len()) },
            "missing AppKit window"
        );
        Ok(())
    }
}
impl PreviewBackend for Mac {
    type Key = Keystroke;
}

struct Pasteboard(Decoder);
fn copy(bytes: &[u8], image: bool) -> anyhow::Result<()> {
    ensure!(
        unsafe { shotori_copy(bytes.as_ptr(), bytes.len(), image) },
        "NSPasteboard write failed"
    );
    Ok(())
}
impl ClipboardBackend for Pasteboard {
    fn copy_text(&self, text: &str) -> anyhow::Result<()> {
        copy(text.as_bytes(), false)
    }
    fn copy_image(&self, _: u32, _: u32, _: &[u8], png: &[u8], _: bool) -> anyhow::Result<()> {
        ensure!(!png.is_empty(), "missing PNG");
        copy(png, true)
    }
    fn read(&self, preferences: &[Format]) -> anyhow::Result<ClipboardData> {
        for format in preferences {
            let kind = match format {
                Format::Png => 0,
                Format::Tiff => 1,
                Format::Text => 2,
                Format::Jpeg => 3,
                Format::Webp => 4,
                Format::Bmp => 5,
            };
            let mut data = std::ptr::null();
            let mut len = 0;
            let owner = unsafe { shotori_paste(kind, &mut data, &mut len) };
            if owner.is_null() {
                continue;
            }
            // The retained NSData keeps this nonempty slice alive through decoding.
            let bytes = unsafe { std::slice::from_raw_parts(data, len) };
            let result = if *format == Format::Text {
                String::from_utf8(bytes.to_vec())
                    .map(ClipboardData::Text)
                    .map_err(Into::into)
            } else {
                (self.0)(bytes)
            };
            unsafe { shotori_release(owner) };
            return result;
        }
        anyhow::bail!("no supported pasteboard data")
    }
}
impl NotificationBackend for Mac {
    fn notify(&self, request: Notification<'_>) -> anyhow::Result<bool> {
        const SCRIPT: &str = "on run argv\n\
            display notification (item 2 of argv) with title (item 1 of argv)\n\
            end run";
        let result = system::process::run(
            std::process::Command::new("/usr/bin/osascript")
                .args(["-e", SCRIPT, "--", request.summary, request.body]),
            system::process::Input::None,
            0,
            4096,
            Duration::from_secs(5),
        )?;
        ensure!(
            result.status.success(),
            "osascript failed: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        Ok(false)
    }
}
impl Platform for Mac {
    fn session(&self) -> Session {
        Session {
            protocol: "AppKit",
            display: "CoreGraphics".into(),
            desktop: "macOS".into(),
            snap_backend: None,
        }
    }
    fn clipboard(&self, decode: Decoder) -> impl ClipboardBackend {
        Pasteboard(decode)
    }
    fn capabilities(&self) -> DesktopCapabilities {
        DesktopCapabilities {
            floating_covers_dialogs: true,
            overlay_settle: Duration::from_millis(150),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retina_metadata_matches_gpui_without_screen_recording() {
        let screen = Screen {
            uuid: [7; 16],
            x: -1512,
            y: -20,
            width: 1512,
            height: 982,
            pixels_w: 3024,
            pixels_h: 1964,
            ..Default::default()
        };
        let info = screen.info();
        assert_eq!(
            Mac.display_uuid(&info.name),
            Some(Uuid::from_bytes(screen.uuid))
        );
        assert_eq!(Mac.display_uuid("Display 0"), None);
        assert_eq!(info.effective_scale(), 2.);
        assert_eq!(info.logical_pos, (-1512, -20));
        assert_eq!(info.logical_size, (1512, 982));
    }

    #[test]
    fn adjacent_regions_round_shared_edge_once() {
        assert_eq!(span(0, 1, 2, 3), 2);
        assert_eq!(span(1, 1, 2, 3), 1);
        assert_eq!(span(0, 2, 2, 3), 3);
    }
}
