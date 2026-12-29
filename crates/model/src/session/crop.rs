//! Select a pixel grid once for the dimension chip and the export paths.
//! Measuring a drag never copies the captured pixels.
use super::{RasterSelection, Screen, ScreenshotSession, ScrollRect};
use crate::{export::PixelCrop, placement::round_px};
use ::geometry::*;
use ::platform::capture::Capture;

/// The logical selection can extend over a gap or an empty image backdrop.
/// In that case there may be no physical pixels to deliver.
#[derive(Clone, Copy)]
pub struct SelectionGeometry {
    pub logical: Bounds<Pixels>,
    pub physical: Option<(u32, u32)>,
    pub preview_scale: f32,
}

impl ScreenshotSession {
    fn rounded_selection(&self, mut selection: Bounds<Pixels>) -> Option<Bounds<Pixels>> {
        // Round on a non-negative logical grid. Rounding negative half-points
        // away from zero would shift an edge on outputs left of the origin.
        let origin = self.desktop_bounds()?.origin;
        selection.origin -= origin;
        let mut rounded = round_px(selection);
        rounded.origin += origin;
        Some(rounded)
    }

    pub fn selection_geometry(&self) -> Option<SelectionGeometry> {
        let selection = self.selection.bounds()?;
        let grid = CropGrid::new(&self.screens, selection);
        let physical = match &self.image_source {
            Some(src) => src
                .crop(self.selection)
                .map(|area| (area.width, area.height)),
            None => grid.as_ref().map(|g| (g.width, g.height)),
        };
        Some(SelectionGeometry {
            logical: self.rounded_selection(selection)?,
            physical,
            preview_scale: grid.map_or(0., |g| g.scale),
        })
    }

    /// Scroll and recording requests are integer logical pixels on one output.
    /// Check containment before rounding so a real straddle stays ineligible.
    pub fn scroll_region(&self, output: &str) -> Option<ScrollRect> {
        let screen = self.screen_bounds(output)?;
        let selection = self.selection.bounds()?;
        // Reconstructing the width of an intersection introduces enough
        // roundoff to reject an entirely interior selection after one zoom.
        if selection.left() < screen.left()
            || selection.top() < screen.top()
            || selection.right() > screen.right()
            || selection.bottom() > screen.bottom()
        {
            return None;
        }
        let rounded = self.rounded_selection(selection)?;
        let local = rounded.origin - screen.origin;
        let rect = ScrollRect {
            x: f32::from(local.x) as i32,
            y: f32::from(local.y) as i32,
            width: f32::from(rounded.size.width) as i32,
            height: f32::from(rounded.size.height) as i32,
        };
        (rect.width >= 16 && rect.height >= 16).then_some(rect)
    }
}

struct Tile<'a> {
    capture: &'a Capture,
    logical: Bounds<Pixels>,
    area: PixelCrop,
    scale: f32,
}

fn tiles(screens: &[Screen], selection: Bounds<Pixels>) -> impl Iterator<Item = Tile<'_>> {
    screens.iter().filter_map(move |screen| {
        let bounds = screen.bounds();
        let logical = selection.intersect(&bounds);
        let mut local = logical;
        local.origin -= bounds.origin;
        let capture = &screen.capture;
        let scale = screen.pixel_scale()?;
        // A logical sliver can round to zero on its native screen. It
        // contributes neither pixels nor an upscaling vote to the result.
        let area = PixelCrop::new(capture.width, capture.height, local, scale)?;
        Some(Tile {
            capture,
            logical,
            area,
            scale,
        })
    })
}

// Align the composite to a participating native grid. Starting a new
// grid at the fractional selection origin can turn a real edge column
// into a zero-width destination, even on two adjacent 1x screens.
struct CropGrid<'a> {
    anchor: Point<Pixels>,
    start: Point<i64>,
    width: u32,
    height: u32,
    scale: f32,
    single: Option<Tile<'a>>,
}

fn project(position: Point<Pixels>, anchor: Point<Pixels>, scale: f32) -> Point<i64> {
    let local = position - anchor;
    // On the negative side of the anchor a half-pixel still rounds right
    // or down. Widen before adding 0.5 to preserve the last fractional bit.
    let edge = |v: Pixels| (f64::from(f32::from(v) * scale) + 0.5).floor() as i64;
    point(edge(local.x), edge(local.y))
}

impl<'a> CropGrid<'a> {
    fn new(screens: &'a [Screen], selection: Bounds<Pixels>) -> Option<Self> {
        let mut tiles = tiles(screens, selection);
        let first = tiles.next()?;
        let mut scale = first.scale;
        let mut reference = first.capture.logical_pos;
        let mut extent = first.logical;
        let mut single = Some(first);
        for tile in tiles {
            single = None;
            extent = extent.union(&tile.logical);
            // Resolve ties independently of compositor enumeration order.
            if tile.scale > scale || (tile.scale == scale && tile.capture.logical_pos < reference) {
                scale = tile.scale;
                reference = tile.capture.logical_pos;
            }
        }
        let anchor = point(px(reference.0 as f32), px(reference.1 as f32));
        let (start, width, height) = if let Some(tile) = &single {
            let area = &tile.area;
            (
                point(i64::from(area.x), i64::from(area.y)),
                area.width,
                area.height,
            )
        } else {
            let start = project(extent.origin, anchor, scale);
            let end = project(extent.bottom_right(), anchor, scale);
            let width = u32::try_from(end.x.checked_sub(start.x)?).ok()?;
            let height = u32::try_from(end.y.checked_sub(start.y)?).ok()?;
            (start, width, height)
        };
        (width > 0 && height > 0).then_some(Self {
            anchor,
            start,
            width,
            height,
            scale,
            single,
        })
    }

    fn origin(&self) -> Point<Pixels> {
        self.anchor
            + point(
                px(self.start.x as f32 / self.scale),
                px(self.start.y as f32 / self.scale),
            )
    }

    fn offset(&self, edge: Point<Pixels>) -> Point<u32> {
        let p = project(edge, self.anchor, self.scale);
        point(
            p.x.saturating_sub(self.start.x)
                .clamp(0, i64::from(self.width)) as u32,
            p.y.saturating_sub(self.start.y)
                .clamp(0, i64::from(self.height)) as u32,
        )
    }

    fn compose(&self, screens: &[Screen], selection: Bounds<Pixels>) -> Option<Vec<u8>> {
        if let Some(tile) = &self.single {
            return tile.area.copy_from(&tile.capture.rgba);
        }
        let bytes = (self.width as usize)
            .checked_mul(self.height as usize)?
            .checked_mul(4)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(bytes).ok()?;
        pixels.resize(bytes, 0);
        let mut out = image::RgbaImage::from_raw(self.width, self.height, pixels)?;
        for tile in tiles(screens, selection) {
            let start = self.offset(tile.logical.origin);
            let end = self.offset(tile.logical.bottom_right());
            let width = end.x.checked_sub(start.x)?;
            let height = end.y.checked_sub(start.y)?;
            if width == 0 || height == 0 {
                continue;
            }
            let source = tile.area.copy_from(&tile.capture.rgba)?;
            let image = image::RgbaImage::from_raw(tile.area.width, tile.area.height, source)?;
            // imageops::resize copies even at 1:1. The highest-density
            // screen typically already matches the composite grid.
            let image = if image.dimensions() == (width, height) {
                image
            } else {
                image::imageops::resize(
                    &image,
                    width,
                    height,
                    image::imageops::FilterType::Triangle,
                )
            };
            image::imageops::replace(&mut out, &image, start.x.into(), start.y.into());
        }
        Some(out.into_raw())
    }
}

pub(super) fn crop_pixels(screens: &[Screen], selected: Bounds<Pixels>) -> Option<RasterSelection> {
    let grid = CropGrid::new(screens, selected)?;
    Some(RasterSelection {
        scale: grid.scale,
        width: grid.width,
        height: grid.height,
        rgba: grid.compose(screens, selected)?,
        bounds: Bounds::new(
            grid.origin(),
            size(
                px(grid.width as f32 / grid.scale),
                px(grid.height as f32 / grid.scale),
            ),
        ),
    })
}
