//! Pull compressed frames from the native stream. Only this worker borrows
//! the packet bytes, and only until the next poll or close.
use super::{Screen, screens};
use anyhow::{Context, ensure};
use platform::record::{
    EncodedPacket, PhysicalRect, RecordRegion, VideoCodec, VideoConfig, map_region_to_physical,
};
use record::{CropUpdate, PacketSource, h264};
use std::{ffi::c_void, ptr::NonNull, time::Duration};

#[repr(C)]
#[derive(Default)]
struct Sample {
    bytes: *const u8,
    len: usize,
    pts_ns: u64,
    prefix_len: u32,
}

unsafe extern "C" {
    fn shotori_record_open(
        screen: Screen,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        fps: u32,
        cursor: bool,
        interactive: bool,
        handle: *mut *mut c_void,
    ) -> i32;
    fn shotori_record_require_fresh(handle: *mut c_void);
    fn shotori_record_move(handle: *mut c_void, x: u32, y: u32) -> i32;
    fn shotori_record_poll(
        handle: *mut c_void,
        timeout_ns: i64,
        force: bool,
        sample: *mut Sample,
    ) -> i32;
    fn shotori_record_close(handle: *mut c_void);
}

struct Source {
    handle: NonNull<c_void>,
    config: VideoConfig,
    force_idr: bool,
    screen: Screen,
    crop: PhysicalRect,
    moves: Option<async_channel::Receiver<CropUpdate>>,
}

pub fn open(
    output: &str,
    region: RecordRegion,
    show_cursor: bool,
    fps: u32,
    moves: Option<async_channel::Receiver<CropUpdate>>,
) -> anyhow::Result<impl PacketSource + use<>> {
    ensure!(
        super::screen_recording_granted(),
        "macOS Screen Recording permission required"
    );
    let screen = screens()?
        .into_iter()
        .find(|s| s.info().name == output)
        .context("recording display disconnected")?;
    ensure!(
        region.fits(screen.width, screen.height),
        "recording region outside display"
    );
    ensure!((1..=240).contains(&fps), "invalid recording frame rate");
    let crop = map_region_to_physical(
        region,
        (screen.width, screen.height),
        (screen.pixels_w, screen.pixels_h),
    )
    .context("empty physical recording region")?;
    let mut raw = std::ptr::null_mut();
    // The native side transfers one retained reference only on success.
    let status = unsafe {
        shotori_record_open(
            screen,
            crop.x,
            crop.y,
            crop.width,
            crop.height,
            fps,
            show_cursor,
            moves.is_some(),
            &mut raw,
        )
    };
    ensure!(
        status == 0,
        "starting ScreenCaptureKit / VideoToolbox failed ({status})"
    );
    Ok(Source {
        handle: NonNull::new(raw).context("missing macOS recording handle")?,
        config: VideoConfig {
            codec: VideoCodec::H264,
            width: crop.width,
            height: crop.height,
            max_fps: fps,
            sps: vec![],
            pps: vec![],
        },
        force_idr: true,
        screen,
        crop,
        moves,
    })
}

// ScreenCaptureKit excludes the host windows, so no compositor
// presentation matching is needed. Resume at the newest position only.
fn latest_origin(rx: &async_channel::Receiver<CropUpdate>) -> Option<(i32, i32)> {
    let mut last = None;
    while let Ok(update) = rx.try_recv() {
        if let CropUpdate::Positioned(origin) | CropUpdate::Presented { origin, .. } = update {
            last = Some(origin);
        }
    }
    last
}

impl PacketSource for Source {
    fn config(&self) -> VideoConfig {
        self.config.clone()
    }
    fn request_keyframe(&mut self) {
        unsafe { shotori_record_require_fresh(self.handle.as_ptr()) };
        self.force_idr = true;
    }

    fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>> {
        if let Some(origin) = self.moves.as_ref().and_then(latest_origin) {
            let screen = self.screen;
            let crop = self.crop.moved(
                origin,
                (screen.width, screen.height),
                (screen.pixels_w, screen.pixels_h),
            );
            if crop != self.crop {
                let status = unsafe { shotori_record_move(self.handle.as_ptr(), crop.x, crop.y) };
                ensure!(
                    status == 0,
                    "moving ScreenCaptureKit region failed ({status})"
                );
                self.crop = crop;
            }
        }
        let mut sample = Sample::default();
        let ns = timeout.as_nanos().min(i64::MAX as u128) as i64;
        let status =
            unsafe { shotori_record_poll(self.handle.as_ptr(), ns, self.force_idr, &mut sample) };
        ensure!(
            status == 0,
            "macOS capture or H.264 encoding failed ({status})"
        );
        if sample.len == 0 {
            return Ok(None);
        }
        ensure!(
            !sample.bytes.is_null() && sample.len <= isize::MAX as usize,
            "invalid native sample"
        );
        // The handle owns immutable storage. Callbacks only replace raw frames.
        let bytes = unsafe { std::slice::from_raw_parts(sample.bytes, sample.len) };
        let packet = h264::packet_from_avcc(bytes, sample.prefix_len as usize, sample.pts_ns)?;
        if self.force_idr {
            ensure!(
                packet.keyframe,
                "VideoToolbox did not produce the requested IDR"
            );
            self.force_idr = false;
        }
        Ok(Some(packet))
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // The source is unique and never crosses worker threads.
        unsafe { shotori_record_close(self.handle.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resume_coalesces_queued_moves_and_keeps_final_position() {
        let (tx, rx) = async_channel::bounded(2);
        assert_eq!(latest_origin(&rx), None);
        tx.try_send(CropUpdate::Moving).unwrap();
        tx.try_send(CropUpdate::Presented {
            origin: (3, 7),
            pts_ns: 1,
        })
        .unwrap();
        tx.force_send(CropUpdate::Positioned((9, 11))).unwrap();
        drop(tx);
        assert_eq!(latest_origin(&rx), Some((9, 11)));
        assert_eq!(latest_origin(&rx), None);
    }
}
