//! Application-level long capture. Native sources supply sampled regions.
//! The session applies user limits, drives the stitching engine and translates
//! failures for the editor. Only the underlying application consumes wheel input.

use i18n::_rust_i18n_try_translate;
use std::sync::Arc;

use ::platform::scroll::{FrameSource, RegionFrame, StartupError};

/// Own the live selection on the sampling worker. Never hold its lock during I/O.
trait Sampler {
    fn capture_once(&mut self) -> anyhow::Result<RegionFrame>;
}
impl<F: FnMut() -> anyhow::Result<RegionFrame>> Sampler for F {
    fn capture_once(&mut self) -> anyhow::Result<RegionFrame> {
        self()
    }
}
use async_channel::{Receiver, Sender};

use model::scroll_sheet::{Axis as ScrollAxis, Phase, PreviewGeometry, SheetLimits};
use model::session::ScrollRect;
use model::settings::{ScrollSettings, ScrollTransparencyMode};

mod session;
pub use session::{FrozenPreview, frozen_preview};

pub use desktop::effects::detected_builtin_compositor;

/// Configuration for temporarily disabling compositor transparency & blur
/// while a long-screenshot session is active.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScrollEffectsConfig {
    pub mode: ScrollTransparencyMode,
    pub enter_command: Option<String>,
    pub exit_command: Option<String>,
}

impl Default for ScrollEffectsConfig {
    fn default() -> Self {
        Self {
            mode: ScrollTransparencyMode::Auto,
            enter_command: None,
            exit_command: None,
        }
    }
}

impl ScrollEffectsConfig {
    pub fn from_settings(scroll: &ScrollSettings) -> Self {
        Self {
            mode: scroll.transparency_mode,
            enter_command: scroll.enter_command.clone(),
            exit_command: scroll.exit_command.clone(),
        }
    }

    fn to_effects_config(&self) -> desktop::effects::EffectsConfig {
        use desktop::effects::{EffectsConfig, EffectsMode};

        let mode = match self.mode {
            ScrollTransparencyMode::Auto => EffectsMode::Auto,
            ScrollTransparencyMode::Custom => EffectsMode::Custom,
            ScrollTransparencyMode::Off => EffectsMode::Off,
        };
        EffectsConfig {
            mode,
            enter_command: self.enter_command.clone(),
            exit_command: self.exit_command.clone(),
        }
    }
}

/// Which screen to watch and where (output-local LOGICAL integer px —
/// the `capture_output_region` contract).
pub struct ScrollSpec {
    pub output: String,
    /// The capture rectangle, SHARED with the UI: dragging the region
    /// frame rewrites it and the next poll captures the new spot (w/h
    /// stay fixed — drags move, never resize).
    pub rect: Arc<std::sync::Mutex<ScrollRect>>,
    /// Initial growth direction; the HUD can switch it until the first
    /// frame is accepted.
    pub axis: ScrollAxis,
    /// Shared preview well height (logical px) and physical sample
    /// width published by the preview panel; unset (`None`) marks a
    /// chrome-free session where no preview pixels are rendered.
    pub preview: PreviewGeometry,
    /// Compositor transparency/blur guard configuration for this session.
    pub effects: ScrollEffectsConfig,
}

/// What the engine reports to the UI. `Finished` carries the folded
/// image; every terminal event (`Finished`/`Failed`/`Cancelled`) is sent
/// exactly once, then the thread exits.
#[derive(Debug)]
pub enum ScrollEvent {
    /// Seed dimensions and initial direction, independent of any direction
    /// change the caller requested while the source was opening.
    Started {
        width: u32,
        height: u32,
        axis: ScrollAxis,
    },
    /// A requested switch was handled or the first accepted frame locked
    /// the direction.
    Axis { axis: ScrollAxis, locked: bool },
    /// Confirmed between samples. The HUD must not infer this from a key press.
    Paused(bool),
    /// Rows captured beyond the initial viewport, plus the sheet height
    /// the header can show as "W × H" (progress UI).
    Progress { extent: u32, total: u32 },
    /// The viewport moved (preview pixels along the scroll axis,
    /// engine-mapped) — no bitmap, cheap enough to fire on every
    /// accepted frame so the highlight and scrollbar track in real time.
    Viewport {
        top: u32,
        height: u32,
        sheet_len: u32,
        window_top: u32,
        window_rows: u32,
        sheet_viewport_top: u32,
        sheet_viewport_len: u32,
        peeking: bool,
    },
    /// A bounded, display-oriented texture for moving the preview locally.
    /// Invalidate it when the live sheet advances, even without growth.
    Overview {
        width: u32,
        height: u32,
        rgba: Arc<Vec<u8>>,
        viewport: (u32, u32),
        sheet_len: u32,
        window_rows: u32,
    },
    /// A downscaled WINDOW of the sheet for the live preview panel:
    /// area-box filtered and oriented in screen coordinates by
    /// [`PreviewGeometry::slice_oriented`], cut at the window
    /// [`preview_window`](model::scroll_sheet::preview_window)
    /// picked. `viewport_*` place the capture viewport inside that
    /// window (preview pixels along the growth axis; `None` when the
    /// viewport lies outside the shown window).
    Preview {
        /// Last released thumb position reflected in this exact slice.
        seek_id: u64,
        width: u32,
        height: u32,
        rgba: Arc<Vec<u8>>,
        viewport_top: Option<u32>,
        viewport_height: u32,
        sheet_len: u32,
        window_top: u32,
        window_rows: u32,
        sheet_viewport_top: u32,
        sheet_viewport_len: u32,
        peeking: bool,
    },
    /// What the session is doing right now (see [`Phase`]). Fired on
    /// change only. A refusal is a STATE, not a failure: the session
    /// keeps sampling and the chip explains what happened instead of the
    /// capture dying under the user.
    Phase(Phase),
    /// The canvas is complete (user finish or command channel closed).
    Finished {
        width: u32,
        height: u32,
        rgba: Arc<Vec<u8>>,
    },
    /// Unrecoverable (missing protocol, unsupported output, idle
    /// timeout, compositor disconnect). `partial` carries whatever was
    /// folded before the failure — a session that captured something
    /// must never silently discard it; the UI copies/saves it and says
    /// so in the notification.
    Failed {
        reason: String,
        /// (width, height, rgba) of the canvas so far, when one exists.
        partial: Option<(u32, u32, Arc<Vec<u8>>)>,
    },
    /// User cancelled; nothing is delivered.
    Cancelled,
}

enum Cmd {
    /// Acknowledge between samples and wait until the UI drops the grip.
    HoldFrame(Sender<()>),
    /// Settle pending repaints if active, then deliver the canvas.
    Finish,
    /// Stop and discard.
    Cancel,
    /// Stop sampling; keep the session and its canvas alive.
    Pause,
    /// Resume after [`Cmd::Pause`].
    Resume,
    /// Switch growth direction (ignored once locked).
    SetAxis(ScrollAxis),
    Peek(PreviewRequest),
}

/// Coalesce camera input without reordering a release and a subsequent
/// wheel or Follow. Only motion after the last absolute target survives.
#[derive(Default, Clone, Copy)]
pub struct PreviewRequest {
    target: CameraTarget,
    delta: i32,
    seek_id: u64,
}

#[derive(Default, Clone, Copy)]
enum CameraTarget {
    #[default]
    Current,
    Follow,
    Ratio(f32),
}

impl PreviewRequest {
    pub fn wheel(&mut self, delta: i32) {
        self.delta = self.delta.saturating_add(delta);
    }

    pub fn follow(&mut self) {
        self.target = CameraTarget::Follow;
        self.delta = 0;
    }

    pub fn seek(&mut self, ratio: f32, seek_id: u64) {
        self.target = CameraTarget::Ratio(ratio.clamp(0., 1.));
        self.delta = 0;
        self.seek_id = self.seek_id.max(seek_id);
    }
}

/// The UI's handle onto a running engine. Cheap to clone; dropping it
/// does NOT stop the engine (the thread ends itself on its terminal
/// conditions or a command).
#[derive(Clone)]
pub struct ScrollControls {
    tx: Sender<Cmd>,
}

impl ScrollControls {
    fn send(&self, command: Cmd) -> bool {
        if let Err(error) = self.tx.try_send(command) {
            // The sampler may already have sent its terminal event. The
            // controller still drains that event, including a partial sheet.
            eprintln!("[shotori] scroll command not delivered: {error}");
            return false;
        }
        true
    }

    /// Motion must never draw over an in-flight sample. A closed reply
    /// without an acknowledgement means the worker declined the drag.
    pub fn hold_frame(&self) -> Option<Receiver<()>> {
        let (ready, held) = async_channel::bounded(1);
        self.send(Cmd::HoldFrame(ready)).then_some(held)
    }

    pub fn finish(&self) {
        self.send(Cmd::Finish);
    }

    pub fn cancel(&self) {
        self.send(Cmd::Cancel);
    }

    /// Freeze the capture without ending the session. The engine keeps
    /// matching against the last accepted frame after resume. An
    /// unverified jump must never become the next anchor.
    #[must_use]
    pub fn set_paused(&self, paused: bool) -> bool {
        self.send(if paused { Cmd::Pause } else { Cmd::Resume })
    }

    /// Switch growth direction; the engine confirms with a `ScrollEvent::Axis`
    /// (or reports it locked). No-op once the first frame was accepted.
    #[must_use]
    pub fn set_axis(&self, axis: ScrollAxis) -> bool {
        self.send(Cmd::SetAxis(axis))
    }

    /// Leave a busy worker's input intact for the next UI tick. A new
    /// gesture can supersede the target while a previous request waits.
    pub fn flush_preview(&self, input: &mut PreviewRequest) {
        if (!matches!(input.target, CameraTarget::Current) || input.delta != 0)
            && self.tx.is_empty()
            && self.tx.try_send(Cmd::Peek(*input)).is_ok()
        {
            *input = PreviewRequest::default();
        }
    }

    /// Inert fallback for a panel that has already released its controls.
    pub fn dead() -> Self {
        let (tx, _rx) = async_channel::bounded(1);
        Self { tx }
    }
}

fn user_message(error: &StartupError) -> String {
    match error {
        StartupError::RotatedOutput => i18n::t!("scroll.fail.rotated_output").into_owned(),
        StartupError::OutsideOutput => i18n::t!("scroll.fail.outside_output").into_owned(),
        StartupError::SelectionTooLarge => i18n::t!("scroll.fail.max_length").into_owned(),
        StartupError::SelectionTooSmall => i18n::t!("scroll.fail.selection_too_small").into_owned(),
        StartupError::Other(err) => {
            i18n::t!("scroll.fail.start_error", error = format!("{err:#}")).into_owned()
        }
    }
}

/// Set up the UI channels immediately. Start sampling only after the
/// editor has requested teardown of every frozen overlay.
pub fn prepare(
    spec: ScrollSpec,
    options: SheetLimits,
) -> (
    ScrollControls,
    Receiver<ScrollEvent>,
    impl FnOnce() + 'static,
) {
    prepare_for(desktop::backend(), spec, options)
}

fn prepare_for(
    driver: &'static impl ::platform::driver::Platform,
    spec: ScrollSpec,
    options: SheetLimits,
) -> (
    ScrollControls,
    Receiver<ScrollEvent>,
    impl FnOnce() + 'static,
) {
    prepare_with(spec, options, move |spec| {
        use desktop::effects::{self, EffectsScope};
        let selection = spec.rect.clone();
        let snapshot = move || *selection.lock().unwrap_or_else(|e| e.into_inner());
        let rect = snapshot();
        let mut source = driver.open_region(spec.output.clone(), rect)?;
        let scope = EffectsScope {
            output: spec.output.clone(),
            rect,
        };
        let guard = effects::enter(driver, &scope, &spec.effects.to_effects_config());
        Ok(move || {
            let _keep_alive = &guard;
            source.capture_region(snapshot())
        })
    })
}

// Open and drop the source on the worker. Native connections and guards
// never cross threads, even when the first frame cannot seed a sheet.
fn prepare_with<S: Sampler + 'static>(
    spec: ScrollSpec,
    options: SheetLimits,
    open: impl FnOnce(&ScrollSpec) -> Result<S, StartupError> + Send + 'static,
) -> (
    ScrollControls,
    Receiver<ScrollEvent>,
    impl FnOnce() + 'static,
) {
    // Control gestures stay in order, including Pause followed by Finish.
    // Only the preview can produce a continuous stream. Its single UI
    // producer coalesces motion locally while any command is queued.
    let (cmd_tx, cmd_rx) = async_channel::unbounded();
    // Unbounded so lightweight state transitions (`Phase`, `Axis`) and
    // terminal deliverables (`Finished`, `Failed`, `Cancelled`) can
    // NEVER be silently dropped if the UI loop stalls briefly; heavy
    // `Preview` bitmaps self-throttle on `ev_tx.len()` in `session.rs`.
    let (ev_tx, ev_rx) = async_channel::unbounded();
    let start = move || {
        if ev_tx.is_closed() {
            return;
        }
        let failure = ev_tx.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("shotori-scroll".into())
            .spawn(move || {
                let result = open(&spec)
                    .and_then(|source| session::run(source, &spec, options, &ev_tx, &cmd_rx));
                if let Err(err) = result {
                    // Pre-canvas failures only — once a sheet exists,
                    // `session::run_session` reports via `fail_with_partial`
                    // so the captured rows survive.
                    drop(ev_tx.try_send(ScrollEvent::Failed {
                        reason: user_message(&err),
                        partial: None,
                    }));
                }
            })
        {
            eprintln!("[shotori] scroll engine failed to start: {error}");
            drop(failure.try_send(ScrollEvent::Failed {
                reason:
                    i18n::t!("scroll.fail.start_error", error = format!("{error:#}")).into_owned(),
                partial: None,
            }));
        }
    };
    (ScrollControls { tx: cmd_tx }, ev_rx, start)
}
