//! Zero-copy Linux Vulkan preprocessing + H.264 hardware encoding pipeline.

mod context;
mod convert;
mod encode_h264;

use std::sync::Arc;
use std::time::Duration;

use platform::record::{DmabufCaptureSource, EncodedPacket, VideoCodec, VideoConfig};

use crate::PacketSource;
use context::VulkanContext;
use convert::Nv12Converter;
use encode_h264::H264Encoder;

const DMABUF_RING_SIZE: u32 = 3;

/// Combines a Wayland DMA-BUF capture source with Vulkan Compute RGB→NV12
/// conversion and Vulkan Video H.264 hardware encoding.
pub struct WaylandVulkanSource {
    capture: Box<dyn DmabufCaptureSource>,
    converter: Nv12Converter,
    encoder: H264Encoder,
    config: VideoConfig,
    force_next_idr: bool,
    min_interval_ns: u64,
    last_encoded_pts_ns: Option<u64>,
}

impl WaylandVulkanSource {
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
            encoder,
            config,
            force_next_idr: false,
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
        let Some(frame) = self.capture.next_frame(timeout)? else {
            return Ok(None);
        };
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
