//! Wayland `zwlr-screencopy` plumbing for long-screenshot region capture.
//!
//! Connects a dedicated Wayland queue for the scroll thread, validates
//! output orientation and bounds, and keeps the effects guard alive until
//! the shared session releases its frame source.

use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, bail};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
};
use wl_shm::Format;

use crate::capture::{convert_to_rgba, shm_bytes_per_pixel};
use crate::effects::{EFFECTS_SETTLE_DELAY, EffectsGuard};
use platform::BackendError;
use platform::effects::{CaptureRegion, EffectsScope};
use platform::scroll::{FrameSource, RegionFrame, RegionRequest, ScrollRect, StartupError};

/// One screencopy frame must arrive within this.
const FRAME_DEADLINE: Duration = Duration::from_millis(2000);

pub fn open(spec: &RegionRequest) -> Result<impl FrameSource + use<>, StartupError> {
    let conn = Connection::connect_to_env().context("connecting to the compositor")?;
    // registry_queue_init performs its own blocking sync. Bind globals
    // during dispatch so the same deadline covers startup and geometry.
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let mut state = EngineState::default();
    crate::wayland_wait::roundtrip(&conn, &mut queue, &mut state)
        .context("discovering Wayland globals")?;
    if let Some(xdg) = state.xdg_manager.clone() {
        for (i, o) in state.outputs.iter().enumerate() {
            xdg.get_xdg_output(&o.output, &qh, i);
        }
    }
    crate::wayland_wait::roundtrip(&conn, &mut queue, &mut state)
        .context("output geometry roundtrip")?;

    let screencopy = state
        .screencopy
        .clone()
        .ok_or(BackendError::Unsupported("zwlr_screencopy_manager_v1"))
        .context("starting region capture")?;

    let mut matches = state
        .outputs
        .iter()
        .enumerate()
        .filter(|(_, o)| !o.name.is_empty() && o.name == spec.output);
    let (idx, _) = matches
        .next()
        .ok_or_else(|| anyhow!("output {} not found", spec.output))?;
    if matches.next().is_some() {
        return Err(anyhow!("ambiguous output {}", spec.output).into());
    }
    let target = state.outputs[idx].clone();
    // 90°-family rotations swap the output's axes — the logical region
    // math and the row-based sheet both break there. Flips are fine:
    // screencopy buffers come orientation-normalized (measured on niri's
    // winit backend, which advertises Flipped180 with upright buffers).
    if matches!(
        target.transform,
        wl_output::Transform::_90
            | wl_output::Transform::_270
            | wl_output::Transform::Flipped90
            | wl_output::Transform::Flipped270
    ) {
        eprintln!(
            "[shotori] scroll: output {} has unsupported rotation {:?}",
            spec.output, target.transform
        );
        return Err(StartupError::RotatedOutput);
    }
    let (logical_w, logical_h) = target.logical_size.ok_or_else(|| {
        anyhow!(
            "no logical size for {} (zxdg_output_v1 missing)",
            spec.output
        )
    })?;
    let initial_rect = *spec
        .rect
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if initial_rect.x < 0
        || initial_rect.y < 0
        || initial_rect.width <= 0
        || initial_rect.height <= 0
        || initial_rect
            .x
            .checked_add(initial_rect.width)
            .is_none_or(|x| x > logical_w)
        || initial_rect
            .y
            .checked_add(initial_rect.height)
            .is_none_or(|y| y > logical_h)
    {
        eprintln!("[shotori] scroll: selection {initial_rect:?} outside {logical_w}x{logical_h}");
        return Err(StartupError::OutsideOutput);
    }

    // Temporarily disable compositor transparency/blur BEFORE the seed frame
    // so stationary wallpaper/backdrop pixels never confuse the stitcher.
    // The RAII guard restores immediately when the source drops on ANY path
    // (Copy, Save, Pin, Cancel, failure, or early startup error).
    let settle_start = Instant::now();
    let effects_scope = EffectsScope::ScrollRegion {
        output: spec.output.clone(),
        rect: CaptureRegion {
            x: initial_rect.x,
            y: initial_rect.y,
            width: initial_rect.width,
            height: initial_rect.height,
        },
    };
    let effects_guard = EffectsGuard::enter(&effects_scope, &spec.effects);

    // The editor requested overlay teardown before starting this worker.
    // The destroy requests still need a few loop passes
    // to reach the compositor (same flush lag the save flow's 150 ms
    // quit delay exists for). Capturing any earlier folds overlay chrome
    // into the seed frame. When the effects guard ran, also leave at least
    // 120 ms AFTER it finished so the compositor repaints opaque first.
    let overlay_wait = Duration::from_millis(400).saturating_sub(settle_start.elapsed());
    let effects_wait = if effects_guard.is_active() {
        EFFECTS_SETTLE_DELAY
    } else {
        Duration::ZERO
    };
    let grace = overlay_wait.max(effects_wait);
    if !grace.is_zero() {
        std::thread::sleep(grace);
    }
    Ok(WaylandCapturer {
        conn,
        queue,
        state,
        screencopy,
        output: target.output,
        rect: spec.rect.clone(),
        _effects_guard: effects_guard,
    })
}

/// The connection and reusable shared memory belong to the same worker.
struct WaylandCapturer {
    conn: Connection,
    queue: wayland_client::EventQueue<EngineState>,
    state: EngineState,
    screencopy: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
    output: wl_output::WlOutput,
    rect: std::sync::Arc<std::sync::Mutex<ScrollRect>>,
    _effects_guard: EffectsGuard,
}

impl FrameSource for WaylandCapturer {
    /// Snapshot the region at request time. A drag can update the shared
    /// coordinates while the compositor is still copying the previous frame.
    fn capture_once(&mut self) -> anyhow::Result<RegionFrame> {
        self.state.cur = Some(FrameCapture::default());
        let rect = *self
            .rect
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let frame = self.screencopy.capture_output_region(
            0,
            &self.output,
            rect.x,
            rect.y,
            rect.width,
            rect.height,
            &self.queue.handle(),
            (),
        );
        let result = wait_frame(&self.conn, &mut self.queue, &mut self.state);
        frame.destroy();
        result?;
        let cur = self
            .state
            .cur
            .take()
            .ok_or_else(|| anyhow!("frame state vanished"))?;
        if cur.failed {
            bail!("screencopy frame failed");
        }
        let (fmt, w, h, stride) = cur
            .geometry
            .ok_or_else(|| anyhow!("frame ready without buffer info"))?;
        let bcx = self
            .state
            .buffer
            .as_ref()
            .ok_or_else(|| anyhow!("no shm buffer was created for the frame"))?;
        if (fmt, w, h, stride) != (bcx.fmt, bcx.w, bcx.h, bcx.stride) {
            bail!("region buffer geometry changed mid-session ({fmt:?} {w}x{h} s{stride})");
        }
        let rgba = convert_to_rgba(&bcx.mmap[..], fmt, w, h, stride, cur.y_invert);
        RegionFrame::new(rect, w as u32, h as u32, rgba)
            .with_context(|| format!("invalid region pixels ({fmt:?} {w}x{h} s{stride})"))
    }
}

fn wait_frame(
    conn: &Connection,
    queue: &mut wayland_client::EventQueue<EngineState>,
    state: &mut EngineState,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        crate::wayland_wait::dispatch_until(conn, queue, state, FRAME_DEADLINE, |state| state
            .cur
            .as_ref()
            .is_some_and(|c| c.ready || c.failed))?,
        "screencopy frame timed out"
    );
    Ok(())
}

#[derive(Default)]
struct EngineState {
    shm: Option<wl_shm::WlShm>,
    screencopy: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,
    /// The bound screencopy manager version (gates the `buffer_done`
    /// handshake; see [`EngineState::handle_buffer`]).
    screencopy_version: u32,
    xdg_manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    outputs: Vec<OutputInfo>,
    /// The persistent region buffer (created on the first Buffer event,
    /// reused for every frame — one tempfile + one mmap per session).
    buffer: Option<BufferCtx>,
    /// The in-flight frame's flags; reset before every capture.
    cur: Option<FrameCapture>,
}

#[derive(Clone)]
struct OutputInfo {
    output: wl_output::WlOutput,
    name: String,
    logical_pos: (i32, i32),
    logical_size: Option<(i32, i32)>,
    transform: wl_output::Transform,
}

impl OutputInfo {
    fn new(output: wl_output::WlOutput) -> Self {
        Self {
            output,
            name: String::new(),
            logical_pos: (0, 0),
            logical_size: None,
            transform: wl_output::Transform::Normal,
        }
    }
}

#[derive(Default)]
struct FrameCapture {
    geometry: Option<(wl_shm::Format, i32, i32, i32)>,
    y_invert: bool,
    copied: bool,
    ready: bool,
    failed: bool,
}

struct BufferCtx {
    mmap: memmap2::MmapMut,
    buffer: wl_buffer::WlBuffer,
    fmt: Format,
    w: i32,
    h: i32,
    stride: i32,
}

impl EngineState {
    /// Record the announced geometry and (once) create the shm buffer.
    /// The `copy` itself does NOT happen here: screencopy v3 announces
    /// several buffer options (shm, dmabuf) and the request is legal
    /// only after `buffer_done` — sending it early makes compositors
    /// drop the frame silently (measured on niri; v1/v2 managers never
    /// send `buffer_done`, and `copy_after_announce` handles that).
    fn handle_buffer(&mut self, qh: &QueueHandle<Self>, fmt: Format, w: i32, h: i32, stride: i32) {
        if self
            .cur
            .as_ref()
            .is_some_and(|c| c.geometry.is_some() || c.failed)
        {
            return;
        }
        let Some(bpp) = shm_bytes_per_pixel(fmt) else {
            eprintln!(
                "[shotori] scroll: unsupported buffer format {fmt:?} ({w}x{h} stride {stride})"
            );
            return;
        };
        let reusable = self
            .buffer
            .as_ref()
            .is_some_and(|b| (fmt, w, h, stride) == (b.fmt, b.w, b.h, b.stride));
        let min_stride = i64::from(w) * bpp as i64;
        let size = i64::from(stride).saturating_mul(i64::from(h));
        if !reusable
            && (w <= 0
                || h <= 0
                || i64::from(stride) < min_stride
                || size <= 0
                || size > i64::from(i32::MAX))
        {
            self.fail_cur();
            eprintln!(
                "[shotori] scroll: impossible buffer geometry {w}x{h} stride {stride} ({fmt:?})"
            );
            return;
        }
        if !reusable {
            let size = size as u64;
            let file = match tempfile::tempfile() {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("[shotori] scroll: temp file failed: {e}");
                    self.fail_cur();
                    return;
                }
            };
            if let Err(e) = file.set_len(size) {
                eprintln!("[shotori] scroll: setting file length failed: {e}");
                self.fail_cur();
                return;
            }
            let mmap = match unsafe { memmap2::MmapMut::map_mut(&file) } {
                Ok(m) => m,
                Err(e) => {
                    eprintln!("[shotori] scroll: mmap failed: {e}");
                    self.fail_cur();
                    return;
                }
            };
            let Some(shm) = self.shm.as_ref() else {
                eprintln!("[shotori] scroll: no wl_shm global");
                self.fail_cur();
                return;
            };
            let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
            let buffer = pool.create_buffer(0, w, h, stride, fmt, qh, ());
            pool.destroy();
            if let Some(previous) = self.buffer.take() {
                previous.buffer.destroy();
            }
            self.buffer = Some(BufferCtx {
                mmap,
                buffer,
                fmt,
                w,
                h,
                stride,
            });
        }
        if let Some(c) = self.cur.as_mut() {
            c.geometry = Some((fmt, w, h, stride));
        }
    }

    fn copy_after_announce(&mut self, frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1) {
        let Some(c) = self.cur.as_mut() else {
            return;
        };
        if c.copied || c.failed {
            return;
        }
        if c.geometry.is_some()
            && let Some(bcx) = self.buffer.as_ref()
        {
            c.copied = true;
            frame.copy(&bcx.buffer);
        } else {
            c.failed = true;
        }
    }

    fn fail_cur(&mut self) {
        if let Some(c) = self.cur.as_mut() {
            c.failed = true;
        }
    }
}

macro_rules! noop_dispatch {
    ($($t:ty),* $(,)?) => { $(
        impl Dispatch<$t, ()> for EngineState {
            fn event(
                _: &mut Self,
                _: &$t,
                _: <$t as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
            }
        }
    )* };
}
noop_dispatch!(
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
);

impl Dispatch<wl_registry::WlRegistry, ()> for EngineState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_shm" => state.shm = Some(registry.bind(name, 1, qh, ())),
            "zwlr_screencopy_manager_v1" => {
                state.screencopy_version = version.min(3);
                state.screencopy = Some(registry.bind(name, state.screencopy_version, qh, ()));
            }
            "zxdg_output_manager_v1" => {
                state.xdg_manager = Some(registry.bind(name, version.min(3), qh, ()))
            }
            "wl_output" => {
                let output = registry.bind(name, version.min(4), qh, state.outputs.len());
                state.outputs.push(OutputInfo::new(output));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for EngineState {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.get_mut(*idx) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => crate::capture::record_name(&mut o.name, name, true),
            wl_output::Event::Geometry {
                x, y, transform, ..
            } => {
                o.logical_pos = (x, y);
                o.transform = transform
                    .into_result()
                    .unwrap_or(wl_output::Transform::Normal);
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for EngineState {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.get_mut(*idx) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::Name { name } => {
                crate::capture::record_name(&mut o.name, name, false)
            }
            zxdg_output_v1::Event::LogicalPosition { x, y } => o.logical_pos = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                o.logical_size = Some((width, height));
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for EngineState {
    fn event(
        state: &mut Self,
        frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                match format.into_result() {
                    Ok(fmt) => {
                        state.handle_buffer(qh, fmt, width as i32, height as i32, stride as i32)
                    }
                    Err(unknown) => {
                        if !state
                            .cur
                            .as_ref()
                            .is_some_and(|c| c.geometry.is_some() || c.failed)
                        {
                            eprintln!(
                                "[shotori] scroll: unsupported buffer format {unknown:?} ({width}x{height} stride {stride})"
                            );
                        }
                    }
                }
                if state.screencopy_version < 3 {
                    // v1/v2 managers never send buffer_done — the copy
                    // is legal the moment a buffer was announced (or fail
                    // immediately if the sole offer was unsupported).
                    state.copy_after_announce(frame);
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                state.copy_after_announce(frame);
            }
            zwlr_screencopy_frame_v1::Event::Flags { flags } => {
                if let Some(c) = state.cur.as_mut() {
                    c.y_invert = flags
                        .into_result()
                        .is_ok_and(|f| f.contains(zwlr_screencopy_frame_v1::Flags::YInvert));
                }
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                if let Some(c) = state.cur.as_mut() {
                    c.ready = true;
                }
            }
            zwlr_screencopy_frame_v1::Event::Failed => state.fail_cur(),
            _ => {}
        }
    }
}
