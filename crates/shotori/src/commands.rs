//! # CLI subcommand runners (`full`, `ocr`, `qr`, `pin`, `record`, `outputs`) and shared
//! selection-target resolution
//!
//! Kept separate from `main.rs` so the binary entry point stays focused on
//! process dispatch and overlay window assembly, and so target resolution,
//! pin placement math, and output formatting are unit-tested without a
//! compositor.

use std::fmt;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::Context as _;
use desktop::pin;
use geometry::*;

use cli::{
    FullArgs, HistoryArgs, HistoryTab, OcrArgs, OutputsArgs, PinArgs, PointSpec, QrArgs,
    RecordArgs, RegionSpec, SelectionTarget,
};
use desktop::capture::{self, Capture, DisplayGeometry, OutputInfo};
use desktop::windowsnap::{self, CompositorSnapshot};
use model::session::ScreenshotSession;
use save_dialog::gif;

#[cfg(target_os = "linux")]
mod collage;

/// Sleep before screen capture when `--delay` was requested.
/// Values are already validated as finite and `>= 0` by clap; capped at one
/// hour because `--delay` settles transient menus/popups, not cron jobs.
pub fn sleep_delay(delay: f32) {
    if delay > 0.0 && delay.is_finite() {
        std::thread::sleep(Duration::from_secs_f32(delay.min(3600.0)));
    }
}

/// Failure modes when resolving a [`SelectionTarget`] against captured screens.
#[derive(Debug, PartialEq)]
pub enum TargetError {
    NoOutputs,
    UnknownOutput {
        requested: String,
        available: Vec<String>,
    },
    OutOfBounds {
        region: RegionSpec,
        desktop: Option<Bounds<Pixels>>,
    },
    NoFocusedWindow,
    NoFocusedScreen,
}

impl fmt::Display for TargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFocusedScreen => write!(
                f,
                "cannot determine the focused screen; specify --output NAME"
            ),
            Self::NoOutputs => write!(f, "no outputs available"),
            Self::UnknownOutput {
                requested,
                available,
            } => {
                write!(
                    f,
                    "unknown output '{requested}' (connected: {})",
                    if available.is_empty() {
                        "none".to_owned()
                    } else {
                        available.join(", ")
                    }
                )
            }
            Self::OutOfBounds { region, desktop } => match desktop {
                Some(d) => write!(
                    f,
                    "region {region} is outside the desktop bounds ({:.0},{:.0} {:.0}x{:.0})",
                    f32::from(d.origin.x),
                    f32::from(d.origin.y),
                    f32::from(d.size.width),
                    f32::from(d.size.height),
                ),
                None => write!(f, "region {region} does not overlap any connected output"),
            },
            Self::NoFocusedWindow => write!(
                f,
                "no focused window geometry available (unsupported compositor IPC or empty workspace)"
            ),
        }
    }
}

impl std::error::Error for TargetError {}

/// Apply a CLI [`SelectionTarget`] onto an initialized [`ScreenshotSession`].
pub fn apply_target(
    session: &mut ScreenshotSession,
    target: &SelectionTarget,
    snapshot: &CompositorSnapshot,
) -> Result<(), TargetError> {
    match target {
        SelectionTarget::AllScreens => {
            session.select_all_on(snapshot.focused_output.as_deref());
            session
                .active_output_name()
                .map(|_| ())
                .ok_or(TargetError::NoOutputs)
        }
        SelectionTarget::FocusedScreen => {
            if session.desktop_logical_bounds().is_none() {
                return Err(TargetError::NoOutputs);
            }
            if let Some(focused) = snapshot.focused_output.as_deref() {
                return session
                    .select_output(focused)
                    .then_some(())
                    .ok_or(TargetError::NoFocusedScreen);
            }
            if let Some(win) = snapshot.focused_window().map(model::windowsnap::bounds)
                && let Some(dom) = session.dominant_output_for(win).map(str::to_owned)
                && session.select_output(&dom)
            {
                return Ok(());
            }
            Err(TargetError::NoFocusedScreen)
        }
        SelectionTarget::Output(name) => {
            if session.select_output(name) {
                Ok(())
            } else {
                Err(TargetError::UnknownOutput {
                    requested: name.clone(),
                    available: session
                        .output_names()
                        .into_iter()
                        .map(str::to_owned)
                        .collect(),
                })
            }
        }
        SelectionTarget::Region(spec) => {
            let bounds = Bounds::new(
                point(px(spec.x), px(spec.y)),
                size(px(spec.width), px(spec.height)),
            );
            if session.select_bounds(bounds) {
                Ok(())
            } else {
                Err(TargetError::OutOfBounds {
                    region: *spec,
                    desktop: session.desktop_logical_bounds(),
                })
            }
        }
        SelectionTarget::FocusedWindow => {
            let Some(bounds) = snapshot.focused_window().map(model::windowsnap::bounds) else {
                return Err(TargetError::NoFocusedWindow);
            };
            if session.select_bounds(bounds) {
                Ok(())
            } else {
                Err(TargetError::NoFocusedWindow)
            }
        }
    }
}

// Focus is optional for all-screen placement. Explicit targets must
// preserve discovery errors instead of silently exporting another display.
fn target_snapshot(target: &SelectionTarget) -> anyhow::Result<CompositorSnapshot> {
    match target {
        SelectionTarget::FocusedScreen | SelectionTarget::FocusedWindow => {
            windowsnap::SnapshotQuery::try_start()?
                .finish_result()
                .context("discovering the focused capture target")
        }
        SelectionTarget::AllScreens => Ok(windowsnap::query_snapshot().unwrap_or_default()),
        _ => Ok(CompositorSnapshot::default()),
    }
}

/// Gate the interactive capture behind the platform's screen-recording
/// permission. Returns false only when the user dismisses the macOS guide;
/// other backends always report access as granted.
pub fn ensure_screen_recording() -> bool {
    if desktop::permission::screen_recording_granted() {
        return true;
    }
    let title = i18n::t!("permission.screen_recording.title").into_owned();
    let message = if desktop::permission::screen_recording_drag_supported() {
        i18n::t!("permission.screen_recording.message").into_owned()
    } else {
        i18n::t!("permission.screen_recording.message_add").into_owned()
    };
    let open_settings = i18n::t!("permission.screen_recording.open_settings").into_owned();
    let quit = i18n::t!("permission.screen_recording.quit").into_owned();
    desktop::permission::request_screen_recording(&desktop::permission::ScreenRecordingGuide {
        title: &title,
        message: &message,
        open_settings: &open_settings,
        quit: &quit,
    })
}

/// `shotori full`: non-interactive screen capture (all screens, focused screen,
/// named output, region, or focused window) to clipboard, file, and/or stdout.
pub fn run_full(args: &FullArgs) -> i32 {
    sleep_delay(args.delay);

    let target = args.target();
    let snapshot = match target_snapshot(&target) {
        Ok(snapshot) => snapshot,
        Err(error) => {
            eprintln!("[shotori] {error:#}");
            return 1;
        }
    };

    let caps = match capture::capture_all_outputs() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[shotori] capture failed: {e:#}");
            if !args.no_notify {
                notification::send(
                    i18n::t!("notify.capture_failed.title").as_ref(),
                    i18n::t!("notify.capture_failed.body").as_ref(),
                );
            }
            return 1;
        }
    };
    let mut session = ScreenshotSession::new(
        caps.into_iter().map(Arc::new).collect(),
        snapshot.rects.clone(),
    );
    if let Err(err) = apply_target(&mut session, &target, &snapshot) {
        eprintln!("[shotori] {err}");
        return 1;
    }
    let Some((w, h, rgba)) = session
        .active_output_name()
        .and_then(|host| session.crop_original(host))
    else {
        eprintln!("[shotori] capture produced an empty region");
        return 1;
    };

    let path_is_stdout = args.path.as_deref() == Some(Path::new("-"));
    let file_dest = args.path.as_deref().filter(|p| *p != Path::new("-"));
    let to_stdout = args.stdout || path_is_stdout;
    let to_clipboard = args.clipboard || (!to_stdout && file_dest.is_none());

    let mut ok = true;
    let fast_png = if to_clipboard || to_stdout {
        match model::export::encode_clipboard_png(w, h, &rgba) {
            Ok(png) => Some(png),
            Err(e) => {
                eprintln!("[shotori] PNG encode failed: {e:#}");
                ok = false;
                None
            }
        }
    } else {
        None
    };

    if to_clipboard && let Some(png) = fast_png.as_deref() {
        if let Err(e) = clipboard::copy_image(w, h, &rgba, png) {
            eprintln!("[shotori] clipboard: {e:#}");
            ok = false;
        } else if !args.no_notify {
            notification::copied(png);
        }
    }

    if to_stdout && let Some(png) = fast_png.as_deref() {
        let mut out = std::io::stdout().lock();
        if let Err(e) = out.write_all(png).and_then(|()| out.flush()) {
            eprintln!("[shotori] stdout: {e}");
            ok = false;
        }
    }

    if let Some(p) = file_dest {
        let saved = if p.is_dir() {
            model::export::save_to_dir(p, w, h, &rgba, model::settings::current().export())
        } else {
            model::export::save_image(p, w, h, &rgba).map(|()| p.to_path_buf())
        };
        match saved {
            Ok(file) => {
                if !args.no_notify {
                    notification::saved(&file);
                }
            }
            Err(e) => {
                eprintln!("[shotori] save: {e:#}");
                ok = false;
            }
        }
    }

    i32::from(!ok)
}

#[derive(Clone, Copy)]
enum CliTextKind {
    Ocr,
    Qr,
}

impl CliTextKind {
    fn tag(self) -> &'static str {
        match self {
            Self::Ocr => "ocr",
            Self::Qr => "qr",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Ocr => "OCR",
            Self::Qr => "QR",
        }
    }

    fn notify_empty(self) {
        match self {
            Self::Ocr => notification::send(
                i18n::t!("notify.ocr.empty.title").as_ref(),
                i18n::t!("notify.ocr.empty.body").as_ref(),
            ),
            Self::Qr => notification::send(
                i18n::t!("notify.qr.empty.title").as_ref(),
                i18n::t!("notify.qr.empty.body").as_ref(),
            ),
        }
    }

    fn notify_copied(self, text: &str, preview: &str) {
        match self {
            Self::Ocr => notification::ocr_copied(text, preview),
            Self::Qr => notification::qr_copied(text, preview),
        }
    }
}

fn load_or_capture_rgba(
    cmd: &str,
    image: Option<&Path>,
    delay: f32,
    target: SelectionTarget,
) -> Result<(u32, u32, Vec<u8>), i32> {
    if let Some(path) = image {
        return load_rgba_path(path).map_err(|e| {
            eprintln!("[shotori] {cmd}: {e:#}");
            1
        });
    }
    sleep_delay(delay);
    let snapshot = target_snapshot(&target).map_err(|error| {
        eprintln!("[shotori] {error:#}");
        1
    })?;
    let caps = capture::capture_all_outputs().map_err(|e| {
        eprintln!("[shotori] capture failed: {e:#}");
        1
    })?;
    let mut session = ScreenshotSession::new(
        caps.into_iter().map(Arc::new).collect(),
        snapshot.rects.clone(),
    );
    if let Err(err) = apply_target(&mut session, &target, &snapshot) {
        eprintln!("[shotori] {err}");
        return Err(1);
    }
    let Some(crop) = session
        .active_output_name()
        .and_then(|host| session.crop_original(host))
    else {
        eprintln!("[shotori] {cmd}: capture produced an empty region");
        return Err(1);
    };
    Ok(crop)
}

fn deliver_cli_text(
    kind: CliTextKind,
    text: &str,
    clipboard: bool,
    path: Option<&Path>,
    stdout: bool,
    no_notify: bool,
) -> i32 {
    let path_is_stdout = path == Some(Path::new("-"));
    let file_dest = path.filter(|p| *p != Path::new("-"));
    let to_stdout = stdout || path_is_stdout || (!clipboard && file_dest.is_none());

    let mut ok = true;
    if to_stdout {
        let mut out = std::io::stdout().lock();
        let res = if text.is_empty() {
            out.flush()
        } else {
            out.write_all(text.as_bytes())
                .and_then(|()| out.write_all(b"\n"))
                .and_then(|()| out.flush())
        };
        if let Err(e) = res {
            eprintln!("[shotori] stdout: {e}");
            ok = false;
        }
    }

    if clipboard {
        if text.is_empty() {
            if !no_notify {
                kind.notify_empty();
            }
        } else if let Err(e) = clipboard::copy_text(text.to_owned()) {
            eprintln!("[shotori] {} clipboard copy failed: {e:#}", kind.label());
            ok = false;
        } else if !no_notify {
            let preview = notification::preview_snippet(text);
            kind.notify_copied(text, &preview);
        }
    }

    if let Some(file) = file_dest {
        let payload = if text.is_empty() {
            String::new()
        } else {
            format!("{text}\n")
        };
        if let Err(e) = std::fs::write(file, payload) {
            eprintln!("[shotori] {} write {}: {e}", kind.tag(), file.display());
            ok = false;
        }
    }

    i32::from(!ok)
}

/// `shotori ocr`: recognize text from an image file / stdin or screen capture.
pub fn run_ocr(args: &OcrArgs) -> i32 {
    let (w, h, rgba) = match load_or_capture_rgba(
        "ocr",
        args.image.as_deref(),
        args.delay,
        args.screen_target(),
    ) {
        Ok(crop) => crop,
        Err(code) => return code,
    };

    if args.download {
        if let Err(e) = install_ocr_components_cli() {
            eprintln!("[shotori] OCR component download failed: {e:#}");
            return 1;
        }
    } else if ocr_service::components_missing() {
        eprintln!(
            "[shotori] OCR components are missing (stored in {}).\n\
                 Pass `--download` to download them now, or open `shotori settings ocr`.",
            ocr_service::model_dir_display()
        );
        return 1;
    }

    let text = match ocr_service::run_ocr(&rgba, w, h) {
        Ok(t) => {
            ocr_service::normalize_recognized_text(t, model::settings::current().ocr_join_lines())
        }
        Err(e) => {
            eprintln!("[shotori] OCR failed: {e:#}");
            return 1;
        }
    };

    deliver_cli_text(
        CliTextKind::Ocr,
        &text,
        args.clipboard,
        args.path.as_deref(),
        args.stdout,
        args.no_notify,
    )
}

/// `shotori qr`: scan and decode QR code(s) from an image file / stdin or screen capture.
pub fn run_qr(args: &QrArgs) -> i32 {
    let (w, h, rgba) = match load_or_capture_rgba(
        "qr",
        args.image.as_deref(),
        args.delay,
        args.screen_target(),
    ) {
        Ok(crop) => crop,
        Err(code) => return code,
    };

    let payloads = match qr::scan_qr(&rgba, w, h) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[shotori] QR scan failed: {e:#}");
            return 1;
        }
    };
    let text = qr::join_payloads(&payloads);
    deliver_cli_text(
        CliTextKind::Qr,
        &text,
        args.clipboard,
        args.path.as_deref(),
        args.stdout,
        args.no_notify,
    )
}

fn install_ocr_components_cli() -> anyhow::Result<()> {
    let progress = Arc::new(ocr_service::DownloadProgress::default());
    ocr_service::spawn_download(progress.clone());
    let mut last_idx = 0u8;
    while progress.is_running() {
        let idx = progress.file_idx.load(Ordering::Relaxed);
        if idx != 0 && idx != last_idx {
            last_idx = idx;
            eprintln!(
                "[shotori] downloading OCR component {}/{}: {}…",
                idx,
                progress.file_count(),
                progress.component_name(idx)
            );
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    if progress.finished_ok() {
        eprintln!("[shotori] OCR component download complete");
        Ok(())
    } else {
        anyhow::bail!("{}", progress.error())
    }
}

/// `shotori pin`: float an image file / stdin, clipboard payload, history
/// entry, or screen capture as an always-on-top desktop pin — or dispatch
/// history/session management flags (`--history`, `--restore`, `--unlock`,
/// `--toggle-hide`, `--close-all`).
pub fn run_pin(args: &PinArgs) -> i32 {
    if args.history {
        return shotori_nsh::panels::run_history(HistoryTab::Pins);
    }
    if args.unlock {
        return match pin::send_control(pin::ControlCommand::UnlockAll) {
            Ok(true) => {
                eprintln!("[shotori] unlocked click-through pins");
                0
            }
            Ok(false) => {
                eprintln!("[shotori] no active pins on this display");
                0
            }
            Err(e) => {
                eprintln!("[shotori] pin unlock failed: {e:#}");
                1
            }
        };
    }
    if args.toggle_hide {
        return match pin::send_control(pin::ControlCommand::ToggleVisibility) {
            Ok(true) => 0,
            Ok(false) => {
                eprintln!("[shotori] no active pins on this display");
                0
            }
            Err(e) => {
                eprintln!("[shotori] pin toggle-hide failed: {e:#}");
                1
            }
        };
    }
    if args.close_all {
        return match pin::send_control(pin::ControlCommand::CloseAll) {
            Ok(_) => 0,
            Err(e) => {
                eprintln!("[shotori] pin close-all failed: {e:#}");
                1
            }
        };
    }
    if args.restore {
        match pin::send_control(pin::ControlCommand::RestoreLast) {
            Ok(true) => {
                eprintln!("[shotori] restored pin into active session");
                return 0;
            }
            Ok(false) => {}
            Err(e) => {
                eprintln!("[shotori] pin restore failed: {e:#}");
                return 1;
            }
        }
    }

    let (spec, layout) = match build_pin_payload(args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("[shotori] pin: {e:#}");
            return 1;
        }
    };
    run_pin_spec(spec, layout)
}

fn run_pin_spec(spec: pin::PinSpec, layout: Vec<DisplayGeometry>) -> i32 {
    match shotori_nsh::pin(spec, layout) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("[shotori] pin: {error:#}");
            1
        }
    }
}

/// `shotori history`: open the unified History window (`screenshots` or `pins`
/// tab), or launch an editor / pin session from a cached copied screenshot ID.
pub fn run_history(args: &HistoryArgs) -> i32 {
    if let Some(id) = &args.edit {
        return match edit_history_entry(id) {
            Ok(()) => 0,
            Err(error) => {
                eprintln!("[shotori] history edit: {error:#}");
                1
            }
        };
    }
    if let Some(id) = &args.pin {
        return match pin_history_screenshot(id) {
            Ok((spec, layout)) => run_pin_spec(spec, layout),
            Err(error) => {
                eprintln!("[shotori] history pin: {error:#}");
                1
            }
        };
    }
    shotori_nsh::panels::run_history(args.tab.unwrap_or_default())
}

fn edit_history_entry(id: &str) -> anyhow::Result<()> {
    let store = model::screenshot_history::ScreenshotHistoryStore::default_store()?;
    let (entry, rgba) = store.load_entry(id)?;
    let infos = capture::probe_outputs()?;
    let target_info = select_target_output_info(&infos, None)?;
    let backdrop = if ui::theme::c().is_dark() {
        [18, 18, 22, 255]
    } else {
        [236, 236, 242, 255]
    };
    let (session, frame) =
        ScreenshotSession::for_image(target_info, entry.width, entry.height, rgba, backdrop)?;
    if let Some(exit) = shotori_nsh::edit_image(frame, session)? {
        deliver(exit)?;
    }
    save_dialog::complete_pending()
}

fn pin_history_screenshot(id: &str) -> anyhow::Result<(pin::PinSpec, Vec<DisplayGeometry>)> {
    let store = model::screenshot_history::ScreenshotHistoryStore::default_store()?;
    let (entry, rgba) = store.load_entry(id)?;
    let infos = capture::probe_outputs()?;
    let target_info = select_target_output_info(&infos, None)?;
    let rect = compute_image_pin_bounds(entry.width, entry.height, target_info, None);
    let layout = infos.into_iter().map(DisplayGeometry::from).collect();
    Ok((
        pin::PinSpec::new(entry.width, entry.height, rgba, rect),
        layout,
    ))
}

#[cfg(windows)]
mod record_signal {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::System::Console::*;
    static STOP: AtomicBool = AtomicBool::new(false);
    unsafe extern "system" fn handle(signal: u32) -> i32 {
        if matches!(signal, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
            STOP.store(true, Ordering::Relaxed);
            return 1;
        }
        0
    }
    pub fn install() {
        if unsafe { SetConsoleCtrlHandler(Some(handle), 1) } == 0 {
            eprintln!(
                "[shotori] console handler unavailable: {}",
                std::io::Error::last_os_error()
            );
        }
    }
    pub fn requested() -> bool {
        STOP.load(Ordering::Relaxed)
    }
}

#[cfg(unix)]
mod record_signal {
    use std::sync::atomic::{AtomicBool, Ordering};

    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    const SIG_IGN: usize = 1;
    const SIG_ERR: usize = usize::MAX;
    static STOP: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_signal(_: i32) {
        STOP.store(true, Ordering::Relaxed);
    }

    unsafe extern "C" {
        fn signal(sig: i32, handler: usize) -> usize;
        fn siginterrupt(sig: i32, flag: i32) -> i32;
    }

    fn install_one(sig: i32) {
        // Check previous disposition so backgrounded `SIG_IGN` stays ignored,
        // and request SA_RESTART via POSIX siginterrupt (zero struct-ABI risk).
        let handler = on_signal as *const () as usize;
        let prev = unsafe { signal(sig, handler) };
        if prev == SIG_IGN {
            unsafe {
                signal(sig, SIG_IGN);
            }
        } else if prev != SIG_ERR {
            unsafe {
                siginterrupt(sig, 0);
            }
        }
    }

    pub fn install() {
        STOP.store(false, Ordering::Relaxed);
        install_one(SIGINT);
        install_one(SIGTERM);
    }

    pub fn requested() -> bool {
        STOP.load(Ordering::Relaxed)
    }
}

fn default_record_filename() -> String {
    chrono::Local::now()
        .format("shotori_%Y-%m-%d_%H-%M-%S.mp4")
        .to_string()
}

fn resolve_record_path(path: Option<&Path>) -> std::path::PathBuf {
    match path {
        Some(p) if p.is_dir() => p.join(default_record_filename()),
        Some(p) => p.to_path_buf(),
        None => std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("."))
            .join(default_record_filename()),
    }
}

fn dominant_output(infos: &[OutputInfo], bounds: Bounds<Pixels>) -> Option<&OutputInfo> {
    let x1 = f32::from(bounds.left());
    let y1 = f32::from(bounds.top());
    let x2 = f32::from(bounds.right());
    let y2 = f32::from(bounds.bottom());
    infos
        .iter()
        .filter_map(|o| {
            let ox1 = o.logical_pos.0 as f32;
            let oy1 = o.logical_pos.1 as f32;
            let ox2 = ox1 + o.logical_size.0 as f32;
            let oy2 = oy1 + o.logical_size.1 as f32;
            let iw = (x2.min(ox2) - x1.max(ox1)).max(0.);
            let ih = (y2.min(oy2) - y1.max(oy1)).max(0.);
            let area = iw * ih;
            (area > 0.).then_some((area, o))
        })
        .max_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, o)| o)
}

fn resolve_record_target(
    infos: &[OutputInfo],
    explicit: Option<&SelectionTarget>,
    snapshot: &CompositorSnapshot,
) -> anyhow::Result<(String, platform::record::RecordRegion)> {
    let pick_output = |name: &str| -> Result<&OutputInfo, TargetError> {
        infos
            .iter()
            .find(|o| o.name == name)
            .ok_or_else(|| TargetError::UnknownOutput {
                requested: name.to_owned(),
                available: infos.iter().map(|o| o.name.clone()).collect(),
            })
    };
    let full_output = |info: &OutputInfo| {
        let region = platform::record::RecordRegion {
            x: 0,
            y: 0,
            width: info.logical_size.0,
            height: info.logical_size.1,
        };
        anyhow::ensure!(
            region.width >= platform::record::RecordRegion::MIN_DIM
                && region.height >= platform::record::RecordRegion::MIN_DIM,
            "output {} ({}x{}) is smaller than minimum recording size {}x{}",
            info.name,
            region.width,
            region.height,
            platform::record::RecordRegion::MIN_DIM,
            platform::record::RecordRegion::MIN_DIM
        );
        Ok((info.name.clone(), region))
    };

    match explicit {
        None => {
            let info = snapshot
                .focused_output
                .as_deref()
                .and_then(|name| pick_output(name).ok())
                .or_else(|| {
                    snapshot
                        .focused_window()
                        .and_then(|w| dominant_output(infos, model::windowsnap::bounds(w)))
                })
                .or_else(|| infos.first())
                .ok_or(TargetError::NoOutputs)?;
            full_output(info)
        }
        Some(SelectionTarget::Output(name)) => full_output(pick_output(name)?),
        Some(SelectionTarget::FocusedScreen) => {
            let info = snapshot
                .focused_output
                .as_deref()
                .and_then(|name| pick_output(name).ok())
                .or_else(|| {
                    snapshot
                        .focused_window()
                        .and_then(|w| dominant_output(infos, model::windowsnap::bounds(w)))
                })
                .ok_or(TargetError::NoFocusedScreen)?;
            full_output(info)
        }
        Some(SelectionTarget::AllScreens) => {
            let info = infos.first().ok_or(TargetError::NoOutputs)?;
            full_output(info)
        }
        Some(SelectionTarget::FocusedWindow) => {
            let bounds = snapshot
                .focused_window()
                .map(model::windowsnap::bounds)
                .ok_or(TargetError::NoFocusedWindow)?;
            let info = dominant_output(infos, bounds).ok_or(TargetError::NoFocusedWindow)?;
            let ox = info.logical_pos.0;
            let oy = info.logical_pos.1;
            let left = (f32::from(bounds.left()).round() as i32 - ox).clamp(0, info.logical_size.0);
            let top = (f32::from(bounds.top()).round() as i32 - oy).clamp(0, info.logical_size.1);
            let right =
                (f32::from(bounds.right()).round() as i32 - ox).clamp(0, info.logical_size.0);
            let bottom =
                (f32::from(bounds.bottom()).round() as i32 - oy).clamp(0, info.logical_size.1);
            let region = platform::record::RecordRegion {
                x: left,
                y: top,
                width: (right - left).max(0),
                height: (bottom - top).max(0),
            };
            anyhow::ensure!(
                region.width >= platform::record::RecordRegion::MIN_DIM
                    && region.height >= platform::record::RecordRegion::MIN_DIM,
                "focused window region ({}x{}) is smaller than minimum recording size {}x{}",
                region.width,
                region.height,
                platform::record::RecordRegion::MIN_DIM,
                platform::record::RecordRegion::MIN_DIM
            );
            Ok((info.name.clone(), region))
        }
        Some(SelectionTarget::Region(spec)) => {
            let left = spec.x.round() as i32;
            let top = spec.y.round() as i32;
            let right = (spec.x + spec.width).round() as i32;
            let bottom = (spec.y + spec.height).round() as i32;
            anyhow::ensure!(
                right - left >= platform::record::RecordRegion::MIN_DIM
                    && bottom - top >= platform::record::RecordRegion::MIN_DIM,
                "region ({}x{}) is smaller than minimum recording size {}x{}",
                right - left,
                bottom - top,
                platform::record::RecordRegion::MIN_DIM,
                platform::record::RecordRegion::MIN_DIM
            );
            let containing: Vec<&OutputInfo> = infos
                .iter()
                .filter(|o| {
                    let ox = o.logical_pos.0;
                    let oy = o.logical_pos.1;
                    left >= ox
                        && top >= oy
                        && right <= ox + o.logical_size.0
                        && bottom <= oy + o.logical_size.1
                })
                .collect();
            let info = match containing.as_slice() {
                [single] => *single,
                [] => {
                    let overlapping = infos
                        .iter()
                        .filter(|o| {
                            let ox = o.logical_pos.0;
                            let oy = o.logical_pos.1;
                            left < ox + o.logical_size.0
                                && right > ox
                                && top < oy + o.logical_size.1
                                && bottom > oy
                        })
                        .count();
                    anyhow::ensure!(
                        overlapping <= 1,
                        "recording region spans multiple monitors; specify a single-output region"
                    );
                    return Err(TargetError::OutOfBounds {
                        region: *spec,
                        desktop: None,
                    }
                    .into());
                }
                [first, ..] => *first,
            };
            let ox = info.logical_pos.0;
            let oy = info.logical_pos.1;
            Ok((
                info.name.clone(),
                platform::record::RecordRegion {
                    x: left - ox,
                    y: top - oy,
                    width: right - left,
                    height: bottom - top,
                },
            ))
        }
    }
}

fn send_record_stop(stream: &mut dyn platform::ipc::Stream) -> i32 {
    if let Err(err) = stream.write_all(b"stop\n").and_then(|()| stream.flush()) {
        eprintln!("[shotori] record stop failed: {err}");
        return 1;
    }
    // Wait until the owner closes the stream after finalizing the output file.
    let mut ack = [0u8; 16];
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        match stream.read(&mut ack) {
            Ok(0) => break,
            Ok(_) => continue,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
    0
}

fn deliver_recording(args: &RecordArgs, source: std::path::PathBuf, destination: &Path) -> i32 {
    let path = match gif::finish(source.clone(), destination) {
        Ok(path) => path,
        Err(e) => {
            eprintln!(
                "[shotori] GIF export failed: {e:#}. MP4 retained at {}",
                source.display()
            );
            return 1;
        }
    };
    let copy_only = args.clipboard && args.path.is_none();
    if copy_only {
        let staged = match save_dialog::copy_video(path.clone()) {
            Ok(p) => p,
            Err(err) => {
                eprintln!("[shotori] copy recording failed: {err:#}");
                return 1;
            }
        };
        if !args.no_notify {
            notification::video_copied(&staged);
        }
    } else {
        if args.clipboard
            && let Err(err) = clipboard::copy_file(&path)
        {
            eprintln!("[shotori] copy recording failed: {err:#}");
            return 1;
        }
        if !args.no_notify {
            if args.clipboard {
                notification::video_copied(&path);
            } else {
                notification::video_saved(&path);
            }
        }
    }

    0
}

/// `shotori record`: hardware video recording CLI without overlay windows.
pub fn run_record(args: &RecordArgs) -> i32 {
    {
        use platform::driver::Platform as _;
        use platform::ipc::Channel;
        use std::io::Read as _;

        if args.stop {
            return match desktop::backend().connect("record", Duration::from_secs(2)) {
                Ok(Some(mut stream)) => send_record_stop(&mut *stream),
                Ok(None) => {
                    eprintln!("[shotori] no active recording session");
                    0
                }
                Err(err) => {
                    eprintln!("[shotori] record stop failed: {err:#}");
                    1
                }
            };
        }

        // Using connect_or_bind directly eliminates the TOCTOU window where
        // another instance binds between connect() and connect_or_bind().
        let listener = match desktop::backend().connect_or_bind("record", Duration::from_secs(2)) {
            Ok(Channel::Owner(listener)) => Some(listener),
            Ok(Channel::LocalOnly) => None,
            Ok(Channel::Peer(mut stream)) if args.toggle => {
                return send_record_stop(&mut *stream);
            }
            Ok(Channel::Peer(_)) => {
                eprintln!("[shotori] another recording session is already running");
                return 1;
            }
            Err(err) => {
                eprintln!("[shotori] record IPC error: {err:#}");
                return 1;
            }
        };

        let copy_only = args.clipboard && args.path.is_none();
        let destination = if copy_only {
            save_dialog::temp_video_path()
        } else {
            resolve_record_path(args.path.as_deref())
        };
        if !copy_only
            && let Some(parent) = destination.parent()
            && !parent.as_os_str().is_empty()
            && !parent.is_dir()
        {
            eprintln!(
                "[shotori] output directory does not exist: {}",
                parent.display()
            );
            return 1;
        }

        let cfg = model::settings::current();
        let rec_cfg = cfg.record();
        let fps = args.fps.unwrap_or(rec_cfg.fps);
        let show_cursor = if args.no_cursor {
            false
        } else {
            rec_cfg.show_cursor
        };
        let max_duration = args.duration.map(Duration::from_secs_f32).or_else(|| {
            (rec_cfg.max_duration_secs > 0)
                .then(|| Duration::from_secs(u64::from(rec_cfg.max_duration_secs)))
        });

        record_signal::install();

        let output_path = if gif::is_gif(&destination) {
            save_dialog::temp_video_path()
        } else {
            destination.clone()
        };
        #[cfg(target_os = "linux")]
        if args.portal {
            use desktop::record::portal::{self, Codec};
            let codec = match args.codec.unwrap_or(cli::PortalCodec::H264) {
                cli::PortalCodec::H264 => Codec::H264,
                cli::PortalCodec::Hevc => Codec::Hevc,
                cli::PortalCodec::Av1 => Codec::Av1,
            };
            if gif::is_gif(&destination) && (args.system_audio || args.microphone || args.hdr) {
                eprintln!("[shotori] GIF cannot preserve audio or HDR");
                return 1;
            }
            let mut peers = Vec::new();
            let result = portal::record(
                &output_path,
                portal::Options {
                    fps,
                    cursor: show_cursor,
                    duration: max_duration,
                    codec,
                    hdr: args.hdr,
                    microphone: args.microphone,
                    system_audio: args.system_audio,
                },
                || {
                    if let Some(listener) = &listener
                        && let Ok(Some(mut stream)) = listener.try_accept()
                    {
                        let mut buf = [0; 64];
                        if let Ok(n) = stream.read(&mut buf)
                            && buf[..n].starts_with(b"stop")
                        {
                            peers.push(stream);
                            return true;
                        }
                    }
                    record_signal::requested()
                },
            );
            if let Err(err) = result {
                eprintln!("[shotori] portal recording failed: {err:#}");
                return 1;
            }
            return deliver_recording(args, output_path, &destination);
        }
        let explicit = args.explicit_target();
        let snapshot = match &explicit {
            None => windowsnap::query_snapshot().unwrap_or_default(),
            Some(target) => match target_snapshot(target) {
                Ok(s) => s,
                Err(err) => {
                    eprintln!("[shotori] {err:#}");
                    return 1;
                }
            },
        };
        let infos = match capture::probe_outputs() {
            Ok(i) => i,
            Err(err) => {
                eprintln!("[shotori] failed to query outputs: {err:#}");
                return 1;
            }
        };
        let (output, region) = match resolve_record_target(&infos, explicit.as_ref(), &snapshot) {
            Ok(pair) => pair,
            Err(err) => {
                eprintln!("[shotori] {err:#}");
                return 1;
            }
        };

        let (controls, events, start) = record::prepare_with(
            record::RecordSpec {
                output_path: output_path.clone(),
                max_duration,
            },
            move || {
                desktop::record::open(
                    &output,
                    region,
                    show_cursor,
                    fps,
                    desktop::record::Host::Cli,
                )
            },
        );
        start();

        let stop_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_done = stop_flag.clone();
        let ipc_controls = controls.clone();
        let ipc_thread = listener.map(|listener| {
            std::thread::Builder::new()
                .name("shotori-record-ipc".into())
                .spawn(move || {
                    let mut peers = Vec::new();
                    while !stop_done.load(Ordering::Relaxed) {
                        if let Ok(Some(mut stream)) = listener.try_accept() {
                            let mut buf = [0u8; 64];
                            if let Ok(n) = stream.read(&mut buf)
                                && buf[..n].starts_with(b"stop")
                            {
                                peers.push(stream);
                                ipc_controls.finish();
                            }
                        }
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    // Closing accepted stop peers here lets `--stop`/`--toggle`
                    // return only after finalization and copy/save complete.
                    drop(peers);
                })
                .ok()
        });

        let mut finish_sent = false;
        let exit_code = loop {
            if !finish_sent && record_signal::requested() {
                finish_sent = true;
                controls.finish();
            }
            match events.try_recv() {
                Ok(record::RecordEvent::Finished {
                    path,
                    frames_written,
                    bytes_written,
                    duration,
                }) => {
                    eprintln!(
                        "[shotori] recorded {} frames ({:.2}s, {} bytes) -> {}",
                        frames_written,
                        duration.as_secs_f32(),
                        bytes_written,
                        path.display()
                    );
                    break deliver_recording(args, path, &destination);
                }
                Ok(record::RecordEvent::Failed {
                    reason,
                    partial_path,
                }) => {
                    eprintln!("[shotori] record failed: {reason}");
                    if let Some(p) = partial_path {
                        if copy_only {
                            match save_dialog::copy_video(p.clone()) {
                                Ok(staged) => {
                                    eprintln!(
                                        "[shotori] copied partial recording -> {}",
                                        staged.display()
                                    );
                                    if !args.no_notify {
                                        notification::send(
                                            i18n::t!("record.notify.stopped_early.title").as_ref(),
                                            i18n::t!(
                                                "record.notify.stopped_early.partial",
                                                reason = reason
                                            )
                                            .as_ref(),
                                        );
                                    }
                                }
                                Err(copy_err) => {
                                    eprintln!(
                                        "[shotori] failed copying partial recording {}: {copy_err:#}",
                                        p.display()
                                    );
                                    if let Err(rm_err) = std::fs::remove_file(&p)
                                        && rm_err.kind() != std::io::ErrorKind::NotFound
                                    {
                                        eprintln!(
                                            "[shotori] failed removing temp recording {}: {rm_err}",
                                            p.display()
                                        );
                                    }
                                }
                            }
                        } else {
                            eprintln!("[shotori] saved partial recording to {}", p.display());
                        }
                    }
                    break 1;
                }
                Ok(record::RecordEvent::Unverified { reason, path }) => {
                    eprintln!(
                        "[shotori] record failed: {reason}. Unverified MP4 retained at {}",
                        path.display()
                    );
                    break 1;
                }
                Ok(record::RecordEvent::Cancelled) => break 0,
                Ok(record::RecordEvent::Phase(_) | record::RecordEvent::Stats(_)) => {}
                Err(err) if err.is_empty() => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break 1,
            }
        };

        stop_flag.store(true, Ordering::Relaxed);
        if let Some(Some(handle)) = ipc_thread {
            drop(handle.join());
        }
        exit_code
    }
}

/// Deliver after all capture surfaces have been dismissed, including the
/// exclusive keyboard grab that would otherwise block a portal dialog.
pub fn deliver(exit: shotori_nsh::Exit) -> anyhow::Result<()> {
    let open_pin = |spec| -> anyhow::Result<()> {
        let layout = capture::probe_outputs()?
            .into_iter()
            .map(DisplayGeometry::from)
            .collect();
        anyhow::ensure!(run_pin_spec(spec, layout) == 0, "pin failed");
        Ok(())
    };
    let (action, output, crop, annotated) = match exit {
        #[cfg(target_os = "linux")]
        shotori_nsh::Exit::Collage {
            output,
            crop,
            finish,
        } => {
            return collage::run(output, crop, finish);
        }
        shotori_nsh::Exit::Scroll(spec) => {
            if let Some(pin) = shotori_nsh::scroll(spec)? {
                open_pin(pin)?;
            }
            return Ok(());
        }
        shotori_nsh::Exit::Record(spec) => {
            shotori_nsh::record(spec)?;
            return Ok(());
        }
        shotori_nsh::Exit::Pin(pin) => return open_pin(pin),
        shotori_nsh::Exit::Image {
            action,
            output,
            crop,
            annotated,
        } => (action, output, crop, annotated),
    };
    let (w, h, rgba, bounds) = (crop.width, crop.height, crop.rgba, crop.bounds);
    let pin_image = |width, height, data| open_pin(pin::PinSpec::new(width, height, data, bounds));
    match action.as_str() {
        "copy" => shotori_nsh::copy_interactive(w, h, &rgba)?,
        "save" => save_dialog::stash(w, h, rgba),
        "pin" => pin_image(w, h, rgba)?,
        "ocr" => {
            if !ocr_service::components_missing() || shotori_nsh::panels::setup_ocr()? {
                ocr_service::deliver_text(w, h, ocr_service::run_ocr(&rgba, w, h));
            }
        }
        "qr" => {
            let text = qr::join_payloads(&qr::scan_qr(&rgba, w, h)?);
            anyhow::ensure!(
                deliver_cli_text(CliTextKind::Qr, &text, true, None, false, false) == 0,
                "QR delivery failed"
            );
        }
        _ => {
            let config = model::settings::current();
            let action = config
                .custom_action(action.trim_start_matches("custom:"))
                .context("unknown custom action")?;
            let payload = custom_action::ActionPayload {
                width: w,
                height: h,
                rgba,
                bounds_logical: bounds,
                output_name: output,
                annotated,
            };
            match custom_action::execute(action, payload) {
                custom_action::ActionOutcome::Done => {}
                custom_action::ActionOutcome::PinImage {
                    width,
                    height,
                    rgba,
                } => pin_image(width, height, rgba)?,
                custom_action::ActionOutcome::Failed { title, reason } => {
                    notification::send(&title, &reason);
                    anyhow::bail!("{reason}");
                }
            }
        }
    }
    Ok(())
}

fn select_target_output_info<'a>(
    infos: &'a [OutputInfo],
    requested: Option<&String>,
) -> anyhow::Result<&'a OutputInfo> {
    if let Some(requested) = requested {
        infos.iter().find(|o| o.name == *requested).ok_or_else(|| {
            TargetError::UnknownOutput {
                requested: requested.clone(),
                available: infos.iter().map(|o| o.name.clone()).collect(),
            }
            .into()
        })
    } else {
        let first = infos.first().ok_or(TargetError::NoOutputs)?;
        let focused = windowsnap::query_snapshot().and_then(|s| s.focused_output);
        Ok(focused
            .as_deref()
            .and_then(|name| infos.iter().find(|o| o.name == name))
            .unwrap_or(first))
    }
}

fn build_pin_payload(args: &PinArgs) -> anyhow::Result<(pin::PinSpec, Vec<DisplayGeometry>)> {
    if args.restore || args.restore_id.is_some() {
        let store = model::pin_history::PinHistoryStore::default_store()?;
        let (entry, rgba) = match &args.restore_id {
            Some(id) => store.load_entry(id)?,
            None => store
                .load_first(|_| true)?
                .context("pin history is empty; nothing to restore")?,
        };
        let infos = capture::probe_outputs()?;
        let layout = infos.into_iter().map(DisplayGeometry::from).collect();
        let mut spec = pin::PinSpec::new(entry.width, entry.height, rgba, entry.logical_bounds());
        spec.opacity = Some(entry.opacity);
        spec.history_id = Some(entry.id);
        spec.label = entry.label;
        return Ok((spec, layout));
    }

    if args.clipboard {
        let infos = capture::probe_outputs()?;
        let target_info = select_target_output_info(&infos, args.output.as_ref())?;
        let scale = target_info.effective_scale().max(1.0);
        let c = ui::theme::c();
        let (w, h, rgba, label) = match clipboard::read_clipboard()? {
            clipboard::ClipboardData::Image { w, h, rgba } => (w, h, rgba, None),
            clipboard::ClipboardData::Text(text) => {
                let first_line = Some(text.lines().next().unwrap_or("").to_owned());
                let (w, h, rgba) =
                    annotation::text::render_text_card(&text, scale, c.toolbar_bg, c.toolbar_text)?;
                (w, h, rgba, first_line)
            }
        };
        let rect = compute_image_pin_bounds(w, h, target_info, args.at);
        let layout = infos.into_iter().map(DisplayGeometry::from).collect();
        let mut spec = pin::PinSpec::new(w, h, rgba, rect);
        spec.label = label;
        return Ok((spec, layout));
    }

    if let Some(path) = &args.image {
        let (w, h, rgba) = load_rgba_path(path)?;
        let infos = capture::probe_outputs()?;
        let target_info = select_target_output_info(&infos, args.output.as_ref())?;
        let rect = compute_image_pin_bounds(w, h, target_info, args.at);
        let layout = infos.into_iter().map(DisplayGeometry::from).collect();
        return Ok((pin::PinSpec::new(w, h, rgba, rect), layout));
    }

    let target = args.capture_target().context(
        "missing pin source (expected an image path, --clipboard, or a capture target flag)",
    )?;
    sleep_delay(args.delay);
    let snapshot = target_snapshot(&target)?;
    let caps = capture::capture_all_outputs()?;
    let arc_caps: Vec<Arc<Capture>> = caps.into_iter().map(Arc::new).collect();
    let mut session = ScreenshotSession::new(arc_caps.clone(), snapshot.rects.clone());
    apply_target(&mut session, &target, &snapshot)?;
    let mut crop = session
        .active_output_name()
        .and_then(|host| session.crop_for_pin(host))
        .context("capture produced an empty pin crop")?;
    if let Some(at) = args.at {
        crop.bounds.origin = point(px(at.x), px(at.y));
    }
    // The pin owner retains the desktop layout, never full-screen buffers.
    let layout = arc_caps
        .iter()
        .map(|frame| DisplayGeometry::from(frame.as_ref()))
        .collect();
    Ok((
        pin::PinSpec::new(crop.width, crop.height, crop.rgba, crop.bounds),
        layout,
    ))
}

/// Compute initial desktop logical bounds for a local image pinned onto `output`.
/// Images smaller than 85% of the output display at crisp 1:1 device pixels;
/// oversized images scale down proportionally so the whole image fits on-screen
/// (scroll-zooming still accesses the full-resolution raster).
pub fn compute_image_pin_bounds(
    img_w: u32,
    img_h: u32,
    output: &OutputInfo,
    at: Option<PointSpec>,
) -> Bounds<Pixels> {
    let scale = output.effective_scale();
    let out_w = (output.logical_size.0.max(1)) as f32;
    let out_h = (output.logical_size.1.max(1)) as f32;
    let base_w = (img_w.max(1) as f32 / scale).max(1.);
    let base_h = (img_h.max(1) as f32 / scale).max(1.);
    let max_w = (out_w * 0.85).max(1.);
    let max_h = (out_h * 0.85).max(1.);
    let fit = (max_w / base_w).min(max_h / base_h).min(1.0);
    let pin_w = (base_w * fit).round().max(1.);
    let pin_h = (base_h * fit).round().max(1.);
    let origin = match at {
        Some(p) => point(px(p.x), px(p.y)),
        None => point(
            px(output.logical_pos.0 as f32 + ((out_w - pin_w) * 0.5).round()),
            px(output.logical_pos.1 as f32 + ((out_h - pin_h) * 0.5).round()),
        ),
    };
    Bounds::new(origin, size(px(pin_w), px(pin_h)))
}

/// `shotori outputs`: list connected outputs in plain text or JSON.
pub fn run_outputs(args: &OutputsArgs) -> i32 {
    let outputs = match capture::probe_outputs() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("[shotori] could not query outputs: {e:#}");
            return 1;
        }
    };
    let focused = windowsnap::query_snapshot().and_then(|s| s.focused_output);
    let text = format_outputs(&outputs, focused.as_deref(), args.json);
    let mut out = std::io::stdout().lock();
    if let Err(e) = out
        .write_all(text.as_bytes())
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
    {
        eprintln!("[shotori] stdout: {e}");
        return 1;
    }
    0
}

/// Format probed output metadata as human-readable rows or pretty JSON.
pub fn format_outputs(outputs: &[OutputInfo], focused: Option<&str>, json: bool) -> String {
    if json {
        let items: Vec<serde_json::Value> = outputs
            .iter()
            .map(|o| {
                let is_focused = focused == Some(o.name.as_str());
                let scale = (o.effective_scale() * 100.0).round() / 100.0;
                let refresh_hz = o.refresh_mhz.map(|mhz| (mhz as f64 / 10.0).round() / 100.0);
                serde_json::json!({
                    "name": o.name,
                    "focused": is_focused,
                    "make": o.make,
                    "model": o.model,
                    "description": o.description,
                    "physical_size": {
                        "width": o.physical_size.0,
                        "height": o.physical_size.1,
                    },
                    "logical_pos": {
                        "x": o.logical_pos.0,
                        "y": o.logical_pos.1,
                    },
                    "logical_size": {
                        "width": o.logical_size.0,
                        "height": o.logical_size.1,
                    },
                    "scale": scale,
                    // Retain the original JSON wire key for scripts.
                    "wl_output_scale": o.native_scale() as i32,
                    "transform": o.transform.as_str(),
                    "refresh_hz": refresh_hz,
                })
            })
            .collect();
        return serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".into());
    }

    let name_w = outputs.iter().map(|o| o.name.len()).max().unwrap_or(4);
    outputs
        .iter()
        .map(|o| {
            let marker = if focused == Some(o.name.as_str()) {
                '*'
            } else {
                ' '
            };
            let phys = if o.physical_size.0 > 0 && o.physical_size.1 > 0 {
                format!("{}x{}", o.physical_size.0, o.physical_size.1)
            } else {
                "?x?".to_owned()
            };
            let (lx, ly) = o.logical_pos;
            let (lw, lh) = o.logical_size;
            let scale = o.effective_scale();
            let scale_num = format!("{scale:.2}");
            let scale_str = format!(
                "{}x",
                scale_num.trim_end_matches('0').trim_end_matches('.')
            );
            let refresh = o
                .refresh_mhz
                .map(|m| format!("  {:.0}Hz", m as f64 / 1000.0))
                .unwrap_or_default();
            let label = if !o.description.is_empty() {
                format!("  ({})", o.description)
            } else if !o.make.is_empty() || !o.model.is_empty() {
                format!("  ({} {})", o.make, o.model).replace("  ", " ")
            } else {
                String::new()
            };
            format!(
                "{:<name_w$} {marker}  {phys:<10}  logical {lw}x{lh}{lx:+}{ly:+}  scale {scale_str}  {}{refresh}{label}",
                o.name,
                o.transform.as_str(),
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn load_rgba_path(path: &Path) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    use model::input::{MAX_IMAGE_BYTES, read_limited};
    let bytes = if path == Path::new("-") {
        read_limited(std::io::stdin().lock(), MAX_IMAGE_BYTES)
            .context("reading image from stdin")?
    } else {
        model::input::regular_image(path).with_context(|| format!("reading {}", path.display()))?
    };
    decode_rgba_bytes(&bytes).with_context(|| format!("decoding image {}", path.display()))
}

fn decode_rgba_bytes(bytes: &[u8]) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    let rgba = model::input::decode(bytes)?.into_rgba8();
    let (w, h) = rgba.dimensions();
    anyhow::ensure!(w > 0 && h > 0, "image has zero dimensions");
    Ok((w, h, rgba.into_raw()))
}

#[cfg(test)]
mod tests {
    use super::{
        TargetError, apply_target, compute_image_pin_bounds, decode_rgba_bytes, format_outputs,
    };
    use cli::{PointSpec, RegionSpec, SelectionTarget};
    use desktop::capture::{Capture, OutputInfo, Transform};
    use desktop::windowsnap::{CompositorSnapshot, SnapRect};
    use geometry::{Bounds, point, px, size};
    use model::session::ScreenshotSession;
    use std::sync::Arc;

    fn screen(name: &str, pos: (i32, i32), scale: f32) -> Arc<Capture> {
        let mut cap = Capture::for_test(pos, scale);
        cap.output_name = name.into();
        cap.width = (200. * scale) as u32;
        cap.height = (100. * scale) as u32;
        cap.rgba = vec![128; (cap.width * cap.height * 4) as usize];
        Arc::new(cap)
    }

    fn dual_session() -> ScreenshotSession {
        ScreenshotSession::new(
            vec![screen("DP-1", (0, 0), 1.), screen("eDP-1", (200, 0), 2.)],
            Vec::new(),
        )
    }

    #[test]
    fn empty_output_sets_are_not_valid_capture_targets() {
        let mut session = ScreenshotSession::new(vec![], vec![]);
        for target in [SelectionTarget::AllScreens, SelectionTarget::FocusedScreen] {
            assert_eq!(
                apply_target(&mut session, &target, &CompositorSnapshot::default()),
                Err(TargetError::NoOutputs)
            );
        }
        assert!(super::select_target_output_info(&[], None).is_err());
    }

    #[test]
    fn image_path_rejects_non_regular_inputs_before_decoding() {
        let dir = tempfile::tempdir().unwrap();
        let error = super::load_rgba_path(dir.path()).unwrap_err();
        assert!(format!("{error:#}").contains("regular"));
    }

    #[test]
    fn explicit_screen_never_substitutes_an_unfocused_display() {
        for name in [None, Some("missing".to_owned())] {
            let mut session = dual_session();
            let snap = CompositorSnapshot {
                focused_output: name,
                ..Default::default()
            };
            assert_eq!(
                apply_target(&mut session, &SelectionTarget::FocusedScreen, &snap),
                Err(TargetError::NoFocusedScreen)
            );
            assert!(!session.selection().is_selected());
        }
    }

    #[test]
    fn apply_target_resolves_focused_screen_output_region_and_window() {
        let snap = CompositorSnapshot {
            rects: vec![SnapRect::from_xywh(
                220.,
                10.,
                120.,
                60.,
                "kitty".into(),
                true,
                1,
            )],
            focused_output: Some("eDP-1".into()),
        };

        let mut s = dual_session();
        apply_target(&mut s, &SelectionTarget::FocusedScreen, &snap).unwrap();
        assert_eq!(s.active_output_name(), Some("eDP-1"));
        assert_eq!(
            s.selection().bounds(),
            Some(Bounds::new(
                point(px(200.), px(0.)),
                size(px(200.), px(100.))
            ))
        );

        let mut s = dual_session();
        apply_target(&mut s, &SelectionTarget::FocusedWindow, &snap).unwrap();
        assert_eq!(s.active_output_name(), Some("eDP-1"));
        assert_eq!(
            s.selection().bounds(),
            Some(Bounds::new(
                point(px(220.), px(10.)),
                size(px(120.), px(60.))
            ))
        );

        let mut s = dual_session();
        assert_eq!(
            apply_target(&mut s, &SelectionTarget::Output("HDMI-9".into()), &snap),
            Err(TargetError::UnknownOutput {
                requested: "HDMI-9".into(),
                available: vec!["DP-1".into(), "eDP-1".into()],
            })
        );

        let mut s = dual_session();
        assert!(matches!(
            apply_target(
                &mut s,
                &SelectionTarget::Region(RegionSpec {
                    x: 9000.,
                    y: 9000.,
                    width: 50.,
                    height: 50.,
                }),
                &snap,
            ),
            Err(TargetError::OutOfBounds { .. })
        ));

        let mut s = dual_session();
        assert_eq!(
            apply_target(
                &mut s,
                &SelectionTarget::FocusedWindow,
                &CompositorSnapshot::default()
            ),
            Err(TargetError::NoFocusedWindow)
        );
    }

    #[test]
    fn image_pin_bounds_centers_at_native_dpi_and_caps_oversized_images() {
        let info = OutputInfo {
            identity: ::platform::capture::OutputIdentity::Native,
            name: "DP-1".into(),
            description: "Dell U2723QE".into(),
            make: "Dell".into(),
            model: "U2723QE".into(),
            logical_pos: (1920, 0),
            physical_size: (3840, 2160),
            logical_size: (1920, 1080),
            native_scale: 2.0,
            transform: Transform::Normal,
            refresh_mhz: Some(60_000),
        };
        // 400x200 physical px on a 2x monitor → 200x100 logical px, centered
        let small = compute_image_pin_bounds(400, 200, &info, None);
        assert_eq!(
            small,
            Bounds::new(point(px(1920. + 860.), px(490.)), size(px(200.), px(100.)))
        );

        // Explicit --at overrides origin while preserving DPI-scaled size
        let placed = compute_image_pin_bounds(400, 200, &info, Some(PointSpec { x: -50., y: 30. }));
        assert_eq!(
            placed,
            Bounds::new(point(px(-50.), px(30.)), size(px(200.), px(100.)))
        );

        // Oversized 8000x6000 image fits inside 85% of 1920x1080
        let huge = compute_image_pin_bounds(8000, 6000, &info, None);
        assert!(f32::from(huge.size.width) <= 1920. * 0.85 + 1.0);
        assert!(f32::from(huge.size.height) <= 1080. * 0.85 + 1.0);
    }

    #[test]
    fn format_outputs_renders_table_and_json() {
        let outs = [
            OutputInfo {
                identity: ::platform::capture::OutputIdentity::Native,
                name: "DP-1".into(),
                description: "Primary".into(),
                make: "Dell".into(),
                model: "P27".into(),
                logical_pos: (0, 0),
                physical_size: (3840, 2160),
                logical_size: (2560, 1440),
                native_scale: 2.0,
                transform: Transform::Normal,
                refresh_mhz: Some(144_000),
            },
            OutputInfo {
                identity: ::platform::capture::OutputIdentity::Native,
                name: "DP-2".into(),
                description: String::new(),
                make: String::new(),
                model: String::new(),
                logical_pos: (-720, -100),
                physical_size: (1080, 1920),
                logical_size: (720, 1280),
                native_scale: 2.0,
                transform: Transform::Rot90,
                refresh_mhz: None,
            },
        ];
        let plain = format_outputs(&outs, Some("DP-1"), false);
        assert!(plain.contains("DP-1 *"));
        assert!(plain.contains("logical 2560x1440+0+0"));
        assert!(plain.contains("scale 1.5x"));
        assert!(plain.contains("logical 720x1280-720-100"));
        assert!(plain.contains("90"));

        let js: serde_json::Value =
            serde_json::from_str(&format_outputs(&outs, Some("DP-1"), true)).unwrap();
        assert_eq!(js[0]["name"], "DP-1");
        assert_eq!(js[0]["focused"], true);
        assert_eq!(js[0]["scale"], 1.5);
        assert_eq!(js[0]["wl_output_scale"], 2);
        assert_eq!(js[1]["focused"], false);
        assert_eq!(js[1]["transform"], "90");
    }

    #[test]
    fn decode_rgba_bytes_roundtrips_encoded_png() {
        let src = vec![
            255, 0, 0, 255, 0, 255, 0, 255, //
            0, 0, 255, 255, 255, 255, 0, 255,
        ];
        let png = model::export::encode_png_fast(2, 2, &src).unwrap();
        let (w, h, decoded) = decode_rgba_bytes(&png).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(decoded, src);
    }

    #[test]
    fn resolve_record_target_handles_implicit_strict_cross_monitor_and_min_dim() {
        let outs = [
            OutputInfo {
                identity: ::platform::capture::OutputIdentity::Native,
                name: "DP-1".into(),
                description: String::new(),
                make: String::new(),
                model: String::new(),
                logical_pos: (0, 0),
                physical_size: (1920, 1080),
                logical_size: (1920, 1080),
                native_scale: 1.0,
                transform: Transform::Normal,
                refresh_mhz: None,
            },
            OutputInfo {
                identity: ::platform::capture::OutputIdentity::Native,
                name: "DP-2".into(),
                description: String::new(),
                make: String::new(),
                model: String::new(),
                logical_pos: (1920, 0),
                physical_size: (1920, 1080),
                logical_size: (1920, 1080),
                native_scale: 1.0,
                transform: Transform::Normal,
                refresh_mhz: None,
            },
        ];
        let empty = CompositorSnapshot::default();
        // Implicit default falls back to first output when focus metadata is absent.
        let (name, _) = super::resolve_record_target(&outs, None, &empty).unwrap();
        assert_eq!(name, "DP-1");
        // Explicit --screen refuses to substitute an unfocused display.
        assert!(
            super::resolve_record_target(&outs, Some(&SelectionTarget::FocusedScreen), &empty)
                .is_err()
        );
        // Cross-monitor region is rejected instead of silently clamped.
        let span = SelectionTarget::Region(RegionSpec {
            x: 1800.,
            y: 100.,
            width: 300.,
            height: 200.,
        });
        assert!(super::resolve_record_target(&outs, Some(&span), &empty).is_err());
        // Region below MIN_DIM is rejected early.
        let tiny = SelectionTarget::Region(RegionSpec {
            x: 10.,
            y: 10.,
            width: 8.,
            height: 8.,
        });
        assert!(super::resolve_record_target(&outs, Some(&tiny), &empty).is_err());
        // Valid single-output region translates into output-local coordinates.
        let ok = SelectionTarget::Region(RegionSpec {
            x: 2000.,
            y: 100.,
            width: 640.,
            height: 480.,
        });
        let (out_name, rect) = super::resolve_record_target(&outs, Some(&ok), &empty).unwrap();
        assert_eq!(out_name, "DP-2");
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (80, 100, 640, 480)
        );
    }

    #[test]
    fn resolve_record_path_keeps_explicit_file_and_appends_name_for_dir() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("custom.mp4");
        assert_eq!(super::resolve_record_path(Some(&file)), file);
        let in_dir = super::resolve_record_path(Some(dir.path()));
        assert_eq!(in_dir.parent(), Some(dir.path()));
        assert!(in_dir.extension().is_some_and(|e| e == "mp4"));
    }
}
