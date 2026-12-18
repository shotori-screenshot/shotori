//! A sampled region and its exact geometry travel together.
use crate::effects::EffectsConfig;
use std::sync::{Arc, Mutex};

pub struct RegionRequest {
    pub output: String,
    pub rect: Arc<Mutex<ScrollRect>>,
    pub effects: EffectsConfig,
}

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
    fn capture_once(&mut self) -> anyhow::Result<RegionFrame>;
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
