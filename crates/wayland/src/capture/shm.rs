//! Linux screencopy buffer negotiation and conversion for both capture paths.
use anyhow::Context as _;
use std::os::fd::AsFd;
use wayland_client::protocol::{wl_buffer, wl_shm, wl_shm_pool};
use wayland_client::{Dispatch, QueueHandle};

/// Only a supported pixel format and a complete, signed-i32 SHM pool can
/// cross the protocol boundary. A compositor may offer another format later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShmLayout {
    pub(crate) format: wl_shm::Format,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) stride: i32,
    size: i32,
}

/// The layout, mapping and Wayland proxy belong to the same accepted offer.
pub struct PreparedBuffer {
    pub proxy: wl_buffer::WlBuffer,
    pub(crate) mmap: memmap2::MmapMut,
    pub(crate) layout: ShmLayout,
}

impl ShmLayout {
    pub fn new(
        format: wl_shm::Format,
        width: i32,
        height: i32,
        stride: i32,
    ) -> anyhow::Result<Self> {
        let bpp = shm_bytes_per_pixel(format)
            .with_context(|| format!("unsupported buffer format {format:?}"))?;
        anyhow::ensure!(
            width > 0 && height > 0 && i64::from(stride) >= i64::from(width) * bpp as i64,
            "impossible buffer geometry {width}x{height} stride {stride} ({format:?})"
        );
        let size = stride
            .checked_mul(height)
            .context("buffer exceeds wl_shm_pool size")?;
        Ok(Self {
            format,
            width,
            height,
            stride,
            size,
        })
    }

    pub fn allocate<S>(
        self,
        shm: Option<&wl_shm::WlShm>,
        qh: &QueueHandle<S>,
    ) -> anyhow::Result<PreparedBuffer>
    where
        S: Dispatch<wl_shm_pool::WlShmPool, ()> + Dispatch<wl_buffer::WlBuffer, ()> + 'static,
    {
        let shm = shm.context("no wl_shm global")?;
        let file = tempfile::tempfile().context("creating shm file")?;
        file.set_len(self.size as u64).context("sizing shm file")?;
        // SAFETY: the file is private and sized once. Only the compositor
        // writes it, and we read the mapping only after Ready.
        let mmap = unsafe { memmap2::MmapMut::map_mut(&file) }.context("mapping shm file")?;
        let pool = shm.create_pool(file.as_fd(), self.size, qh, ());
        let proxy =
            pool.create_buffer(0, self.width, self.height, self.stride, self.format, qh, ());
        // wl_buffer keeps the pool storage alive, and mmap survives
        // closing our local file descriptor.
        pool.destroy();
        Ok(PreparedBuffer {
            proxy,
            mmap,
            layout: self,
        })
    }
}

/// Bytes per pixel for every `wl_shm::Format` that [`convert_to_rgba`]
/// supports. Shared with the Wayland buffer-negotiation handlers so the
/// format allow-list and minimum-stride checks never drift apart.
fn shm_bytes_per_pixel(format: wl_shm::Format) -> Option<usize> {
    match format {
        wl_shm::Format::Xrgb8888
        | wl_shm::Format::Argb8888
        | wl_shm::Format::Xbgr8888
        | wl_shm::Format::Abgr8888 => Some(4),
        wl_shm::Format::Bgr888 | wl_shm::Format::Rgb888 => Some(3),
        _ => None,
    }
}

/// wl_shm format names describe the byte order of the pixel word
/// (MSB→LSB); little-endian memory byte order is exactly reversed:
///   Xrgb8888 (XR24) → memory B,G,R,X   Argb8888 → memory B,G,R,A
///   Xbgr8888 (XB24) → memory R,G,B,X   Abgr8888 → memory R,G,B,A
///   Bgr888   (BG24) → memory R,G,B     Rgb888   (RG24) → memory B,G,R
/// Note: wl_shm uses ordinals for Argb8888 (0) and Xrgb8888 (1), and DRM
/// fourccs for all other formats.
pub(crate) fn convert_to_rgba(
    bytes: &[u8],
    format: wl_shm::Format,
    w: i32,
    h: i32,
    stride: i32,
    y_invert: bool,
) -> Vec<u8> {
    // Allow-list the 8-bit formats the swizzles below actually implement.
    // Anything else (the 10-bit/HDR family KWin announces for HDR shm
    // copies, RGB565, …) would land in the wrong branch and come out with
    // scrambled channels — the worst failure mode for a screenshot tool —
    // so fail soft instead: both one-shot and scroll capture
    // treat an empty buffer as a skipped frame.
    let Some(bpp) = shm_bytes_per_pixel(format) else {
        return Vec::new();
    };
    // The buffer contract (stride >= w*bpp, len >= stride*h) is the
    // compositor's; a buggy or malicious compositor can violate it, so
    // fail soft (empty result → caller skips the output) instead of
    // panicking on a slice in the event loop.
    let min_stride = i64::from(w) * bpp as i64;
    let required = i64::from(stride).saturating_mul(i64::from(h));
    if w <= 0
        || h <= 0
        || i64::from(stride) < min_stride
        || required < 0
        || (required as u64) > (bytes.len() as u64)
    {
        return Vec::new();
    }
    let Some(out_len) = (w as usize)
        .checked_mul(h as usize)
        .and_then(|px| px.checked_mul(4))
    else {
        return Vec::new();
    };
    let mut rgba = vec![0u8; out_len];

    if bpp == 3 {
        // 24-bit packed formats (e.g. wlroots GLES2 on drivers whose
        // GL_IMPLEMENTATION_COLOR_READ_FORMAT is GL_RGB → DRM_FORMAT_BGR888).
        // Little-endian memory layout: Bgr888 → [R,G,B], Rgb888 → [B,G,R].
        let swap_rb = matches!(format, wl_shm::Format::Rgb888);
        let src_row_bytes = (w as usize) * 3;
        let dst_row_bytes = (w as usize) * 4;
        for y in 0..h as usize {
            let src_row = &bytes[y * stride as usize..][..src_row_bytes];
            let dst_y = if y_invert { h as usize - 1 - y } else { y };
            let dst_row = &mut rgba[dst_y * dst_row_bytes..][..dst_row_bytes];
            let (src_chunks, _) = src_row.as_chunks::<3>();
            let (dst_chunks, _) = dst_row.as_chunks_mut::<4>();
            for (px, chunk) in src_chunks.iter().zip(dst_chunks) {
                if swap_rb {
                    // B,G,R → R,G,B,A
                    chunk[0] = px[2];
                    chunk[1] = px[1];
                    chunk[2] = px[0];
                    chunk[3] = 255;
                } else {
                    // R,G,B → R,G,B,A
                    chunk[0] = px[0];
                    chunk[1] = px[1];
                    chunk[2] = px[2];
                    chunk[3] = 255;
                }
            }
        }
        return rgba;
    }

    let is_xrgb = matches!(format, wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888);

    let row_bytes = (w as usize) * 4;
    for y in 0..h as usize {
        let src_row = &bytes[y * stride as usize..][..row_bytes];
        let dst_y = if y_invert { h as usize - 1 - y } else { y };
        let dst_row = &mut rgba[dst_y * row_bytes..][..row_bytes];
        // Fast path: whole-pixel u32 swizzle (little-endian: memory
        // B,G,R,X reads as B | G<<8 | R<<16 | X<<24). Two shifts + two
        // ORs per pixel instead of four byte stores; the compiler keeps
        // it register-resident. The API does not promise 4-byte
        // alignment, so fall back to the byte loop when unaligned —
        // mmap pages and fresh Vec allocations always qualify.
        let (sw, dw) = (
            src_row.as_ptr() as *const u32,
            dst_row.as_mut_ptr() as *mut u32,
        );
        if (sw.addr() % 4) == 0 && (dw.addr() % 4) == 0 {
            let (s, d) = unsafe {
                (
                    std::slice::from_raw_parts(sw, w as usize),
                    std::slice::from_raw_parts_mut(dw, w as usize),
                )
            };
            for (out, &word) in d.iter_mut().zip(s) {
                if is_xrgb {
                    // B,G,R,(X) → R,G,B,A
                    *out = ((word & 0xFF) << 16)
                        | (word & 0x00FF00)
                        | ((word >> 16) & 0xFF)
                        | 0xFF00_0000;
                } else {
                    // R,G,B,(X) → R,G,B,A
                    *out = (word & 0x00FF_FFFF) | 0xFF00_0000;
                }
            }
            continue;
        }
        let (src_chunks, _) = src_row.as_chunks::<4>();
        let (dst_chunks, _) = dst_row.as_chunks_mut::<4>();
        for (px, chunk) in src_chunks.iter().zip(dst_chunks) {
            if is_xrgb {
                // B,G,R,(A) → R,G,B,A
                chunk[0] = px[2];
                chunk[1] = px[1];
                chunk[2] = px[0];
                chunk[3] = 255;
            } else {
                // R,G,B,(A) → R,G,B,A
                chunk[0] = px[0];
                chunk[1] = px[1];
                chunk[2] = px[2];
                chunk[3] = 255;
            }
        }
    }
    rgba
}

/// The benchmark should follow the same native conversion as live captures.
pub fn convert_xrgb(bytes: &[u8], w: i32, h: i32, y_invert: bool) -> Vec<u8> {
    convert_to_rgba(
        bytes,
        wl_shm::Format::Xrgb8888,
        w,
        h,
        w.saturating_mul(4),
        y_invert,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shm_layout_rejects_short_rows_and_unrepresentable_pools() {
        use wl_shm::Format::{Bgr888, Rgb565, Xrgb8888};
        assert_eq!(ShmLayout::new(Bgr888, 2, 2, 8).unwrap().size, 16);
        assert!(ShmLayout::new(Rgb565, 1, 1, 4).is_err());
        for (w, h, stride) in [
            (2, 1, 7),
            (1, 0, 4),
            (-1, 1, 8),
            (i32::MAX, 1, 4),
            (1, 2, i32::MAX),
        ] {
            assert!(ShmLayout::new(Xrgb8888, w, h, stride).is_err());
        }
    }

    #[test]
    fn convert_xrgb_little_endian_swizzle() {
        // 1×2 pixels, stride=12: each row = [B,G,R,X] + 8 bytes of other
        // content (tests stride-skipping reads)
        let bytes = [
            10, 20, 30, 255, 0, 0, 0, 0, 0, 0, 0, 0, // row 0
            11, 21, 31, 255, 0, 0, 0, 0, 0, 0, 0, 0, // row 1
        ];
        let out = convert_to_rgba(&bytes, wl_shm::Format::Xrgb8888, 1, 2, 12, false);
        assert_eq!(&out[..8], &[30, 20, 10, 255, 31, 21, 11, 255]);
    }

    #[test]
    fn convert_y_invert() {
        // 1×2, stride=8: two rows, each [B,G,R,X]
        let bytes = [10, 20, 30, 255, 0, 0, 0, 0, 11, 21, 31, 255, 0, 0, 0, 0];
        let out = convert_to_rgba(&bytes, wl_shm::Format::Xrgb8888, 1, 2, 8, true);
        // rows swapped: the second row becomes the first
        assert_eq!(&out[..4], &[31, 21, 11, 255]);
        assert_eq!(&out[4..8], &[30, 20, 10, 255]);
    }

    #[test]
    fn convert_bgr888_and_rgb888_with_padding_and_y_invert() {
        assert_eq!(shm_bytes_per_pixel(wl_shm::Format::Bgr888), Some(3));
        assert_eq!(shm_bytes_per_pixel(wl_shm::Format::Rgb888), Some(3));
        assert_eq!(shm_bytes_per_pixel(wl_shm::Format::Xrgb8888), Some(4));
        assert_eq!(shm_bytes_per_pixel(wl_shm::Format::Rgb565), None);

        // 2×2 packed 24-bit with 2 padding bytes per row (stride = 8 > 2 * 3)
        let bytes = [
            10, 20, 30, 40, 50, 60, 0xAA, 0xBB, // row 0
            70, 80, 90, 100, 110, 120, 0xCC, 0xDD, // row 1
        ];
        // Bgr888 on little-endian: memory [R,G,B] → RGBA [R,G,B,255]
        let bgr = convert_to_rgba(&bytes, wl_shm::Format::Bgr888, 2, 2, 8, false);
        assert_eq!(
            bgr,
            vec![
                10, 20, 30, 255, 40, 50, 60, 255, // row 0
                70, 80, 90, 255, 100, 110, 120, 255, // row 1
            ]
        );
        // Rgb888 on little-endian: memory [B,G,R] → RGBA [R,G,B,255], plus y_invert
        let rgb_inv = convert_to_rgba(&bytes, wl_shm::Format::Rgb888, 2, 2, 8, true);
        assert_eq!(
            rgb_inv,
            vec![
                90, 80, 70, 255, 120, 110, 100, 255, // original row 1
                30, 20, 10, 255, 60, 50, 40, 255, // original row 0
            ]
        );
    }

    #[test]
    fn convert_rejects_short_stride_and_unsupported_formats() {
        // 2×1 Bgr888 needs stride >= 6; stride 5 must fail soft
        assert!(convert_to_rgba(&[0u8; 16], wl_shm::Format::Bgr888, 2, 1, 5, false).is_empty());
        // Truncated backing buffer must fail soft
        assert!(convert_to_rgba(&[0u8; 5], wl_shm::Format::Bgr888, 2, 1, 6, false).is_empty());
        // Unsupported formats (16-bit / 10-bit HDR) must fail soft
        assert!(convert_to_rgba(&[0u8; 16], wl_shm::Format::Rgb565, 2, 1, 8, false).is_empty());
        assert!(
            convert_to_rgba(&[0u8; 16], wl_shm::Format::Xrgb2101010, 2, 1, 8, false).is_empty()
        );
    }
}
