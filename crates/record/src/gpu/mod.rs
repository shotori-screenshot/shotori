//! Zero-copy Linux Vulkan preprocessing + H.264 hardware encoding pipeline.

mod context;
mod convert;
mod encode_h264;

use std::sync::Arc;
use std::time::{Duration, Instant};

use platform::record::{DmabufCaptureSource, EncodedPacket, VideoCodec, VideoConfig};

use crate::PacketSource;
use context::VulkanContext;
use convert::Nv12Converter;
use encode_h264::H264Encoder;

const DMABUF_RING_SIZE: u32 = 3;

/// Match captured pixels to the border the compositor actually presented.
pub enum CropUpdate {
    Moving,
    Presented { pts_ns: u64, origin: (i32, i32) },
    Positioned((i32, i32)),
}

#[derive(Default)]
struct CropTracker {
    moving: bool,
    discard_pending: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum CropDecision {
    Keep,
    Sample((i32, i32)),
    Drop,
    Settled((i32, i32)),
}

impl CropTracker {
    // Called before requesting a new frame. A paused worker can wake up to
    // several old positions, including an evicted Moving event.
    fn drain(
        &mut self,
        updates: &async_channel::Receiver<CropUpdate>,
        pending: bool,
    ) -> Option<(i32, i32)> {
        let mut settled = None;
        while let Ok(update) = updates.try_recv() {
            match update {
                CropUpdate::Moving | CropUpdate::Presented { .. } => self.moving = true,
                CropUpdate::Positioned(origin) => {
                    self.moving = false;
                    self.discard_pending = pending;
                    settled = Some(origin);
                }
            }
        }
        settled
    }

    fn resolve(
        &mut self,
        updates: &async_channel::Receiver<CropUpdate>,
        frame_ns: u64,
        timeout: Duration,
    ) -> CropDecision {
        if std::mem::take(&mut self.discard_pending) {
            return CropDecision::Drop;
        }
        if !self.moving && updates.is_empty() {
            return CropDecision::Keep;
        }
        // Feedback arrives on a different Wayland connection, usually on
        // GTK's next tick. Only the worker waits, bounded by its poll budget.
        let start = Instant::now();
        loop {
            match updates.try_recv() {
                Ok(CropUpdate::Moving) => self.moving = true,
                Ok(CropUpdate::Positioned(origin)) => {
                    self.moving = false;
                    // This request predates the settled position.
                    return CropDecision::Settled(origin);
                }
                Ok(CropUpdate::Presented { pts_ns, origin }) => {
                    self.moving = true;
                    // On Sway the capture timestamp precedes presentation
                    // feedback by a fraction of a millisecond. Reject adjacent
                    // refreshes rather than burning a stale border into video.
                    if pts_ns.abs_diff(frame_ns) <= 3_000_000 {
                        return CropDecision::Sample(origin);
                    }
                    if pts_ns > frame_ns {
                        return CropDecision::Drop;
                    }
                }
                Err(_) if start.elapsed() >= timeout => return CropDecision::Drop,
                Err(_) => std::thread::sleep(Duration::from_millis(1)),
            }
        }
    }
}

/// Combines a Wayland DMA-BUF capture source with Vulkan Compute RGB→NV12
/// conversion and Vulkan Video H.264 hardware encoding.
pub struct WaylandVulkanSource {
    capture: Box<dyn DmabufCaptureSource>,
    converter: Nv12Converter,
    moves: Option<async_channel::Receiver<CropUpdate>>,
    encoder: H264Encoder,
    config: VideoConfig,
    force_next_idr: bool,
    tracker: CropTracker,
    min_interval_ns: u64,
    last_encoded_pts_ns: Option<u64>,
}

impl WaylandVulkanSource {
    /// Keep movement separate from lifecycle commands so a burst of pointer
    /// events can never evict a stop request.
    pub fn with_moves(mut self, moves: async_channel::Receiver<CropUpdate>) -> Self {
        self.moves = Some(moves);
        self
    }

    /// Initialize Vulkan on the compositor's DRM device (when advertised),
    /// allocate a 3-slot DMA-BUF ring directly on the encoder GPU, register all
    /// slots with `capture`, and prepare compute + H.264 encode pipelines.
    pub fn open(mut capture: Box<dyn DmabufCaptureSource>, max_fps: u32) -> anyhow::Result<Self> {
        let constraints = capture.constraints().clone();
        let mut ctx = VulkanContext::new(constraints.device)?;
        let exported = Arc::get_mut(&mut ctx)
            .ok_or_else(|| anyhow::anyhow!("Vulkan context unexpectedly shared during init"))?
            .allocate_dmabuf_ring(&constraints, DMABUF_RING_SIZE)?;
        for buf in exported {
            capture.register_buffer(buf)?;
        }

        let fps = max_fps.max(1);
        let encoder = H264Encoder::new(
            ctx.clone(),
            (constraints.crop.width, constraints.crop.height),
            fps,
        )?;
        let converter = Nv12Converter::new(
            ctx,
            (constraints.width, constraints.height),
            constraints.crop,
            encoder.coded_size(),
        )?;

        let config = VideoConfig {
            codec: VideoCodec::H264,
            width: constraints.crop.width,
            height: constraints.crop.height,
            max_fps: fps,
            sps: encoder.sps().to_vec(),
            pps: encoder.pps().to_vec(),
        };

        // 85% tolerance lets 60fps pacing catch vsync ticks near 16.6ms without
        // dropping legitimate frames while filtering 100Hz/144Hz extras.
        let min_interval_ns = (1_000_000_000u64 / u64::from(fps)) * 85 / 100;

        Ok(Self {
            capture,
            converter,
            moves: None,
            encoder,
            config,
            force_next_idr: false,
            tracker: CropTracker::default(),
            min_interval_ns,
            last_encoded_pts_ns: None,
        })
    }
}

impl PacketSource for WaylandVulkanSource {
    fn config(&self) -> VideoConfig {
        self.config.clone()
    }

    fn request_keyframe(&mut self) {
        self.force_next_idr = true;
    }

    fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>> {
        if let Some(moves) = &self.moves
            && let Some(origin) = self.tracker.drain(moves, self.capture.frame_pending())
        {
            let crop = self.capture.constraints().moved_crop(origin);
            self.converter.set_origin(crop.x, crop.y);
        }
        let Some(frame) = self.capture.next_frame(timeout)? else {
            self.tracker.discard_pending &= self.capture.frame_pending();
            return Ok(None);
        };
        if let Some(moves) = &self.moves {
            let decision = self.tracker.resolve(moves, frame.pts_ns, timeout);
            if let CropDecision::Sample(origin) | CropDecision::Settled(origin) = decision {
                let crop = self.capture.constraints().moved_crop(origin);
                self.converter.set_origin(crop.x, crop.y);
            }
            if matches!(decision, CropDecision::Drop | CropDecision::Settled(_)) {
                self.capture.release_buffer(frame.buffer_id)?;
                return Ok(None);
            }
        }
        if !self.force_next_idr
            && self
                .last_encoded_pts_ns
                .is_some_and(|prev| frame.pts_ns.saturating_sub(prev) < self.min_interval_ns)
        {
            self.capture.release_buffer(frame.buffer_id)?;
            return Ok(None);
        }
        let force_idr = std::mem::take(&mut self.force_next_idr);
        let encode_result = self
            .converter
            .convert(frame.buffer_id, self.encoder.input_image(), frame.transform)
            .and_then(|sem| self.encoder.encode_frame(sem, force_idr));
        if encode_result.is_err() {
            // Ensure neither queue can still read the DMA-BUF slot before returning
            // it to the compositor for reuse.
            self.converter.wait_idle();
            self.encoder.wait_idle();
        }
        let release_result = self.capture.release_buffer(frame.buffer_id);
        let (data, keyframe) = encode_result?;
        release_result?;
        self.last_encoded_pts_ns = Some(frame.pts_ns);
        Ok(Some(EncodedPacket {
            pts_ns: frame.pts_ns,
            keyframe,
            data,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_crop_uses_the_presented_origin_and_rejects_unmatched_frames() {
        let (tx, rx) = async_channel::bounded(4);
        let mut tracker = CropTracker::default();
        tx.try_send(CropUpdate::Moving).unwrap();
        for (pts_ns, x) in [(8_000_000, 1), (16_250_000, 2), (24_000_000, 3)] {
            tx.try_send(CropUpdate::Presented {
                pts_ns,
                origin: (x, 0),
            })
            .unwrap();
        }
        assert_eq!(
            tracker.resolve(&rx, 16_000_000, Duration::ZERO),
            CropDecision::Sample((2, 0))
        );
        assert_eq!(
            tracker.resolve(&rx, 18_000_000, Duration::ZERO),
            CropDecision::Drop
        );
        assert_eq!(
            tracker.resolve(&rx, 25_000_000, Duration::ZERO),
            CropDecision::Drop
        );
        tx.try_send(CropUpdate::Positioned((4, 0))).unwrap();
        assert_eq!(
            tracker.resolve(&rx, 27_000_000, Duration::ZERO),
            CropDecision::Settled((4, 0))
        );
        assert_eq!(
            tracker.resolve(&rx, 32_000_000, Duration::ZERO),
            CropDecision::Keep
        );
    }

    #[test]
    fn resume_discards_an_outstanding_request_after_a_move() {
        let (tx, rx) = async_channel::bounded(1);
        let mut tracker = CropTracker::default();
        tx.try_send(CropUpdate::Positioned((5, 8))).unwrap();
        assert_eq!(tracker.drain(&rx, true), Some((5, 8)));
        assert_eq!(tracker.resolve(&rx, 0, Duration::ZERO), CropDecision::Drop);
        assert_eq!(tracker.resolve(&rx, 1, Duration::ZERO), CropDecision::Keep);
    }
}
