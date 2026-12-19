//! Immutable RGBA snapshots. Native views can share a frame without encoding it.
use std::sync::Arc;
#[derive(Debug)]
pub struct RasterImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
impl AsRef<[u8]> for RasterImage {
    fn as_ref(&self) -> &[u8] {
        &self.rgba
    }
}
pub fn rgba_to_render_image(rgba: Vec<u8>, width: u32, height: u32) -> Arc<RasterImage> {
    Arc::new(RasterImage {
        width,
        height,
        rgba,
    })
}
pub fn render_image_from_rgba_slice(rgba: &[u8], w: u32, h: u32) -> Arc<RasterImage> {
    rgba_to_render_image(rgba.to_vec(), w, h)
}
#[cfg(test)]
mod tests {
    #[test]
    fn borrowed_and_owned_keep_rgba_order() {
        let pixels = [1, 2, 3, 4, 5, 6, 7, 8];
        let owned = super::rgba_to_render_image(pixels.to_vec(), 2, 1);
        let borrowed = super::render_image_from_rgba_slice(&pixels, 2, 1);
        assert_eq!(owned.rgba, pixels);
        assert_eq!(borrowed.rgba, owned.rgba);
    }
}
