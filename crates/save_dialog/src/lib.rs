//! Stash cropped pixels until the editor exits, then ask the selected
//! system backend for a path on the main thread. Only the parent encodes
//! and writes the image. A late reply cannot commit an abandoned save.

use i18n::_rust_i18n_try_translate;
pub mod gif;
mod picker;
pub use picker::Picker;

use std::path::PathBuf;

use model::export;

/// A cropped image waiting for the user to pick a save location.
pub enum PendingSave {
    Image { w: u32, h: u32, rgba: Vec<u8> },
}

/// Overlay → main-thread handoff. Shared by every overlay window (one per
/// screen) and drained exactly once, from `main`.
static PENDING: std::sync::OnceLock<std::sync::Mutex<Option<PendingSave>>> =
    std::sync::OnceLock::new();

/// Stash a cropped selection; the caller then quits the overlay.
pub fn stash(w: u32, h: u32, rgba: Vec<u8>) {
    let slot = PENDING.get_or_init(|| std::sync::Mutex::new(None));
    *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some(PendingSave::Image { w, h, rgba });
}

/// Suggested MP4 file name using the current local timestamp.
pub fn suggested_video_name() -> String {
    chrono::Local::now()
        .format("shotori_%Y-%m-%d_%H-%M-%S.mp4")
        .to_string()
}

fn take_pending() -> Option<PendingSave> {
    PENDING
        .get()?
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
}

/// Where the dialog starts: last chosen folder when `remember_last_dir` is
/// enabled, otherwise `[export].save_dir` (`~/Pictures/Shotori` by default,
/// created on demand because portals reject a non-existent default folder).
fn picker_dir() -> PathBuf {
    let settings = model::settings::current();
    let export = settings.export();
    let dir = if export.remember_last_dir
        && let Some(last) = model::settings::read_last_save_dir()
    {
        last
    } else {
        export
            .resolved_save_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
    };
    // Best-effort: an unwritable path degrades to the portal's own default
    drop(std::fs::create_dir_all(&dir));
    dir
}

fn filter_label(format: model::settings::ExportFormat) -> std::borrow::Cow<'static, str> {
    use model::settings::ExportFormat;
    match format {
        ExportFormat::Png => i18n::t!("save.png_filter"),
        ExportFormat::Jpeg => i18n::t!("save.jpeg_filter"),
        ExportFormat::Webp => i18n::t!("save.webp_filter"),
    }
}

/// Suggested file name from `[export]` settings (template + format extension).
pub fn suggested_name_for(w: u32, h: u32) -> String {
    export::suggested_filename(w, h)
}

static FIXED_PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

pub fn set_fixed_path(path: PathBuf) {
    FIXED_PATH.get_or_init(|| path);
}

pub fn auto_save() -> bool {
    FIXED_PATH.get().is_none() && model::settings::current().export().auto_save
}

/// Finish the one-shot handoff only once all layer-shell windows have gone away.
pub fn complete_pending() -> anyhow::Result<()> {
    let Some(pending) = take_pending() else {
        return Ok(());
    };
    let PendingSave::Image { w, h, rgba } = pending;
    // The editor is already gone. A failed automatic sheet export cannot
    // return to a live draft like an ordinary capture or a collage can.
    let automatic = auto_save();
    if automatic && save_direct_and_notify(w, h, &rgba) {
        return Ok(());
    }
    if let Err(error) = save_with_picker(w, h, &rgba, true, automatic) {
        if FIXED_PATH.get().is_some() {
            return Err(error);
        }
        // Explicit cancellation returns Ok(false). Only a broken or timed
        // out picker can strand the sole copy of a requested save here.
        let recovery =
            export::encode_png_fast(w, h, &rgba).and_then(|png| notification::recover_image(&png));
        return Err(match recovery {
            Ok(path) => error.context(format!("temporary screenshot at {}", path.display())),
            Err(failure) => {
                picker::report_error(&error);
                error.context(format!("screenshot recovery also failed: {failure:#}"))
            }
        });
    }
    Ok(())
}

/// A multi-round caller can keep its draft on cancellation or failure.
pub fn save_interactive(w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<bool> {
    if auto_save() {
        anyhow::ensure!(save_direct_and_notify(w, h, rgba), "direct save failed");
        return Ok(true);
    }
    save_with_picker(w, h, rgba, true, false).inspect_err(report_picker_error)
}

fn report_picker_error(error: &anyhow::Error) {
    if FIXED_PATH.get().is_none() {
        picker::report_error(error);
    }
}

fn clipboard_video_dir() -> anyhow::Result<PathBuf> {
    use system::{DirectoryBackend, System};
    let dir = System::cache()
        .map(|d| d.join("clipboard"))
        .unwrap_or_else(|| std::env::temp_dir().join("shotori-clipboard"));
    System::private_dir(&dir)?;
    Ok(dir)
}

/// Allocate a hidden temporary recording path in a private `0o700` directory
/// (preferring disk-backed cache storage so active captures avoid RAM-backed
/// `/tmp` and cannot be pruned by `stage_video`).
pub fn temp_video_path() -> PathBuf {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = clipboard_video_dir().unwrap_or_else(|_| {
        use system::{DirectoryBackend, System};
        let fallback = std::env::temp_dir().join("shotori-clipboard");
        if let Err(err) = System::private_dir(&fallback) {
            eprintln!(
                "[shotori] failed creating private recording dir {}: {err}",
                fallback.display()
            );
        }
        fallback
    });
    system::clipboard_files::cleanup_stale_temp_recordings(
        &dir,
        std::time::Duration::from_secs(24 * 3600),
    );
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string();
    dir.join(format!(
        ".shotori_rec_{stamp}_{}_{seq}.mp4",
        std::process::id()
    ))
}

/// Move a finished recording into the private clipboard cache and offer it on
/// the clipboard as a file URI.
pub fn copy_video(temp_path: PathBuf) -> anyhow::Result<PathBuf> {
    copy_video_with_progress(temp_path, |_, _| {})
}

/// Same as [`copy_video`], reporting byte transfer progress `(copied, total)`.
pub fn copy_video_with_progress(
    temp_path: PathBuf,
    on_progress: impl FnMut(u64, u64),
) -> anyhow::Result<PathBuf> {
    let dir = clipboard_video_dir()?;
    let staged = system::clipboard_files::stage_video_with_progress(
        &dir,
        &temp_path,
        &suggested_video_name(),
        on_progress,
    )?;
    clipboard::copy_file(&staged)?;
    Ok(staged)
}

/// Move a finished recording directly into the default save directory without
/// opening a dialog, reporting byte transfer progress `(copied, total)`,
/// honoring `copy_on_save`, and sending a video notification.
pub fn save_video_direct_with_progress(
    temp_path: PathBuf,
    on_progress: impl FnMut(u64, u64),
) -> anyhow::Result<PathBuf> {
    // Remembering the last picker location must never redirect automatic saves.
    let dir = std::path::absolute(model::settings::current().export().resolved_save_dir()?)?;
    std::fs::create_dir_all(&dir)?;
    let dest = system::clipboard_files::move_file_unique_with_progress(
        &dir,
        &temp_path,
        &suggested_video_name(),
        '_',
        on_progress,
    )?;
    video_saved(&dest);
    Ok(dest)
}

/// Publish a successful move exactly once, whether it used rename or a copy.
pub fn video_saved(dest: &std::path::Path) {
    println!("[shotori] saved recording → {}", dest.display());
    if model::settings::current().export().copy_on_save
        && let Err(err) = clipboard::copy_file(dest)
    {
        eprintln!("[shotori] video copy_on_save failed: {err:#}");
    }
    notification::video_saved(dest);
}

/// Open the native save picker (or return `FIXED_PATH` in headless tests),
/// appending `.mp4` when omitted and remembering the last chosen directory.
pub fn choose_video_destination() -> anyhow::Result<Option<PathBuf>> {
    if let Some(path) = FIXED_PATH.get() {
        return Ok(Some(path.clone()));
    }
    let settings = model::settings::current();
    let export_cfg = settings.export();
    let Some(mut chosen) = Picker::Video.choose(Some(&picker_dir()), &suggested_video_name())?
    else {
        return Ok(None);
    };
    if chosen.extension().is_none() {
        chosen.set_extension("mp4");
    }
    if export_cfg.remember_last_dir
        && let Some(parent) = chosen.parent()
        && !parent.as_os_str().is_empty()
    {
        model::settings::write_last_save_dir(parent);
    }
    Ok(Some(chosen))
}

/// Move a finished temporary recording to `dest` with progress reporting,
/// honor `copy_on_save`, and send a saved-video notification.
pub fn finish_video_save_to(
    temp_path: PathBuf,
    dest: PathBuf,
    on_progress: impl FnMut(u64, u64),
) -> anyhow::Result<PathBuf> {
    system::clipboard_files::move_file_with_progress(&temp_path, &dest, on_progress)?;
    video_saved(&dest);
    Ok(dest)
}

fn image_path(w: u32, h: u32, retry: bool) -> anyhow::Result<Option<PathBuf>> {
    let settings = model::settings::current();
    let export_cfg = settings.export();
    let picker = Picker::Image {
        preferred: export_cfg.format,
        width: w,
        height: h,
    };
    let dir = picker_dir();
    picker.choose_image(
        dir.is_dir().then_some(&dir),
        &suggested_name_for(w, h),
        retry,
    )
}

/// Only a fresh, confirmed destination permits another attempt. A canceled
/// dialog, timeout or backend error must never launch another picker.
fn choose_and_write(
    mut retry: bool,
    mut choose: impl FnMut(bool) -> anyhow::Result<Option<PathBuf>>,
    mut write: impl FnMut(&std::path::Path) -> anyhow::Result<()>,
) -> anyhow::Result<Option<PathBuf>> {
    while let Some(path) = choose(retry)? {
        match write(&path) {
            Ok(()) => return Ok(Some(path)),
            Err(error) => eprintln!("[shotori] save failed: {error:#}"),
        }
        retry = true;
    }
    Ok(None)
}

fn save_with_picker(w: u32, h: u32, rgba: &[u8], copy: bool, retry: bool) -> anyhow::Result<bool> {
    if let Some(path) = FIXED_PATH.get() {
        write_and_notify(path, w, h, rgba, copy, export::save_image)?;
        return Ok(true);
    }
    let write = |path: &std::path::Path| {
        if path.extension().is_some() {
            return write_and_notify(path, w, h, rgba, copy, export::save_image);
        }
        // The picker only confirmed the exact name it returned. A different
        // file may already exist under the suggested extension.
        let format = model::settings::current()
            .export()
            .format
            .for_dimensions(w, h);
        let completed = path.with_extension(format.extension());
        write_and_notify(&completed, w, h, rgba, copy, export::save_new_image)
    };
    let Some(saved) = choose_and_write(retry, |retry| image_path(w, h, retry), write)? else {
        return Ok(false);
    };
    if model::settings::current().export().remember_last_dir
        && let Some(parent) = saved.parent()
        && !parent.as_os_str().is_empty()
    {
        model::settings::write_last_save_dir(parent);
    }
    Ok(true)
}

/// Pins share the save picker but keep the clipboard intact on manual save.
pub fn save_pin(w: u32, h: u32, rgba: &[u8]) -> bool {
    if auto_save() {
        return save_direct_and_notify(w, h, rgba);
    }
    save_as(w, h, rgba)
}

/// Always open the native save picker so cached history captures can be saved
/// to a user-chosen location without altering the clipboard.
pub fn save_as(w: u32, h: u32, rgba: &[u8]) -> bool {
    match save_with_picker(w, h, rgba, false, false) {
        Ok(saved) => saved,
        Err(error) => {
            report_picker_error(&error);
            eprintln!("[shotori] save as failed: {error:#}");
            false
        }
    }
}

/// Direct save to `[export].save_dir` without opening a dialog (issue #42),
/// plus optional `copy_on_save` clipboard copy and desktop notification.
pub fn save_direct_and_notify(w: u32, h: u32, rgba: &[u8]) -> bool {
    let path = match export::save_to_default_dir(w, h, rgba) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("[shotori] direct save failed: {e:#}");
            notification::send(
                i18n::t!("save.failed.title").as_ref(),
                i18n::t!("save.failed.body").as_ref(),
            );
            return false;
        }
    };
    println!("[shotori] saved {w}x{h} → {}", path.display());
    maybe_copy_on_save(w, h, rgba);
    notification::saved(&path);
    true
}

fn maybe_copy_on_save(w: u32, h: u32, rgba: &[u8]) {
    if !model::settings::current().export().copy_on_save {
        return;
    }
    match export::encode_clipboard_png(w, h, rgba)
        .and_then(|png| clipboard::copy_image(w, h, rgba, &png))
    {
        Ok(()) => println!("[shotori] also copied {w}x{h} to clipboard (copy_on_save)"),
        Err(e) => eprintln!("[shotori] copy_on_save failed: {e:#}"),
    }
}

fn write_and_notify(
    path: &std::path::Path,
    w: u32,
    h: u32,
    rgba: &[u8],
    copy: bool,
    write: impl FnOnce(&std::path::Path, u32, u32, &[u8]) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    if let Err(e) = write(path, w, h, rgba) {
        notification::send(
            i18n::t!("save.failed.title").as_ref(),
            i18n::t!("save.failed.body").as_ref(),
        );
        return Err(e);
    }
    println!("[shotori] saved {w}x{h} → {}", path.display());
    if copy {
        maybe_copy_on_save(w, h, rgba);
    }
    // The path is the thing users actually need — stdout is lost when
    // launched from a keybinding, so the notification is the feedback.
    // The thumbnail renders inside the notify child from this very file
    notification::saved(path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use std::fs;

    #[test]
    fn failed_write_reuses_pixels_and_only_commits_the_successful_path() -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let invalid = root.path().join("missing").join("sheet.png");
        let valid = root.path().join("other.png");
        let mut choices = [invalid.clone(), valid.clone()].into_iter();
        let mut retries = Vec::new();
        let pixels = [23, 50, 168, 255];
        let saved = choose_and_write(
            false,
            |retry| {
                retries.push(retry);
                Ok(choices.next())
            },
            |path| export::save_image_with(path, 1, 1, &pixels, &Default::default()),
        )?;
        assert_eq!(retries, [false, true]);
        assert_eq!(saved.as_ref(), Some(&valid));
        assert!(!invalid.exists());
        assert_eq!(std::fs::read(valid)?, export::encode_png(1, 1, &pixels)?);
        Ok(())
    }

    #[test]
    fn cancellation_and_picker_errors_end_the_attempt_even_after_a_failed_write() {
        for failed_write in [false, true] {
            for canceled in [false, true] {
                let mut attempts = 0;
                let mut writes = 0;
                let result = choose_and_write(
                    false,
                    |retry| {
                        attempts += 1;
                        assert_eq!(retry, attempts > 1);
                        if failed_write && !retry {
                            return Ok(Some("unwritable.png".into()));
                        }
                        anyhow::ensure!(canceled, "picker unavailable");
                        Ok(None)
                    },
                    |_| {
                        writes += 1;
                        anyhow::bail!("disk full")
                    },
                );
                assert_eq!(writes, usize::from(failed_write));
                assert_eq!(attempts, writes + 1);
                assert_eq!(result.is_ok(), canceled);
                assert!(result.ok().flatten().is_none());
            }
        }
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn automatic_saves_ignore_picker_history_and_honor_fixed_paths() -> anyhow::Result<()> {
        // Both the active settings and the fixed path are process-global.
        const CHILD: &str = "SHOTORI_TEST_SAVE_CHILD";
        let Some(root) = std::env::var_os(CHILD).map(PathBuf::from) else {
            let dir = tempfile::tempdir()?;
            let status = std::process::Command::new(std::env::current_exe()?)
                .args([
                    "--exact",
                    "tests::automatic_saves_ignore_picker_history_and_honor_fixed_paths",
                ])
                .env_clear()
                .env(CHILD, dir.path())
                .env("HOME", dir.path())
                .env("XDG_CONFIG_HOME", dir.path().join("config"))
                .env("XDG_STATE_HOME", dir.path().join("state"))
                .env("XDG_CACHE_HOME", dir.path().join("cache"))
                .status()?;
            assert!(status.success());
            return Ok(());
        };
        let config = root.join("config/shotori");
        fs::create_dir_all(&config)?;
        fs::write(
            config.join("settings.toml"),
            r#"
[export]
auto_save = true
remember_last_dir = true
save_dir = "~/chosen"
filename_template = "sheet"
[notify]
enabled = false
"#,
        )?;
        model::settings::init(false);
        assert!(auto_save());
        let remembered = root.join("remembered");
        fs::create_dir(&remembered)?;
        model::settings::write_last_save_dir(&remembered);
        assert_eq!(picker_dir(), remembered);

        // The scroll host publishes an owned sheet before the deferred
        // handoff. Neither that handoff nor direct video uses the picker.
        stash(1, 2, vec![140; 8]);
        complete_pending()?;
        complete_pending()?;
        let chosen = root.join("chosen");
        assert!(chosen.join("sheet.png").is_file());
        assert_eq!(fs::read_dir(&chosen)?.count(), 1);
        let recording = temp_video_path();
        fs::write(&recording, b"finished")?;
        let video = save_video_direct_with_progress(recording, |_, _| {})?;
        assert_eq!(video.parent(), Some(chosen.as_path()));
        assert_eq!(fs::read(video)?, b"finished");
        assert_eq!(fs::read_dir(&remembered)?.count(), 0);

        let fixed = root.join("fixed.png");
        set_fixed_path(fixed.clone());
        assert!(!auto_save());
        stash(1, 2, vec![140; 8]);
        complete_pending()?;
        assert!(fixed.is_file());
        assert_eq!(choose_video_destination()?, Some(fixed));
        assert_eq!(picker_dir(), remembered);
        fs::remove_file(FIXED_PATH.get().unwrap())?;
        fs::create_dir(FIXED_PATH.get().unwrap())?;
        stash(1, 2, vec![140; 8]);
        assert!(complete_pending().is_err());
        assert!(take_pending().is_none());
        assert_eq!(picker_dir(), remembered);
        Ok(())
    }
}
