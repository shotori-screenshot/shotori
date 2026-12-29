//! Non-interactive recognition and text delivery for CLI and editor.
use super::{capture_original, load_rgba_path};
use anyhow::Context as _;
use cli::{OcrArgs, QrArgs, ScanCapture};
use std::{
    io::Write as _,
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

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
    kind: CliTextKind,
    image: Option<&Path>,
    capture: &ScanCapture,
) -> anyhow::Result<(u32, u32, Vec<u8>)> {
    match image {
        Some(path) => load_rgba_path(path).with_context(|| kind.tag()),
        None => capture_original(capture.delay, capture.target(), false),
    }
}

pub(super) fn copy_qr(w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<()> {
    let text = qr::join_payloads(&qr::scan_qr(rgba, w, h)?);
    anyhow::ensure!(
        deliver_cli_text(CliTextKind::Qr, &text, true, None, false, false) == 0,
        "QR delivery failed"
    );
    Ok(())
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
    let (w, h, rgba) =
        match load_or_capture_rgba(CliTextKind::Ocr, args.image.as_deref(), &args.capture) {
            Ok(crop) => crop,
            Err(err) => {
                eprintln!("[shotori] {err:#}");
                return 1;
            }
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
    let (w, h, rgba) =
        match load_or_capture_rgba(CliTextKind::Qr, args.image.as_deref(), &args.capture) {
            Ok(crop) => crop,
            Err(err) => {
                eprintln!("[shotori] {err:#}");
                return 1;
            }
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
