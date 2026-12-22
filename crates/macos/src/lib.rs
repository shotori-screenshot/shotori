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
    windowsnap::{CompositorSnapshot, SnapRect},
};
use std::{
    ffi::{CString, c_char, c_void},
    time::{Duration, Instant},
};
use uuid::Uuid;

pub struct Mac;

pub mod record;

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

/// One on-screen window as reported by `CGWindowListCopyWindowInfo`. Bounds
/// are already in the signed global logical points that `Screen` uses, so
/// no scale or origin conversion is applied. `layer`, `alpha` and `pid`
/// filtering lives in Rust to keep the policy testable without a display.
#[repr(C)]
#[derive(Clone, Copy)]
struct Window {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    alpha: f64,
    pid: i32,
    layer: i32,
    owner: [u8; 256],
}

fn blank_window() -> Window {
    Window {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
        alpha: 0.0,
        pid: 0,
        layer: 0,
        owner: [0; 256],
    }
}

const WINDOW_CAPACITY: usize = 512;

impl Window {
    fn owner_name(&self) -> String {
        let len = self
            .owner
            .iter()
            .position(|&byte| byte == 0)
            .unwrap_or(self.owner.len());
        String::from_utf8_lossy(&self.owner[..len]).into_owned()
    }
}

// All slices are borrowed synchronously. Native completion handlers own
// their results and never access a Rust allocation after a timeout.
unsafe extern "C" {
    fn shotori_screens(screens: *mut Screen, capacity: usize) -> usize;
    fn shotori_windows(windows: *mut Window, capacity: usize) -> usize;
    fn shotori_capture(screen: Screen, rect: Rect, width: u32, height: u32, rgba: *mut u8) -> i32;
    fn shotori_copy_file(path: *const c_char) -> bool;
    fn shotori_copy(bytes: *const u8, len: usize, image: bool) -> bool;
    fn shotori_paste(kind: i32, data: *mut *const u8, len: *mut usize) -> *mut c_void;
    fn shotori_release(owner: *mut c_void);
    fn shotori_notify(
        title: *const c_char,
        body: *const c_char,
        error: *mut c_char,
        capacity: usize,
    ) -> i32;
    #[cfg(target_os = "macos")]
    fn shotori_screen_recording_granted() -> bool;
    #[cfg(target_os = "macos")]
    fn shotori_screen_recording_drag_supported() -> bool;
    #[cfg(target_os = "macos")]
    fn shotori_screen_recording_guide(
        title: *const c_char,
        message: *const c_char,
        open_label: *const c_char,
        quit_label: *const c_char,
    ) -> bool;
}

/// Copy a NUL-terminated native message into an owned Rust string.
fn c_error(message: &[c_char]) -> String {
    let bytes: Vec<u8> = message
        .iter()
        .take_while(|&&byte| byte != 0)
        .map(|&byte| byte.cast_unsigned())
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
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

/// Whether the OS accepts an app bundle dropped into the Screen &
/// System Audio Recording list. False from macOS 27.3, where the list
/// only grows through its "+" button or the TCC request prompt.
pub fn screen_recording_drag_supported() -> bool {
    #[cfg(target_os = "macos")]
    {
        unsafe { shotori_screen_recording_drag_supported() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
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

fn windows() -> anyhow::Result<Vec<Window>> {
    let mut raw = vec![blank_window(); WINDOW_CAPACITY];
    let count = unsafe { shotori_windows(raw.as_mut_ptr(), raw.len()) };
    ensure!(
        count != usize::MAX,
        "CoreGraphics window enumeration failed"
    );
    raw.truncate(count.min(raw.len()));
    Ok(raw)
}

/// Normal application windows in front-to-back order. CoreGraphics reports
/// bounds in global logical points on every display, including negative
/// secondary origins, so no scale or origin conversion is applied here.
/// Own overlays, Dock/menu-bar layers, fully transparent windows and
/// zero-area placeholders are excluded. The first surviving window is the
/// frontmost normal window and stands in for the focused one; the rest keep
/// their stacking rank as recency.
fn snap_rects(windows: &[Window], own_pid: i32) -> Vec<SnapRect> {
    let mut rects = Vec::new();
    for (index, window) in windows.iter().enumerate() {
        if window.pid == own_pid
            || window.layer != 0
            || window.alpha <= 0.0
            || window.alpha.is_nan()
        {
            continue;
        }
        if !window.x.is_finite()
            || !window.y.is_finite()
            || !window.width.is_finite()
            || !window.height.is_finite()
            || window.width <= 0.0
            || window.height <= 0.0
        {
            continue;
        }
        rects.push(SnapRect::from_xywh(
            window.x as f32,
            window.y as f32,
            window.width as f32,
            window.height as f32,
            window.owner_name(),
            rects.is_empty(),
            u64::MAX - index as u64,
        ));
    }
    rects
}

fn overlap(window: &SnapRect, screen: &Screen) -> f64 {
    let left = f64::from(window.x).max(f64::from(screen.x));
    let top = f64::from(window.y).max(f64::from(screen.y));
    let right = (f64::from(window.x) + f64::from(window.width))
        .min(f64::from(screen.x) + f64::from(screen.width));
    let bottom = (f64::from(window.y) + f64::from(window.height))
        .min(f64::from(screen.y) + f64::from(screen.height));
    (right - left).max(0.0) * (bottom - top).max(0.0)
}

/// Focused output is the display with the largest overlap with the focused
/// window; windows spanning a Retina and an external display land on the one
/// showing most of their area instead of whichever display contains a corner.
fn focused_output(rects: &[SnapRect], screens: &[Screen]) -> Option<String> {
    let focused = rects.iter().find(|rect| rect.focused)?;
    screens
        .iter()
        .map(|screen| (screen, overlap(focused, screen)))
        .filter(|(_, area)| *area > 0.0)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(screen, _)| screen.info().name)
}

fn snapshot(deadline: Instant) -> anyhow::Result<CompositorSnapshot> {
    ensure!(Instant::now() < deadline, "window enumeration timed out");
    let screens = screens()?;
    let windows = windows()?;
    let rects = snap_rects(&windows, std::process::id() as i32);
    Ok(CompositorSnapshot {
        focused_output: focused_output(&rects, &screens),
        rects,
    })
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
    fn copy_file(&self, path: &std::path::Path) -> anyhow::Result<()> {
        let file = std::fs::canonicalize(path).context("resolving pasteboard file")?;
        let path = CString::new(file.as_os_str().as_encoded_bytes())?;
        ensure!(
            unsafe { shotori_copy_file(path.as_ptr()) },
            "NSPasteboard file URL write failed"
        );
        Ok(())
    }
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
        let title = CString::new(request.summary).context("notification title contains NUL")?;
        let body = CString::new(request.body).context("notification body contains NUL")?;
        let mut message = [0 as c_char; 512];
        let status = unsafe {
            shotori_notify(
                title.as_ptr(),
                body.as_ptr(),
                message.as_mut_ptr(),
                message.len(),
            )
        };
        notification_result(status, &message)
    }
}

fn notification_result(status: i32, message: &[c_char]) -> anyhow::Result<bool> {
    match status {
        1 => Ok(false), // Delivery does not imply the user clicked the banner.
        0 => anyhow::bail!("macOS notifications require an app bundle; run Shotori.app"),
        _ => {
            let reason = c_error(message);
            ensure!(!reason.is_empty(), "notification failed (status {status})");
            anyhow::bail!("notification failed: {reason}")
        }
    }
}

// Darwin limits sockaddr_un.sun_path to 104 bytes. Use a short, fixed
// channel under the per-user temporary directory shared with CLI children.
#[cfg(unix)]
fn record_endpoint() -> anyhow::Result<std::path::PathBuf> {
    use platform::system::DirectoryBackend;
    let directory = std::env::temp_dir().join("shotori-record");
    unix_system::UnixSystem::private_dir(&directory)?;
    Ok(directory.join("r.sock"))
}

impl Platform for Mac {
    #[cfg(unix)]
    fn connect(
        &self,
        name: &str,
        timeout: Duration,
    ) -> anyhow::Result<Option<Box<dyn platform::ipc::Stream>>> {
        if name != "record" {
            return Ok(None);
        }
        unix_system::ipc::connect_at(&record_endpoint()?, timeout)
    }
    #[cfg(unix)]
    fn connect_or_bind(
        &self,
        name: &str,
        timeout: Duration,
    ) -> anyhow::Result<platform::ipc::Channel> {
        if name != "record" {
            return Ok(platform::ipc::Channel::LocalOnly);
        }
        unix_system::ipc::bind_or_join_at(&record_endpoint()?, timeout)
    }

    fn session(&self) -> Session {
        Session {
            protocol: "AppKit",
            display: "CoreGraphics".into(),
            desktop: "macOS".into(),
            snap_backend: Some("CGWindowList"),
        }
    }
    fn snapshot(&self, deadline: Instant) -> anyhow::Result<CompositorSnapshot> {
        snapshot(deadline)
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

    fn window(x: f64, y: f64, width: f64, height: f64, pid: i32, owner: &str) -> Window {
        let mut window = blank_window();
        window.x = x;
        window.y = y;
        window.width = width;
        window.height = height;
        window.alpha = 1.0;
        window.pid = pid;
        let bytes = owner.as_bytes();
        let len = bytes.len().min(window.owner.len() - 1);
        window.owner[..len].copy_from_slice(&bytes[..len]);
        window
    }

    fn screen(x: i32, y: i32, width: i32, height: i32, uuid: [u8; 16]) -> Screen {
        Screen {
            uuid,
            x,
            y,
            width,
            height,
            ..Default::default()
        }
    }

    #[test]
    fn notifications_require_a_bundle_and_never_report_activation() {
        assert!(!notification_result(1, &[]).unwrap());
        assert!(
            notification_result(0, &[])
                .unwrap_err()
                .to_string()
                .contains("Shotori.app")
        );
        assert!(notification_result(2, &[]).is_err());
    }

    #[test]
    fn native_error_message_stops_at_nul() {
        let bytes: Vec<c_char> = b"denied\0trailing"
            .iter()
            .map(|&b| c_char::try_from(b).expect("ASCII fits c_char"))
            .collect();
        assert_eq!(c_error(&bytes), "denied");
        assert_eq!(
            notification_result(-1, &bytes).unwrap_err().to_string(),
            "notification failed: denied"
        );
        assert_eq!(c_error(&[0]), "");
    }

    #[test]
    fn snap_rects_keep_logical_points_and_stacking_order() {
        let mut chrome = window(0., 0., 1512., 30., 8, "Window Server");
        chrome.layer = 25;
        let mut hidden = window(50., 50., 300., 300., 43, "Hidden");
        hidden.alpha = 0.;
        let windows = [
            window(0., 0., 1512., 982., 7, "Shotori"),
            chrome,
            window(100., 120., 800., 600., 42, "Finder"),
            hidden,
            window(-1900., 50., 1200., 900., 44, "Terminal"),
            window(10., 10., 0., 100., 45, "Empty"),
        ];
        let rects = snap_rects(&windows, 7);
        assert_eq!(rects.len(), 2);

        let finder = &rects[0];
        assert_eq!(
            (finder.x, finder.y, finder.width, finder.height),
            (100., 120., 800., 600.)
        );
        assert_eq!(finder.app_id, "Finder");
        assert!(finder.focused);
        assert_eq!(finder.recency, u64::MAX - 2);

        let terminal = &rects[1];
        assert_eq!(
            (terminal.x, terminal.y, terminal.width, terminal.height),
            (-1900., 50., 1200., 900.)
        );
        assert_eq!(terminal.app_id, "Terminal");
        assert!(!terminal.focused);
        assert!(terminal.recency < finder.recency);
    }

    #[test]
    fn focused_output_picks_the_display_with_the_largest_overlap() {
        let screens = [
            screen(0, 0, 1512, 982, [1; 16]),
            screen(-1920, -200, 1920, 1080, [2; 16]),
        ];
        let focused = |x: f32, y: f32, width: f32, height: f32| {
            vec![SnapRect::from_xywh(
                x,
                y,
                width,
                height,
                String::new(),
                true,
                u64::MAX,
            )]
        };

        // Straddles the seam at x = 0: 600 pt on the main display, 400 pt
        // on the external one, including a negative vertical origin.
        assert_eq!(
            focused_output(&focused(-400., -100., 1000., 700.), &screens),
            Some(Uuid::from_bytes([1; 16]).to_string())
        );
        assert_eq!(
            focused_output(&focused(-1600., 80., 800., 600.), &screens),
            Some(Uuid::from_bytes([2; 16]).to_string())
        );
        // A window completely outside every active display maps nowhere.
        assert_eq!(
            focused_output(&focused(2000., 2000., 400., 300.), &screens),
            None
        );
        assert_eq!(focused_output(&[], &screens), None);
    }

    #[test]
    fn window_bridge_layout_matches_native_struct() {
        assert_eq!(size_of::<Window>(), 304);
        assert_eq!(std::mem::offset_of!(Window, alpha), 32);
        assert_eq!(std::mem::offset_of!(Window, pid), 40);
        assert_eq!(std::mem::offset_of!(Window, layer), 44);
        assert_eq!(std::mem::offset_of!(Window, owner), 48);
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a graphical session with visible windows"]
    fn live_snapshot_reports_visible_windows() {
        let snapshot = snapshot(Instant::now() + Duration::from_secs(2)).unwrap();
        eprintln!(
            "{} window(s), focused output {:?}",
            snapshot.rects.len(),
            snapshot.focused_output
        );
        for rect in &snapshot.rects {
            eprintln!("{rect:?}");
        }
        assert!(snapshot.rects.iter().filter(|rect| rect.focused).count() <= 1);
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
