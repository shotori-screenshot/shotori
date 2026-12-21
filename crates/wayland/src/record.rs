//! Zero-copy Wayland DMA-BUF region capture.
//!
//! Prefers `ext-image-copy-capture-v1` (modern staging protocol with explicit
//! DMA-BUF device/format/modifier constraints and damage-driven VFR) and falls
//! back to `zwlr-screencopy-manager-v1` v3 (`linux_dmabuf` + `copy_with_damage`).
//! Zero Vulkan or encoding dependencies live here.

use std::collections::{HashMap, VecDeque};
use std::os::fd::AsFd;
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail, ensure};
use platform::capture::Transform;
use platform::record::{
    DmabufCaptureSource, DmabufConstraints, DmabufFormat, ExportedDmabuf, FrameReady, RecordRegion,
    RecordStartupError, map_region_to_physical,
};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::ext::image_capture_source::v1::client::{
    ext_image_capture_source_v1, ext_output_image_capture_source_manager_v1,
};
use wayland_protocols::ext::image_copy_capture::v1::client::{
    ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1,
    ext_image_copy_capture_session_v1,
};
use wayland_protocols::wp::linux_dmabuf::zv1::client::{
    zwp_linux_buffer_params_v1, zwp_linux_dmabuf_v1,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
};

const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

fn map_wl_transform(t: wl_output::Transform) -> Transform {
    match t {
        wl_output::Transform::_90 => Transform::Rot90,
        wl_output::Transform::_180 => Transform::Rot180,
        wl_output::Transform::_270 => Transform::Rot270,
        wl_output::Transform::Flipped => Transform::Flipped,
        wl_output::Transform::Flipped90 => Transform::Flipped90,
        wl_output::Transform::Flipped180 => Transform::Flipped180,
        wl_output::Transform::Flipped270 => Transform::Flipped270,
        _ => Transform::Normal,
    }
}

fn parse_dev_t(bytes: &[u8]) -> Option<u64> {
    match bytes.len() {
        8 => Some(u64::from_ne_bytes(bytes.try_into().ok()?)),
        4 => Some(u64::from(u32::from_ne_bytes(bytes.try_into().ok()?))),
        _ => None,
    }
}

fn parse_modifiers(bytes: &[u8]) -> Vec<u64> {
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|&chunk| u64::from_ne_bytes(chunk))
        .collect()
}

fn compose_y_invert(transform: Transform) -> Transform {
    match transform {
        Transform::Normal => Transform::Flipped180,
        Transform::Rot90 => Transform::Flipped90,
        Transform::Rot180 => Transform::Flipped,
        Transform::Rot270 => Transform::Flipped270,
        Transform::Flipped => Transform::Rot180,
        Transform::Flipped90 => Transform::Rot90,
        Transform::Flipped180 => Transform::Normal,
        Transform::Flipped270 => Transform::Rot270,
    }
}

fn monotonic_now_ns() -> u64 {
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    (ts.tv_sec.max(0) as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec.max(0) as u64)
}

fn presentation_ns(tv_sec_hi: u32, tv_sec_lo: u32, tv_nsec: u32) -> Option<u64> {
    if tv_sec_hi == 0 && tv_sec_lo == 0 && tv_nsec == 0 {
        return None;
    }
    let secs = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
    Some(
        secs.saturating_mul(1_000_000_000)
            .saturating_add(u64::from(tv_nsec)),
    )
}

#[derive(Clone)]
struct OutputEntry {
    output: wl_output::WlOutput,
    name: String,
    logical_size: Option<(i32, i32)>,
    transform: Transform,
}

#[derive(Default)]
struct ExtFrameState {
    transform: Transform,
    pts_ns: Option<u64>,
    ready: bool,
    failed: Option<ExtFailure>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExtFailure {
    Retryable,
    ConstraintsChanged,
    Stopped,
}

#[derive(Default)]
struct WlrFrameState {
    dmabuf: Option<(u32, u32, u32)>, // (fourcc, width, height)
    buffer_done: bool,
    y_invert: bool,
    pts_ns: Option<u64>,
    ready: bool,
    failed: bool,
}

#[derive(Default)]
struct WaylandState {
    xdg_manager: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    dmabuf: Option<zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1>,
    dmabuf_version: u32,
    ext_source_mgr:
        Option<ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1>,
    ext_capture_mgr: Option<ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1>,
    wlr_screencopy: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,
    wlr_version: u32,
    outputs: Vec<OutputEntry>,

    // ext-image-copy-capture session constraints & frame state
    ext_buf_size: Option<(u32, u32)>,
    ext_device: Option<u64>,
    ext_formats: Vec<DmabufFormat>,
    ext_done: bool,
    ext_stopped: bool,
    ext_frame: Option<ExtFrameState>,

    // zwlr-screencopy fallback state
    wlr_frame: Option<WlrFrameState>,
}

macro_rules! noop_dispatch {
    ($($t:ty),* $(,)?) => { $(
        impl Dispatch<$t, ()> for WaylandState {
            fn event(
                _: &mut Self,
                _: &$t,
                _: <$t as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {}
        }
    )* };
}

noop_dispatch!(
    wl_buffer::WlBuffer,
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
    ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
);

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandState {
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
            "zxdg_output_manager_v1" => {
                state.xdg_manager = Some(registry.bind(name, version.min(3), qh, ()));
            }
            "zwp_linux_dmabuf_v1" => {
                let v = version.min(5);
                if v >= 2 {
                    state.dmabuf_version = v;
                    state.dmabuf = Some(registry.bind(name, v, qh, ()));
                }
            }
            "ext_output_image_capture_source_manager_v1" => {
                state.ext_source_mgr = Some(registry.bind(name, version.min(1), qh, ()));
            }
            "ext_image_copy_capture_manager_v1" => {
                state.ext_capture_mgr = Some(registry.bind(name, version.min(1), qh, ()));
            }
            "zwlr_screencopy_manager_v1" => {
                let v = version.min(3);
                state.wlr_version = v;
                state.wlr_screencopy = Some(registry.bind(name, v, qh, ()));
            }
            "wl_output" => {
                let output = registry.bind(name, version.min(4), qh, state.outputs.len());
                state.outputs.push(OutputEntry {
                    output,
                    name: String::new(),
                    logical_size: None,
                    transform: Transform::Normal,
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for WaylandState {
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
            wl_output::Event::Name { name } => {
                crate::capture::record_name(&mut o.name, name, true);
            }
            wl_output::Event::Geometry { transform, .. } => {
                o.transform = transform
                    .into_result()
                    .map(map_wl_transform)
                    .unwrap_or(Transform::Normal);
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for WaylandState {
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
                crate::capture::record_name(&mut o.name, name, false);
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                o.logical_size = Some((width, height));
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1, ()>
    for WaylandState
{
    fn event(
        state: &mut Self,
        _: &ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                if state.ext_done {
                    state.ext_formats.clear();
                    state.ext_done = false;
                }
                state.ext_buf_size = Some((width, height));
            }
            ext_image_copy_capture_session_v1::Event::DmabufDevice { device } => {
                if state.ext_done {
                    state.ext_formats.clear();
                    state.ext_done = false;
                }
                state.ext_device = parse_dev_t(&device);
            }
            ext_image_copy_capture_session_v1::Event::DmabufFormat { format, modifiers } => {
                if state.ext_done {
                    state.ext_formats.clear();
                    state.ext_done = false;
                }
                let mods = parse_modifiers(&modifiers);
                if let Some(existing) = state.ext_formats.iter_mut().find(|f| f.fourcc == format) {
                    existing.modifiers.extend(mods);
                } else {
                    state.ext_formats.push(DmabufFormat {
                        fourcc: format,
                        modifiers: mods,
                    });
                }
            }
            ext_image_copy_capture_session_v1::Event::Done => {
                state.ext_done = true;
            }
            ext_image_copy_capture_session_v1::Event::Stopped => {
                state.ext_stopped = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(f) = state.ext_frame.as_mut() else {
            return;
        };
        match event {
            ext_image_copy_capture_frame_v1::Event::Transform { transform } => {
                f.transform = transform
                    .into_result()
                    .map(map_wl_transform)
                    .unwrap_or(Transform::Normal);
            }
            ext_image_copy_capture_frame_v1::Event::PresentationTime {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                f.pts_ns = presentation_ns(tv_sec_hi, tv_sec_lo, tv_nsec);
            }
            ext_image_copy_capture_frame_v1::Event::Ready => {
                f.ready = true;
            }
            ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                f.failed = Some(match reason.into_result() {
                    Ok(ext_image_copy_capture_frame_v1::FailureReason::Stopped) => {
                        ExtFailure::Stopped
                    }
                    Ok(ext_image_copy_capture_frame_v1::FailureReason::BufferConstraints) => {
                        ExtFailure::ConstraintsChanged
                    }
                    _ => ExtFailure::Retryable,
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(f) = state.wlr_frame.as_mut() else {
            return;
        };
        match event {
            zwlr_screencopy_frame_v1::Event::LinuxDmabuf {
                format,
                width,
                height,
            } => {
                f.dmabuf = Some((format, width, height));
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                f.buffer_done = true;
            }
            zwlr_screencopy_frame_v1::Event::Flags { flags } => {
                f.y_invert = flags
                    .into_result()
                    .is_ok_and(|fl| fl.contains(zwlr_screencopy_frame_v1::Flags::YInvert));
            }
            zwlr_screencopy_frame_v1::Event::Ready {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                f.pts_ns = presentation_ns(tv_sec_hi, tv_sec_lo, tv_nsec);
                f.ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                f.failed = true;
            }
            _ => {}
        }
    }
}

enum CaptureMode {
    Ext {
        source: ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        session: ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
        in_flight: Option<(
            ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
            u32,
        )>,
    },
    Wlr {
        manager: zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
        output: wl_output::WlOutput,
        show_cursor: bool,
        expected_fourcc: u32,
        output_transform: Transform,
        in_flight: Option<(
            zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
            u32,
            bool, // copy_with_damage issued
        )>,
    },
}

struct WaylandDmabufSource {
    conn: Connection,
    queue: wayland_client::EventQueue<WaylandState>,
    state: WaylandState,
    dmabuf: zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    constraints: DmabufConstraints,
    buffers: HashMap<u32, (wl_buffer::WlBuffer, ExportedDmabuf)>,
    free_buffers: VecDeque<u32>,
    mode: CaptureMode,
}

impl Drop for WaylandDmabufSource {
    fn drop(&mut self) {
        match &mut self.mode {
            CaptureMode::Ext {
                source,
                session,
                in_flight,
            } => {
                if let Some((frame, _)) = in_flight.take() {
                    frame.destroy();
                }
                session.destroy();
                source.destroy();
            }
            CaptureMode::Wlr { in_flight, .. } => {
                if let Some((frame, _, _)) = in_flight.take() {
                    frame.destroy();
                }
            }
        }
        for (_, (buf, _)) in self.buffers.drain() {
            buf.destroy();
        }
        drop(self.conn.flush());
    }
}

/// Open a zero-copy Wayland DMA-BUF capture source on `output` cropped to `region`.
pub(crate) fn open(
    output: &str,
    region: RecordRegion,
    show_cursor: bool,
) -> Result<Box<dyn DmabufCaptureSource>, RecordStartupError> {
    if region.width < RecordRegion::MIN_DIM || region.height < RecordRegion::MIN_DIM {
        return Err(RecordStartupError::SelectionTooSmall);
    }

    let conn = Connection::connect_to_env().context("connecting to Wayland compositor")?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let mut state = WaylandState::default();
    crate::wayland_wait::roundtrip(&conn, &mut queue, &mut state)
        .context("discovering Wayland globals")?;

    if let Some(xdg) = state.xdg_manager.clone() {
        let proxies: Vec<_> = state
            .outputs
            .iter()
            .enumerate()
            .map(|(i, o)| xdg.get_xdg_output(&o.output, &qh, i))
            .collect();
        let res = crate::wayland_wait::roundtrip(&conn, &mut queue, &mut state)
            .context("querying Wayland output geometry");
        for proxy in proxies {
            proxy.destroy();
        }
        res?;
    }

    let dmabuf = state
        .dmabuf
        .clone()
        .ok_or_else(|| RecordStartupError::Unsupported("zwp_linux_dmabuf_v1".into()))?;

    let mut matches = state
        .outputs
        .iter()
        .filter(|o| !o.name.is_empty() && o.name == output);
    let target = matches
        .next()
        .ok_or_else(|| RecordStartupError::Other(anyhow!("output {output} not found")))?
        .clone();
    if matches.next().is_some() {
        return Err(RecordStartupError::Other(anyhow!(
            "ambiguous output {output}"
        )));
    }
    let logical_size = target.logical_size.ok_or_else(|| {
        RecordStartupError::Other(anyhow!(
            "no logical size for {output} (zxdg_output_v1 missing)"
        ))
    })?;
    if !region.fits(logical_size.0, logical_size.1) {
        return Err(RecordStartupError::OutsideOutput);
    }

    // Prefer ext-image-copy-capture-v1 when advertised.
    if let (Some(source_mgr), Some(capture_mgr)) =
        (state.ext_source_mgr.clone(), state.ext_capture_mgr.clone())
    {
        state.ext_buf_size = None;
        state.ext_device = None;
        state.ext_formats.clear();
        state.ext_done = false;
        state.ext_stopped = false;
        let source = source_mgr.create_source(&target.output, &qh, ());
        let options = if show_cursor {
            ext_image_copy_capture_manager_v1::Options::PaintCursors
        } else {
            ext_image_copy_capture_manager_v1::Options::empty()
        };
        let session = capture_mgr.create_session(&source, options, &qh, ());
        let settled = crate::wayland_wait::dispatch_until(
            &conn,
            &mut queue,
            &mut state,
            Duration::from_secs(3),
            |s| s.ext_done || s.ext_stopped,
        )
        .context("waiting for ext-image-copy-capture constraints")?;
        if !settled || state.ext_stopped {
            session.destroy();
            source.destroy();
            return Err(RecordStartupError::Other(anyhow!(
                "ext-image-copy-capture session failed during negotiation"
            )));
        }
        let Some((buf_w, buf_h)) = state.ext_buf_size else {
            session.destroy();
            source.destroy();
            return Err(RecordStartupError::Other(anyhow!(
                "compositor did not advertise buffer_size"
            )));
        };
        if state.ext_formats.is_empty() {
            session.destroy();
            source.destroy();
            return Err(RecordStartupError::Unsupported(
                "ext-image-copy-capture DMA-BUF formats".into(),
            ));
        }
        let upright_size = pixels::rotated_size(buf_w, buf_h, target.transform);
        let Some(crop) = map_region_to_physical(region, logical_size, upright_size) else {
            session.destroy();
            source.destroy();
            return Err(RecordStartupError::SelectionTooSmall);
        };
        let constraints = DmabufConstraints {
            logical_size,
            upright_size,
            width: buf_w,
            height: buf_h,
            crop,
            device: state.ext_device,
            formats: std::mem::take(&mut state.ext_formats),
        };
        return Ok(Box::new(WaylandDmabufSource {
            conn,
            queue,
            state,
            dmabuf,
            constraints,
            buffers: HashMap::new(),
            free_buffers: VecDeque::new(),
            mode: CaptureMode::Ext {
                source,
                session,
                in_flight: None,
            },
        }));
    }

    // Fallback: zwlr-screencopy-manager-v1 v3 with linux_dmabuf.
    let manager = state
        .wlr_screencopy
        .clone()
        .filter(|_| state.wlr_version >= 3)
        .ok_or_else(|| {
            RecordStartupError::Unsupported(
                "ext-image-copy-capture-v1 or zwlr-screencopy-manager-v1 v3".into(),
            )
        })?;

    state.wlr_frame = Some(WlrFrameState::default());
    let probe = manager.capture_output(i32::from(show_cursor), &target.output, &qh, ());
    let settled = crate::wayland_wait::dispatch_until(
        &conn,
        &mut queue,
        &mut state,
        Duration::from_secs(3),
        |s| {
            s.wlr_frame
                .as_ref()
                .is_some_and(|f| f.buffer_done || f.failed)
        },
    )
    .context("probing zwlr-screencopy DMA-BUF constraints")?;
    probe.destroy();
    let probe_state = state.wlr_frame.take().unwrap_or_default();
    if !settled || probe_state.failed {
        return Err(RecordStartupError::Other(anyhow!(
            "zwlr-screencopy probe failed"
        )));
    }
    let Some((fourcc, buf_w, buf_h)) = probe_state.dmabuf else {
        return Err(RecordStartupError::Unsupported(
            "zwlr-screencopy linux_dmabuf".into(),
        ));
    };
    let upright_size = pixels::rotated_size(buf_w, buf_h, target.transform);
    let Some(crop) = map_region_to_physical(region, logical_size, upright_size) else {
        return Err(RecordStartupError::SelectionTooSmall);
    };
    let constraints = DmabufConstraints {
        logical_size,
        upright_size,
        width: buf_w,
        height: buf_h,
        crop,
        device: None,
        formats: vec![DmabufFormat {
            fourcc,
            modifiers: vec![DRM_FORMAT_MOD_INVALID],
        }],
    };
    Ok(Box::new(WaylandDmabufSource {
        conn,
        queue,
        state,
        dmabuf,
        constraints,
        buffers: HashMap::new(),
        free_buffers: VecDeque::new(),
        mode: CaptureMode::Wlr {
            manager,
            output: target.output,
            show_cursor,
            expected_fourcc: fourcc,
            output_transform: target.transform,
            in_flight: None,
        },
    }))
}

// Wayland ready can precede completion of the compositor GPU writes.
// Vulkan queue-family acquisition alone does not wait on implicit DMA-BUF
// fences. Reading too early can resurrect a grip from a previous slot use.
fn wait_for_writes(
    buffers: &HashMap<u32, (wl_buffer::WlBuffer, ExportedDmabuf)>,
    id: u32,
) -> anyhow::Result<()> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let (_, buffer) = buffers.get(&id).context("unknown capture slot")?;
    for (fd, _) in &buffer.planes {
        let mut fds = [PollFd::new(fd, PollFlags::IN)];
        let limit = Timespec {
            tv_sec: 1,
            tv_nsec: 0,
        };
        loop {
            match poll(&mut fds, Some(&limit)) {
                Err(rustix::io::Errno::INTR) => continue,
                result => {
                    ensure!(
                        result? > 0 && fds[0].revents().contains(PollFlags::IN),
                        "DMA-BUF write fence did not signal"
                    );
                    break;
                }
            }
        }
    }
    Ok(())
}

impl DmabufCaptureSource for WaylandDmabufSource {
    fn constraints(&self) -> &DmabufConstraints {
        &self.constraints
    }

    fn register_buffer(&mut self, buffer: ExportedDmabuf) -> anyhow::Result<()> {
        ensure!(
            buffer.width == self.constraints.width && buffer.height == self.constraints.height,
            "registered DMA-BUF dimensions {}x{} do not match session {}x{}",
            buffer.width,
            buffer.height,
            self.constraints.width,
            self.constraints.height
        );
        ensure!(
            !buffer.planes.is_empty(),
            "registered DMA-BUF has zero planes"
        );
        ensure!(
            !self.buffers.contains_key(&buffer.id),
            "DMA-BUF slot {} is already registered",
            buffer.id
        );
        let qh = self.queue.handle();
        let params = self.dmabuf.create_params(&qh, ());
        let mod_hi = (buffer.modifier >> 32) as u32;
        let mod_lo = buffer.modifier as u32;
        for (idx, (fd, meta)) in buffer.planes.iter().enumerate() {
            params.add(
                fd.as_fd(),
                idx as u32,
                meta.offset,
                meta.stride,
                mod_hi,
                mod_lo,
            );
        }
        let wl_buf = params.create_immed(
            buffer.width as i32,
            buffer.height as i32,
            buffer.fourcc,
            zwp_linux_buffer_params_v1::Flags::empty(),
            &qh,
            (),
        );
        params.destroy();
        crate::wayland_wait::roundtrip(&self.conn, &mut self.queue, &mut self.state)
            .context("validating imported DMA-BUF wl_buffer")?;
        self.free_buffers.push_back(buffer.id);
        self.buffers.insert(buffer.id, (wl_buf, buffer));
        Ok(())
    }

    fn frame_pending(&self) -> bool {
        match &self.mode {
            CaptureMode::Ext { in_flight, .. } => in_flight.is_some(),
            CaptureMode::Wlr { in_flight, .. } => in_flight.is_some(),
        }
    }

    fn next_frame(&mut self, timeout: Duration) -> anyhow::Result<Option<FrameReady>> {
        let qh = self.queue.handle();
        match &mut self.mode {
            CaptureMode::Ext {
                session, in_flight, ..
            } => {
                if self.state.ext_stopped {
                    bail!("ext-image-copy-capture session stopped");
                }
                if in_flight.is_none() {
                    let buffer_id = self
                        .free_buffers
                        .pop_front()
                        .context("no free DMA-BUF slots available for capture")?;
                    let (wl_buf, _) = self
                        .buffers
                        .get(&buffer_id)
                        .context("registered wl_buffer missing for slot")?;
                    self.state.ext_frame = Some(ExtFrameState::default());
                    let frame = session.create_frame(&qh, ());
                    frame.attach_buffer(wl_buf);
                    frame.damage_buffer(
                        0,
                        0,
                        self.constraints.width as i32,
                        self.constraints.height as i32,
                    );
                    frame.capture();
                    *in_flight = Some((frame, buffer_id));
                }

                let done = crate::wayland_wait::dispatch_until(
                    &self.conn,
                    &mut self.queue,
                    &mut self.state,
                    timeout,
                    |s| {
                        s.ext_stopped
                            || s.ext_frame
                                .as_ref()
                                .is_some_and(|f| f.ready || f.failed.is_some())
                    },
                )
                .context("waiting for ext-image-copy-capture frame")?;
                if !done {
                    return Ok(None);
                }
                let Some((frame, buffer_id)) = in_flight.take() else {
                    return Ok(None);
                };
                frame.destroy();
                let fstate = self.state.ext_frame.take().unwrap_or_default();
                if self.state.ext_stopped || fstate.failed == Some(ExtFailure::Stopped) {
                    bail!("ext-image-copy-capture session stopped");
                }
                if let Some(reason) = fstate.failed {
                    self.free_buffers.push_back(buffer_id);
                    if reason == ExtFailure::ConstraintsChanged {
                        bail!("compositor buffer constraints changed mid-recording");
                    }
                    return Ok(None);
                }
                let pts_ns = fstate.pts_ns.unwrap_or_else(monotonic_now_ns);
                wait_for_writes(&self.buffers, buffer_id)?;
                Ok(Some(FrameReady {
                    buffer_id,
                    pts_ns,
                    transform: fstate.transform,
                }))
            }
            CaptureMode::Wlr {
                manager,
                output,
                show_cursor,
                expected_fourcc,
                output_transform,
                in_flight,
            } => {
                if in_flight.is_none() {
                    let buffer_id = self
                        .free_buffers
                        .pop_front()
                        .context("no free DMA-BUF slots available for capture")?;
                    self.state.wlr_frame = Some(WlrFrameState::default());
                    let frame = manager.capture_output(i32::from(*show_cursor), output, &qh, ());
                    *in_flight = Some((frame, buffer_id, false));
                }

                let buf_id_copy = in_flight.as_ref().map(|(_, id, _)| *id);
                let wl_buf = buf_id_copy
                    .and_then(|id| self.buffers.get(&id))
                    .map(|(wl, _)| wl);
                let deadline = Instant::now() + timeout;
                loop {
                    if !in_flight.as_ref().is_some_and(|(_, _, c)| *c)
                        && self
                            .state
                            .wlr_frame
                            .as_ref()
                            .is_some_and(|f| f.buffer_done && !f.failed)
                    {
                        let actual = self.state.wlr_frame.as_ref().and_then(|f| f.dmabuf);
                        let expected = Some((
                            *expected_fourcc,
                            self.constraints.width,
                            self.constraints.height,
                        ));
                        if actual != expected {
                            if let Some((frame, buffer_id, _)) = in_flight.take() {
                                frame.destroy();
                                self.free_buffers.push_back(buffer_id);
                            }
                            self.state.wlr_frame = None;
                            bail!(
                                "zwlr-screencopy buffer format changed mid-recording: expected {expected:?}, got {actual:?}"
                            );
                        }
                        if let Some((frame, _, c)) = in_flight.as_mut()
                            && let Some(buf) = wl_buf
                        {
                            frame.copy_with_damage(buf);
                            *c = true;
                            self.conn
                                .flush()
                                .context("flushing zwlr-screencopy copy request")?;
                        }
                    }
                    let issued = in_flight.as_ref().is_some_and(|(_, _, c)| *c);
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    let done = crate::wayland_wait::dispatch_until(
                        &self.conn,
                        &mut self.queue,
                        &mut self.state,
                        remaining,
                        |s| {
                            s.wlr_frame
                                .as_ref()
                                .is_some_and(|f| f.ready || f.failed || (!issued && f.buffer_done))
                        },
                    )
                    .context("waiting for zwlr-screencopy frame")?;
                    if self
                        .state
                        .wlr_frame
                        .as_ref()
                        .is_some_and(|f| f.ready || f.failed)
                    {
                        break;
                    }
                    if !done || Instant::now() >= deadline {
                        if !in_flight.as_ref().is_some_and(|(_, _, c)| *c)
                            && self
                                .state
                                .wlr_frame
                                .as_ref()
                                .is_some_and(|f| f.buffer_done && !f.failed)
                            && let Some((frame, _, c)) = in_flight.as_mut()
                            && let Some(buf) = wl_buf
                        {
                            let actual = self.state.wlr_frame.as_ref().and_then(|f| f.dmabuf);
                            let expected = Some((
                                *expected_fourcc,
                                self.constraints.width,
                                self.constraints.height,
                            ));
                            if actual == expected {
                                frame.copy_with_damage(buf);
                                *c = true;
                                self.conn
                                    .flush()
                                    .context("flushing zwlr-screencopy copy request")?;
                            }
                        }
                        return Ok(None);
                    }
                }
                let Some((frame, buffer_id, _)) = in_flight.take() else {
                    return Ok(None);
                };
                frame.destroy();
                let fstate = self.state.wlr_frame.take().unwrap_or_default();
                if fstate.failed {
                    self.free_buffers.push_back(buffer_id);
                    return Ok(None);
                }
                let pts_ns = fstate.pts_ns.unwrap_or_else(monotonic_now_ns);
                let transform = if fstate.y_invert {
                    compose_y_invert(*output_transform)
                } else {
                    *output_transform
                };
                wait_for_writes(&self.buffers, buffer_id)?;
                Ok(Some(FrameReady {
                    buffer_id,
                    pts_ns,
                    transform,
                }))
            }
        }
    }

    fn release_buffer(&mut self, buffer_id: u32) -> anyhow::Result<()> {
        ensure!(
            self.buffers.contains_key(&buffer_id),
            "unknown DMA-BUF slot {buffer_id}"
        );
        let is_in_flight = match &self.mode {
            CaptureMode::Ext { in_flight, .. } => {
                in_flight.as_ref().is_some_and(|(_, id)| *id == buffer_id)
            }
            CaptureMode::Wlr { in_flight, .. } => in_flight
                .as_ref()
                .is_some_and(|(_, id, _)| *id == buffer_id),
        };
        ensure!(
            !is_in_flight,
            "cannot release DMA-BUF slot {buffer_id} while still in flight"
        );
        ensure!(
            !self.free_buffers.contains(&buffer_id),
            "DMA-BUF slot {buffer_id} is already free"
        );
        self.free_buffers.push_back(buffer_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presentation_ns_treats_zero_as_missing() {
        assert_eq!(presentation_ns(0, 0, 0), None);
        assert_eq!(presentation_ns(0, 2, 500), Some(2_000_000_500));
    }

    #[test]
    fn compose_y_invert_matches_rotate_rgba_for_all_transforms() {
        let w = 3u32;
        let h = 2u32;
        let mut grid = Vec::new();
        for y in 0..h {
            for x in 0..w {
                grid.extend_from_slice(&[x as u8 * 10 + y as u8, 0, 0, 255]);
            }
        }
        let flipped_src = pixels::rotate_rgba(grid.clone(), w, h, Transform::Flipped180);
        for t in [
            Transform::Normal,
            Transform::Rot90,
            Transform::Rot180,
            Transform::Rot270,
            Transform::Flipped,
            Transform::Flipped90,
            Transform::Flipped180,
            Transform::Flipped270,
        ] {
            let expected = pixels::rotate_rgba(flipped_src.clone(), w, h, t);
            let actual = pixels::rotate_rgba(grid.clone(), w, h, compose_y_invert(t));
            assert_eq!(actual, expected, "mismatch for {t:?}");
        }
    }
}
