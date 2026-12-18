//! Stash cropped pixels until the editor exits, then ask the selected
//! system backend for a path on the main thread. Only the parent encodes
//! and writes the image. A late reply cannot commit an abandoned save.

use i18n::_rust_i18n_try_translate;
mod picker;
pub use picker::Picker;

use std::path::PathBuf;

use model::export;

/// A cropped selection waiting for the user to pick a save location.
pub struct PendingSave {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

/// Overlay → main-thread handoff. Shared by every overlay window (one per
/// screen) and drained exactly once, from `main`.
static PENDING: std::sync::OnceLock<std::sync::Mutex<Option<PendingSave>>> =
    std::sync::OnceLock::new();

/// Stash a cropped selection; the caller then quits the overlay.
pub fn stash(w: u32, h: u32, rgba: Vec<u8>) {
    let slot = PENDING.get_or_init(|| std::sync::Mutex::new(None));
    *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) =
        Some(PendingSave { w, h, rgba });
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
fn default_dir() -> PathBuf {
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

pub fn needs_picker() -> bool {
    FIXED_PATH.get().is_none() && !model::settings::current().export().auto_save
}

/// Open the picker only once all layer-shell windows have gone away.
pub fn complete_pending() {
    let Some(PendingSave { w, h, rgba }) = take_pending() else {
        return;
    };

    if let Some(path) = image_path(w, h) {
        write_and_notify(&path, w, h, &rgba, true);
    }
}

fn image_path(w: u32, h: u32) -> Option<PathBuf> {
    if let Some(path) = FIXED_PATH.get() {
        return Some(path.clone());
    }
    let settings = model::settings::current();
    let export_cfg = settings.export();
    let mut path =
        Picker::Image(export_cfg.format).choose(Some(&default_dir()), &suggested_name_for(w, h))?;
    // If the user drops the extension while renaming, append the configured format
    if path.extension().is_none() {
        path.set_extension(export_cfg.format.extension());
    }
    if export_cfg.remember_last_dir
        && let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        model::settings::write_last_save_dir(parent);
    }
    Some(path)
}

/// Pins share the save picker but keep the clipboard intact on manual save.
pub fn save_pin(w: u32, h: u32, rgba: &[u8]) -> bool {
    if auto_save() {
        return save_direct_and_notify(w, h, rgba);
    }
    image_path(w, h).is_some_and(|path| write_and_notify(&path, w, h, rgba, false))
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

fn write_and_notify(path: &std::path::Path, w: u32, h: u32, rgba: &[u8], copy: bool) -> bool {
    if let Err(e) = export::save_image(path, w, h, rgba) {
        eprintln!("[shotori] save failed: {e:#}");
        notification::send(
            i18n::t!("save.failed.title").as_ref(),
            i18n::t!("save.failed.body").as_ref(),
        );
        return false;
    }
    println!("[shotori] saved {w}x{h} → {}", path.display());
    if copy {
        maybe_copy_on_save(w, h, rgba);
    }
    // The path is the thing users actually need — stdout is lost when
    // launched from a keybinding, so the notification is the feedback.
    // The thumbnail renders inside the notify child from this very file
    notification::saved(path);
    true
}
