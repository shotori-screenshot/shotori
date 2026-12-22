//! Resolve the native capture and encoder pair on the recording worker.
use platform::record::RecordRegion;
use record::{CropUpdate, PacketSource};

pub fn open(
    output: &str,
    region: RecordRegion,
    show_cursor: bool,
    fps: u32,
    moves: Option<async_channel::Receiver<CropUpdate>>,
) -> anyhow::Result<impl PacketSource + use<>> {
    #[cfg(target_os = "linux")]
    {
        use platform::driver::Platform as _;
        let capture = super::backend().open_dmabuf_capture(output, region, show_cursor)?;
        let source = record::gpu::WaylandVulkanSource::open(capture, fps)?;
        Ok(match moves {
            Some(rx) => source.with_moves(rx),
            None => source,
        })
    }
    #[cfg(target_os = "macos")]
    {
        anyhow::ensure!(moves.is_none(), "live recording crop unavailable on macOS");
        macos::record::open(output, region, show_cursor, fps)
    }
}
