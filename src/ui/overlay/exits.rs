//! The post-selection exits: clipboard copy, native save dialog,
//! scroll capture, pin — plus the OCR exit (background inference) and
//! its first-run model-setup dialog.

use super::Overlay;
use crate::model::session::RasterSelection;
use crate::platform::capture::Capture;
use gpui_kit::*;

impl Overlay {
    /// Keep the triggering window for portal teardown and restore the
    /// shared session even if that output disappears during the crop.
    fn with_crop(
        &mut self,
        marked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, RasterSelection, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.session.read(cx).blocked() {
            return;
        }
        let session = self.session.clone();
        let job = session.update(cx, |s, cx| {
            if marked {
                s.edit_annotations(|a| a.finish_polyline());
            }
            s.set_blocked(true);
            cx.notify();
            s.crop_job(&self.capture.output_name, marked)
        });
        let work = cx.background_spawn(async move { job() });
        cx.spawn_in(window, async move |this, cx| {
            let crop = work.await;
            session.update(cx, |s, cx| {
                s.set_blocked(false);
                cx.notify();
            });
            let Some(crop) = crop else {
                eprintln!("[shotori] empty crop, ignoring");
                return;
            };
            if let Err(err) =
                this.update_in(cx, |overlay, window, cx| done(overlay, crop, window, cx))
            {
                eprintln!("[shotori] crop output closed: {err}");
            }
        })
        .detach();
    }

    /// Enter / Ctrl+C / toolbar [Copy]: crop → PNG (fast, background) →
    /// clipboard (resident daemon) → exit. The primary exit of daily use.
    /// The encode + clipboard handoff run on the background executor so the
    /// overlay never blocks on compression or daemon startup.
    pub(super) fn copy_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_crop(true, window, cx, Self::copy_crop);
    }

    fn copy_crop(&mut self, crop: RasterSelection, _: &mut Window, cx: &mut Context<Self>) {
        let (w, h, rgba) = (crop.width, crop.height, crop.rgba);
        let name = self.capture.output_name.clone();
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            copy_to_clipboard(w, h, rgba, name, entity, cx).await;
        })
        .detach();
    }

    /// Ctrl+S / toolbar [Save]: either write directly to `[export].save_dir`
    /// (`auto_save = true`, issue #42) or stash pixels and quit the overlay so
    /// the native portal Save dialog can open without layer-shell occlusion.
    pub(super) fn save_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_crop(true, window, cx, Self::save_crop);
    }

    fn save_crop(&mut self, crop: RasterSelection, window: &mut Window, cx: &mut Context<Self>) {
        let (w, h, rgba) = (crop.width, crop.height, crop.rgba);
        let debug_save = std::env::var_os("SHOTORI_DEBUG_SAVE_PATH").is_some();
        if !debug_save && crate::model::settings::current().export().auto_save {
            if crate::model::settings::current()
                .capture()
                .keep_open_after_save
            {
                cx.background_executor()
                    .spawn(async move {
                        crate::save_dialog::save_direct_and_notify(w, h, &rgba);
                    })
                    .detach();
            } else {
                cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
                crate::save_dialog::close_overlays(window, cx);
                let work = cx.background_executor().spawn(async move {
                    crate::save_dialog::save_direct_and_notify(w, h, &rgba);
                });
                cx.spawn(async move |_, cx| {
                    work.await;
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(150))
                        .await;
                    cx.update(|cx| cx.quit());
                })
                .detach();
            }
            return;
        }
        println!(
            "[shotori] save: handing {w}x{h} (from {}) to the file dialog",
            self.capture.output_name
        );
        crate::save_dialog::stash(w, h, rgba);
        // Unmap all overlays — they would cover the save dialog (layer-shell
        // Overlay layer + exclusive keyboard) — and quit on a delay (see
        // quit_after_close)
        crate::save_dialog::quit_after_close(window, cx);
    }

    /// Ctrl+L / toolbar [Scroll]: the fifth exit — a long screenshot.
    /// The overlays show frozen pixels, so they must unmap for the live
    /// content to scroll; the slim control bar (`ui::scroll_bar`) is
    /// opened FIRST (never zero windows — the loop must survive the
    /// overlay teardown) and then drives the scroll engine. The bar owns
    /// the exits from here (Enter copies, Ctrl+S saves, Esc cancels).
    pub(super) fn scroll_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.session.update(cx, |s, cx| {
            s.edit_annotations(|a| a.finish_polyline());
            cx.notify();
        });
        let session = self.session.read(cx);
        let Some(rect) = session.scroll_region(&self.capture.output_name) else {
            println!("[shotori] scroll: the selection must sit fully inside one screen");
            crate::notify::send(
                crate::i18n::t!("notify.scroll.start_failed.title").as_ref(),
                crate::i18n::t!("notify.scroll.start_failed.cross_screen").as_ref(),
            );
            return;
        };
        // The bar lives on the output that hosts the selection (mixed-DPI
        // placement is a lottery otherwise — AGENTS "the 240Hz case").
        let (lw, lh) = self.capture.logical_size_f32();
        let output_scale = (self.capture.width as f32 / lw.max(1.)).max(1.);
        let center = point(
            px(self.capture.logical_pos.0 as f32 + lw / 2.),
            px(self.capture.logical_pos.1 as f32 + lh / 2.),
        );
        let display_id = crate::ui::pin::display_containing(center);
        let shared_rect = std::sync::Arc::new(std::sync::Mutex::new(rect));
        // Filled in by the preview panel once it knows its own well
        // height and output scale (unset = chrome-free: no panel, no
        // preview pixels rendered).
        let preview = crate::model::scroll_sheet::PreviewGeometry::new();
        let scroll_settings = crate::model::settings::current().scroll().clone();
        let spec = crate::platform::scroll_capture::ScrollSpec {
            output: self.capture.output_name.clone(),
            rect: shared_rect,
            preview,
            axis: scroll_settings.default_axis.to_axis(),
            effects: crate::platform::scroll_capture::ScrollEffectsConfig::from_settings(
                &scroll_settings,
            ),
        };
        let chrome = crate::ui::scroll_bar::ScrollChrome {
            display_id,
            output_origin: point(
                px(self.capture.logical_pos.0 as f32),
                px(self.capture.logical_pos.1 as f32),
            ),
            output_width: lw,
            output_height: lh,
            output_scale,
        };
        if let Err(e) = crate::ui::scroll_bar::launch(spec, chrome, cx) {
            eprintln!("[shotori] scroll: could not open the control bar: {e:#}");
            crate::notify::send(
                crate::i18n::t!("notify.scroll.start_failed.title").as_ref(),
                crate::i18n::t!("notify.scroll.start_failed.no_bar").as_ref(),
            );
            return;
        }
        // Overlay teardown LAST: the bar is up, the loop has a window.
        // Same flush caveat as the save flow — close_overlays removes
        // this window through its own reference.
        crate::save_dialog::close_overlays(window, cx);
    }

    /// Ctrl+P / toolbar [Pin]: crop → floating pinned layer surfaces →
    /// overlays down. The pin is one shared state plus a transparent
    /// Top-layer surface per output (see `ui::pin`) — first frame at
    /// the selection's exact spot, draggable across outputs, no
    /// compositor IPC. The app stays alive on pins and exits when the
    /// last one closes — no `cx.quit()` here, unlike copy/save.
    pub(super) fn pin_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_crop(true, window, cx, Self::pin_crop);
    }

    fn pin_crop(&mut self, crop: RasterSelection, window: &mut Window, cx: &mut Context<Self>) {
        let (w, h) = (crop.width, crop.height);
        let spec = crate::ui::pin::PinSpec::new(w, h, crop.rgba, crop.bounds);
        self.session.update(cx, |session, cx| {
            session.set_blocked(true);
            cx.notify();
        });
        let prepared = cx.background_spawn(async move { crate::ui::pin::prepare(spec) });
        cx.spawn_in(window, async move |this, cx| {
            let prepared = prepared.await;
            if let Err(err) = this.update_in(cx, |this, window, cx| {
                this.session.update(cx, |session, cx| {
                    session.set_blocked(false);
                    cx.notify();
                });
                match prepared.and_then(|prepared| crate::ui::pin::open(prepared, cx)) {
                    Ok(()) => {
                        println!("[shotori] pinned {w}x{h}");
                        crate::save_dialog::close_overlays(window, cx);
                    }
                    Err(error) => {
                        eprintln!("[shotori] pin failed: {error:#}");
                        crate::notify::send(
                            crate::i18n::t!("notify.pin.failed.title").as_ref(),
                            crate::i18n::t!("notify.pin.failed.body").as_ref(),
                        );
                    }
                }
            }) {
                eprintln!("[shotori] pin output closed: {err}");
            }
        })
        .detach();
    }

    /// Ctrl+O / toolbar [OCR]. With cached models this runs immediately; on
    /// the very first use it opens the setup dialog (confirm → progress →
    /// cancel) instead — [`crate::ui::ocr_setup`].
    pub(super) fn ocr_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_crop(false, window, cx, Self::ocr_crop);
    }

    fn ocr_crop(&mut self, crop: RasterSelection, window: &mut Window, cx: &mut Context<Self>) {
        let (w, h, rgba) = (crop.width, crop.height, crop.rgba);
        let snapshot = crate::ui::ocr_setup::Snapshot { w, h, rgba };

        self.session.update(cx, |s, cx| {
            s.set_blocked(true);
            cx.notify();
        });
        if crate::ocr::models_missing() {
            self.ocr_setup = Some(Box::new(crate::ui::ocr_setup::OcrSetup::new(snapshot)));
            self.setup_focus.focus_confirm(window, cx);
            cx.notify();
        } else {
            exit_into_background_ocr(snapshot, &self.capture, window, cx);
        }
    }

    /// Ctrl+Q / toolbar [QR]: scan the raw captured selection for QR codes,
    /// copy decoded payload(s) to the clipboard, and notify. Every failure
    /// outcome tears the overlay down too — behind the frozen mask a failed
    /// scan leaves nothing to do, so lingering reads as a hang (issue #54).
    pub(super) fn qr_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.with_crop(false, window, cx, Self::qr_crop);
    }

    fn qr_crop(&mut self, crop: RasterSelection, _: &mut Window, cx: &mut Context<Self>) {
        let (w, h, rgba) = (crop.width, crop.height, crop.rgba);
        self.session.update(cx, |s, cx| {
            s.edit_annotations(|a| a.finish_polyline());
            s.set_blocked(true);
            cx.notify();
        });
        let name = self.capture.output_name.clone();
        let entity = cx.entity();
        cx.spawn(async move |_, cx| {
            scan_qr_to_clipboard(w, h, rgba, name, entity, cx).await;
        })
        .detach();
    }

    /// Setup dialog [Download]/[Retry]: switch to Downloading, spawn the
    /// download thread and start the poll loop that drives the progress bar
    /// and the completion transition. The loop holds an Arc clone of the
    /// progress and the entity handle — no shared state mutation races with
    /// the UI thread.
    pub(super) fn ocr_setup_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Retry after a failure needs a fresh progress arc — through
        // for_selected_set, NOT Default: Default carries file_count = 0
        // (its doc says it serves lock holders that never render), and
        // this arc DOES render — a Default here showed "(2/0)" in the
        // file counter.
        let fresh = std::sync::Arc::new(crate::ocr::DownloadProgress::for_selected_set());
        if let Some(setup) = self.ocr_setup.as_mut() {
            if !matches!(setup.stage, crate::ui::ocr_setup::Stage::Confirm)
                && !matches!(setup.stage, crate::ui::ocr_setup::Stage::Failed(_))
            {
                return; // already downloading
            }
            setup.progress = fresh;
            setup.stage = crate::ui::ocr_setup::Stage::Downloading;
        } else {
            return; // nothing to confirm (no dialog open)
        }
        let Some(setup) = self.ocr_setup.as_ref() else {
            return;
        };
        let progress = setup.progress.clone();
        self.setup_focus.focus_cancel(window, cx);
        crate::ocr::spawn_download(progress.clone());
        cx.notify();

        let entity = cx.entity();
        let window_handle = window.window_handle();

        cx.spawn(async move |_, cx| {
            let mut last = (0u64, 0u64, 0u8);
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(80))
                    .await;
                if !entity.update(cx, |this, _| {
                    this.ocr_setup
                        .as_ref()
                        .is_some_and(|s| s.owns_download(&progress))
                }) {
                    return; // cancelled, closed, or replaced by a newer attempt
                }
                if !progress.is_running() {
                    break;
                }
                let readout = (
                    progress.bytes.load(std::sync::atomic::Ordering::Relaxed),
                    progress.total.load(std::sync::atomic::Ordering::Relaxed),
                    progress.file_idx.load(std::sync::atomic::Ordering::Relaxed),
                );
                if readout != last {
                    last = readout;
                    // re-render: the card reads the atomics at draw time
                    entity.update(cx, |_, cx| cx.notify());
                }
            }
            if progress.finished_ok() {
                println!("[shotori] model download complete");
                // hand the frozen snapshot over to OCR
                let snap = entity.update(cx, |this, _| {
                    if this
                        .ocr_setup
                        .as_ref()
                        .is_some_and(|s| s.owns_download(&progress))
                    {
                        this.ocr_setup
                            .take()
                            .map(|s| (s.snapshot, this.capture.clone()))
                    } else {
                        None
                    }
                });
                if let Some((snapshot, capture)) = snap {
                    // Not inside this window's action handler, so the
                    // handle update works here (the no-op trap only hits
                    // action handlers)
                    let _ = window_handle.update(cx, |_, window, cx| {
                        exit_into_background_ocr(snapshot, &capture, window, cx);
                    });
                }
            } else {
                let err = progress.error();
                let _ = window_handle.update(cx, |_, window, cx| {
                    entity.update(cx, |this, cx| {
                        if let Some(setup) = this.ocr_setup.as_mut()
                            && setup.owns_download(&progress)
                        {
                            setup.stage = crate::ui::ocr_setup::Stage::Failed(err);
                            this.setup_focus.focus_confirm(window, cx);
                            cx.notify();
                        }
                    });
                });
            }
        })
        .detach();
    }

    /// Setup dialog [Cancel]/[Close] and Esc: abort the download, clean up,
    /// back to plain selection mode.
    pub(super) fn ocr_setup_cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.ocr_setup.take() else {
            return;
        };
        setup
            .progress
            .cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
        self.session.update(cx, |s, cx| {
            s.set_blocked(false);
            cx.notify();
        });
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    /// Toolbar button or shortcut for a user-defined custom action.
    ///
    /// When `action.close_overlay` is true (default), mirrors the OCR exit:
    /// unmaps overlays immediately, shows a non-interactive top-center OSD pill
    /// while the command runs on the background executor, delivers the output
    /// (clipboard / notification / floating Pin), and quits after the Wayland
    /// flush beat. When `false`, runs in the background while keeping the
    /// overlay open for further edits or exports.
    pub(super) fn run_custom_action(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.session.read(cx).blocked() {
            return;
        }
        let Some(action) = crate::model::settings::current().custom_action(id).cloned() else {
            eprintln!("[shotori] custom action {id:?} is not defined");
            return;
        };
        self.session.update(cx, |s, cx| {
            s.edit_annotations(|a| a.finish_polyline());
            cx.notify();
        });
        let (bounds_logical, cropped, annotated) = {
            let session = self.session.read(cx);
            let Some(bounds) = session.selection().bounds() else {
                println!("[shotori] empty selection, ignoring custom action {id:?}");
                return;
            };
            match action.source {
                crate::model::settings::CustomActionSource::Annotated => {
                    (bounds, session.crop(&self.capture.output_name), true)
                }
                crate::model::settings::CustomActionSource::Raw => (
                    bounds,
                    session.crop_original(&self.capture.output_name),
                    false,
                ),
            }
        };
        let Some((width, height, rgba)) = cropped else {
            println!("[shotori] empty selection, ignoring custom action {id:?}");
            return;
        };
        let payload = crate::custom_action::ActionPayload {
            width,
            height,
            rgba,
            bounds_logical,
            output_name: self.capture.output_name.clone(),
            annotated,
        };

        if action.close_overlay {
            cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
            let label = crate::i18n::t!("osd.custom_action_running", name = action.name.as_str())
                .into_owned();
            let osd = crate::platform::display::display_for_capture(&self.capture, cx)
                .and_then(|did| crate::ui::ocr_osd::open_with_label(Some(did), label, cx));
            crate::save_dialog::close_overlays(window, cx);

            let work = cx
                .background_executor()
                .spawn(async move { crate::custom_action::execute(&action, payload) });
            cx.spawn(async move |_, cx| {
                let outcome = work.await;
                match outcome {
                    crate::custom_action::ActionOutcome::PinImage {
                        width,
                        height,
                        rgba,
                    } => {
                        let spec =
                            crate::ui::pin::PinSpec::new(width, height, rgba, bounds_logical);
                        let prepared = cx
                            .background_executor()
                            .spawn(async move { crate::ui::pin::prepare(spec) })
                            .await;
                        cx.update(|cx| {
                            if let Some(osd) = osd {
                                let _ = osd.update(cx, |_, window, _| window.remove_window());
                            }
                            match prepared.and_then(|p| crate::ui::pin::open(p, cx)) {
                                Ok(()) => {
                                    cx.set_quit_mode(gpui_kit::QuitMode::LastWindowClosed);
                                }
                                Err(error) => {
                                    eprintln!("[shotori] custom action pin failed: {error:#}");
                                    crate::notify::send(
                                        crate::i18n::t!("notify.pin.failed.title").as_ref(),
                                        crate::i18n::t!("notify.pin.failed.body").as_ref(),
                                    );
                                    quit_after_osd_flush(cx);
                                }
                            }
                        });
                    }
                    crate::custom_action::ActionOutcome::Failed { title, reason } => {
                        crate::notify::send(&title, &reason);
                        cx.update(|cx| {
                            if let Some(osd) = osd {
                                let _ = osd.update(cx, |_, window, _| window.remove_window());
                            }
                            quit_after_osd_flush(cx);
                        });
                    }
                    crate::custom_action::ActionOutcome::Done => {
                        cx.update(|cx| {
                            if let Some(osd) = osd {
                                let _ = osd.update(cx, |_, window, _| window.remove_window());
                            }
                            quit_after_osd_flush(cx);
                        });
                    }
                }
            })
            .detach();
        } else {
            let work = cx
                .background_executor()
                .spawn(async move { crate::custom_action::execute(&action, payload) });
            cx.spawn_in(window, async move |this, cx| match work.await {
                crate::custom_action::ActionOutcome::PinImage {
                    width,
                    height,
                    rgba,
                } => {
                    let spec = crate::ui::pin::PinSpec::new(width, height, rgba, bounds_logical);
                    let prepared = cx
                        .background_executor()
                        .spawn(async move { crate::ui::pin::prepare(spec) })
                        .await;
                    let _ = this.update_in(cx, |_, window, cx| {
                        match prepared.and_then(|p| crate::ui::pin::open(p, cx)) {
                            Ok(()) => crate::save_dialog::close_overlays(window, cx),
                            Err(error) => {
                                eprintln!("[shotori] custom action pin failed: {error:#}");
                                crate::notify::send(
                                    crate::i18n::t!("notify.pin.failed.title").as_ref(),
                                    crate::i18n::t!("notify.pin.failed.body").as_ref(),
                                );
                            }
                        }
                    });
                }
                crate::custom_action::ActionOutcome::Failed { title, reason } => {
                    crate::notify::send(&title, &reason);
                }
                crate::custom_action::ActionOutcome::Done => {}
            })
            .detach();
        }
    }
}

fn quit_after_osd_flush(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(150))
            .await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}

/// Enter/Ctrl+C exit path: PNG-encode (fast tier) + clipboard handoff run
/// on the background executor so the frozen overlay never blocks on
/// compression. The daemon spawn (Linux) is blocking I/O
/// and rides the same background task.
async fn copy_to_clipboard(
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    name: String,
    entity: gpui_kit::Entity<Overlay>,
    cx: &mut gpui_kit::AsyncApp,
) {
    let result = cx
        .background_executor()
        .spawn(async move {
            let png = crate::model::export::encode_clipboard_png(w, h, &rgba)?;
            crate::clipboard::copy_image(w, h, &rgba, &png)?;
            if crate::model::settings::current().export().save_on_copy
                && let Err(e) = crate::model::export::save_to_default_dir(w, h, &rgba)
            {
                eprintln!("[shotori] save_on_copy failed: {e:#}");
            }
            Ok::<Vec<u8>, anyhow::Error>(png)
        })
        .await;
    match result {
        Ok(png) => {
            println!("[shotori] copied {w}x{h} (from {name}) to clipboard");
            // The thumbnail renders inside the detached notify child —
            // the parent does no pixel work (see notify::copied)
            crate::notify::copied(&png);
            if !crate::model::settings::current()
                .capture()
                .keep_open_after_copy
            {
                cx.update(|cx| cx.quit());
            }
        }
        Err(e) => {
            // Stay in the overlay on failure: the user can still Ctrl+S
            eprintln!("[shotori] copy failed: {e:#}");
            entity.update(cx, |_, cx| cx.notify());
            crate::notify::send(
                crate::i18n::t!("notify.copy.failed.title").as_ref(),
                crate::i18n::t!("notify.copy.failed.body").as_ref(),
            );
        }
    }
}

enum QrScanOutcome {
    Empty,
    Copied {
        count: usize,
        text: String,
        preview: String,
    },
    CopyFailed(anyhow::Error),
    ScanFailed(anyhow::Error),
}

async fn scan_qr_to_clipboard(
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    name: String,
    entity: gpui_kit::Entity<Overlay>,
    cx: &mut gpui_kit::AsyncApp,
) {
    let outcome = cx
        .background_executor()
        .spawn(async move {
            let payloads = match crate::qr::scan_qr(&rgba, w, h) {
                Ok(p) => p,
                Err(e) => return QrScanOutcome::ScanFailed(e),
            };
            if payloads.is_empty() {
                return QrScanOutcome::Empty;
            }
            let count = payloads.len();
            let text = crate::qr::join_payloads(&payloads);
            if let Err(e) = crate::clipboard::copy_text(text.clone()) {
                return QrScanOutcome::CopyFailed(e);
            }
            let preview = crate::notify::preview_snippet(&text);
            QrScanOutcome::Copied {
                count,
                text,
                preview,
            }
        })
        .await;

    entity.update(cx, |this, cx| {
        this.session.update(cx, |s, cx| {
            s.set_blocked(false);
            cx.notify();
        });
    });

    // Every failure quits as well: behind the frozen overlay a failed
    // scan leaves nothing worth staying for (no Ctrl+S fallback like a
    // copy failure has), so a lingering mask only reads as a hang
    // (issue #54). Success quits too unless keep_open_after_copy opts
    // into keeping the session.
    match outcome {
        QrScanOutcome::Empty => {
            println!("[shotori] QR scan {w}x{h} (from {name}): no QR code found");
            crate::notify::send(
                crate::i18n::t!("notify.qr.empty.title").as_ref(),
                crate::i18n::t!("notify.qr.empty.body").as_ref(),
            );
            cx.update(|cx| cx.quit());
        }
        QrScanOutcome::Copied {
            count,
            text,
            preview,
        } => {
            println!(
                "[shotori] QR scanned {w}x{h} (from {name}) → {count} code(s) → clipboard (preview: {preview})"
            );
            crate::notify::qr_copied(&text, &preview);
            if !crate::model::settings::current()
                .capture()
                .keep_open_after_copy
            {
                cx.update(|cx| cx.quit());
            }
        }
        QrScanOutcome::CopyFailed(e) => {
            eprintln!("[shotori] QR copy failed: {e:#}");
            crate::notify::send(
                crate::i18n::t!("notify.qr.copy_failed.title").as_ref(),
                crate::i18n::t!("notify.qr.copy_failed.body").as_ref(),
            );
            cx.update(|cx| cx.quit());
        }
        QrScanOutcome::ScanFailed(e) => {
            eprintln!("[shotori] QR scan failed: {e:#}");
            let reason = crate::notify::short_error_reason(&e);
            crate::notify::send(
                crate::i18n::t!("notify.qr.failed.title").as_ref(),
                crate::i18n::t!("notify.qr.failed.body", reason = reason).as_ref(),
            );
            cx.update(|cx| cx.quit());
        }
    }
}

/// The OCR exit: the desktop comes back the moment the overlays unmap and
/// the inference runs on the background executor while a tiny
/// non-interactive OSD chip (top-center of the triggering output, see
/// [`crate::ui::ocr_osd`]) is the only in-flight feedback — no frozen
/// screen, no stolen keyboard. On completion the text is delivered
/// (clipboard + notification) and the process quits. `window` is the
/// triggering overlay's window: the current window must remove itself
/// through its own reference (see save_dialog's teardown notes). Shared by
/// the Ctrl+O fast path and the post-download handover.
fn exit_into_background_ocr(
    snapshot: crate::ui::ocr_setup::Snapshot,
    capture: &Capture,
    window: &mut Window,
    cx: &mut App,
) {
    let crate::ui::ocr_setup::Snapshot { w, h, rgba } = snapshot;
    // Explicit quit BEFORE anything closes: between the overlays unmapping
    // and the completion callback the app is down to zero windows, and the
    // default auto-quit would kill the in-flight inference with them
    cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
    // Pin the chip to the triggering output (position-matched — see
    // display_for_capture for why Window::display is not usable here)
    let osd = crate::platform::display::display_for_capture(capture, cx)
        .and_then(|did| crate::ui::ocr_osd::open(Some(did), cx));
    crate::save_dialog::close_overlays(window, cx);

    let work = cx.background_executor().spawn(async move {
        let result = crate::ocr::run_ocr(&rgba, w, h);
        crate::ocr::deliver_text(w, h, result);
    });
    cx.spawn(async move |cx| {
        work.await;
        cx.update(|cx| {
            if let Some(osd) = osd {
                let _ = osd.update(cx, |_, window, _| window.remove_window());
            }
            // The usual flush lag (quit_after_close's measured details):
            // the compositor learns of the OSD's destroy only when the
            // loop pumps, so quit waits a beat
            cx.spawn(async move |cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                cx.update(|cx| cx.quit());
            })
            .detach();
        });
    })
    .detach();
}
