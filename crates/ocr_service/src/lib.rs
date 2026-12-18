//! Application delivery for the OCR worker.
pub use ::ocr::{
    DownloadProgress, cache_stats, clear_model_cache, custom_config_from, custom_config_status,
    model_dir_display, normalize_recognized_text, open_model_dir,
};
use i18n::_rust_i18n_try_translate;
use settings::OcrModel;
use std::sync::{Arc, LazyLock};

// Capture processes retain their startup configuration. The settings
// window previews other choices through the explicit model APIs below.
static ENGINE: LazyLock<::ocr::Engine> = LazyLock::new(|| {
    let s = settings::current();
    ::ocr::Engine::new(
        s.ocr_model().id(),
        s.ocr_assume_upright(),
        custom_config_from(s.ocr_custom_config()),
    )
});

pub fn warmup() {
    ENGINE.warmup();
}
pub fn models_missing() -> bool {
    ENGINE.models_missing()
}
pub fn run_ocr(rgba: &[u8], w: u32, h: u32) -> anyhow::Result<String> {
    ENGINE.run_ocr(rgba, w, h)
}
pub fn download_progress() -> DownloadProgress {
    let s = settings::current();
    DownloadProgress::for_model(s.ocr_model().id(), s.ocr_assume_upright())
}
pub fn asset_name(idx: u8) -> &'static str {
    let s = settings::current();
    ::ocr::asset_name(s.ocr_model().id(), s.ocr_assume_upright(), idx)
}
pub fn spawn_download(progress: Arc<DownloadProgress>) {
    let s = settings::current();
    spawn_download_for(s.ocr_model(), s.ocr_assume_upright(), progress);
}
pub fn spawn_download_for(model: OcrModel, upright: bool, progress: Arc<DownloadProgress>) {
    ::ocr::spawn_download_for(model.id(), upright, progress);
}
pub fn set_ready(model: OcrModel, upright: bool) -> bool {
    ::ocr::set_ready(model.id(), upright)
}
pub fn template_config_toml(model: OcrModel) -> anyhow::Result<String> {
    ::ocr::template_config_toml(model.id())
}

/// Deliver a finished OCR run: text → clipboard (resident daemon) →
/// notification. Every outcome notifies — the overlays are gone and the
/// OSD chip (`editor::ocr_osd`) is non-interactive, so the
/// notification is the only feedback a keybinding user gets. Runs on the
/// background executor (the daemon handshake sleeps 100 ms); the OSD's
/// completion callback quits only after this returns.
pub fn deliver_text(w: u32, h: u32, result: anyhow::Result<String>) {
    match result {
        Ok(t) if t.trim().is_empty() => {
            notification::send(
                i18n::t!("notify.ocr.empty.title").as_ref(),
                i18n::t!("notify.ocr.empty.body").as_ref(),
            );
        }
        Ok(t) => {
            let t = normalize_recognized_text(t, settings::current().ocr_join_lines());
            if let Err(e) = clipboard::copy_text(t.clone()) {
                eprintln!("[shotori] OCR copy failed: {e:#}");
                notification::send(
                    i18n::t!("notify.ocr.copy_failed.title").as_ref(),
                    i18n::t!("notify.ocr.copy_failed.body").as_ref(),
                );
                return;
            }
            let lines = t.lines().count();
            let preview = notification::preview_snippet(&t);
            println!(
                "[shotori] OCR done {w}x{h} → {lines} line(s) → clipboard (preview: {preview})"
            );
            // The full text is cached as a `.txt` so clicking the
            // notification reopens it in the default editor — the body
            // only carries a one-line preview.
            notification::ocr_copied(&t, &preview);
        }
        Err(e) => {
            eprintln!("[shotori] OCR failed: {e:#}");
            // The notification is the only feedback surface for this
            // path, and the generic “try again” hid model problems
            // (corrupt cache, broken custom config) it can't fix —
            // lead with the first line of the error chain instead.
            let reason = notification::short_error_reason(&e);
            notification::send(
                i18n::t!("notify.ocr.failed.title").as_ref(),
                i18n::t!("notify.ocr.failed.body", reason = reason).as_ref(),
            );
        }
    }
}

#[test]
fn all_built_in_assets_have_https_and_checksums() {
    for model in OcrModel::ALL {
        let assets = ::ocr::assets_needed_for(model.id(), false);
        assert!(!assets.is_empty());
        for asset in assets {
            assert!(asset.url.starts_with("https://"));
            assert!(asset.sha256.is_some_and(|s| s.len() == 64));
        }
    }
}
