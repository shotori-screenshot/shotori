//! A sampled region and its exact geometry travel together.
/// A long-screenshot capture region: output-local logical integer px,
/// the coordinate contract of `capture_output_region` (see
/// the editor selection).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl ScrollRect {
    pub fn fits(self, width: i32, height: i32) -> bool {
        self.x >= 0
            && self.y >= 0
            && self.width > 0
            && self.height > 0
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

/// Each buffer carries the exact request that produced it. Looking up a
/// mutable rectangle after a copy can pair old pixels with a newer drag.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub rect: ScrollRect,
    pub width: u32,
    pub height: u32,
}

pub struct RegionFrame {
    geometry: Geometry,
    rgba: Vec<u8>,
}

impl RegionFrame {
    pub fn into_parts(self) -> (Geometry, Vec<u8>) {
        (self.geometry, self.rgba)
    }

    pub fn new(rect: ScrollRect, width: u32, height: u32, rgba: Vec<u8>) -> anyhow::Result<Self> {
        anyhow::ensure!(
            rect.x >= 0 && rect.y >= 0 && rect.width > 0 && rect.height > 0,
            "invalid logical region"
        );
        anyhow::ensure!(
            !rgba.is_empty() && pixels::frame_matches(&rgba, (width, height)),
            "invalid RGBA region"
        );
        Ok(Self {
            geometry: Geometry {
                rect,
                width,
                height,
            },
            rgba,
        })
    }
}

pub trait FrameSource {
    fn capture_region(&mut self, rect: ScrollRect) -> anyhow::Result<RegionFrame>;
}

/// Pre-canvas startup errors mapped onto localized `scroll.fail.*` keys
/// so user notifications never expose untranslated internal prose.
#[derive(Debug)]
pub enum StartupError {
    RotatedOutput,
    OutsideOutput,
    SelectionTooSmall,
    SelectionTooLarge,
    Other(anyhow::Error),
}

impl From<anyhow::Error> for StartupError {
    fn from(err: anyhow::Error) -> Self {
        Self::Other(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_edges_are_inclusive_but_overflow_is_invalid() {
        let rect = ScrollRect {
            x: 9,
            y: 19,
            width: 1,
            height: 1,
        };
        assert!(rect.fits(10, 20));
        assert!(!rect.fits(9, 20));
        assert!(!rect.fits(10, 19));
        assert!(!ScrollRect { width: 0, ..rect }.fits(10, 20));
        assert!(
            !ScrollRect {
                y: i32::MAX,
                ..rect
            }
            .fits(10, i32::MAX)
        );
    }
}
