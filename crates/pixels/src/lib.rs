//! Pure pixel transforms. Tests use small asymmetric matrices to expose
//! accidental reflection or axis swaps.

/// Output orientation, platform-neutral (converted from
/// `wl_output::Transform`)
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Transform {
    #[default]
    Normal,
    Rot90,
    Rot180,
    Rot270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl Transform {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Rot90 => "90",
            Self::Rot180 => "180",
            Self::Rot270 => "270",
            Self::Flipped => "flipped",
            Self::Flipped90 => "flipped-90",
            Self::Flipped180 => "flipped-180",
            Self::Flipped270 => "flipped-270",
        }
    }
}

pub fn frame_matches(frame: &[u8], (width, height): (u32, u32)) -> bool {
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        == Some(frame.len())
}

/// Size after transform (90/270 swap width and height; 180 and the flipped
/// family keep them)
pub fn rotated_size(w: u32, h: u32, t: Transform) -> (u32, u32) {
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
pub fn transpose_rgba(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    swap_axes::<false, false>(rgba, w, h)
}

pub fn rotate_clockwise(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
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
/// Returns an empty buffer for mismatched dimensions.
pub fn rotate_rgba(rgba: Vec<u8>, w: u32, h: u32, t: Transform) -> Vec<u8> {
    use Transform::*;
    if rgba.is_empty() || !frame_matches(&rgba, (w, h)) {
        return Vec::new();
    }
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
            let row_len = w as usize * 4;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_validates_frame_before_indexing() {
        for (w, h) in [(0, 1), (1, 2), (u32::MAX, u32::MAX)] {
            assert!(rotate_rgba(vec![0; 4], w, h, Transform::Rot180).is_empty());
        }
        assert_eq!(rotate_rgba(vec![1; 4], 1, 1, Transform::Rot180), vec![1; 4]);
    }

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
}
