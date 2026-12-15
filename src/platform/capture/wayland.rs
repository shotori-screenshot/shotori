//! # Wayland event state machine: the Dispatch family for multi-output screencopy
//!
//! Orchestration lives in [`super::capture_all_outputs`]; this file is pure
//! "wiring": one [`Dispatch`] impl per bound protocol object, output state
//! keyed by registry index.

use std::os::fd::AsFd;

use anyhow::Context;

use wayland_client::{
    Connection, Dispatch, QueueHandle,
    protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool},
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::{self, ZxdgOutputManagerV1},
    zxdg_output_v1::{self, ZxdgOutputV1},
};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};

use super::Transform;

/// Map the protocol's transform onto the platform-neutral enum (the
/// word around `_90` semantics is preserved by pixels::rotate_rgba)
impl From<wl_output::Transform> for Transform {
    fn from(t: wl_output::Transform) -> Self {
        use wl_output::Transform as T;
        match t {
            T::Normal => Self::Normal,
            T::_90 => Self::Rot90,
            T::_180 => Self::Rot180,
            T::_270 => Self::Rot270,
            T::Flipped => Self::Flipped,
            T::Flipped90 => Self::Flipped90,
            T::Flipped180 => Self::Flipped180,
            T::Flipped270 => Self::Flipped270,
            _ => Self::Normal,
        }
    }
}

#[derive(Default)]
pub(super) struct App {
    pub shm: Option<wl_shm::WlShm>,
    pub manager: Option<ZwlrScreencopyManagerV1>,
    /// Negotiated zwlr_screencopy_manager_v1 version: v3+ completes its
    /// announcement batch with a buffer_done event, and copying earlier
    /// races the batch (same handling as scroll_capture.rs).
    pub screencopy_version: u32,
    /// xdg-output manager: the authoritative source for an output's
    /// LOGICAL geometry (true fractional scale + transform applied —
    /// wl_output only reports the integer-rounded scale)
    pub xdg_manager: Option<ZxdgOutputManagerV1>,
    /// All outputs in registry order (the index doubles as udata everywhere)
    pub outputs: Vec<OutputState>,
}

pub(super) struct OutputState {
    pub output: wl_output::WlOutput,
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    pub logical_pos: (i32, i32),
    /// Logical size from zxdg_output_v1 (true scale + transform); None
    /// until the event arrives (or ever, if the protocol is absent)
    pub logical_size: Option<(i32, i32)>,
    /// Unrotated current mode size (physical pixels) from `wl_output::Event::Mode`
    pub mode_size: Option<(u32, u32)>,
    /// Current mode refresh rate in mHz (`wl_output::Event::Mode`)
    pub refresh_mhz: Option<i32>,
    pub scale: f32,
    pub transform: Transform,
    pub frame: Option<FrameState>,
}

#[derive(Default)]
pub(super) struct FrameState {
    buffer: Option<PreparedBuffer>,
    y_invert: bool,
    failed: bool,
    ready: bool,
    /// v3 compositors may send buffer events twice (shm + dmabuf
    /// batches); copy_prepared must not copy twice.
    copied: bool,
}

// The layout and mapping belong to the same accepted offer.
struct PreparedBuffer {
    proxy: wl_buffer::WlBuffer,
    mmap: memmap2::MmapMut,
    format: wl_shm::Format,
    width: i32,
    height: i32,
    stride: i32,
}

impl PreparedBuffer {
    fn allocate(
        shm: Option<&wl_shm::WlShm>,
        qh: &QueueHandle<App>,
        format: wl_shm::Format,
        width: i32,
        height: i32,
        stride: i32,
        size: i32,
    ) -> anyhow::Result<Self> {
        let shm = shm.context("no wl_shm global")?;
        let file = tempfile::tempfile().context("creating shm file")?;
        file.set_len(size as u64).context("sizing shm file")?;
        // SAFETY: the file is private and sized once. Only the compositor
        // writes it, and we read the mapping only after Ready.
        let mmap = unsafe { memmap2::MmapMut::map_mut(&file) }.context("mapping shm file")?;
        let pool = shm.create_pool(file.as_fd(), size, qh, ());
        let proxy = pool.create_buffer(0, width, height, stride, format, qh, ());
        // wl_buffer keeps the pool storage alive, and mmap survives
        // closing our local file descriptor.
        pool.destroy();
        Ok(Self {
            proxy,
            mmap,
            format,
            width,
            height,
            stride,
        })
    }
}

impl FrameState {
    pub(super) fn expire(&mut self) -> bool {
        if self.ready || self.failed {
            return false;
        }
        self.fail();
        true
    }

    fn fail(&mut self) {
        self.failed = true;
        self.buffer = None;
    }

    /// Consume the mapping here so a quarter-turn never holds it alongside
    /// both the unrotated and rotated RGBA allocations.
    pub(super) fn into_rgba(self) -> anyhow::Result<(u32, u32, Vec<u8>)> {
        anyhow::ensure!(self.ready && !self.failed, "frame did not complete");
        let PreparedBuffer {
            mmap,
            format,
            width,
            height,
            stride,
            ..
        } = self.buffer.context("ready without a mapped buffer")?;
        let rgba =
            super::pixels::convert_to_rgba(&mmap, format, width, height, stride, self.y_invert);
        anyhow::ensure!(!rgba.is_empty(), "malformed pixels");
        Ok((width as u32, height as u32, rgba))
    }
}

impl App {
    /// Ignore outputs plugged in after the capture requests were issued.
    /// They have no frame and can never signal completion for this batch.
    pub fn all_frames_done(&self) -> bool {
        self.outputs
            .iter()
            .filter_map(|o| o.frame.as_ref())
            .all(|f| f.ready || f.failed)
    }

    fn frame_mut(&mut self, idx: usize) -> Option<&mut FrameState> {
        self.outputs.get_mut(idx)?.frame.as_mut()
    }

    fn handle_buffer(
        &mut self,
        idx: usize,
        qh: &QueueHandle<Self>,
        fmt: wl_shm::Format,
        w: i32,
        h: i32,
        stride: i32,
    ) {
        // The compositor may advertise multiple supported buffer formats (e.g.
        // ARGB8888 then XRGB8888, or a 10-bit HDR offer before an 8-bit one).
        // The wlr-screencopy protocol specifies that clients pick one and call
        // copy once per frame; ignore subsequent buffer events once a buffer is
        // prepared or after a fatal allocation error.
        let Some(frame) = self.outputs.get_mut(idx).and_then(|o| o.frame.as_mut()) else {
            return;
        };
        if frame.buffer.is_some() || frame.failed {
            return;
        }
        let Some(bpp) = super::shm_bytes_per_pixel(fmt) else {
            eprintln!(
                "[shotori] capture: unsupported buffer format {fmt:?} ({w}x{h} stride {stride})"
            );
            return;
        };
        let min_stride = i64::from(w) * bpp as i64;
        let size = i64::from(stride).saturating_mul(i64::from(h));
        if w <= 0
            || h <= 0
            || i64::from(stride) < min_stride
            || size <= 0
            || size > i64::from(i32::MAX)
        {
            eprintln!(
                "[shotori] capture: impossible buffer geometry {w}x{h} stride {stride} ({fmt:?})"
            );
            return;
        }
        // A bad offer can be followed by a usable one. Allocation
        // failures, in contrast, are terminal for this output alone.
        match PreparedBuffer::allocate(self.shm.as_ref(), qh, fmt, w, h, stride, size as i32) {
            Ok(buffer) => frame.buffer = Some(buffer),
            Err(err) => {
                eprintln!("[shotori] capture: {err:#}");
                frame.fail();
            }
        }
    }

    /// Issue the copy once the buffer is prepared — but only once per
    /// frame, and only after the compositor finished announcing (v3).
    /// If no supported buffer offer survived the announcement batch, mark
    /// this frame failed immediately instead of hanging until the deadline.
    fn copy_prepared(&mut self, frame: &ZwlrScreencopyFrameV1, idx: usize) {
        let Some(f) = self.frame_mut(idx) else {
            return;
        };
        if f.copied || f.failed {
            return;
        }
        if let Some(buffer) = f.buffer.as_ref() {
            f.copied = true;
            frame.copy(&buffer.proxy);
        } else {
            f.fail();
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for App {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_shm" => state.shm = Some(registry.bind(name, 1, qh, ())),
                "zwlr_screencopy_manager_v1" => {
                    state.screencopy_version = version.min(3);
                    state.manager = Some(registry.bind(name, version.min(3), qh, ()))
                }
                "zxdg_output_manager_v1" => {
                    state.xdg_manager = Some(registry.bind(name, version.min(3), qh, ()))
                }
                "wl_output" => {
                    // Bind all outputs; udata = index
                    let idx = state.outputs.len();
                    let output = registry.bind(name, version.min(4), qh, idx);
                    state.outputs.push(OutputState {
                        output,
                        name: String::new(),
                        description: String::new(),
                        make: String::new(),
                        model: String::new(),
                        logical_pos: (0, 0),
                        logical_size: None,
                        mode_size: None,
                        refresh_mhz: None,
                        scale: 1.,
                        transform: Transform::Normal,
                        frame: None,
                    });
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for App {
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
            wl_output::Event::Name { name } => o.name = name,
            wl_output::Event::Description { description } => o.description = description,
            wl_output::Event::Geometry {
                x,
                y,
                make,
                model,
                transform,
                ..
            } => {
                o.logical_pos = (x, y);
                o.make = make;
                o.model = model;
                o.transform = transform
                    .into_result()
                    .map(Transform::from)
                    .unwrap_or(Transform::Normal);
            }
            wl_output::Event::Mode {
                flags,
                width,
                height,
                refresh,
            } => {
                if flags
                    .into_result()
                    .is_ok_and(|f| f.contains(wl_output::Mode::Current))
                    && width > 0
                    && height > 0
                {
                    o.mode_size = Some((width as u32, height as u32));
                    if refresh > 0 {
                        o.refresh_mhz = Some(refresh);
                    }
                }
            }
            wl_output::Event::Scale { factor } => o.scale = (factor as f32).max(1.),
            _ => {}
        }
    }
}

// Invalid xdg geometry must take the same fallback as a missing
// extension, for both output probing and captured frames.
fn logical_size(width: i32, height: i32) -> Option<(i32, i32)> {
    (width > 0 && height > 0).then_some((width, height))
}

impl Dispatch<ZxdgOutputV1, usize> for App {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.get_mut(*idx) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::Name { name } if o.name.is_empty() => o.name = name,
            zxdg_output_v1::Event::Description { description } if o.description.is_empty() => {
                o.description = description;
            }
            zxdg_output_v1::Event::LogicalPosition { x, y } => o.logical_pos = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                o.logical_size = logical_size(width, height)
            }
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputManagerV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &ZxdgOutputManagerV1,
        _: zxdg_output_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for App {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for App {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for App {
    fn event(
        _: &mut Self,
        _: &ZwlrScreencopyManagerV1,
        _: zwlr_screencopy_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for App {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, usize> for App {
    fn event(
        state: &mut Self,
        frame: &ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        idx: &usize,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            // The compositor announces this frame's format/size/stride →
            // create the shm buffer and request the copy
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                match format.into_result() {
                    Ok(fmt) => state.handle_buffer(
                        *idx,
                        qh,
                        fmt,
                        width as i32,
                        height as i32,
                        stride as i32,
                    ),
                    Err(unknown) => {
                        if !state
                            .frame_mut(*idx)
                            .is_some_and(|f| f.buffer.is_some() || f.failed)
                        {
                            eprintln!(
                                "[shotori] capture: unsupported buffer format {unknown:?} ({width}x{height} stride {stride})"
                            );
                        }
                    }
                }
                if state.screencopy_version < 3 {
                    // v1/v2 managers never send buffer_done — the copy
                    // is legal the moment a buffer was prepared (or fail
                    // immediately if the sole offer was unsupported).
                    state.copy_prepared(frame, *idx);
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                // v3: the announcement batch is complete; copy may go.
                state.copy_prepared(frame, *idx);
            }
            zwlr_screencopy_frame_v1::Event::Flags { flags } => {
                if let Some(f) = state.frame_mut(*idx) {
                    f.y_invert = flags
                        .into_result()
                        .is_ok_and(|f| f.contains(zwlr_screencopy_frame_v1::Flags::YInvert));
                }
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                if let Some(f) = state.frame_mut(*idx) {
                    f.ready = true;
                }
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                if let Some(f) = state.frame_mut(*idx) {
                    f.fail();
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Connection, FrameState, PreparedBuffer, wl_buffer, wl_shm};
    use std::os::unix::net::UnixStream;
    use wayland_client::Proxy;

    #[test]
    fn invalid_output_size_falls_back_on_both_axes() {
        assert_eq!(super::logical_size(0, 800), None);
        assert_eq!(super::logical_size(1280, -1), None);
        assert_eq!(super::logical_size(1, 1), Some((1, 1)));
    }

    fn mapped_frame() -> anyhow::Result<FrameState> {
        let (socket, _peer) = UnixStream::pair()?;
        let conn = Connection::from_socket(socket)?;
        let mut mmap = memmap2::MmapMut::map_anon(8)?;
        mmap.copy_from_slice(&[3, 2, 1, 0, 6, 5, 4, 0]);
        Ok(FrameState {
            buffer: Some(PreparedBuffer {
                proxy: wl_buffer::WlBuffer::inert(conn.backend().downgrade()),
                mmap,
                format: wl_shm::Format::Xrgb8888,
                width: 1,
                height: 2,
                stride: 4,
            }),
            y_invert: true,
            ..FrameState::default()
        })
    }

    #[test]
    fn ready_mapping_survives_disconnect_and_preserves_flags() -> anyhow::Result<()> {
        let mut frame = mapped_frame()?;
        frame.ready = true;
        assert_eq!(frame.into_rgba()?, (1, 2, vec![4, 5, 6, 255, 1, 2, 3, 255]));
        Ok(())
    }

    #[test]
    fn timeout_preserves_completed_outputs_only() -> anyhow::Result<()> {
        let mut ready = mapped_frame()?;
        ready.ready = true;
        let mut pending = mapped_frame()?;
        assert!(!ready.expire());
        assert!(pending.expire());
        assert!(!pending.expire());
        assert!(pending.into_rgba().is_err());
        assert!(ready.into_rgba().is_ok());
        Ok(())
    }

    #[test]
    fn failure_releases_mapping_and_late_ready_cannot_revive_it() -> anyhow::Result<()> {
        let mut frame = mapped_frame()?;
        frame.fail();
        assert!(frame.buffer.is_none());
        frame.ready = true;
        assert!(frame.into_rgba().is_err());
        assert!(
            FrameState {
                ready: true,
                ..FrameState::default()
            }
            .into_rgba()
            .is_err()
        );
        Ok(())
    }
}
