//! # Scroll capture engine: native frames and shared long screenshots
//!
//! On Linux one dedicated thread owns a Wayland connection that re-captures
//! the selection (`zwlr_screencopy_manager_v1.capture_output_region`, in
//! LOGICAL px per the protocol) and folds the frames through
//! [`crate::model::scroll_sheet`] (the pure decision core). The user
//! scrolls; the engine only watches — there is no wheel injection here,
//! so a capture can never race a scroll the engine did not cause.
//!
//! The platform→model import here is a conscious exception to the
//! "ui → model → platform" arrows: the sheet imports nothing
//! platform-side, and keeping the engine next to the other compositor
//! clients beats inventing a trait seam for exactly one consumer.
//!
//! Split by concern:
//! - [`scroll_capture`](self): public contract (`ScrollSpec`,
//!   `ScrollEvent`, `ScrollControls`) and thread entrypoint;
//! - `session`: pure capture-loop coordinator and preview camera,
//!   unit-tested against synthetic frame streams without a compositor;
//! - `wayland`: `zwlr_screencopy_manager_v1` connection, shm buffer
//!   reuse and protocol dispatch.

use std::sync::Arc;

use anyhow::Context as _;
use async_channel::{Receiver, Sender};

use crate::model::scroll_sheet::{Axis as ScrollAxis, Phase, PreviewGeometry, SheetLimits};
use crate::model::session::ScrollRect;
use crate::model::settings::{ScrollSettings, ScrollTransparencyMode};

mod session;
#[cfg(target_os = "linux")]
mod wayland;

pub use crate::platform::effects::detected_builtin_compositor;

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

    pub(super) fn to_effects_config(&self) -> crate::platform::effects::EffectsConfig {
        use crate::platform::effects::{EffectsConfig, EffectsMode};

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
    /// First frame captured; the physical frame size (post-scale).
    Started { width: u32, height: u32 },
    /// Growth direction changed (or the initial direction, sent right
    /// after `Started`). `locked` is true once a frame was accepted and
    /// the axis can no longer be swapped.
    Axis { axis: ScrollAxis, locked: bool },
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
    /// A downscaled WINDOW of the sheet for the live preview panel:
    /// area-box filtered and oriented in screen coordinates by
    /// [`PreviewGeometry::slice_oriented`], cut at the window
    /// [`preview_window`](crate::model::scroll_sheet::preview_window)
    /// picked. `viewport_*` place the capture viewport inside that
    /// window (preview pixels along the growth axis; `None` when the
    /// viewport lies outside the shown window).
    Preview {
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

pub(super) enum Cmd {
    /// Stop scrolling and deliver the canvas as-is.
    Finish,
    /// Stop and discard.
    Cancel,
    /// Stop sampling; keep the session and its canvas alive.
    Pause,
    /// Resume after [`Cmd::Pause`].
    Resume,
    /// Switch growth direction (ignored once locked).
    SetAxis(ScrollAxis),
    /// Step the preview away from the live edge (`Some(preview rows)`,
    /// negative = look further up) or return to it (`None`).
    Peek(Option<i32>),
    /// Scrub the preview window to a normalized position `[0.0, 1.0]`
    /// along the captured sheet (`0.0` = start, `1.0` = end).
    PeekRatio(f32),
}

/// The UI's handle onto a running engine. Cheap to clone; dropping it
/// does NOT stop the engine (the thread ends itself on its terminal
/// conditions or a command).
#[derive(Clone)]
pub struct ScrollControls {
    tx: Sender<Cmd>,
}

impl ScrollControls {
    pub fn finish(&self) {
        drop(self.tx.force_send(Cmd::Finish));
    }

    pub fn cancel(&self) {
        drop(self.tx.force_send(Cmd::Cancel));
    }

    /// Freeze the capture without ending the session. The engine keeps
    /// matching against the last accepted frame after resume. An
    /// unverified jump must never become the next anchor.
    pub fn set_paused(&self, paused: bool) {
        drop(
            self.tx
                .try_send(if paused { Cmd::Pause } else { Cmd::Resume }),
        );
    }

    /// Switch growth direction; the engine confirms with a `ScrollEvent::Axis`
    /// (or reports it locked). No-op once the first frame was accepted.
    pub fn set_axis(&self, axis: ScrollAxis) {
        drop(self.tx.try_send(Cmd::SetAxis(axis)));
    }

    /// Aim the preview at history (`Some(preview-row delta)`, negative =
    /// up) or back at the live edge (`None`).
    pub fn peek(&self, delta: Option<i32>) {
        drop(self.tx.try_send(Cmd::Peek(delta)));
    }

    /// Scrub the preview window to `[0.0, 1.0]` along the captured sheet.
    pub fn peek_ratio(&self, ratio: f32) {
        drop(self.tx.try_send(Cmd::PeekRatio(ratio.clamp(0.0, 1.0))));
    }

    /// A handle to nowhere — commands vanish. For the UI when the engine
    /// thread could not even spawn; the failure arrives as a `Failed`
    /// event on the paired (synthetic) stream.
    pub fn dead() -> Self {
        let (tx, _rx) = async_channel::bounded(1);
        Self { tx }
    }
}

/// Pre-canvas startup errors mapped onto localized `scroll.fail.*` keys
/// so user notifications never expose untranslated internal prose.
#[derive(Debug)]
enum StartupError {
    RotatedOutput,
    OutsideOutput,
    SelectionTooSmall,
    SelectionTooLarge,
    Other(anyhow::Error),
}

impl StartupError {
    fn user_message(&self) -> String {
        match self {
            Self::RotatedOutput => crate::i18n::t!("scroll.fail.rotated_output").into_owned(),
            Self::OutsideOutput => crate::i18n::t!("scroll.fail.outside_output").into_owned(),
            Self::SelectionTooLarge => crate::i18n::t!("scroll.fail.max_length").into_owned(),
            Self::SelectionTooSmall => {
                crate::i18n::t!("scroll.fail.selection_too_small").into_owned()
            }
            Self::Other(err) => {
                crate::i18n::t!("scroll.fail.start_error", error = format!("{err:#}")).into_owned()
            }
        }
    }
}

impl From<anyhow::Error> for StartupError {
    fn from(err: anyhow::Error) -> Self {
        Self::Other(err)
    }
}

/// Spawn the scroll engine. Returns the control handle and the event
/// stream; the caller owns the receiving end (typically a gpui spawn
/// pumping events into the control-bar window).
#[cfg(target_os = "linux")]
pub fn start(
    spec: ScrollSpec,
    options: SheetLimits,
) -> anyhow::Result<(ScrollControls, Receiver<ScrollEvent>)> {
    start_with(spec, options, wayland::open)
}

// Open and drop the source on the worker. Native connections and guards
// never cross threads, even when the first frame cannot seed a sheet.
fn start_with<S: session::FrameSource>(
    spec: ScrollSpec,
    options: SheetLimits,
    open: impl FnOnce(&ScrollSpec) -> Result<S, StartupError> + Send + 'static,
) -> anyhow::Result<(ScrollControls, Receiver<ScrollEvent>)> {
    let (cmd_tx, cmd_rx) = async_channel::bounded(16);
    // Unbounded so lightweight state transitions (`Phase`, `Axis`) and
    // terminal deliverables (`Finished`, `Failed`, `Cancelled`) can
    // NEVER be silently dropped if the UI loop stalls briefly; heavy
    // `Preview` bitmaps self-throttle on `ev_tx.len()` in `session.rs`.
    let (ev_tx, ev_rx) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("shotori-scroll".into())
        .spawn(move || {
            let result = open(&spec)
                .and_then(|source| session::run(source, &spec, options, &ev_tx, &cmd_rx));
            if let Err(err) = result {
                // Pre-canvas failures only — once a sheet exists,
                // `session::run_session` reports via `fail_with_partial`
                // so the captured rows survive.
                drop(ev_tx.try_send(ScrollEvent::Failed {
                    reason: err.user_message(),
                    partial: None,
                }));
            }
        })
        .context("spawning the scroll thread")?;
    Ok((ScrollControls { tx: cmd_tx }, ev_rx))
}
