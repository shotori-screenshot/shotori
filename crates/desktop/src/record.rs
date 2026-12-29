//! Resolve the native capture and encoder pair on the recording worker.
#[cfg(target_os = "linux")]
pub mod portal;
pub mod stop;
use platform::record::RecordRegion;
use record::{CropUpdate, PacketSource};

/// Editor sessions require capture-safe controls, including a full-screen crop.
pub enum Host {
    Cli,
    Editor {
        moves: async_channel::Receiver<CropUpdate>,
    },
}

pub fn open(
    output: &str,
    region: RecordRegion,
    show_cursor: bool,
    fps: u32,
    host: Host,
) -> anyhow::Result<impl PacketSource + use<>> {
    #[cfg(windows)]
    {
        crate::win32::record::open(output, region, show_cursor, fps, host)
    }
    #[cfg(target_os = "linux")]
    {
        use platform::driver::Platform as _;
        let capture = super::backend().open_dmabuf_capture(output, region, show_cursor)?;
        let source = record::gpu::WaylandVulkanSource::open(capture, fps)?;
        Ok(match host {
            Host::Editor { moves } => source.with_moves(moves),
            Host::Cli => source,
        })
    }
    #[cfg(target_os = "macos")]
    {
        macos::record::open(
            output,
            region,
            show_cursor,
            fps,
            match host {
                Host::Cli => None,
                Host::Editor { moves } => Some(moves),
            },
        )
    }
}
