//! Video recording session engine, VFR monotonic clock, H.264 bitstream helpers,
//! and crash-safe Fragmented MP4 (fMP4) muxer.

pub mod clock;
#[cfg(target_os = "linux")]
pub mod gpu;
pub mod h264;
pub mod mux;
mod session;

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_channel::{Receiver, Sender};
use platform::record::{EncodedPacket, VideoConfig};

/// Match captured pixels to the border the compositor actually presented.
pub enum CropUpdate {
    Moving,
    Presented { pts_ns: u64, origin: (i32, i32) },
    Positioned((i32, i32)),
}

/// Both backends write a private sibling on the destination volume.
/// A generated name can be claimed while capture is in progress, so
/// successful recordings for it stay staged until CLI delivery.
#[derive(Debug, Clone)]
pub enum RecordOutput {
    Exact(PathBuf),
    Generated(PathBuf),
}

impl RecordOutput {
    pub fn path(&self) -> &Path {
        match self {
            Self::Exact(path) | Self::Generated(path) => path,
        }
    }
}

/// Output and limit specification for one recording session.
#[derive(Debug, Clone)]
pub struct RecordSpec {
    pub output: RecordOutput,
    pub max_duration: Option<Duration>,
}

/// Lifecycle phase emitted by the recording worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordPhase {
    Recording,
    Paused,
    Finalizing,
}

/// Periodic lightweight progress snapshot for HUD rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordStats {
    pub elapsed: Duration,
    pub frames_written: u64,
    pub bytes_written: u64,
}

/// Events reported from the background recording worker to the caller/UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordEvent {
    Phase(RecordPhase),
    Stats(RecordStats),
    Finished {
        path: PathBuf,
        frames_written: u64,
        bytes_written: u64,
        duration: Duration,
    },
    Failed {
        reason: String,
        partial_path: Option<PathBuf>,
    },
    /// Retain the bytes for diagnostics, but never export a file we could
    /// not seal or present the internal path as a playable recording.
    Unverified {
        reason: String,
        path: PathBuf,
    },
    Cancelled,
}

/// Pull-based source of encoded H.264 Annex-B packets owned by the recording worker.
pub trait PacketSource {
    fn config(&self) -> VideoConfig;
    /// Stop accepting frames and yield pending access units until exhausted.
    /// Synchronous encoders have no outstanding work at a poll boundary.
    fn drain_packet(&mut self) -> anyhow::Result<Option<EncodedPacket>> {
        Ok(None)
    }
    /// Resume on a fresh sample. Invalidate queued capture work as well as
    /// requesting an IDR: an encoder can give old pixels a new timestamp.
    /// This must also work before the first packet and on repeated resumes.
    fn request_keyframe(&mut self);
    fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>>;
}

pub(crate) enum Cmd {
    Pause,
    Resume,
    Finish,
    Cancel,
}

/// Caller-side control handle onto a running recording session.
#[derive(Clone)]
pub struct RecordControls {
    tx: Sender<Cmd>,
}

impl RecordControls {
    pub fn pause(&self) {
        drop(self.tx.try_send(Cmd::Pause));
    }

    pub fn resume(&self) {
        drop(self.tx.try_send(Cmd::Resume));
    }

    pub fn finish(&self) {
        drop(self.tx.force_send(Cmd::Finish));
    }

    pub fn cancel(&self) {
        drop(self.tx.force_send(Cmd::Cancel));
    }

    /// Inert fallback for panels that have already released their controls.
    pub fn dead() -> Self {
        let (tx, _rx) = async_channel::bounded(1);
        Self { tx }
    }
}

/// Create control/event channels and a deferred starter closure that spawns the
/// recording worker thread once caller overlays have closed.
pub fn prepare_with<S: PacketSource + 'static>(
    spec: RecordSpec,
    open: impl FnOnce() -> anyhow::Result<S> + Send + 'static,
) -> (
    RecordControls,
    Receiver<RecordEvent>,
    impl FnOnce() + 'static,
) {
    let (cmd_tx, cmd_rx) = async_channel::bounded(16);
    let (ev_tx, ev_rx) = async_channel::unbounded();
    let start = move || {
        if ev_tx.is_closed() {
            return;
        }
        let failure = ev_tx.clone();
        if let Err(err) = std::thread::Builder::new()
            .name("shotori-record".into())
            .spawn(move || {
                // `source` (Vulkan device/instance + loaded libvulkan + Wayland
                // DMA-BUF capture) must drop before the terminal event wakes callers
                // that may immediately call `std::process::exit`, avoiding a race
                // between `dlclose`/Vulkan teardown and glibc exit handlers.
                let terminal = match open() {
                    Ok(source) => session::run(source, &spec, &ev_tx, &cmd_rx),
                    Err(err) => RecordEvent::Failed {
                        reason: format!("{err:#}"),
                        partial_path: None,
                    },
                };
                drop(ev_tx.try_send(terminal));
            })
        {
            drop(failure.try_send(RecordEvent::Failed {
                reason: format!("failed to start recording worker: {err}"),
                partial_path: None,
            }));
        }
    };
    (RecordControls { tx: cmd_tx }, ev_rx, start)
}
