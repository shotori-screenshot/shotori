//! Zero-copy Linux Vulkan preprocessing + H.264 hardware encoding pipeline.

mod context;
mod convert;
mod encode_h264;

use std::sync::Arc;
use std::time::{Duration, Instant};

use platform::record::{DmabufCaptureSource, EncodedPacket, FrameReady, VideoCodec, VideoConfig};

use crate::PacketSource;
use context::VulkanContext;
use convert::Nv12Converter;
use encode_h264::H264Encoder;

const DMABUF_RING_SIZE: u32 = 3;

use crate::CropUpdate;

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

// A compositor can stop sending frames immediately after a repaint.
// Keep one slot of the three-buffer ring for the most recent early frame.
// Its crop belongs to that presentation, even if the grip has since moved.
#[derive(Debug, PartialEq, Eq)]
struct Sample {
    frame: FrameReady,
    origin: (u32, u32),
}

struct Pacer {
    interval_ns: u64,
    last_pts: Option<u64>,
    next_slot_ns: u64,
    pending: Option<(Sample, Instant)>,
}

impl Pacer {
    fn new(fps: u32) -> Self {
        // Leave headroom for jitter near a vsync while filtering extras
        // on 100 Hz and 144 Hz outputs.
        Self {
            interval_ns: (1_000_000_000 / u64::from(fps.max(1))) * 85 / 100,
            last_pts: None,
            next_slot_ns: 0,
            pending: None,
        }
    }

    /// Return the slot that can go straight back to the compositor.
    fn offer(&mut self, sample: Sample, now: Instant, force: bool) -> Option<u32> {
        let pts = sample.frame.pts_ns;
        if !force
            && (self.last_pts.is_some_and(|last| pts <= last)
                || self
                    .pending
                    .as_ref()
                    .is_some_and(|(old, _)| pts <= old.frame.pts_ns))
        {
            return Some(sample.frame.buffer_id);
        }
        // Use source timestamps for pacing and a local deadline only to
        // release the tail when there is no further damage. A burst of
        // early frames must not start a new full interval on every offer.
        if force {
            self.next_slot_ns = pts;
        }
        let remaining = self.next_slot_ns.saturating_sub(pts).min(self.interval_ns);
        let due = now + Duration::from_nanos(remaining);
        self.pending
            .replace((sample, due))
            .map(|(old, _)| old.frame.buffer_id)
    }

    fn take(&mut self, now: Instant, finishing: bool) -> Option<Sample> {
        if !finishing && self.pending.as_ref()?.1 > now {
            return None;
        }
        let (sample, _) = self.pending.take()?;
        self.last_pts = Some(sample.frame.pts_ns);
        // Idle delivery consumes the slot it waited for. Scheduling from
        // its earlier source PTS alone lets the next repaint bypass the cap.
        self.next_slot_ns = self
            .next_slot_ns
            .max(sample.frame.pts_ns)
            .saturating_add(self.interval_ns);
        Some(sample)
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
    origin: (u32, u32),
    pacer: Pacer,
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

        Ok(Self {
            capture,
            converter,
            moves: None,
            encoder,
            config,
            force_next_idr: false,
            tracker: CropTracker::default(),
            origin: (constraints.crop.x, constraints.crop.y),
            pacer: Pacer::new(fps),
        })
    }
}

impl PacketSource for WaylandVulkanSource {
    fn config(&self) -> VideoConfig {
        self.config.clone()
    }

    fn request_keyframe(&mut self) {
        // A pending damage request may hold pixels from the pause even if
        // the grip never moved. Do not turn those pixels into the new IDR.
        self.capture.require_fresh_frame();
        self.tracker.discard_pending = false;
        self.force_next_idr = true;
    }

    fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>> {
        if let Some(moves) = &self.moves
            && let Some(origin) = self.tracker.drain(moves, self.capture.frame_pending())
        {
            let crop = self.capture.constraints().moved_crop(origin);
            self.origin = (crop.x, crop.y);
        }
        let Some(frame) = self.capture.next_frame(timeout)? else {
            self.tracker.discard_pending &= self.capture.frame_pending();
            if self.force_next_idr {
                return Ok(None);
            }
            return self.encode_pending(false);
        };
        if let Some(moves) = &self.moves {
            let decision = self.tracker.resolve(moves, frame.pts_ns, timeout);
            if let CropDecision::Sample(origin) | CropDecision::Settled(origin) = decision {
                let crop = self.capture.constraints().moved_crop(origin);
                self.origin = (crop.x, crop.y);
            }
            if matches!(decision, CropDecision::Drop | CropDecision::Settled(_)) {
                self.capture.release_buffer(frame.buffer_id)?;
                return Ok(None);
            }
        }
        let sample = Sample {
            frame,
            origin: self.origin,
        };
        if let Some(old) = self
            .pacer
            .offer(sample, Instant::now(), self.force_next_idr)
        {
            self.capture.release_buffer(old)?;
        }
        self.encode_pending(false)
    }

    fn drain_packet(&mut self) -> anyhow::Result<Option<EncodedPacket>> {
        // Resuming needs a fresh IDR. Never convert a pre-pause sample
        // into a keyframe when Stop follows Resume before new damage.
        if self.force_next_idr {
            if let Some((sample, _)) = self.pacer.pending.take() {
                self.capture.release_buffer(sample.frame.buffer_id)?;
            }
            return Ok(None);
        }
        self.encode_pending(true)
    }
}

impl WaylandVulkanSource {
    fn encode_pending(&mut self, finishing: bool) -> anyhow::Result<Option<EncodedPacket>> {
        let Some(Sample { frame, origin }) = self.pacer.take(Instant::now(), finishing) else {
            return Ok(None);
        };
        self.converter.set_origin(origin.0, origin.1);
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

    fn sample(buffer_id: u32, ms: u64) -> Sample {
        Sample {
            frame: FrameReady {
                buffer_id,
                pts_ns: ms * 1_000_000,
                transform: platform::capture::Transform::Normal,
            },
            origin: (buffer_id * 2, 8),
        }
    }

    #[test]
    fn static_tail_preserves_the_latest_repaint_and_its_original_crop() {
        let mut p = Pacer::new(2);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(p.offer(sample(1, 0), start, false), None);
        assert_eq!(p.take(start, false), Some(sample(1, 0)));
        assert_eq!(p.offer(sample(2, 16), at(16), false), None);
        assert_eq!(p.take(at(16), false), None);
        assert_eq!(p.offer(sample(3, 120), at(120), false), Some(2));
        assert_eq!(p.offer(sample(1, 100), at(130), false), Some(1));
        assert_eq!(p.take(at(424), false), None);
        assert_eq!(p.take(at(425), false), Some(sample(3, 120)));
        assert_eq!(p.take(at(900), false), None);
    }

    #[test]
    fn idle_delivery_cannot_spend_the_same_frame_slot_twice() {
        let mut p = Pacer::new(1);
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(p.offer(sample(1, 0), start, false), None);
        assert_eq!(p.take(start, false), Some(sample(1, 0)));
        assert_eq!(p.offer(sample(2, 160), at(160), false), None);
        assert_eq!(p.take(at(850), false), Some(sample(2, 160)));
        assert_eq!(p.offer(sample(1, 1050), at(1050), false), None);
        assert_eq!(p.take(at(1050), false), None);
        assert_eq!(p.offer(sample(3, 1150), at(1150), false), Some(1));
        assert_eq!(p.take(at(1699), false), None);
        assert_eq!(p.take(at(1700), false), Some(sample(3, 1150)));
    }

    #[test]
    fn stop_drains_once_and_fresh_or_forced_frames_supersede_early_samples() {
        for (ms, force) in [(16, true), (34, false)] {
            let mut p = Pacer::new(30);
            let now = Instant::now();
            assert_eq!(p.offer(sample(1, 0), now, false), None);
            assert_eq!(p.take(now, false), Some(sample(1, 0)));
            assert_eq!(p.offer(sample(2, 8), now, false), None);
            assert_eq!(p.offer(sample(3, ms), now, force), Some(2));
            assert_eq!(p.take(now, false), Some(sample(3, ms)));
            assert_eq!(p.offer(sample(1, ms + 1), now, false), None);
            assert_eq!(p.take(now, false), None);
            assert_eq!(p.take(now, true), Some(sample(1, ms + 1)));
            assert_eq!(p.take(now, true), None);
        }
    }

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
