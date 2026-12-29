//! Selection exports and the retained layers used by the native canvas.
//! This path can reuse an exact raster cache hit, but never starts a preview worker.

use super::{RasterSelection, ScreenshotSession, crop::crop_pixels};

impl ScreenshotSession {
    pub fn crop(&self, output: &str) -> Option<(u32, u32, Vec<u8>)> {
        self.crop_impl(output, true)
            .map(|r| (r.width, r.height, r.rgba))
    }

    /// Preserve the exact logical bounds of the rasterized crop for pin placement.
    pub fn crop_for_pin(&self, output: &str) -> Option<RasterSelection> {
        self.crop_impl(output, true)
    }

    /// Recognition needs original pixels even after the user draws over them.
    pub fn original_selection(&self, output: &str) -> Option<RasterSelection> {
        self.crop_impl(output, false)
    }

    /// Composite only through the last mark that reads the backdrop.
    /// Later source-over marks stay separate in the native preview.
    pub fn preview_backdrop(&self, output: &str, count: usize) -> Option<RasterSelection> {
        self.preview_layers(output, self.annotations.visible().take(count))
    }

    /// Render a retained stack in paint order, excluding independent live layers.
    pub fn preview_layers<'a>(
        &self,
        output: &str,
        shapes: impl Iterator<Item = &'a annotation::Shape>,
    ) -> Option<RasterSelection> {
        let mut crop = self.original_selection(output)?;
        let rasterize = if self.pin_anchor.is_some() {
            annotation::Annotations::rasterize_pin_shapes
        } else {
            annotation::Annotations::rasterize_shapes
        };
        rasterize(
            shapes,
            &mut crop.rgba,
            crop.width,
            crop.height,
            crop.bounds.origin,
            crop.scale,
        );
        Some(crop)
    }

    /// Export without annotations — also the `full` subcommand's path.
    pub fn crop_original(&self, output: &str) -> Option<(u32, u32, Vec<u8>)> {
        self.original_selection(output)
            .map(|r| (r.width, r.height, r.rgba))
    }

    /// Keep the original single-output crop when possible. Spanning selections
    /// use the highest participating pixel density; desktop gaps stay transparent.
    fn crop_impl(&self, fallback_output: &str, marked: bool) -> Option<RasterSelection> {
        self.crop_composite(fallback_output, marked, true)
    }

    /// Test seam: the export-grade composite of the COMMITTED marks only —
    /// exactly what the filtered preview shows while a freehand draft is
    /// in flight, since the live stroke rides as a vector overlay
    /// (see `Overlay::render`) and never bakes into the preview image.
    #[cfg(any(test, feature = "test-support"))]
    pub fn crop_without_freehand_draft(&self, output: &str) -> Option<(u32, u32, Vec<u8>)> {
        Self::crop_composite(self, output, true, false).map(|r| (r.width, r.height, r.rgba))
    }

    /// Freeze the selection at dispatch. The worker owns shared captures
    /// and visible marks only, so later edits cannot change the export.
    pub fn crop_job(
        &self,
        output: &str,
        marked: bool,
    ) -> impl FnOnce() -> Option<RasterSelection> + Send + use<> {
        let cached = if marked { self.cached_crop() } else { None };
        let selected = self
            .selection
            .bounds()
            .or_else(|| self.screen_bounds(output));
        let screens = self.screens.clone();
        let annotations = (marked && cached.is_none()).then(|| self.annotations.render_snapshot());
        move || {
            if let Some(cached) = cached {
                return Some(cached());
            }
            let mut raster = crop_pixels(&screens, selected?)?;
            if let Some(annotations) = annotations {
                annotations.rasterize(
                    &mut raster.rgba,
                    raster.width,
                    raster.height,
                    raster.bounds.origin,
                    raster.scale,
                );
            }
            Some(raster)
        }
    }

    fn crop_composite(
        &self,
        fallback_output: &str,
        marked: bool,
        include_draft: bool,
    ) -> Option<RasterSelection> {
        if marked && let Some(cached) = self.cached_crop() {
            return Some(cached());
        }
        let selected = self
            .selection
            .bounds()
            .or_else(|| self.screen_bounds(fallback_output))?;
        let mut raster = crop_pixels(&self.screens, selected)?;
        if marked {
            let (w, h, origin, scale) = (
                raster.width,
                raster.height,
                raster.bounds.origin,
                raster.scale,
            );
            if include_draft {
                self.annotations
                    .rasterize(&mut raster.rgba, w, h, origin, scale);
            } else {
                annotation::Annotations::rasterize_shapes(
                    self.annotations.committed().iter(),
                    &mut raster.rgba,
                    w,
                    h,
                    origin,
                    scale,
                );
            }
        }
        Some(raster)
    }
}
