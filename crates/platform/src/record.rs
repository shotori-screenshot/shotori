//! Portable video recording contracts shared between `crates/record` and native
//! desktop backends. Zero graphics-library dependencies live here so non-Linux
//! and portable builds stay lightweight.

use std::fmt;
use std::time::Duration;

/// Capture rectangle in output-local logical integer pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordRegion {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Physical crop rectangle aligned to even dimensions for 4:2:0 video codecs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl RecordRegion {
    /// Minimum logical edge accepted for starting a recording session.
    pub const MIN_DIM: i32 = 16;

    /// Returns `true` when the region lies entirely inside `[0, width) × [0, height)`
    /// without integer overflow.
    pub fn fits(self, width: i32, height: i32) -> bool {
        self.x >= 0
            && self.y >= 0
            && self.width >= 1
            && self.height >= 1
            && self
                .x
                .checked_add(self.width)
                .is_some_and(|right| right <= width)
            && self
                .y
                .checked_add(self.height)
                .is_some_and(|bottom| bottom <= height)
    }
}

/// Round each dimension down to the nearest even integer for 4:2:0 video codecs.
/// Returns `None` if either rounded dimension is smaller than 2 pixels.
pub fn even_dimensions(width: u32, height: u32) -> Option<(u32, u32)> {
    let w = width & !1;
    let h = height & !1;
    (w >= 2 && h >= 2).then_some((w, h))
}

/// Map an output-local logical region into clamped, even-sized physical buffer
/// pixels by rounding each edge independently.
pub fn map_region_to_physical(
    region: RecordRegion,
    logical_size: (i32, i32),
    buffer_size: (u32, u32),
) -> Option<PhysicalRect> {
    let (lw, lh) = logical_size;
    let (bw, bh) = buffer_size;
    if lw <= 0 || lh <= 0 || bw < 2 || bh < 2 {
        return None;
    }
    if region.width <= 0 || region.height <= 0 {
        return None;
    }
    let round_edge = |edge: i64, logical: i32, physical: u32| -> u32 {
        let clamped = edge.clamp(0, i64::from(logical));
        ((clamped as f64 * f64::from(physical) / f64::from(logical)).round() as u32).min(physical)
    };
    let left = round_edge(i64::from(region.x), lw, bw);
    let top = round_edge(i64::from(region.y), lh, bh);
    let right = round_edge(i64::from(region.x) + i64::from(region.width), lw, bw);
    let bottom = round_edge(i64::from(region.y) + i64::from(region.height), lh, bh);
    let raw_w = right.checked_sub(left)?;
    let raw_h = bottom.checked_sub(top)?;
    let (width, height) = even_dimensions(raw_w, raw_h)?;
    Some(PhysicalRect {
        x: left,
        y: top,
        width,
        height,
    })
}

/// Video codecs supported by the recording pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    H264,
}

/// Elementary video stream configuration emitted by an encoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoConfig {
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub max_fps: u32,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

/// One encoded Annex-B access unit stamped on a monotonic nanosecond clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedPacket {
    pub pts_ns: u64,
    pub keyframe: bool,
    pub data: Vec<u8>,
}

/// DRM format fourcc and compatible modifiers advertised by a compositor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmabufFormat {
    pub fourcc: u32,
    pub modifiers: Vec<u64>,
}

/// Buffer allocation constraints advertised by a DMA-BUF capture source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmabufConstraints {
    pub width: u32,
    pub height: u32,
    /// Same output-local coordinate spaces used for the initial crop, including rotation.
    pub logical_size: (i32, i32),
    pub upright_size: (u32, u32),
    pub crop: PhysicalRect,
    pub device: Option<u64>,
    pub formats: Vec<DmabufFormat>,
}

impl DmabufConstraints {
    pub fn moved_crop(&self, origin: (i32, i32)) -> PhysicalRect {
        self.crop
            .moved(origin, self.logical_size, self.upright_size)
    }
}

impl PhysicalRect {
    /// Moving an existing MP4 track preserves its dimensions. Use the same
    /// chroma pair alignment for native source rectangles and shader offsets.
    pub fn moved(self, origin: (i32, i32), logical: (i32, i32), upright: (u32, u32)) -> Self {
        fn axis(pos: i32, logical: i32, pixels: u32, extent: u32) -> u32 {
            let pairs =
                (f64::from(pos) * f64::from(pixels) / (2. * f64::from(logical.max(1)))).round();
            (pairs as u32).min(pixels.saturating_sub(extent) / 2) * 2
        }
        PhysicalRect {
            x: axis(origin.0, logical.0, upright.0, self.width),
            y: axis(origin.1, logical.1, upright.1, self.height),
            ..self
        }
    }
}

/// Byte layout metadata for a single DMA-BUF plane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DmabufPlaneMeta {
    pub offset: u32,
    pub stride: u32,
}

/// Notification that a previously registered DMA-BUF slot contains a new frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameReady {
    pub buffer_id: u32,
    pub pts_ns: u64,
    pub transform: crate::capture::Transform,
}

/// Pre-recording startup errors mapped cleanly to user-facing diagnostics.
#[derive(Debug)]
pub enum RecordStartupError {
    OutsideOutput,
    SelectionTooSmall,
    Unsupported(String),
    Other(anyhow::Error),
}

impl fmt::Display for RecordStartupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutsideOutput => write!(f, "recording region lies outside the target output"),
            Self::SelectionTooSmall => write!(
                f,
                "recording region must be at least {0}×{0} pixels",
                RecordRegion::MIN_DIM
            ),
            Self::Unsupported(what) => write!(f, "backend does not support {what}"),
            Self::Other(err) => write!(f, "{err:#}"),
        }
    }
}

impl std::error::Error for RecordStartupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(err) => Some(err.as_ref()),
            _ => None,
        }
    }
}

impl From<anyhow::Error> for RecordStartupError {
    fn from(err: anyhow::Error) -> Self {
        Self::Other(err)
    }
}

/// GPU-allocated DMA-BUF exported as owned file descriptors for compositor binding.
#[cfg(unix)]
pub struct ExportedDmabuf {
    pub id: u32,
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    pub planes: Vec<(std::os::fd::OwnedFd, DmabufPlaneMeta)>,
}

/// Allocator implemented by the GPU pipeline (e.g., Vulkan) so capture backends
/// bind directly into encoder-owned memory without an export/import round-trip.
#[cfg(unix)]
pub trait DmabufAllocator {
    fn allocate(&mut self, constraints: &DmabufConstraints) -> anyhow::Result<ExportedDmabuf>;
    fn release(&mut self, buffer_id: u32);
}

/// Continuous zero-copy capture source feeding DMA-BUF frames to the GPU encoder.
#[cfg(unix)]
pub trait DmabufCaptureSource {
    fn constraints(&self) -> &DmabufConstraints;
    fn register_buffer(&mut self, buffer: ExportedDmabuf) -> anyhow::Result<()>;
    /// An outstanding request may still contain chrome at the previous origin.
    fn frame_pending(&self) -> bool;
    /// Invalidate outstanding requests and sample the current output again,
    /// even when all changes since the last poll occurred during a pause.
    fn require_fresh_frame(&mut self);
    fn next_frame(&mut self, timeout: Duration) -> anyhow::Result<Option<FrameReady>>;
    fn release_buffer(&mut self, buffer_id: u32) -> anyhow::Result<()>;
}

/// Keep `Duration` referenced cleanly on non-Unix targets where the Unix trait is compiled out.
#[cfg(not(unix))]
const _: fn(Duration) = |_| {};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pan_preserves_size_on_rotated_fractional_output() {
        let c = DmabufConstraints {
            width: 1921,
            height: 1081,
            logical_size: (720, 1280),
            upright_size: (1081, 1921),
            crop: PhysicalRect {
                x: 3,
                y: 5,
                width: 320,
                height: 180,
            },
            device: None,
            formats: vec![],
        };
        assert_eq!(
            c.moved_crop((101, 200)),
            PhysicalRect {
                x: 152,
                y: 300,
                ..c.crop
            }
        );
        assert_eq!(
            c.moved_crop((i32::MAX, i32::MAX)),
            PhysicalRect {
                x: 760,
                y: 1740,
                ..c.crop
            }
        );
        assert_eq!(
            c.moved_crop((-1, -100)),
            PhysicalRect {
                x: 0,
                y: 0,
                ..c.crop
            }
        );
    }

    #[test]
    fn region_fits_respects_edges_and_overflow() {
        let edge = RecordRegion {
            x: 9,
            y: 19,
            width: 1,
            height: 1,
        };
        assert!(edge.fits(10, 20));
        assert!(!edge.fits(9, 20));
        assert!(!edge.fits(10, 19));

        assert!(!RecordRegion { x: -1, ..edge }.fits(10, 20));
        assert!(!RecordRegion { y: -1, ..edge }.fits(10, 20));
        assert!(!RecordRegion { width: 0, ..edge }.fits(10, 20));
        assert!(!RecordRegion { height: 0, ..edge }.fits(10, 20));
        assert!(
            !RecordRegion {
                x: i32::MAX,
                width: 1,
                y: 0,
                height: 1,
            }
            .fits(i32::MAX, 10)
        );
        assert!(
            !RecordRegion {
                y: i32::MAX,
                height: 1,
                x: 0,
                width: 1,
            }
            .fits(10, i32::MAX)
        );
    }

    #[test]
    fn even_dimensions_rounds_down_and_rejects_tiny() {
        assert_eq!(even_dimensions(1920, 1080), Some((1920, 1080)));
        assert_eq!(even_dimensions(1921, 1081), Some((1920, 1080)));
        assert_eq!(even_dimensions(3, 2), Some((2, 2)));
        assert_eq!(even_dimensions(2, 2), Some((2, 2)));
        assert_eq!(even_dimensions(1, 100), None);
        assert_eq!(even_dimensions(100, 1), None);
        assert_eq!(even_dimensions(0, 0), None);
    }

    #[test]
    fn map_region_to_physical_rounds_edges_and_aligns_even() {
        // 1× scale with odd dimensions rounds down to even.
        let r = RecordRegion {
            x: 100,
            y: 50,
            width: 641,
            height: 481,
        };
        assert_eq!(
            map_region_to_physical(r, (1920, 1080), (1920, 1080)),
            Some(PhysicalRect {
                x: 100,
                y: 50,
                width: 640,
                height: 480,
            })
        );

        // 1.5× fractional DPI (1280×720 logical -> 1920×1080 physical).
        let frac = RecordRegion {
            x: 10,
            y: 20,
            width: 100,
            height: 100,
        };
        assert_eq!(
            map_region_to_physical(frac, (1280, 720), (1920, 1080)),
            Some(PhysicalRect {
                x: 15,
                y: 30,
                width: 150,
                height: 150,
            })
        );

        // Right/bottom edge clamping.
        let clamp = RecordRegion {
            x: 1200,
            y: 700,
            width: 200,
            height: 200,
        };
        assert_eq!(
            map_region_to_physical(clamp, (1280, 720), (1920, 1080)),
            Some(PhysicalRect {
                x: 1800,
                y: 1050,
                width: 120,
                height: 30,
            })
        );

        // Degenerate or invalid inputs return None.
        assert_eq!(
            map_region_to_physical(
                RecordRegion {
                    x: 0,
                    y: 0,
                    width: 1,
                    height: 10,
                },
                (100, 100),
                (100, 100),
            ),
            None
        );
        assert_eq!(map_region_to_physical(r, (0, 1080), (1920, 1080)), None);
    }
}
