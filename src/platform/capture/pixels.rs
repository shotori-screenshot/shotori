//! # Pure pixel processing: format conversion + transform rotation
//!
//! No wayland/gpui dependencies; everything is unit-testable (rotation
//! semantics are checked with small asymmetric matrices).

use super::Transform;

#[cfg(target_os = "linux")]
use wayland_client::protocol::wl_shm;

/// Bytes per pixel for every `wl_shm::Format` that [`convert_to_rgba`]
/// supports. Shared with the Wayland buffer-negotiation handlers so the
/// format allow-list and minimum-stride checks never drift apart.
#[cfg(target_os = "linux")]
pub(crate) fn shm_bytes_per_pixel(format: wl_shm::Format) -> Option<usize> {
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
#[cfg(target_os = "linux")]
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

/// Size after transform (90/270 swap width and height; 180 and the flipped
/// family keep them)
pub(super) fn rotated_size(w: u32, h: u32, t: Transform) -> (u32, u32) {
    use Transform::*;
    match t {
        Normal | Rot180 | Flipped | Flipped180 => (w, h),
        _ => (h, w),
    }
}

/// Reverse one row PIXEL-wise (4-byte groups), not byte-wise — a plain
/// `row.reverse()` would scramble each pixel's channels. The word path
/// needs 4-byte alignment of the row start (fresh allocations and row
/// offsets that are multiples of 4 qualify; fall back to byte swaps).
fn reverse_row_pixels(row: &mut [u8]) {
    let n = row.len() / 4;
    // n == 0 would underflow the index below (debug panic / release OOB);
    // unreachable for real w*4 rows today, one guard from safe.
    if n == 0 {
        return;
    }
    if row.as_ptr().addr().is_multiple_of(4) {
        let words = unsafe { std::slice::from_raw_parts_mut(row.as_mut_ptr().cast::<u32>(), n) };
        words.reverse();
    } else {
        let mut i = 0usize;
        let mut j = n - 1;
        while i < j {
            for k in 0..4 {
                row.swap(i * 4 + k, j * 4 + k);
            }
            i += 1;
            j -= 1;
        }
    }
}

/// Swap axes for horizontal scroll sheets or quarter-turned outputs.
/// Tiles keep both row sets hot, including the short strips at either edge.
pub(crate) fn transpose_rgba(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    swap_axes::<false, false>(rgba, w, h)
}

pub(crate) fn rotate_clockwise(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    swap_axes::<true, false>(rgba, w, h)
}

fn swap_axes<const REVERSE_X: bool, const REVERSE_Y: bool>(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    const TILE: usize = 32;
    let (w, h) = (w as usize, h as usize);
    let (src, tail) = rgba.as_chunks::<4>();
    if !tail.is_empty() || w.checked_mul(h) != Some(src.len()) || src.is_empty() {
        return Vec::new();
    }
    let mut dst = vec![[0u8; 4]; src.len()];
    for top in (0..h).step_by(TILE) {
        for left in (0..w).step_by(TILE) {
            for y in top..(top + TILE).min(h) {
                let dx = if REVERSE_X { h - 1 - y } else { y };
                for x in left..(left + TILE).min(w) {
                    let dy = if REVERSE_Y { w - 1 - x } else { x };
                    dst[dy * h + dx] = src[y * w + x];
                }
            }
        }
    }
    dst.into_flattened()
}

/// Rotate pixels per the output transform so the orientation matches what
/// the screen shows. The physical buffer is in the untransformed orientation.
/// Note: niri's "90° counter-clockwise" (Rot90) actually fills the panel by
/// rotating the buffer **clockwise** 90° (opposite of the protocol wording;
/// pinned down by comparing against grim).
///
/// Wayland defines reflections as a horizontal flip followed by the
/// specified CCW rotation. Each reflection is its own inverse, unlike
/// the pure quarter turns above. Flipped90 reflects across the main
/// diagonal and Flipped270 across the other diagonal.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn rotate_rgba(rgba: Vec<u8>, w: u32, h: u32, t: Transform) -> Vec<u8> {
    use Transform::*;
    match t {
        Normal => rgba,
        Flipped => {
            let mut out = rgba;
            for row in out.chunks_exact_mut((w as usize * 4).max(1)) {
                reverse_row_pixels(row);
            }
            out
        }
        Flipped90 => transpose_rgba(&rgba, w, h),
        Flipped270 => swap_axes::<true, true>(&rgba, w, h),
        Rot180 | Flipped180 => {
            let mut out = rgba;
            let row_len = (w * 4) as usize;
            let n = h as usize;
            let mut tmp = vec![0u8; row_len];
            let mut i = 0;
            while i < n / 2 {
                let a = i * row_len;
                let b = (n - 1 - i) * row_len;
                // Flipped180 swaps rows without reversing their pixels.
                tmp.copy_from_slice(&out[a..a + row_len]);
                out.copy_within(b..b + row_len, a);
                out[b..b + row_len].copy_from_slice(&tmp);
                if t == Rot180 {
                    reverse_row_pixels(&mut out[a..a + row_len]);
                    reverse_row_pixels(&mut out[b..b + row_len]);
                }
                i += 1;
            }
            if t == Rot180 && n % 2 == 1 {
                let m = (n / 2) * row_len;
                reverse_row_pixels(&mut out[m..m + row_len]);
            }
            out
        }
        Rot90 => rotate_clockwise(&rgba, w, h),
        Rot270 => swap_axes::<false, true>(&rgba, w, h),
    }
}

// tests avoids `use super::*`: the parent module's glob import pulls gpui's
// test macro in and shadows the built-in #[test] (see the comment in
// selection.rs)
#[cfg(test)]
mod tests {
    use super::*;

    /// 3×2 pixel grid, values encode coordinates (x*10+y):
    /// ```text
    ///  00 10 20
    ///  01 11 21
    /// ```
    fn grid(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&[x as u8 * 10 + y as u8, 0, 0, 255]);
            }
        }
        v
    }

    fn px_at(rgba: &[u8], w: u32, x: u32, y: u32) -> u8 {
        rgba[(y * w + x) as usize * 4]
    }

    #[test]
    fn tiled_transforms_cover_partial_tiles_and_thin_images() {
        for (w, h) in [(1, 65), (33, 1), (67, 35), (32, 32)] {
            let src: Vec<u8> = (0..w * h).flat_map(u32::to_le_bytes).collect();
            let transpose = transpose_rgba(&src, w, h);
            assert_eq!(transpose_rgba(&transpose, h, w), src);
            let cw = rotate_clockwise(&src, w, h);
            assert_eq!(rotate_rgba(cw, h, w, Transform::Rot270), src);
        }
        assert!(transpose_rgba(&[0; 3], 1, 1).is_empty());
        assert!(transpose_rgba(&[], 0, u32::MAX).is_empty());
    }

    #[test]
    fn rotate_90_clockwise() {
        // niri's _90 (literally 90 CCW) measured = rotate buffer clockwise:
        // 00 10 20        01 00
        // 01 11 21   →    11 10
        //                 21 20
        let out = rotate_rgba(grid(3, 2), 3, 2, Transform::Rot90);
        assert_eq!(out.len(), grid(3, 2).len());
        assert_eq!(px_at(&out, 2, 0, 0), 1); // 01
        assert_eq!(px_at(&out, 2, 1, 0), 0); // 00
        assert_eq!(px_at(&out, 2, 0, 1), 11); // 11
        assert_eq!(px_at(&out, 2, 1, 2), 20); // bottom-right = original top-right
    }

    #[test]
    fn rotate_270_counter_clockwise() {
        // 00 10 20        20 21
        // 01 11 21   →    10 11
        //                 00 01
        let out = rotate_rgba(grid(3, 2), 3, 2, Transform::Rot270);
        assert_eq!(px_at(&out, 2, 0, 0), 20);
        assert_eq!(px_at(&out, 2, 1, 0), 21);
        assert_eq!(px_at(&out, 2, 0, 2), 0); // 00 (bottom-left = original top-left)
        assert_eq!(px_at(&out, 2, 1, 2), 1); // 01
    }

    #[test]
    fn rotate_180() {
        let out = rotate_rgba(grid(3, 2), 3, 2, Transform::Rot180);
        // all four corners correct (rotated_size's _180 branch was once wrong
        // and fake-passed via unwritten memory)
        assert_eq!(px_at(&out, 3, 0, 0), 21); // original bottom-right
        assert_eq!(px_at(&out, 3, 2, 1), 0); // original top-left
        assert_eq!(px_at(&out, 3, 2, 0), 1); // original bottom-left
        assert_eq!(px_at(&out, 3, 0, 1), 20); // original top-right
    }

    #[test]
    fn reflected_output_matrices_and_inverse() {
        use Transform::*;
        for (transform, size, expected) in [
            (Flipped, (3, 2), [20, 10, 0, 21, 11, 1]),
            (Flipped90, (2, 3), [0, 1, 10, 11, 20, 21]),
            (Flipped180, (3, 2), [1, 11, 21, 0, 10, 20]),
            (Flipped270, (2, 3), [21, 20, 11, 10, 1, 0]),
        ] {
            let pixels = rotate_rgba(grid(3, 2), 3, 2, transform);
            assert_eq!(rotated_size(3, 2, transform), size);
            assert_eq!(
                pixels.iter().step_by(4).copied().collect::<Vec<_>>(),
                expected
            );
            assert_eq!(rotate_rgba(pixels, size.0, size.1, transform), grid(3, 2));
        }
    }

    #[test]
    fn rotate_swaps_size() {
        use Transform::*;
        assert_eq!(rotated_size(3, 2, Normal), (3, 2));
        assert_eq!(rotated_size(3, 2, Rot90), (2, 3));
        assert_eq!(rotated_size(3, 2, Rot270), (2, 3));
        assert_eq!(rotated_size(3, 2, Rot180), (3, 2));
    }

    #[cfg(target_os = "linux")]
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

    #[cfg(target_os = "linux")]
    #[test]
    fn convert_y_invert() {
        // 1×2, stride=8: two rows, each [B,G,R,X]
        let bytes = [10, 20, 30, 255, 0, 0, 0, 0, 11, 21, 31, 255, 0, 0, 0, 0];
        let out = convert_to_rgba(&bytes, wl_shm::Format::Xrgb8888, 1, 2, 8, true);
        // rows swapped: the second row becomes the first
        assert_eq!(&out[..4], &[31, 21, 11, 255]);
        assert_eq!(&out[4..8], &[30, 20, 10, 255]);
    }

    #[cfg(target_os = "linux")]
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

    #[cfg(target_os = "linux")]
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
