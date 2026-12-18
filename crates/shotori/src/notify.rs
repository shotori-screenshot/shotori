//! # Desktop notifications: fire-and-forget via a detached child process
//!
//! Why a child process: shotori calls `cx.quit()` right after saving / OCR.
//! A plain background thread would be killed mid-send when the process
//! exits; a detached child (`shotori --notify <summary> <body> [image] [open path]`,
//! same pattern as the Linux clipboard daemon) outlives the parent and always
//! delivers. Failures are silent by design — a missing notification daemon
//! must never break a screenshot tool.
//!
//! Backends: freedesktop `org.freedesktop.Notifications` over D-Bus.
//!
//! Image previews: the freedesktop `image-path` hint with a `file://`-style
//! local path (verified against noctalia). Thumbnails are written to the
//! cache dir and must outlive the notification — cleaned up lazily (24h).
//!
//! Thumbnails render INSIDE the detached child, never in the parent:
//! the parent hands over full-resolution PNG bytes (stdin for copies,
//! the saved file itself for saves) and exits; the child — a short-lived
//! process anyway — does the decode + downscale + thumbnail encode. The
//! copy path additionally caches the full-resolution PNG so the
//! notification's Open action can show it.
//!
//! Recognized text: the OCR exit caches the text as a `.txt` file and
//! passes it as the open target — clicking the notification hands it to
//! the desktop's default text editor through `xdg-open`.

use std::path::PathBuf;
use std::process::{Command, Stdio};

/// The argv marker for the notify child (main.rs dispatches on this)
pub const NOTIFY_ARG: &str = "--notify";

/// Image-argument marker: the child renders the thumbnail itself from
/// the full-resolution PNG — read from the saved path when one is
/// passed, otherwise from stdin. The parent does no pixel work.
pub const STDIN_IMAGE: &str = "-";

/// Max thumbnail edge (px) — enough for any daemon's rendering, tiny file
const PREVIEW_MAX: u32 = 256;
/// Notification cache files (thumbnails, copied screenshots, OCR text)
/// older than this are removed on the next copy/save/OCR run
const PREVIEW_TTL: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// Environment variable passing the configured popup timeout (`2..=30` s)
/// from the parent process into the detached `--notify` child.
const TIMEOUT_ENV: &str = "SHOTORI_NOTIFY_TIMEOUT_SECS";

/// Queue a plain notification and return immediately.
pub fn send(summary: &str, body: &str) {
    if !crate::model::settings::current().notify().enabled {
        return;
    }
    spawn_child(summary, body, None, None);
}

/// Queue a live test notification from the settings window using the
/// edited `timeout_secs` directly (bypasses the startup `enabled` snapshot).
pub fn send_test(summary: &str, body: &str, timeout_secs: u8) {
    spawn_child_with_timeout(summary, body, None, None, timeout_secs);
}

/// Retain the full-resolution clipboard PNG so the notification can open
/// it, and queue the notification. The parent does NO pixel work: writing
/// the cache file is a plain byte copy; the thumbnail renders in the
/// detached child from the same file (see `STDIN_IMAGE`). Cache failures
/// must not turn a successful clipboard copy into an error.
pub fn copied(png: &[u8]) {
    let settings = crate::model::settings::current();
    let cfg = settings.notify();
    if !cfg.enabled || !cfg.on_copy {
        return;
    }
    let path = cache_dir().and_then(|dir| match write_clipboard_image(&dir, png) {
        Ok(path) => Some(path),
        Err(error) => {
            eprintln!("[shotori] could not cache copied screenshot: {error}");
            None
        }
    });
    let image = cfg
        .show_thumbnail
        .then(|| std::path::Path::new(STDIN_IMAGE));
    // Translated in the PARENT (its locale is already resolved) — the
    // child only displays the argv strings it receives.
    spawn_child(
        crate::i18n::t!("notify.copied.title").as_ref(),
        crate::i18n::t!("notify.copied.body").as_ref(),
        image,
        path.as_deref(),
    );
}

fn write_clipboard_image(dir: &std::path::Path, png: &[u8]) -> std::io::Result<PathBuf> {
    use std::io::Write;
    cleanup_old_previews(dir);
    // Exclusive creation also handles simultaneous screenshot sessions.
    let mut file = tempfile::Builder::new()
        .prefix("clipboard-")
        .suffix(".png")
        .tempfile_in(dir)?;
    file.write_all(png)?;
    let (_, path) = file.keep().map_err(|error| error.error)?;
    Ok(path)
}

/// Retain the recognized text so the notification body can open it in the
/// desktop's default text editor, and queue the notification. The text is
/// already on the clipboard — a cache failure only loses the click target,
/// never the primary result.
pub fn ocr_copied(text: &str, preview: &str) {
    let settings = crate::model::settings::current();
    let cfg = settings.notify();
    text_copied(
        cfg.enabled && cfg.on_ocr,
        "ocr-",
        crate::i18n::t!("notify.ocr.copied.title").as_ref(),
        text,
        preview,
    );
}

/// Single-line whitespace-collapsed notification preview (up to 60 chars).
pub fn preview_snippet(text: &str) -> String {
    text.replace('\n', " ")
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect()
}

/// First line of an error chain, capped to 120 chars for notification bodies.
pub fn short_error_reason(error: &anyhow::Error) -> String {
    let chain = format!("{error:#}");
    let first = chain.lines().next().unwrap_or(&chain);
    let cut: String = first.chars().take(120).collect();
    if cut.len() < first.len() {
        format!("{cut}…")
    } else {
        cut
    }
}

/// Decoded QR code text → clipboard notification: same click-to-open `.txt`
/// contract as [`ocr_copied`], gated by `[notify].on_qr`.
pub fn qr_copied(text: &str, preview: &str) {
    let settings = crate::model::settings::current();
    let cfg = settings.notify();
    text_copied(
        cfg.enabled && cfg.on_qr,
        "qr-",
        crate::i18n::t!("notify.qr.copied.title").as_ref(),
        text,
        preview,
    );
}

/// Custom action text → clipboard notification: when `open_url` is present,
/// clicking the notification opens that URL via `xdg-open`; otherwise it
/// caches the text as a `.txt` file just like OCR/QR notifications.
pub fn custom_text_copied(action_name: &str, text: &str, open_url: Option<&str>) {
    let settings = crate::model::settings::current();
    let cfg = settings.notify();
    if !cfg.enabled {
        return;
    }
    let preview = preview_snippet(text);
    let title = crate::i18n::t!("notify.custom_action.copied.title", name = action_name);
    if let Some(url) = open_url {
        spawn_child(
            title.as_ref(),
            &preview,
            None,
            Some(std::path::Path::new(url)),
        );
    } else {
        text_copied(true, "action-", title.as_ref(), text, &preview);
    }
}

/// Custom action status/message notification with an optional clickable URL.
pub fn custom_message(title: &str, body: &str, open_url: Option<&str>) {
    if !crate::model::settings::current().notify().enabled {
        return;
    }
    spawn_child(title, body, None, open_url.map(std::path::Path::new));
}

fn text_copied(enabled: bool, prefix: &str, title: &str, text: &str, preview: &str) {
    if !enabled {
        return;
    }
    let path = cache_dir().and_then(|dir| match write_text_cache(&dir, prefix, text) {
        Ok(path) => Some(path),
        Err(error) => {
            eprintln!("[shotori] could not cache copied text: {error}");
            None
        }
    });
    spawn_child(title, preview, None, path.as_deref());
}

/// The `.txt` suffix is load-bearing: `xdg-open` routes the click by the
/// file's extension, so it lands in the default editor rather than an
/// unknown-type dialog.
fn write_text_cache(dir: &std::path::Path, prefix: &str, text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    cleanup_old_previews(dir);
    // Exclusive creation also handles simultaneous OCR / QR runs.
    let mut file = tempfile::Builder::new()
        .prefix(prefix)
        .suffix(".txt")
        .tempfile_in(dir)?;
    file.write_all(text.as_bytes())?;
    let (_, path) = file.keep().map_err(|error| error.error)?;
    Ok(path)
}

/// Saving has a separate action target: never open the temporary thumbnail.
/// The thumbnail renders in the child from the file the user just saved —
/// the parent has nothing left to do (no pixels, no copy).
pub fn saved(path: &std::path::Path) {
    let settings = crate::model::settings::current();
    let cfg = settings.notify();
    if !cfg.enabled || !cfg.on_save {
        return;
    }
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let image = cfg
        .show_thumbnail
        .then(|| std::path::Path::new(STDIN_IMAGE));
    // The body is the saved file's path — literal content, not translated.
    spawn_child(
        crate::i18n::t!("notify.saved.title").as_ref(),
        &path.to_string_lossy(),
        image,
        Some(&path),
    );
}

fn spawn_child(
    summary: &str,
    body: &str,
    image: Option<&std::path::Path>,
    open_path: Option<&std::path::Path>,
) {
    spawn_child_with_timeout(
        summary,
        body,
        image,
        open_path,
        crate::model::settings::current().notify().timeout_secs,
    );
}

fn spawn_child_with_timeout(
    summary: &str,
    body: &str,
    image: Option<&std::path::Path>,
    open_path: Option<&std::path::Path>,
    timeout_secs: u8,
) {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(_) => return,
    };
    let mut cmd = Command::new(exe);
    cmd.env(TIMEOUT_ENV, timeout_secs.clamp(2, 30).to_string());
    cmd.arg(NOTIFY_ARG).arg(summary).arg(body);
    if image.is_some() || open_path.is_some() {
        cmd.arg(image.unwrap_or_else(|| std::path::Path::new("")));
    }
    if let Some(path) = open_path {
        cmd.arg(path);
    }
    match cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        // stderr inherited: real failures stay visible in the terminal
        .spawn()
    {
        Ok(child) => crate::reap_child(child),
        Err(e) => eprintln!("[shotori] notify: spawn failed: {e:#}"),
    }
}

/// Child entry point: `shotori --notify <summary> <body> [image] [open path]`
/// → show → exit. `image` is either a ready thumbnail path or `-`
/// (`STDIN_IMAGE`), which renders the thumbnail here from the full-resolution
/// PNG at `open path` — the parent process does no pixel work. `open path` is
/// what a notification click opens: a PNG for screenshots, a `.txt` for OCR.
pub fn notify_main() -> i32 {
    // The child produces strings of its own ("View image" / "Open text",
    // the open-failure fallbacks) — resolve the locale the same way the
    // parent did, from the shared settings file.
    crate::i18n::init_child();
    let mut args = std::env::args_os().skip(2);
    let (Some(summary), Some(body)) = (args.next(), args.next()) else {
        eprintln!("[shotori] notify child: usage: --notify <summary> <body> [image] [open path]");
        return 1;
    };
    let image = args.next().filter(|s| !s.is_empty());
    let open_path = args.next();
    let is_marker = image
        .as_deref()
        .is_some_and(|img| img == std::ffi::OsStr::new(STDIN_IMAGE));
    let rendered = if is_marker {
        open_path
            .as_deref()
            .and_then(|p| render_preview(std::path::Path::new(p)))
    } else {
        None
    };
    let image_path = match image.as_deref() {
        Some(_) if is_marker => rendered.as_deref(),
        Some(img) => Some(std::path::Path::new(img)),
        None => None,
    };
    match show(
        &summary.to_string_lossy(),
        &body.to_string_lossy(),
        image_path,
        open_path.as_deref().map(std::path::Path::new),
    ) {
        Ok(()) => 0,
        Err(e) => {
            // No daemon on the bus, disabled, … — not fatal for
            // the caller (the action already succeeded), just report it.
            eprintln!("[shotori] notification not delivered: {e}");
            1
        }
    }
}

// ── Linux: org.freedesktop.Notifications over D-Bus ──────────────────

#[cfg(target_os = "linux")]
fn show(
    summary: &str,
    body: &str,
    image: Option<&std::path::Path>,
    open_path: Option<&std::path::Path>,
) -> anyhow::Result<()> {
    let timeout_secs = std::env::var(TIMEOUT_ENV)
        .ok()
        .and_then(|raw| raw.parse::<u8>().ok())
        .map(|s| s.clamp(2, 30))
        .unwrap_or(10);
    let timeout_ms = u32::from(timeout_secs) * 1000;
    let plain_timeout_ms = timeout_ms.min(3500);
    let mut n = notify_rust::Notification::new();
    n.appname("Shotori")
        .summary(&plain_summary(summary))
        .icon(crate::APP_ID)
        .hint(notify_rust::Hint::DesktopEntry(crate::APP_ID.into()))
        .body(&escape_markup(body))
        .timeout(notify_rust::Timeout::Milliseconds(plain_timeout_ms));
    // An explicit app icon remains available for cargo installs too. Keep it
    // separate from image-path, which belongs to the screenshot thumbnail.
    if let Some(dir) = cache_dir() {
        match cache_app_icon(&dir) {
            Ok(path) => {
                n.icon(&path.to_string_lossy());
            }
            Err(error) => eprintln!("[shotori] could not cache app icon: {error}"),
        }
    }
    if let Some(path) = image {
        n.image_path(&format!("file://{}", path.display()));
    }
    if let Some(path) = open_path {
        // Clicking the notification body invokes the freedesktop
        // "default" action — the standard open gesture and the ONLY
        // control we ship. An explicit button would duplicate exactly
        // what a click already does. The label follows the target: OCR
        // text opens in the default editor, screenshots in the viewer.
        let label = if is_url_target(path) {
            crate::i18n::t!("notify.open_link")
        } else if is_text_target(path) {
            crate::i18n::t!("notify.open_text")
        } else {
            crate::i18n::t!("notify.view_image")
        };
        n.action("default", label.as_ref())
            .timeout(notify_rust::Timeout::Milliseconds(timeout_ms));
    }
    let handle = n.show()?;
    if let Some(path) = open_path {
        // A watchdog bounds this child's lifetime: notification daemons
        // with persistent histories (quickshell, notification centers)
        // may never emit `NotificationClosed`, and `wait_for_action`
        // would then block forever — every screenshot would leave an
        // orphan process holding its fds and D-Bus connection (#23).
        // The 2s grace past `timeout_secs` lets a last-moment click win
        // the race, and any exit path reaps the thread with the process.
        let watchdog_secs = u64::from(timeout_secs) + 2;
        std::thread::Builder::new()
            .name("shotori-notify-watchdog".into())
            .spawn(move || {
                std::thread::sleep(std::time::Duration::from_secs(watchdog_secs));
                std::process::exit(0);
            })?;
        handle.wait_for_action(|action| {
            if action == "default"
                && let Err(error) = crate::platform::process::open_target(path)
            {
                if is_text_target(path) {
                    let is_qr = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("qr-"));
                    let (title, body) = if is_qr {
                        (
                            crate::i18n::t!("notify.qr.open_failed.title"),
                            crate::i18n::t!("notify.qr.open_failed.body"),
                        )
                    } else {
                        (
                            crate::i18n::t!("notify.ocr.open_failed.title"),
                            crate::i18n::t!("notify.ocr.open_failed.body"),
                        )
                    };
                    eprintln!("[shotori] could not open cached text: {error}");
                    send(title.as_ref(), body.as_ref());
                } else {
                    eprintln!("[shotori] could not open saved screenshot: {error}");
                    send(
                        crate::i18n::t!("notify.open_failed.title").as_ref(),
                        crate::i18n::t!("notify.open_failed.body").as_ref(),
                    );
                }
            }
        });
    }
    Ok(())
}

/// Atomic replacement prevents simultaneous notification children from reading
/// a partly written icon. This stable file is not a screenshot-cache entry.
#[cfg(target_os = "linux")]
fn cache_app_icon(dir: &std::path::Path) -> std::io::Result<PathBuf> {
    use std::io::Write;
    const PNG: &[u8] = include_bytes!("../../../assets/app/shotori-128.png");
    let path = dir.join("shotori-icon.png");
    if std::fs::read(&path).is_ok_and(|bytes| bytes == PNG) {
        return Ok(path);
    }
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(PNG)?;
    file.persist(&path).map_err(|error| error.error)?;
    Ok(path)
}

/// OCR results are cached as `.txt`; URL targets open in the browser; every
/// other open target is an image (the copied PNG or the saved file).
#[cfg(target_os = "linux")]
fn is_text_target(path: &std::path::Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
}

#[cfg(target_os = "linux")]
fn is_url_target(path: &std::path::Path) -> bool {
    path.to_str()
        .is_some_and(|s| s.starts_with("https://") || s.starts_with("http://"))
}

// The notification summary is plain text. Entity escaping belongs to the
// body only, otherwise "A & B" appears as "A &amp; B" on compliant daemons.
#[cfg(target_os = "linux")]
fn plain_summary(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Notification daemons may parse body markup, including OCR text and filenames.
#[cfg(target_os = "linux")]
fn escape_markup(text: &str) -> String {
    text.chars()
        .filter(|&c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

// ── Preview thumbnails ────────────────────────────────────────────────

fn cache_dir_raw() -> Option<PathBuf> {
    let base = match std::env::var("XDG_CACHE_HOME") {
        Ok(d) => PathBuf::from(d),
        Err(_) => PathBuf::from(std::env::var("HOME").ok()?).join(".cache"),
    };
    Some(base.join("shotori"))
}

fn cache_dir() -> Option<PathBuf> {
    match open_cache_dir() {
        Ok(dir) => Some(dir),
        Err(error) => {
            eprintln!("[shotori] notification cache unavailable: {error:#}");
            None
        }
    }
}

/// Resolved notification/preview cache directory path (`~/.cache/shotori`).
pub fn cache_dir_display() -> Option<PathBuf> {
    cache_dir_raw()
}

/// Ensure the notification cache directory exists and return its path.
pub fn open_cache_dir() -> anyhow::Result<PathBuf> {
    use anyhow::Context as _;
    let dir = cache_dir_raw().context("HOME environment variable is not set")?;
    crate::model::input::private_dir(&dir)
        .with_context(|| format!("securing {}", dir.display()))?;
    Ok(dir)
}

fn is_transient_cache_entry(name: &str) -> bool {
    name.starts_with("action-")
        || name.starts_with("preview-")
        || name.starts_with("clipboard-")
        || name.starts_with("ocr-")
        || name.starts_with("qr-")
}

/// Count and byte total of transient notification/clipboard cache files.
pub fn cache_stats() -> (usize, u64) {
    let Some(dir) = cache_dir() else {
        return (0, 0);
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return (0, 0);
    };
    let mut count = 0usize;
    let mut bytes = 0u64;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if is_transient_cache_entry(&name.to_string_lossy())
            && let Ok(meta) = entry.metadata()
            && meta.is_file()
        {
            count += 1;
            bytes = bytes.saturating_add(meta.len());
        }
    }
    (count, bytes)
}

/// Remove all transient notification/clipboard preview files in `~/.cache/shotori`.
pub fn clear_cache() -> usize {
    let Some(dir) = cache_dir() else {
        return 0;
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let name = entry.file_name();
        if is_transient_cache_entry(&name.to_string_lossy())
            && std::fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Child-side: load the full-resolution PNG, downscale it to a cached
/// thumbnail and return the thumbnail's path. Runs in the detached child,
/// so the parent never pays for the decode + downscale + re-encode.
fn render_preview(png_path: &std::path::Path) -> Option<PathBuf> {
    let source = std::fs::File::open(png_path).ok()?;
    let bytes =
        crate::model::input::read_limited(source, crate::model::input::MAX_IMAGE_BYTES).ok()?;
    let img = crate::model::input::decode(&bytes).ok()?.into_rgba8();
    let thumb = image::imageops::thumbnail(&img, PREVIEW_MAX, PREVIEW_MAX);
    let dir = cache_dir()?;
    cleanup_old_previews(&dir);
    let mut file = tempfile::Builder::new()
        .prefix("preview-")
        .suffix(".png")
        .tempfile_in(dir)
        .ok()?;
    thumb.write_to(&mut file, image::ImageFormat::Png).ok()?;
    Some(file.keep().ok()?.1)
}

/// Best-effort removal of notification cache files (thumbnails, copied
/// screenshots, OCR text) past their TTL. The file must outlive the
/// notification that references it — 24h is orders of magnitude more than
/// any notification timeout.
fn cleanup_old_previews(dir: &std::path::Path) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age > PREVIEW_TTL);
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if stale
            && is_transient_cache_entry(&name)
            && let Err(error) = std::fs::remove_file(&path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "[shotori] could not remove stale preview {}: {error}",
                path.display()
            );
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn app_icon_cache_repairs_corruption_and_survives_thumbnail_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let path = super::cache_app_icon(dir.path()).unwrap();
        assert_eq!(image::open(&path).unwrap().width(), 128);
        std::fs::write(&path, b"interrupted or old icon").unwrap();
        assert_eq!(super::cache_app_icon(dir.path()).unwrap(), path);
        assert_eq!(
            std::fs::read(&path).unwrap(),
            include_bytes!("../../../assets/app/shotori-128.png")
        );
        let old =
            std::time::SystemTime::now() - super::PREVIEW_TTL - std::time::Duration::from_secs(60);
        std::fs::File::open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(old))
            .unwrap();
        super::cleanup_old_previews(dir.path());
        assert!(path.exists());
        assert!(super::cache_app_icon(&dir.path().join("missing-directory")).is_err());
    }

    #[test]
    fn cache_cleanup_removes_only_expired_notification_images() {
        let dir = tempfile::tempdir().unwrap();
        let old =
            std::time::SystemTime::now() - super::PREVIEW_TTL - std::time::Duration::from_secs(60);
        for name in [
            "clipboard-old.png",
            "preview-old.png",
            "ocr-old.txt",
            "qr-old.txt",
            "action-old.txt",
            "saved.png",
        ] {
            let file = std::fs::File::create(dir.path().join(name)).unwrap();
            file.set_times(std::fs::FileTimes::new().set_modified(old))
                .unwrap();
        }
        let fresh = super::write_clipboard_image(dir.path(), b"new").unwrap();
        assert!(fresh.exists());
        assert!(!dir.path().join("action-old.txt").exists());
        assert!(dir.path().join("saved.png").exists());
        assert!(!dir.path().join("clipboard-old.png").exists());
        assert!(!dir.path().join("preview-old.png").exists());
        assert!(!dir.path().join("ocr-old.txt").exists());
        assert!(!dir.path().join("qr-old.txt").exists());
    }

    #[test]
    fn clipboard_cache_retains_full_png_and_uses_unique_paths() {
        let dir = tempfile::tempdir().unwrap();
        let rgba = [30, 90, 180, 255].repeat(640 * 360);
        let png = crate::model::export::encode_png(640, 360, &rgba).unwrap();
        let first = super::write_clipboard_image(dir.path(), &png).unwrap();
        let second = super::write_clipboard_image(dir.path(), &png).unwrap();
        assert_ne!(first, second);
        let image = image::open(&first).unwrap().into_rgba8();
        assert_eq!(image.dimensions(), (640, 360));
        assert_eq!(image.into_raw(), rgba);
        assert_eq!(std::fs::read(second).unwrap(), png);
    }

    #[test]
    fn ocr_cache_retains_the_full_text_and_uses_txt_paths() {
        let dir = tempfile::tempdir().unwrap();
        let text = "第一行\nsecond line\n";
        let first = super::write_text_cache(dir.path(), "ocr-", text).unwrap();
        let second = super::write_text_cache(dir.path(), "qr-", text).unwrap();
        assert_ne!(first, second);
        // The suffix is what routes a click to the default editor; a
        // suffix-less cache file would hit the unknown-type fallback.
        assert_eq!(first.extension().unwrap(), "txt");
        assert_eq!(second.extension().unwrap(), "txt");
        assert!(super::is_text_target(&first));
        assert!(super::is_text_target(&second));
        assert_eq!(std::fs::read_to_string(&first).unwrap(), text);
        assert_eq!(std::fs::read_to_string(&second).unwrap(), text);
        assert!(!super::is_text_target(std::path::Path::new("shot.png")));
    }

    #[test]
    fn filenames_and_recognized_text_are_literal_notification_content() {
        assert_eq!(
            super::escape_markup("截图 <b>A&B</b>.png"),
            "截图 &lt;b&gt;A&amp;B&lt;/b&gt;.png"
        );
        assert_eq!(super::plain_summary("A & B\nC"), "A & B C");
        assert_eq!(super::escape_markup("a\u{1b}<b>"), "a&lt;b&gt;");
        assert_eq!(super::escape_markup("x > y\nA & B"), "x &gt; y\nA &amp; B");
    }
}
