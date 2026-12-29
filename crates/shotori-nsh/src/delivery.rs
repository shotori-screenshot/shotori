//! Editor commands and asynchronous clipboard delivery.
use super::*;
use model::screenshot_history::ScreenshotHistoryStore;
use notification::CopyHistory;

impl Session {
    pub(super) fn act(&mut self, id: &str) -> Result<bool> {
        if !self.command_allowed(id) {
            return Ok(false);
        }
        let editor = &mut self.editor;
        let idle_screen = self
            .screen_focus
            .filter(|_| {
                id == "select_screen"
                    && matches!(editor.selection(), model::selection::Selection::Idle)
            })
            .and_then(|i| self.outputs.get(i));
        let output = idle_screen
            .or_else(|| self.outputs.iter().find(|o| editor.active_on(&o.name)))
            .unwrap_or(&self.outputs[0])
            .name
            .clone();
        match id {
            "cancel" => return Ok(true),
            "settings" => {
                launcher::launch_detached("settings");
                return Ok(true);
            }
            "select_screen" => {
                editor.cycle_select_all(&output);
            }
            "undo" => editor.undo(),
            "redo" => editor.redo(),
            "clear" => editor.clear_annotations(),
            "delete" => editor.delete_selected_annotations(),
            "larger" | "smaller" => editor.edit_annotation_settings(|a| {
                a.step_size(id == "larger");
            }),
            x if x.starts_with("color:") => {
                let ix = x[6..].parse::<usize>()?;
                if ix < editor.annotations().palette().len() {
                    editor.edit_annotation_settings(|a| a.set_color(ix));
                }
            }
            x if x.starts_with("expand_") || x.starts_with("shrink_") => {
                let n = if x.starts_with("expand_") { 1 } else { -1 };
                let (l, t, r, b) = match &x[7..] {
                    "left" => (-n, 0, 0, 0),
                    "right" => (0, 0, n, 0),
                    "top" => (0, -n, 0, 0),
                    _ => (0, 0, 0, n),
                };
                editor.step_selection_edges(l, r, t, b);
            }
            _ if !editor.selection().is_selected() => return Ok(false),
            #[cfg(target_os = "linux")]
            "collage" | "copy" | "save" | "pin"
                if id == "collage" || editor.collage_count().is_some() =>
            {
                // A draft redaction may still be moving under the pointer.
                // Wait for release before materializing this round's pixels.
                if self.pressed.is_some() || editor.blocked() {
                    return Ok(false);
                }
                let finish = match id {
                    "copy" => Some(collage::Finish::Copy),
                    "save" => Some(collage::Finish::Save),
                    "pin" => Some(collage::Finish::Pin),
                    _ => None,
                };
                if editor.annotations().is_drawing_polyline() {
                    editor.edit_annotations(|a| {
                        a.finish_polyline();
                    });
                }
                let crop = editor
                    .crop_for_pin(&output)
                    .context("could not crop collage selection")?;
                self.exit.replace(Some(Exit::Collage {
                    output,
                    crop,
                    finish,
                }));
                return Ok(true);
            }
            "scroll" => {
                if self.controls.image_only {
                    return Ok(false);
                }
                let Some(rect) = editor.scroll_region(&output) else {
                    return Ok(false);
                };
                let config = settings::current();
                self.exit
                    .replace(Some(Exit::Scroll(scroll_capture::ScrollSpec {
                        output,
                        rect: Arc::new(std::sync::Mutex::new(rect)),
                        axis: config.scroll().default_axis.to_axis(),
                        preview: model::scroll_sheet::PreviewGeometry::new(),
                        effects: scroll_capture::ScrollEffectsConfig::from_settings(
                            config.scroll(),
                        ),
                    })));
                return Ok(true);
            }
            "record" => {
                if self.controls.image_only {
                    return Ok(false);
                }
                let Some(rect) = editor.scroll_region(&output) else {
                    return Ok(false);
                };
                if rect.width < platform::record::RecordRegion::MIN_DIM
                    || rect.height < platform::record::RecordRegion::MIN_DIM
                {
                    return Ok(false);
                }
                let config = settings::current();
                let rec = config.record();
                let max_duration = (rec.max_duration_secs > 0)
                    .then(|| std::time::Duration::from_secs(u64::from(rec.max_duration_secs)));
                self.exit.replace(Some(Exit::Record(RecordLaunchSpec {
                    output,
                    region: platform::record::RecordRegion {
                        x: rect.x,
                        y: rect.y,
                        width: rect.width,
                        height: rect.height,
                    },
                    fps: rec.fps,
                    show_cursor: rec.show_cursor,
                    draggable: rec.draggable,
                    max_duration,
                    outputs: self.outputs.iter().map(|o| o.geometry.clone()).collect(),
                })));
                return Ok(true);
            }
            _ if matches!(id, "copy" | "save" | "ocr" | "qr" | "pin")
                || id.starts_with("custom:") =>
            {
                let cfg = settings::current();
                let custom = id
                    .strip_prefix("custom:")
                    .and_then(|id| cfg.custom_action(id));
                if custom.is_some() {
                    editor.edit_annotations(|a| {
                        a.finish_polyline();
                    });
                }
                let raw = matches!(id, "ocr" | "qr")
                    || custom.is_some_and(|a| a.source == settings::CustomActionSource::Raw);
                let crop = if editor.is_image_editor() {
                    let Some(crop) = editor.export_image_selection(!raw, true) else {
                        return Ok(false);
                    };
                    crop
                } else {
                    if raw {
                        editor.original_selection(&output)
                    } else {
                        editor.crop_for_pin(&output)
                    }
                    .context("could not crop selection")?
                };
                if let Some(action) = custom.filter(|a| !a.close_overlay) {
                    let action = action.clone();
                    let bounds = crop.bounds;
                    let payload = custom_action::ActionPayload {
                        width: crop.width,
                        height: crop.height,
                        rgba: crop.rgba,
                        bounds_logical: bounds,
                        output_name: output,
                        annotated: !raw,
                    };
                    let tx = self.dispatch.clone();
                    std::thread::Builder::new()
                        .name("capture-action".into())
                        .spawn(move || {
                            use custom_action::ActionOutcome;
                            match custom_action::execute(&action, payload) {
                                ActionOutcome::Done => {}
                                ActionOutcome::Failed { title, reason } => {
                                    notification::send(&title, &reason)
                                }
                                ActionOutcome::PinImage {
                                    width,
                                    height,
                                    rgba,
                                } => {
                                    if tx
                                        .try_send(bar::Action::Pin(
                                            bounds,
                                            width,
                                            height,
                                            Arc::new(rgba),
                                        ))
                                        .is_err()
                                    {
                                        eprintln!(
                                            "[shotori] editor closed before action pin completed"
                                        );
                                    }
                                }
                            }
                        })?;
                    return Ok(false);
                }
                if id == "copy" {
                    let record = editor.should_record_copy_history();
                    self.queue_copy(crop, record);
                    return Ok(false);
                }
                if id == "save" && save_dialog::auto_save() {
                    return Ok(save_dialog::save_direct_and_notify(
                        crop.width,
                        crop.height,
                        &crop.rgba,
                    ) && !settings::current().capture().keep_open_after_save);
                }
                self.exit.replace(Some(Exit::Image {
                    action: id.into(),
                    output,
                    crop,
                    annotated: !raw
                        && (custom.is_some() || !editor.annotations().committed().is_empty()),
                }));
                return Ok(true);
            }
            _ => {
                if let Some(kind) = bar::kind(id) {
                    editor.toggle_annotation_tool(kind);
                }
            }
        }
        self.paint()?;
        Ok(false)
    }
}

type Job = Box<dyn FnOnce() + Send>;
struct Worker {
    sender: std::sync::mpsc::SyncSender<Job>,
    handle: std::thread::JoinHandle<()>,
}

/// A single worker preserves clipboard order. Bound the backlog because a
/// queued crop owns all of its pixels, potentially across several displays.
#[derive(Clone, Default)]
pub(super) struct Copies(Rc<RefCell<Option<Worker>>>);

impl Copies {
    fn submit(&self, work: impl FnOnce() + Send + 'static) -> Result<()> {
        let mut slot = self.0.borrow_mut();
        if slot.is_none() {
            let (sender, jobs) = std::sync::mpsc::sync_channel::<Job>(2);
            let handle = std::thread::Builder::new()
                .name("shotori-copy".into())
                .spawn(move || {
                    for job in jobs {
                        job();
                    }
                })?;
            *slot = Some(Worker { sender, handle });
        }
        slot.as_ref()
            .context("copy worker unavailable")?
            .sender
            .try_send(Box::new(work))
            .map_err(|error| anyhow::anyhow!("copy queue: {error}"))
    }

    pub(super) fn finish(&self) -> Result<()> {
        if let Some(Worker { sender, handle }) = self.0.borrow_mut().take() {
            drop(sender);
            handle
                .join()
                .map_err(|_| anyhow::anyhow!("copy worker stopped unexpectedly"))?;
        }
        Ok(())
    }
}

impl Session {
    fn queue_copy(&self, crop: RasterSelection, record: bool) {
        let tx = self.dispatch.clone();
        #[cfg(windows)]
        let wake = windows::action_waker();
        if let Err(err) = self.copies.submit(move || {
            let result = deliver_copy(crop.width, crop.height, &crop.rgba, record, || {
                // Closing the editor does not cancel accepted copies.
                if let Err(error) = tx.try_send(bar::Action::CopyReady) {
                    eprintln!("shotori: copy completed after editor closed: {error}");
                } else {
                    #[cfg(windows)]
                    wake();
                }
            });
            if let Err(error) = result {
                copy_failed(&error);
            }
        }) {
            copy_failed(&err);
        }
    }
}

pub(super) fn copy_failed(error: &anyhow::Error) {
    eprintln!("[shotori] copy: {error:#}");
    notification::send(
        &i18n::t!("notify.copy.failed.title"),
        &i18n::t!("notify.copy.failed.body"),
    );
}

pub fn copy(w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    deliver_copy(w, h, rgba, false, || {})
}

pub fn copy_interactive(w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    deliver_copy(w, h, rgba, true, || {})
}

fn record_copy(w: u32, h: u32, png: &[u8], max_entries: u16) -> CopyHistory {
    if max_entries == 0 {
        return CopyHistory::Normal;
    }
    if !ScreenshotHistoryStore::supports_dimensions(w, h)
        || png.len() as u64 > fs::MAX_HISTORY_BYTES
    {
        return CopyHistory::TooLarge;
    }
    match ScreenshotHistoryStore::default_store()
        .and_then(|store| store.record_png(w, h, png, max_entries))
    {
        Ok(_) => CopyHistory::Normal,
        Err(error) => {
            eprintln!("[shotori] screenshot history: {error:#}");
            CopyHistory::Failed
        }
    }
}

// Return the same encoded bytes to history and notifications. Only the
// clipboard acknowledgement can close the window, never a failed attempt.
fn offer_png(
    w: u32,
    h: u32,
    rgba: &[u8],
    offer: impl FnOnce(&[u8]) -> Result<()>,
    ready: impl FnOnce(),
) -> Result<Vec<u8>> {
    let png = model::export::encode_clipboard_png(w, h, rgba)?;
    offer(&png)?;
    ready();
    Ok(png)
}

fn deliver_copy(w: u32, h: u32, rgba: &[u8], record: bool, ready: impl FnOnce()) -> Result<()> {
    let png = offer_png(
        w,
        h,
        rgba,
        |png| clipboard::copy_image(w, h, rgba, png),
        ready,
    )?;
    let cfg = settings::current();
    let history = cfg.history();
    let limit = if record && history.enabled {
        history.max_entries
    } else {
        0
    };
    let outcome = record_copy(w, h, &png, limit);
    if cfg.export().save_on_copy
        && let Err(error) = model::export::save_to_default_dir(w, h, rgba)
    {
        eprintln!("[shotori] save_on_copy: {error:#}");
    }
    notification::copied_with_history(&png, outcome);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::File, sync::mpsc, time::Duration};

    #[test]
    fn copy_ready_precedes_history_lock_and_close_drains_in_order() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().to_owned();
        let lock = File::create_new(path.join(".history.lock"))?;
        lock.lock()?;
        let copies = Copies::default();
        let (tx, rx) = mpsc::channel();
        let (result, results) = mpsc::channel();
        for n in 1..=2 {
            let (tx, result, path) = (tx.clone(), result.clone(), path.clone());
            copies.submit(move || {
                let png =
                    offer_png(1, 1, &[n, 2, 3, 255], |_| Ok(()), || tx.send(n).unwrap()).unwrap();
                let store = ScreenshotHistoryStore::at(path);
                result.send(store.record_png(1, 1, &png, 3)).unwrap();
            })?;
        }
        assert_eq!(rx.recv_timeout(Duration::from_secs(5))?, 1);
        assert!(results.try_recv().is_err());
        lock.unlock()?;
        copies.finish()?;
        assert_eq!(rx.try_recv()?, 2);
        for _ in 0..2 {
            assert!(results.try_recv()??.is_some());
        }
        Ok(())
    }

    #[test]
    fn failed_clipboard_does_not_close_or_record_and_retry_can_succeed() -> Result<()> {
        let (mut s, _screens) = crate::tests::selected_session()?;
        let ready = || s.dispatch.try_send(bar::Action::CopyReady).unwrap();
        assert!(offer_png(1, 1, &[0; 4], |_| anyhow::bail!("rejected"), ready).is_err());
        assert!(s.inbox.is_empty());
        assert!(s.editor.selection().is_selected());
        offer_png(1, 1, &[0; 4], |_| Ok(()), ready)?;
        let action = s.inbox.try_recv()?;
        assert_eq!(
            s.execute(action)?,
            !settings::current().capture().keep_open_after_copy
        );
        Ok(())
    }

    #[test]
    fn oversized_copies_skip_history_without_raising_decode_limits() {
        for (w, h) in [
            (200, 90_000),
            (90_000, 200),
            (20_000, 20_000),
            (0, 1),
            (u32::MAX, u32::MAX),
        ] {
            assert_eq!(record_copy(w, h, &[], 1), CopyHistory::TooLarge);
            assert_eq!(record_copy(w, h, &[], 0), CopyHistory::Normal);
        }
        assert!(ScreenshotHistoryStore::supports_dimensions(80_000, 1));
        assert!(ScreenshotHistoryStore::supports_dimensions(16_384, 8192));
        assert!(!ScreenshotHistoryStore::supports_dimensions(16_384, 8193));
    }
}
