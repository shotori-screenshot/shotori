//! Windows worker owns its MTA, capture pool and hardware encoder until drain.
mod capture;
mod encoder;
mod video;

use crate::record::Host;
use anyhow::{Context, Result, ensure};
use platform::record::{
    EncodedPacket, PhysicalRect, RecordRegion, VideoCodec, VideoConfig, map_region_to_physical,
};
use record::{CropUpdate, PacketSource};
use std::time::{Duration, Instant};
use windows::{
    Win32::{Graphics::Gdi::HMONITOR, Media::MediaFoundation::*, System::WinRT::*},
    core::Interface,
};

struct Runtime;
impl Runtime {
    fn start() -> Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
            if let Err(err) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                RoUninitialize();
                return Err(err.into());
            }
        }
        Ok(Self)
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            if let Err(err) = MFShutdown() {
                eprintln!("[shotori] MF shutdown: {err}");
            }
            RoUninitialize();
        }
    }
}

pub(crate) fn open(
    output: &str,
    region: RecordRegion,
    cursor: bool,
    fps: u32,
    host: Host,
) -> Result<impl PacketSource + use<>> {
    let runtime = Runtime::start()?;
    let m = super::capture::monitors()?
        .into_iter()
        .find(|m| m.info.name == output)
        .context("recording monitor unavailable")?;
    let logical = m.info.logical_size;
    let physical = m.info.physical_size;
    ensure!(
        fps > 0 && region.fits(logical.0, logical.1),
        "invalid recording region or frame rate"
    );
    let crop = map_region_to_physical(region, logical, physical).context("empty physical crop")?;
    let config = VideoConfig {
        codec: VideoCodec::H264,
        width: crop.width,
        height: crop.height,
        max_fps: fps,
        sps: vec![],
        pps: vec![],
    };
    let monitor = HMONITOR(m.handle);
    let adapter = video::adapter(monitor)?;
    let luid = unsafe { adapter.GetDesc1()? }.AdapterLuid;
    let processor = video::Processor::new(&adapter, physical, crop, fps)?;
    let encoder = encoder::Encoder::open(&processor.device, luid, &config)?;
    let capture = capture::Capture::start(monitor, &processor.device.cast()?, physical, cursor)?;
    let now = Instant::now();
    Ok(Source {
        capture,
        encoder,
        processor,
        host,
        config,
        crop,
        logical,
        physical,
        epoch: now,
        due: now,
        progress: now,
        force: false,
        resume_after: None,
        draining: None,
        _runtime: runtime,
    })
}

const LIMIT: Duration = Duration::from_secs(5);
struct Source {
    capture: capture::Capture,
    encoder: encoder::Encoder,
    processor: video::Processor,
    host: Host,
    config: VideoConfig,
    crop: PhysicalRect,
    logical: (i32, i32),
    physical: (u32, u32),
    epoch: Instant,
    due: Instant,
    progress: Instant,
    force: bool,
    resume_after: Option<u64>,
    draining: Option<Instant>,
    _runtime: Runtime,
}

impl Source {
    fn submit(&mut self) -> Result<()> {
        let mut moved = false;
        if let Host::Editor { moves } = &self.host {
            while let Ok(update) = moves.try_recv() {
                if let CropUpdate::Positioned(origin) | CropUpdate::Presented { origin, .. } =
                    update
                {
                    self.crop = self.crop.moved(origin, self.logical, self.physical);
                    moved = true;
                }
            }
        }
        if let Some(input) = self.capture.texture(moved || self.force)? {
            let now = Instant::now();
            let pts = (now.duration_since(self.epoch).as_nanos() / 100) as i64;
            let fps = u64::from(self.config.max_fps);
            let texture = self.processor.convert(&input, self.crop)?;
            if !self.encoder.pending() {
                self.progress = now;
            }
            self.encoder
                .submit(&texture, pts, (10_000_000 / fps) as i64, self.force)?;
            self.force = false;
            self.due = now + Duration::from_nanos(1_000_000_000u64.div_ceil(fps));
        }
        Ok(())
    }
    fn poll(&mut self) -> Result<Option<EncodedPacket>> {
        while let Some(packet) = self.encoder.poll()? {
            self.progress = Instant::now();
            if let Some(min_pts) = self.resume_after {
                if packet.pts_ns < min_pts {
                    continue;
                }
                // Baseline has no reordered frames. A driver that ignored the
                // force request would otherwise leave an idle session waiting
                // indefinitely for a decodable frame.
                ensure!(
                    packet.keyframe,
                    "hardware encoder did not honor the IDR request"
                );
                self.resume_after = None;
            }
            return Ok(Some(packet));
        }
        Ok(None)
    }
}
impl PacketSource for Source {
    fn config(&self) -> VideoConfig {
        self.config.clone()
    }
    fn request_keyframe(&mut self) {
        self.resume_after = Some((self.epoch.elapsed().as_nanos() / 100 * 100) as u64);
        self.force = true;
        self.progress = Instant::now();
    }
    fn next_packet(&mut self, timeout: Duration) -> Result<Option<EncodedPacket>> {
        let start = Instant::now();
        loop {
            self.capture.check()?;
            unsafe { self.processor.device.GetDeviceRemovedReason()? };
            if let Some(packet) = self.poll()? {
                return Ok(Some(packet));
            }
            if self.encoder.ready() && Instant::now() >= self.due {
                self.submit()?;
            }
            if self.encoder.pending() || self.due == self.epoch || self.resume_after.is_some() {
                ensure!(self.progress.elapsed() < LIMIT, "Windows recording stalled");
            }
            if start.elapsed() >= timeout {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
    fn drain_packet(&mut self) -> Result<Option<EncodedPacket>> {
        if self.draining.is_none() {
            if !self.encoder.pending() {
                return Ok(None);
            }
            self.encoder.drain()?;
            self.draining = Some(Instant::now());
        }
        while !self.encoder.drained {
            if let Some(packet) = self.poll()? {
                return Ok(Some(packet));
            }
            ensure!(
                self.draining.is_some_and(|t| t.elapsed() < LIMIT),
                "hardware encoder drain timed out"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::*};

    // Exercise the native video path without reading the user's desktop.
    #[test]
    #[ignore = "requires Windows and a hardware H.264 encoder"]
    fn synthetic_bgra_reaches_hardware_h264() -> Result<()> {
        let _runtime = Runtime::start()?;
        let monitor = super::super::capture::monitors()?
            .into_iter()
            .next()
            .context("missing monitor")?;
        let adapter = video::adapter(HMONITOR(monitor.handle))?;
        let luid = unsafe { adapter.GetDesc1()? }.AdapterLuid;
        let crop = PhysicalRect {
            x: 16,
            y: 16,
            width: 640,
            height: 360,
        };
        let processor = video::Processor::new(&adapter, (672, 392), crop, 30)?;
        let config = VideoConfig {
            codec: VideoCodec::H264,
            width: 640,
            height: 360,
            max_fps: 30,
            sps: vec![],
            pps: vec![],
        };
        let mut encoder = encoder::Encoder::open(&processor.device, luid, &config)?;
        let mut input = None;
        let pixels = vec![0xff336699u32; 672 * 392];
        unsafe {
            processor.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: 672,
                    Height: 392,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                    ..Default::default()
                },
                Some(&D3D11_SUBRESOURCE_DATA {
                    pSysMem: pixels.as_ptr().cast(),
                    SysMemPitch: 672 * 4,
                    SysMemSlicePitch: 0,
                }),
                Some(&mut input),
            )?;
        }
        let frame = processor.convert(&input.context("missing texture")?, crop)?;
        let start = Instant::now();
        while !encoder.ready() {
            assert!(encoder.poll()?.is_none());
            ensure!(start.elapsed() < LIMIT, "no input credit");
            std::thread::sleep(Duration::from_millis(2));
        }
        encoder.submit(&frame, 0, 333333, false)?;
        encoder.drain()?;
        let mut idr = false;
        while !encoder.drained {
            if let Some(packet) = encoder.poll()? {
                idr |= packet.keyframe;
            }
            ensure!(start.elapsed() < LIMIT, "no drain completion");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(idr);
        Ok(())
    }
}
