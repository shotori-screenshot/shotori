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

pub(super) struct RecordHud {
    pub output: String,
    pub rect: (i32, i32, i32, i32),
    pub root: nsh_core::element::Root,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum FinishAction {
    #[default]
    Save,
    Copy,
}

enum ExportUpdate {
    Progress(f32),
    Done(Result<std::path::PathBuf>),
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
    pub local_hud: bool,
    pub moves: Option<async_channel::Sender<CropUpdate>>,
    drag: Option<Drag>,
    pub paused: bool,
    phase_pending: bool,
    pub finalizing: bool,
    finish_action: FinishAction,
    updates: async_channel::Sender<canvas::RecordHudUpdate>,
    buttons: async_channel::Receiver<canvas::RecordHudCmd>,
    controls: RecordControls,
    events: async_channel::Receiver<RecordEvent>,
    listener: Option<Box<dyn Listener>>,
    /// Kept open until finalization and direct save/copy finish (or the save
    /// picker is about to open) so `--stop` / `--toggle` wait without blocking
    /// on user dialog interaction.
    stop_peers: Vec<Box<dyn Stream>>,
    export_rx: Option<async_channel::Receiver<ExportUpdate>>,
    export_handle: Option<std::thread::JoinHandle<()>>,
    export_progress: Option<f32>,
    pending_picker_path: Option<std::path::PathBuf>,
    partial_reason: Option<String>,
    last_hud_push: Instant,
    elapsed: Duration,
    pub result: Option<RecordEvent>,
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

    fn action_label(&self) -> String {
        match self.finish_action {
            FinishAction::Save => i18n::t!("record.hud.saving").into_owned(),
            FinishAction::Copy => i18n::t!("record.hud.copying").into_owned(),
        }
    }

    // The one-slot channel may replace a reveal with the very next stats
    // update. Keep its generation in every snapshot until the next reveal.
    #[cfg(target_os = "linux")]
    pub fn reveal_hud(&mut self) {
        self.reveal = self.reveal.wrapping_add(1);
        self.push_hud();
    }

    fn push_hud(&mut self) {
        let update = if self.finalizing {
            canvas::RecordHudUpdate::Progress {
                label: self.action_label(),
                fraction: self.export_progress,
            }
        } else {
            canvas::RecordHudUpdate::Recording {
                elapsed: Self::format_elapsed(self.elapsed),
                paused: self.paused,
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

    fn notify_export_error(action: FinishAction, message: &str) {
        let key = match action {
            FinishAction::Copy => "record.notify.copy_failed.title",
            FinishAction::Save => "record.notify.save_failed.title",
        };
        eprintln!("[shotori] record export failed: {message}");
        notification::send(i18n::t!(key).as_ref(), message);
    }

    fn notify_stopped_early_if_needed(&mut self) {
        if let Some(reason) = self.partial_reason.take() {
            notification::send(
                i18n::t!("record.notify.stopped_early.title").as_ref(),
                i18n::t!("record.notify.stopped_early.partial", reason = reason).as_ref(),
            );
        }
    }

    fn spawn_export(&mut self, path: std::path::PathBuf, action: FinishAction) -> bool {
        let (tx, rx) = async_channel::unbounded();
        self.export_rx = Some(rx);
        self.export_progress = Some(0.);
        self.push_hud();

        let export_path = path.clone();
        match std::thread::Builder::new()
            .name("shotori-record-export".into())
            .spawn(move || {
                let mut emit = |done: u64, total: u64| {
                    let frac = if total > 0 {
                        (done as f32 / total as f32).clamp(0., 1.)
                    } else {
                        1.
                    };
                    if let Err(err) = tx.try_send(ExportUpdate::Progress(frac))
                        && !tx.is_closed()
                    {
                        eprintln!("[shotori] record progress send: {err}");
                    }
                };
                let res = match action {
                    FinishAction::Copy => {
                        save_dialog::copy_video_with_progress(export_path, &mut emit).inspect(
                            |staged| {
                                notification::video_copied(staged);
                            },
                        )
                    }
                    FinishAction::Save => {
                        save_dialog::save_video_direct_with_progress(export_path, &mut emit)
                    }
                };
                if let Err(err) = tx.try_send(ExportUpdate::Done(res))
                    && !tx.is_closed()
                {
                    eprintln!("[shotori] record export done send: {err}");
                }
            }) {
            Ok(handle) => {
                self.export_handle = Some(handle);
                true
            }
            Err(err) => {
                self.export_rx = None;
                Self::notify_export_error(action, &format!("{err} ({})", path.display()));
                false
            }
        }
    }

    fn join_export(&mut self) {
        if let Some(handle) = self.export_handle.take()
            && handle.join().is_err()
        {
            eprintln!("[shotori] record export worker panicked");
        }
    }

    /// Drain UI commands, IPC stop requests, recording worker events, and any
    /// in-flight background copy/save export. Returns `(finished, border_changed)`.
    pub fn tick(&mut self) -> (bool, bool) {
        use std::io::Read as _;

        let mut border_changed = false;

        if let Some(rx) = self.export_rx.take() {
            let mut keep = true;
            let mut latest_progress = None;
            loop {
                match rx.try_recv() {
                    Ok(ExportUpdate::Progress(frac)) => {
                        latest_progress = Some(frac);
                    }
                    Ok(ExportUpdate::Done(Ok(_))) => {
                        self.export_progress = Some(1.);
                        self.push_hud();
                        self.notify_stopped_early_if_needed();
                        keep = false;
                        break;
                    }
                    Ok(ExportUpdate::Done(Err(err))) => {
                        Self::notify_export_error(self.finish_action, &format!("{err:#}"));
                        keep = false;
                        break;
                    }
                    Err(async_channel::TryRecvError::Empty) => break,
                    Err(async_channel::TryRecvError::Closed) => {
                        Self::notify_export_error(
                            self.finish_action,
                            "export worker exited unexpectedly",
                        );
                        keep = false;
                        break;
                    }
                }
            }
            if let Some(frac) = latest_progress {
                self.export_progress = Some(frac);
                self.push_hud();
            }
            if keep {
                self.export_rx = Some(rx);
                return (false, border_changed);
            }
            self.join_export();
            return (true, border_changed);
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
                canvas::RecordHudCmd::Save => {
                    if !self.finalizing {
                        self.finish_action = FinishAction::Save;
                        self.enter_finalizing(&mut border_changed);
                        self.controls.finish();
                    }
                }
                canvas::RecordHudCmd::Copy => {
                    if !self.finalizing {
                        self.finish_action = FinishAction::Copy;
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
                Ok(RecordEvent::Finished {
                    path,
                    frames_written,
                    bytes_written,
                    duration,
                }) => {
                    let action = self.finish_action;
                    self.result = Some(RecordEvent::Finished {
                        path: path.clone(),
                        frames_written,
                        bytes_written,
                        duration,
                    });
                    if action == FinishAction::Copy || save_dialog::auto_save() {
                        self.enter_finalizing(&mut border_changed);
                        let started = self.spawn_export(path, action);
                        return (!started, border_changed);
                    }
                    self.pending_picker_path = Some(path);
                    return (true, border_changed);
                }
                Ok(RecordEvent::Failed {
                    reason,
                    partial_path: Some(path),
                }) => {
                    let action = self.finish_action;
                    self.partial_reason = Some(reason.clone());
                    self.result = Some(RecordEvent::Failed {
                        reason,
                        partial_path: Some(path.clone()),
                    });
                    if action == FinishAction::Copy || save_dialog::auto_save() {
                        self.enter_finalizing(&mut border_changed);
                        let started = self.spawn_export(path, action);
                        return (!started, border_changed);
                    }
                    self.pending_picker_path = Some(path);
                    return (true, border_changed);
                }
                Ok(terminal @ (RecordEvent::Failed { .. } | RecordEvent::Cancelled)) => {
                    self.result = Some(terminal);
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
    let hud = hud_placement.as_ref().map(|(name, rect)| RecordHud {
        output: name.clone(),
        rect: *rect,
        root: canvas::record_bar(rx, btn_tx, rect.2, rect.3),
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
        local_hud: panel.is_some(),
        moves: spec.draggable.then_some(moves),
        drag: None,
        paused: false,
        phase_pending: false,
        finalizing: false,
        finish_action: FinishAction::Save,
        updates: tx,
        buttons: btn_rx,
        controls,
        events,
        listener,
        stop_peers: Vec::new(),
        export_rx: None,
        export_handle: None,
        export_progress: None,
        pending_picker_path: None,
        partial_reason: None,
        last_hud_push: Instant::now(),
        elapsed: Duration::ZERO,
        result: None,
    }));

    notification::send(
        i18n::t!("record.notify.running.title").as_ref(),
        i18n::t!("record.notify.running.body").as_ref(),
    );
    host::record(controller.clone(), hud, start)?;

    let (result, pending_picker, partial_reason) = {
        let mut state = controller.borrow_mut();
        state.join_export();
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
            state.pending_picker_path.take(),
            state.partial_reason.take(),
        )
    };
    drop(controller);

    if let RecordEvent::Failed {
        reason,
        partial_path: None,
    } = result
    {
        notification::send(i18n::t!("record.notify.failed.title").as_ref(), &reason);
        anyhow::bail!("{reason}");
    }

    if let Some(temp_path) = pending_picker {
        let Some(dest) = save_dialog::choose_video_destination() else {
            if let Err(err) = std::fs::remove_file(&temp_path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!("[shotori] failed to remove cancelled recording: {err}");
            }
            return Ok(());
        };
        let save_result = match std::fs::rename(&temp_path, &dest) {
            Ok(()) => {
                println!("[shotori] saved recording → {}", dest.display());
                if model::settings::current().export().copy_on_save
                    && let Err(err) = clipboard::copy_file(&dest)
                {
                    eprintln!("[shotori] video copy_on_save failed: {err:#}");
                }
                notification::video_saved(&dest);
                Ok(dest.clone())
            }
            Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices => {
                if let Some((out_name, rect)) = hud_placement {
                    let (prog_tx, prog_rx) = async_channel::bounded(1);
                    let (done_tx, done_rx) = async_channel::unbounded();
                    let label = i18n::t!("record.hud.saving").into_owned();
                    drop(prog_tx.force_send(canvas::RecordHudUpdate::Progress {
                        label: label.clone(),
                        fraction: Some(0.),
                    }));
                    let bg_src = temp_path.clone();
                    let bg_dest = dest.clone();
                    let bg_tx = prog_tx.clone();
                    match std::thread::Builder::new()
                        .name("shotori-record-save".into())
                        .spawn(move || {
                            let res = save_dialog::finish_video_save_to(
                                bg_src,
                                bg_dest,
                                |done, total| {
                                    let frac = if total > 0 {
                                        (done as f32 / total as f32).clamp(0., 1.)
                                    } else {
                                        1.
                                    };
                                    drop(bg_tx.force_send(canvas::RecordHudUpdate::Progress {
                                        label: label.clone(),
                                        fraction: Some(frac),
                                    }));
                                },
                            );
                            if let Err(err) = done_tx.try_send(res)
                                && !done_tx.is_closed()
                            {
                                eprintln!("[shotori] record save done send: {err}");
                            }
                        }) {
                        Ok(handle) => {
                            let hud = RecordHud {
                                output: out_name,
                                rect,
                                root: canvas::record_progress_bar(prog_rx, rect.2, rect.3),
                            };
                            let outcome = Rc::new(RefCell::new(None));
                            let slot = outcome.clone();
                            let poll_rx = done_rx.clone();
                            if let Err(hud_err) =
                                host::record_progress(hud, move || match poll_rx.try_recv() {
                                    Ok(res) => {
                                        *slot.borrow_mut() = Some(res);
                                        true
                                    }
                                    Err(async_channel::TryRecvError::Empty) => false,
                                    Err(async_channel::TryRecvError::Closed) => true,
                                })
                            {
                                eprintln!(
                                    "[shotori] record progress HUD unavailable, waiting for save: {hud_err:#}"
                                );
                                if outcome.borrow().is_none() {
                                    *outcome.borrow_mut() = done_rx.recv_blocking().ok();
                                }
                            }
                            if handle.join().is_err() {
                                eprintln!("[shotori] record save worker panicked");
                            }
                            outcome
                                .take()
                                .unwrap_or_else(|| Err(anyhow::anyhow!("save worker panicked")))
                        }
                        Err(spawn_err) => {
                            eprintln!("[shotori] failed to spawn record save worker: {spawn_err}");
                            save_dialog::finish_video_save_to(temp_path, dest.clone(), |_, _| {})
                        }
                    }
                } else {
                    save_dialog::finish_video_save_to(temp_path, dest.clone(), |_, _| {})
                }
            }
            Err(err) => Err(err.into()),
        };

        match save_result {
            Ok(_) => {
                if let Some(reason) = partial_reason {
                    notification::send(
                        i18n::t!("record.notify.stopped_early.title").as_ref(),
                        i18n::t!("record.notify.stopped_early.partial", reason = reason).as_ref(),
                    );
                }
            }
            Err(err) => {
                eprintln!(
                    "[shotori] failed to save recording to {}: {err:#}",
                    dest.display()
                );
                notification::send(
                    i18n::t!("record.notify.save_failed.title").as_ref(),
                    &format!("{err:#}"),
                );
            }
        }
    }
    Ok(())
}
