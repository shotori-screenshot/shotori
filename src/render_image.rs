//! # In-memory pixels → gpui display: the one place that owns the contract
//!
//! **RenderImage expects BGRA bytes** (gpui's img.rs decode path performs the
//! same RGBA→BGRA swap; we skip decoding and feed memory directly, so we must
//! swap R/B ourselves). Hard-learned lesson: "capture looks right, display
//! looks wrong" — two independent swaps scattered around is a trap, so the
//! conversion is centralized here.
//!
//! This is a leaf module on purpose: `model/` and `annotation/` render caches
//! need the same swap, and both must not depend on `ui/` (dependency
//! direction is `ui → model → platform`). `ui::image_util` re-exports the
//! constructor so existing ui call sites keep their path.

use std::sync::Arc;

use gpui_kit::*;
use image::{Frame, ImageBuffer};
use smallvec::SmallVec;

/// RGBA8 in-memory pixels → a RenderImage ready for `img()` (swaps R/B inside)
pub fn rgba_to_render_image(rgba: Vec<u8>, w: u32, h: u32) -> Arc<RenderImage> {
    let mut bgra = rgba;
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    from_bgra(bgra, w, h)
}

/// A retained RGBA source needs a separate BGRA image. Convert directly
/// into the allocation GPUI will own, avoiding a full memcpy before the
/// swizzle. A fresh image ID is required when atlas pixels change.
pub(crate) fn render_image_from_rgba_slice(rgba: &[u8], w: u32, h: u32) -> Arc<RenderImage> {
    let pixels: Vec<_> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[r, g, b, a]| [b, g, r, a])
        .collect();
    from_bgra(pixels.into_flattened(), w, h)
}

fn from_bgra(bgra: Vec<u8>, w: u32, h: u32) -> Arc<RenderImage> {
    let buf = ImageBuffer::from_raw(w, h, bgra)
        .unwrap_or_else(|| ImageBuffer::from_pixel(1, 1, image::Rgba([0, 0, 0, 255])));
    Arc::new(RenderImage::new(SmallVec::from_elem(Frame::new(buf), 1)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn borrowed_and_owned_images_preserve_alpha_and_swap_red_blue() {
        let input = [0, 1, 2, 3, 4, 5, 6, 7, 8];
        let pixels = &input[1..];
        let owned = super::rgba_to_render_image(pixels.to_vec(), 2, 1);
        let borrowed = super::render_image_from_rgba_slice(pixels, 2, 1);
        assert_eq!(owned.as_bytes(0).unwrap(), &[3, 2, 1, 4, 7, 6, 5, 8]);
        assert_eq!(borrowed.as_bytes(0), owned.as_bytes(0));
    }
}
