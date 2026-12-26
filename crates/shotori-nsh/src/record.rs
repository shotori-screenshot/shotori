//! Floating recording overlay controller: external drag grip,
//! compact non-focus-stealing HUD bar, single-instance IPC, and save handoff.

#[cfg(target_os = "linux")]
use super::linux as host;
#[cfg(target_os = "macos")]
use super::macos as host;
#[cfg(windows)]
use super::windows as host;
use super::*;
use platform::record::RecordRegion;
use save_dialog::{RecordingFormat, VideoDestination};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ::record::{CropUpdate, RecordControls, RecordEvent, RecordPhase, RecordSpec};
use model::placement::record_deck;
use model::session::ScrollRect;
use platform::ipc::{Listener, Stream};
use std::time::Instant;

/// Request returned by the frozen editor when the user chooses the `record` exit.
#[derive(Clone, Debug)]
pub struct RecordLaunchSpec {
    pub output: String,
    pub region: RecordRegion,
    pub fps: u32,
    pub show_cursor: bool,
    pub draggable: bool,
    pub max_duration: Option<Duration>,
    /// Pre-captured display geometries so starting the recording HUD skips a
    /// redundant Wayland `probe_outputs()` roundtrip.
    pub outputs: Vec<platform::capture::DisplayGeometry>,
}

pub(super) fn format_label(format: RecordingFormat) -> String {
    match format {
        RecordingFormat::Mp4 => i18n::t!("record.hud.mp4"),
        RecordingFormat::Gif => i18n::t!("record.hud.gif"),
    }
    .into_owned()
}

pub(super) struct RecordHud {
    pub output: String,
    pub rect: (i32, i32, i32, i32),
    pub root: nsh_core::element::Root,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FinishAction {
    Save,
    Copy,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Export {
    action: FinishAction,
    format: RecordingFormat,
}

impl Export {
    // Duration limits and IPC stop use the same choice as the Save button.
    fn save(format: RecordingFormat) -> Self {
        Self {
            action: FinishAction::Save,
            format,
        }
    }

    fn label(self) -> String {
        match (self.action, self.format) {
            (FinishAction::Save, RecordingFormat::Mp4) => i18n::t!("record.hud.saving"),
            (FinishAction::Save, RecordingFormat::Gif) => i18n::t!("record.hud.exporting_gif"),
            (FinishAction::Copy, RecordingFormat::Gif) => i18n::t!("record.hud.copying_gif"),
            (FinishAction::Copy, RecordingFormat::Mp4) => i18n::t!("record.hud.copying"),
        }
        .into_owned()
    }

    // A palette pass and an encoding pass have no known byte total.
    fn initial_progress(self) -> Option<f32> {
        (self.format == RecordingFormat::Mp4).then_some(0.)
    }
}

// Progress may skip frames. The worker's return value is the only delivery
// result, even if the host closes its progress window early.
struct ExportWorker {
    progress: async_channel::Receiver<f32>,
    handle: std::thread::JoinHandle<Result<PathBuf>>,
}

fn join_export(handle: std::thread::JoinHandle<Result<PathBuf>>) -> Result<PathBuf> {
    handle
        .join()
        .map_err(|_| anyhow::anyhow!("recording export worker panicked"))?
}

fn fraction(done: u64, total: u64) -> f32 {
    if total > 0 {
        (done as f32 / total as f32).clamp(0., 1.)
    } else {
        1.
    }
}

struct Drag {
    start: ScrollRect,
    target: ScrollRect,
    released: bool,
}

pub(super) struct Controller {
    pub output: String,
    pub rect: ScrollRect,
    pub screen: (i32, i32),
    #[cfg(target_os = "linux")]
    pub laser: host::record_frame::Laser,
    #[cfg(target_os = "linux")]
    reveal: u32,
    #[cfg(target_os = "linux")]
    pub format_menu_open: bool,
    pub local_hud: bool,
    pub moves: Option<async_channel::Sender<CropUpdate>>,
    drag: Option<Drag>,
    pub paused: bool,
    phase_pending: bool,
    pub finalizing: bool,
    destination: Export,
    updates: async_channel::Sender<canvas::RecordHudUpdate>,
    buttons: async_channel::Receiver<canvas::RecordHudCmd>,
    controls: RecordControls,
    events: async_channel::Receiver<RecordEvent>,
    listener: Option<Box<dyn Listener>>,
    /// Kept open until finalization and direct save/copy finish (or the save
    /// picker is about to open) so `--stop` / `--toggle` wait without blocking
    /// on user dialog interaction.
    stop_peers: Vec<Box<dyn Stream>>,
    export: Option<Result<ExportWorker>>,
    export_progress: Option<f32>,
    last_hud_push: Instant,
    elapsed: Duration,
    result: Option<RecordEvent>,
}

pub(super) fn phase_ink(paused: bool) -> u32 {
    if paused { 0xf5a623ff } else { 0xe5484dff }
}

impl Controller {
    pub fn local_deck(&self) -> Option<ScrollRect> {
        if self.local_hud {
            record_deck(self.rect, self.screen.0, self.screen.1)
        } else {
            None
        }
    }

    pub fn grip(&self) -> Option<Bounds<Pixels>> {
        if self.finalizing || self.moves.is_none() {
            return None;
        }
        model::placement::record_grab_chip(self.rect, self.screen, self.local_deck())
    }

    pub fn border_color(&self) -> u32 {
        (phase_ink(self.paused) & !255) | 242
    }

    // Ignore a second toggle until the worker acknowledges the first.
    fn toggle_pause(&mut self) {
        if self.paused {
            self.controls.resume();
        } else {
            self.controls.pause();
        }
        self.phase_pending = true;
    }

    fn drag_begin(&mut self) {
        if self.moves.is_none() || self.finalizing || self.phase_pending || self.drag.is_some() {
            return;
        }
        self.drag = Some(Drag {
            start: self.rect,
            target: self.rect,
            released: false,
        });
    }

    pub fn drag_motion(&mut self, delta: (f64, f64), released: bool) -> bool {
        // A grip click alone should not interrupt the video.
        if !released && self.drag.is_none() && delta.0.abs().max(delta.1.abs()) >= 2. {
            self.drag_begin();
        }
        if let Some(drag) = &mut self.drag
            && !drag.released
        {
            drag.target = model::placement::move_record_frame(
                drag.start,
                self.screen,
                (delta.0.round() as i32, delta.1.round() as i32),
                self.local_hud,
            );
            drag.released = released;
        }
        self.drag.is_some()
    }

    // The native UI advances the outline independently of the recording worker.
    pub fn advance_drag(&mut self) -> bool {
        let Some(drag) = &self.drag else { return false };
        let changed = self.rect != drag.target && !self.finalizing;
        if changed {
            self.rect = drag.target;
        }
        if drag.released || self.finalizing {
            self.drag = None;
        }
        changed
    }

    pub fn publish_crop(&self, update: CropUpdate) {
        if let Some(tx) = &self.moves
            && let Err(err) = tx.force_send(update)
            && !tx.is_closed()
        {
            eprintln!("[shotori] recording origin: {err}");
        }
    }

    fn format_elapsed(d: Duration) -> String {
        let secs = d.as_secs();
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }

    // The one-slot channel may replace a reveal with the very next stats
    // update. Keep its generation in every snapshot until the next reveal.
    #[cfg(target_os = "linux")]
    pub fn reveal_hud(&mut self) {
        self.reveal = self.reveal.wrapping_add(1);
        self.push_hud();
    }

    #[cfg(target_os = "linux")]
    pub fn set_format_menu(&mut self, open: bool) {
        if !self.finalizing && self.format_menu_open != open {
            self.format_menu_open = open;
            self.push_hud();
        }
    }

    #[cfg(target_os = "linux")]
    pub fn format(&self) -> RecordingFormat {
        self.destination.format
    }

    pub fn select_format(&mut self, format: RecordingFormat) {
        if self.finalizing || self.destination.format == format {
            return;
        }
        self.destination.format = format;
        self.push_hud();
        if let Err(error) = format.remember() {
            eprintln!("[shotori] could not remember recording format: {error:#}");
        }
    }

    fn push_hud(&mut self) {
        let update = if self.finalizing {
            canvas::RecordHudUpdate::Progress {
                label: self.destination.label(),
                fraction: self.export_progress,
            }
        } else {
            canvas::RecordHudUpdate::Recording {
                elapsed: Self::format_elapsed(self.elapsed),
                paused: self.paused,
                format: self.destination.format,
                #[cfg(target_os = "linux")]
                menu_open: self.format_menu_open,
                #[cfg(target_os = "linux")]
                laser: self.laser.enabled(),
                #[cfg(target_os = "linux")]
                reveal: self.reveal,
            }
        };
        // Bounded(1) + force_send guarantees the latest state (including 100%)
        // replaces stale queued frames instead of dropping.
        if let Err(err) = self.updates.force_send(update)
            && !self.updates.is_closed()
        {
            eprintln!("[shotori] record HUD update: {err}");
        }
        self.last_hud_push = Instant::now();
    }

    fn enter_finalizing(&mut self, border_changed: &mut bool) {
        if !self.finalizing {
            self.finalizing = true;
            *border_changed = true;
            self.push_hud();
        }
    }

    fn spawn_export(&mut self, path: PathBuf) -> Result<ExportWorker> {
        let (tx, progress) = async_channel::bounded(1);
        self.export_progress = self.destination.initial_progress();
        self.push_hud();
        let Export { action, format } = self.destination;
        let handle = std::thread::Builder::new()
            .name("shotori-record-export".into())
            .spawn(move || {
                let emit = |done, total| {
                    if !tx.is_closed()
                        && let Err(error) = tx.force_send(fraction(done, total))
                    {
                        eprintln!("[shotori] record progress send: {error}");
                    }
                };
                match action {
                    FinishAction::Copy => save_dialog::copy_video_with_progress(path, format, emit)
                        .inspect(|staged| notification::video_copied(staged)),
                    FinishAction::Save => {
                        save_dialog::save_video_direct_with_progress(path, format, emit)
                    }
                }
            })?;
        Ok(ExportWorker { progress, handle })
    }

    /// Drain UI commands, IPC stop requests, recording worker events, and any
    /// in-flight background copy/save export. Returns `(finished, border_changed)`.
    pub fn tick(&mut self) -> (bool, bool) {
        use std::io::Read as _;

        let mut border_changed = false;

        if let Some(Ok(worker)) = &self.export {
            let done = worker.handle.is_finished();
            if let Ok(progress) = worker.progress.try_recv() {
                self.export_progress = Some(progress);
                self.push_hud();
            }
            return (done, border_changed);
        }

        while let Ok(cmd) = self.buttons.try_recv() {
            match cmd {
                #[cfg(target_os = "linux")]
                canvas::RecordHudCmd::ToggleLaser => {
                    if !self.finalizing && self.drag.is_none() {
                        self.laser.toggle();
                        border_changed = true;
                        self.push_hud();
                    }
                }
                canvas::RecordHudCmd::TogglePause => {
                    if !self.finalizing && !self.phase_pending && self.drag.is_none() {
                        self.toggle_pause();
                    }
                }
                #[cfg(target_os = "linux")]
                canvas::RecordHudCmd::OpenFormatMenu => self.set_format_menu(true),
                #[cfg(not(target_os = "linux"))]
                canvas::RecordHudCmd::SelectFormat(format) => self.select_format(format),
                canvas::RecordHudCmd::Finish(action) => {
                    if !self.finalizing {
                        self.destination.action = action;
                        self.enter_finalizing(&mut border_changed);
                        self.controls.finish();
                    }
                }
                canvas::RecordHudCmd::Cancel => {
                    if !self.finalizing {
                        self.controls.cancel();
                    }
                }
            }
        }

        if let Some(listener) = &self.listener
            && let Ok(Some(mut stream)) = listener.try_accept()
        {
            let mut buf = [0u8; 64];
            if let Ok(n) = stream.read(&mut buf)
                && buf[..n].starts_with(b"stop")
            {
                self.stop_peers.push(stream);
                if !self.finalizing {
                    self.enter_finalizing(&mut border_changed);
                    self.controls.finish();
                }
            }
        }

        loop {
            match self.events.try_recv() {
                Ok(RecordEvent::Phase(phase)) => {
                    if phase == RecordPhase::Finalizing {
                        self.enter_finalizing(&mut border_changed);
                    } else {
                        let now_paused = phase == RecordPhase::Paused;
                        if now_paused != self.paused {
                            self.phase_pending = false;
                            self.paused = now_paused;
                            border_changed = true;
                            self.push_hud();
                        }
                    }
                }
                Ok(RecordEvent::Stats(stats)) => {
                    self.elapsed = stats.elapsed;
                    if !self.finalizing
                        && self.last_hud_push.elapsed() >= Duration::from_millis(200)
                    {
                        self.push_hud();
                    }
                }
                Ok(terminal) => {
                    let file = match &terminal {
                        RecordEvent::Finished { path, .. }
                        | RecordEvent::Failed {
                            partial_path: Some(path),
                            ..
                        } => Some(path.clone()),
                        _ => None,
                    };
                    self.result = Some(terminal);
                    if let Some(path) = file
                        && (self.destination.action == FinishAction::Copy
                            || save_dialog::auto_save())
                    {
                        self.enter_finalizing(&mut border_changed);
                        let export = self.spawn_export(path);
                        let failed = export.is_err();
                        self.export = Some(export);
                        return (failed, border_changed);
                    }
                    return (true, border_changed);
                }
                Err(async_channel::TryRecvError::Empty) => break,
                Err(async_channel::TryRecvError::Closed) => return (true, border_changed),
            }
        }
        (false, border_changed)
    }
}

pub fn record(spec: RecordLaunchSpec) -> Result<()> {
    use platform::driver::Platform as _;
    use platform::ipc::Channel;

    let listener = match desktop::backend().connect_or_bind("record", Duration::from_secs(2))? {
        Channel::Owner(listener) => Some(listener),
        Channel::LocalOnly => None,
        Channel::Peer(_) => {
            notification::send(
                i18n::t!("record.notify.already_running.title").as_ref(),
                i18n::t!("record.notify.already_running.body").as_ref(),
            );
            return Ok(());
        }
    };

    let mut outputs = if spec.outputs.is_empty() {
        desktop::capture::probe_outputs()?
            .into_iter()
            .map(platform::capture::DisplayGeometry::from)
            .collect::<Vec<_>>()
    } else {
        spec.outputs
    };
    let index = outputs
        .iter()
        .position(|o| o.output_name == spec.output)
        .context("recording display disconnected")?;
    let output = outputs.remove(index);
    let screen_size = (output.logical_size.0 as i32, output.logical_size.1 as i32);
    let rect = ScrollRect {
        x: spec.region.x,
        y: spec.region.y,
        width: spec.region.width,
        height: spec.region.height,
    };

    let panel = record_deck(rect, screen_size.0, screen_size.1);
    let mut hud_placement = panel
        .map(|p| (output.output_name.clone(), (p.x, p.y, p.width, p.height)))
        .or_else(|| {
            let other = outputs.iter().find(|o| {
                o.logical_size.0 >= model::placement::RECORD_BAR_W + 20.
                    && o.logical_size.1 >= model::placement::RECORD_BAR_H + 20.
            })?;
            Some((
                other.output_name.clone(),
                (
                    10,
                    10,
                    model::placement::RECORD_BAR_W as i32,
                    model::placement::RECORD_BAR_H as i32,
                ),
            ))
        });

    // GTK auto-hides overlapping controls. AppKit and Win32 exclude them.
    if hud_placement.is_none() {
        let deck = model::placement::filtered_record_deck(screen_size)
            .context("display too small for recording controls")?;
        #[cfg(target_os = "linux")]
        let deck = ScrollRect {
            y: screen_size.1 - deck.height,
            ..deck
        };
        hud_placement = Some((
            spec.output.clone(),
            (deck.x, deck.y, deck.width, deck.height),
        ));
    }
    let (tx, rx) = async_channel::bounded(1);
    let (btn_tx, btn_rx) = async_channel::unbounded();
    let format = RecordingFormat::last_selected();
    let hud = hud_placement.as_ref().map(|(name, rect)| RecordHud {
        output: name.clone(),
        rect: *rect,
        root: canvas::record_bar(rx, btn_tx, rect.2, rect.3, format),
    });

    let output_path = save_dialog::temp_video_path();

    let out_name = spec.output.clone();
    let region = spec.region;
    let fps = spec.fps;
    let show_cursor = spec.show_cursor;
    let (moves, origins) = async_channel::bounded(16);
    let source_host = desktop::record::Host::Editor { moves: origins };
    let (controls, events, start) = ::record::prepare_with(
        RecordSpec {
            output_path: output_path.clone(),
            max_duration: spec.max_duration,
        },
        move || desktop::record::open(&out_name, region, show_cursor, fps, source_host),
    );

    let controller = Rc::new(RefCell::new(Controller {
        output: spec.output,
        rect,
        screen: screen_size,
        #[cfg(target_os = "linux")]
        laser: Default::default(),
        #[cfg(target_os = "linux")]
        reveal: 0,
        #[cfg(target_os = "linux")]
        format_menu_open: false,
        local_hud: panel.is_some(),
        moves: spec.draggable.then_some(moves),
        drag: None,
        paused: false,
        phase_pending: false,
        finalizing: false,
        destination: Export::save(format),
        updates: tx,
        buttons: btn_rx,
        controls,
        events,
        listener,
        stop_peers: Vec::new(),
        export: None,
        export_progress: None,
        last_hud_push: Instant::now(),
        elapsed: Duration::ZERO,
        result: None,
    }));

    notification::send(
        i18n::t!("record.notify.running.title").as_ref(),
        i18n::t!("record.notify.running.body").as_ref(),
    );
    host::record(controller.clone(), hud, start)?;

    let (result, Export { action, format }, export_result) = {
        let mut state = controller.borrow_mut();
        let export = state
            .export
            .take()
            .map(|worker| worker.and_then(|worker| join_export(worker.handle)));
        if let Some(deck) = state.local_deck() {
            hud_placement = Some((
                state.output.clone(),
                (deck.x, deck.y, deck.width, deck.height),
            ));
        }
        // Release the IPC listener and stop peers before opening any blocking
        // save dialog so `--toggle` / `--stop` never hang on user interaction.
        drop(state.listener.take());
        state.stop_peers.clear();
        (
            state
                .result
                .take()
                .context("recording worker closed without a result")?,
            state.destination,
            export,
        )
    };
    drop(controller);

    let (path, partial_reason) = match result {
        RecordEvent::Finished { path, .. } => (path, None),
        RecordEvent::Failed {
            reason,
            partial_path: Some(path),
        } => (path, Some(reason)),
        RecordEvent::Failed {
            reason,
            partial_path: None,
        } => {
            notification::send(i18n::t!("record.notify.failed.title").as_ref(), &reason);
            anyhow::bail!("{reason}");
        }
        RecordEvent::Cancelled => return Ok(()),
        _ => anyhow::bail!("recording ended without a terminal event"),
    };

    // Do not offer a picker after a background export failed. The captured
    // file may still be the only usable copy, including on a partial stop.
    let delivery = match export_result {
        Some(result) => result.map(Some),
        None => match action {
            FinishAction::Save if !save_dialog::auto_save() => finish_with_picker(
                &path,
                save_dialog::choose_video_destination(format),
                |dest| save_to_destination(&path, dest, hud_placement),
            ),
            _ => Err(anyhow::anyhow!("recording export ended without a result")),
        },
    };
    match delivery {
        Ok(None) => return Ok(()),
        Ok(Some(_)) => {}
        Err(error) => {
            let title = if save_dialog::gif::missing_ffmpeg(&error) {
                i18n::t!("record.notify.save_failed.missing_ffmpeg")
            } else {
                match action {
                    FinishAction::Copy => i18n::t!("record.notify.copy_failed.title"),
                    FinishAction::Save => i18n::t!("record.notify.save_failed.title"),
                }
            };
            if path.is_file() {
                notification::video_export_failed(&path, &title);
                return Err(error).with_context(|| {
                    format!("temporary recording retained at {}", path.display())
                });
            }
            notification::send(&title, &format!("{error:#}"));
            return Err(error);
        }
    }
    if let Some(reason) = partial_reason {
        notification::send(
            i18n::t!("record.notify.stopped_early.title").as_ref(),
            i18n::t!("record.notify.stopped_early.partial", reason = reason).as_ref(),
        );
    }
    Ok(())
}

/// Only an explicit cancellation authorizes deletion. Neither a picker
/// failure nor a failed move should consume the temporary recording.
fn finish_with_picker<T>(
    temp_path: &Path,
    choice: Result<Option<T>>,
    save: impl FnOnce(T) -> Result<PathBuf>,
) -> Result<Option<PathBuf>> {
    if let Some(dest) = choice? {
        return save(dest).map(Some);
    }
    if let Err(err) = std::fs::remove_file(temp_path)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        return Err(err).context("removing cancelled recording");
    }
    Ok(None)
}

fn save_to_destination(
    temp_path: &Path,
    dest: VideoDestination,
    hud_placement: Option<(String, (i32, i32, i32, i32))>,
) -> Result<PathBuf> {
    if dest.try_move(temp_path)? {
        return Ok(dest.path().to_path_buf());
    }
    let Some((output, rect)) = hud_placement else {
        return dest.save(temp_path, |_, _| {});
    };
    let (tx, progress) = async_channel::bounded(1);
    // The user may have changed the extension in the native picker.
    let export = Export::save(dest.format());
    let label = export.label();
    drop(tx.force_send(canvas::RecordHudUpdate::Progress {
        label: label.clone(),
        fraction: export.initial_progress(),
    }));
    let src = temp_path.to_path_buf();
    let target = dest.clone();
    let worker = std::thread::Builder::new()
        .name("shotori-record-save".into())
        .spawn(move || {
            target.save(&src, |done, total| {
                drop(tx.force_send(canvas::RecordHudUpdate::Progress {
                    label: label.clone(),
                    fraction: Some(fraction(done, total)),
                }));
            })
        });
    let handle = match worker {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("[shotori] failed to spawn record save worker: {error}");
            return dest.save(temp_path, |_, _| {});
        }
    };
    let hud = RecordHud {
        output,
        rect,
        root: canvas::record_progress_bar(progress.clone(), rect.2, rect.3),
    };
    if let Err(error) = host::record_progress(hud, move || progress.is_closed()) {
        eprintln!("[shotori] record progress HUD unavailable, waiting for save: {error:#}");
    }
    join_export(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gif_export_keeps_pending_motion_instead_of_a_static_zero_percent() {
        for action in [FinishAction::Save, FinishAction::Copy] {
            let gif = Export {
                action,
                format: RecordingFormat::Gif,
            };
            let mp4 = Export {
                action,
                format: RecordingFormat::Mp4,
            };
            assert_eq!(gif.initial_progress(), None);
            assert_eq!(mp4.initial_progress(), Some(0.));
            assert_ne!(gif.label(), mp4.label());
        }
    }

    #[test]
    fn only_picker_cancellation_discards_a_finished_recording() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let temp = dir.path().join("session.mp4");
        let bytes = b"completed recording";
        std::fs::write(&temp, bytes)?;

        for failure in [
            std::io::Error::from(std::io::ErrorKind::TimedOut).into(),
            std::sync::mpsc::RecvTimeoutError::Timeout.into(),
            anyhow::anyhow!("picker child failed"),
        ] {
            assert!(
                finish_with_picker::<PathBuf>(&temp, Err(failure), |_| panic!("unexpected save"))
                    .is_err()
            );
            assert_eq!(std::fs::read(&temp)?, bytes);
        }

        let blocked = dir.path().join("missing").join("video.mp4");
        let save = |dest: PathBuf| {
            std::fs::rename(&temp, &dest)?;
            Ok(dest)
        };
        assert!(finish_with_picker(&temp, Ok(Some(blocked)), save).is_err());
        assert_eq!(std::fs::read(&temp)?, bytes);

        let dest = dir.path().join("video.mp4");
        assert_eq!(
            finish_with_picker(&temp, Ok(Some(dest.clone())), save)?,
            Some(dest.clone())
        );
        assert_eq!(std::fs::read(&dest)?, bytes);
        assert!(!temp.exists());

        std::fs::write(&temp, bytes)?;
        assert_eq!(
            finish_with_picker::<PathBuf>(&temp, Ok(None), |_| panic!("unexpected save"))?,
            None
        );
        assert!(!temp.exists());
        assert_eq!(std::fs::read(dest)?, bytes);
        Ok(())
    }
}
