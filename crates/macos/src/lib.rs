//! Shotori identifies NSScreens by the CoreGraphics display UUID. Numeric IDs
//! only live long enough to address one ScreenCaptureKit request.
#![cfg(any(target_os = "macos", test))]
use anyhow::{Context, ensure};
use platform::{
    BackendError,
    capture::{Capture, DesktopBackend, OutputIdentity, OutputInfo, Transform},
    clipboard::{ClipboardBackend, ClipboardData, Format},
    diagnostics::Session,
    driver::{
        Decoder, DesktopCapabilities, Notification, NotificationBackend, Platform, ScrollBackend,
    },
    scroll::{FrameSource, RegionFrame, ScrollRect, StartupError},
};
use std::{
    ffi::{c_char, c_void},
    time::Duration,
};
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
    fn shotori_copy(bytes: *const u8, len: usize, image: bool) -> bool;
    fn shotori_paste(kind: i32, data: *mut *const u8, len: *mut usize) -> *mut c_void;
    fn shotori_release(owner: *mut c_void);
    fn shotori_screen_recording_granted() -> bool;
    fn shotori_screen_recording_guide(
        title: *const c_char,
        message: *const c_char,
        open_label: *const c_char,
        quit_label: *const c_char,
    ) -> bool;
}

/// Whether this process already holds the Screen Recording grant.
pub fn screen_recording_granted() -> bool {
    #[cfg(target_os = "macos")]
    {
        unsafe { shotori_screen_recording_granted() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// Show the native macOS permission guide until Screen Recording is granted
/// or the user closes it. Returns true only once access is granted.
pub fn ask_screen_recording(
    title: &str,
    message: &str,
    open_label: &str,
    quit_label: &str,
) -> bool {
    #[cfg(target_os = "macos")]
    {
        let title = c_string(title);
        let message = c_string(message);
        let open = c_string(open_label);
        let quit = c_string(quit_label);
        unsafe {
            shotori_screen_recording_guide(
                title.as_ptr().cast(),
                message.as_ptr().cast(),
                open.as_ptr().cast(),
                quit.as_ptr().cast(),
            )
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (title, message, open_label, quit_label);
        true
    }
}

/// UTF-8 C string with the trailing NUL the C ABI expects. Interior NUL
/// bytes cannot reach the native panel, so drop them instead of failing.
fn c_string(text: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = text.bytes().filter(|&byte| byte != 0).collect();
    bytes.push(0);
    bytes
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
            std::process::Command::new("/usr/bin/osascript").args([
                "-e",
                SCRIPT,
                "--",
                request.summary,
                request.body,
            ]),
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
    fn retina_metadata_uses_uuid_without_screen_recording() {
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
            Uuid::parse_str(&info.name).ok(),
            Some(Uuid::from_bytes(screen.uuid))
        );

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

    #[test]
    fn localized_prompt_strings_become_nul_terminated_c_strings() {
        assert_eq!(
            c_string("权限"),
            vec![0xe6, 0x9d, 0x83, 0xe9, 0x99, 0x90, 0]
        );
        assert_eq!(c_string("a\0b"), b"ab\0".to_vec());
    }
}
