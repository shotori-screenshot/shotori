//! Normalized desktop frames and display discovery. The selected backend
//! owns native acquisition, orientation and display identity.

use crate::platform::effects::EffectsConfig;
use uuid::Uuid;

mod pixels;

// Re-exported at crate level for the microbenchmark harness (`--bench`)
pub(crate) use pixels::convert_to_rgba;
pub(crate) use pixels::shm_bytes_per_pixel;
pub(crate) use pixels::{rotate_clockwise, rotate_rgba, transpose_rgba};

#[cfg(target_os = "linux")]
mod driver;
#[cfg(target_os = "linux")]
mod wayland;

#[cfg(target_os = "linux")]
pub(crate) const BACKEND: driver::Wayland = driver::Wayland;

/// Recoverable native failures. Downcast the anyhow error to distinguish
/// an explicit permission decision from an unsupported operation. Keep
/// ordinary transport and conversion errors intact for diagnostics.
#[derive(Debug, PartialEq, Eq)]
pub enum BackendError {
    PermissionDenied(&'static str),
    Unsupported(&'static str),
}

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PermissionDenied(op) => write!(f, "permission denied for {op}"),
            Self::Unsupported(op) => write!(f, "backend does not support {op}"),
        }
    }
}

impl std::error::Error for BackendError {}

/// Independent operations: freeze returns its own layout, never requiring
/// an earlier probe (which may be stale, or unavailable without permission).
pub trait DesktopBackend {
    /// Metadata only. Names must agree with frames for the same display.
    fn outputs(&self) -> anyhow::Result<Vec<OutputInfo>> {
        Err(BackendError::Unsupported("display discovery").into())
    }

    /// Return successful outputs in global logical coordinates. Normalize
    /// row order, rotation and channel layout before returning ownership.
    fn freeze(&self, effects: &EffectsConfig) -> anyhow::Result<Vec<Capture>>;

    /// Identity in GPUI's namespace. Never guess from desktop positions.
    fn display_uuid(&self, name: &str) -> Option<Uuid>;
}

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

/// Lightweight output metadata queried independently of capture
/// without copying any framebuffers (`shotori outputs`, `shotori pin <FILE>`).
#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    pub logical_pos: (i32, i32),
    /// Physical size AFTER applying `transform` (matches [`Capture::width`] / [`Capture::height`])
    pub physical_size: (u32, u32),
    /// True logical size after fractional scale and transform
    pub logical_size: (i32, i32),
    /// Native fallback scale. The field retains its original public API name.
    pub wl_scale: f32,
    pub transform: Transform,
    pub refresh_mhz: Option<i32>,
}

impl OutputInfo {
    /// Effective physical-to-logical scale factor (e.g. `1.5` on a fractional HiDPI panel).
    pub fn effective_scale(&self) -> f32 {
        let lw = self.logical_size.0.max(1) as f32;
        if self.physical_size.0 > 0 {
            (self.physical_size.0 as f32 / lw).max(1.)
        } else {
            self.wl_scale.max(1.)
        }
    }

    /// Compatibility adapter for callers that still require a geometry-only
    /// capture. New placement code should use [`DisplayGeometry`] directly.
    pub fn into_geometry_capture(self) -> Capture {
        Capture {
            output_name: self.name,
            logical_pos: self.logical_pos,
            logical_size: Some(self.logical_size),
            scale: self.wl_scale,
            transform: self.transform,
            width: self.physical_size.0.max(1),
            height: self.physical_size.1.max(1),
            rgba: Vec::new(),
        }
    }
}

/// Retained by pin windows after the source pixels are released. Logical
/// dimensions may be fractional when a backend can only report a scale.
#[derive(Debug, PartialEq)]
pub struct DisplayGeometry {
    pub output_name: String,
    pub logical_pos: (i32, i32),
    pub logical_size: (f32, f32),
    pub display_scale: f32,
}

impl From<OutputInfo> for DisplayGeometry {
    fn from(info: OutputInfo) -> Self {
        Self {
            display_scale: info.effective_scale(),
            output_name: info.name,
            logical_pos: info.logical_pos,
            logical_size: (info.logical_size.0 as f32, info.logical_size.1 as f32),
        }
    }
}

impl From<&Capture> for DisplayGeometry {
    fn from(frame: &Capture) -> Self {
        let logical_size = frame.logical_size_f32();
        Self {
            output_name: frame.output_name.clone(),
            logical_pos: frame.logical_pos,
            logical_size,
            display_scale: frame.display_scale(logical_size.0),
        }
    }
}

/// One output. A frozen frame has a unique nonempty session name and
/// tightly packed top-down RGBA8 pixels in displayed orientation.
pub struct Capture {
    pub output_name: String,
    /// Signed origin in the global logical desktop.
    pub logical_pos: (i32, i32),
    /// Displayed logical dimensions, including fractional scaling.
    pub logical_size: Option<(i32, i32)>,
    /// Native fallback ratio when logical size is unavailable. Wayland
    /// reports an integer here even for fractional output scales.
    pub scale: f32,
    /// Orientation already applied to the frame by the backend.
    pub transform: Transform,
    /// Physical size (**already rotated per transform**, matching what the
    /// screen shows)
    pub width: u32,
    pub height: u32,
    /// Pixels already converted to RGBA8, Y-flip applied, rotated per transform
    pub rgba: Vec<u8>,
}

impl Capture {
    /// UI density for output chrome and scroll handoffs. Precise crop
    /// ratios can be below one and must not use this display floor.
    pub fn display_scale(&self, logical_width: f32) -> f32 {
        (self.width as f32 / logical_width.max(1.)).max(1.)
    }

    /// Whether the output has a rotation transform (for logs/debugging)
    pub fn rotated(&self) -> bool {
        self.transform != Transform::Normal
    }

    /// The TRUE logical size (fractional scale + transform aware):
    /// the authoritative value when present, else width÷scale (the
    /// integer-scale fallback — wrong on fractional outputs, corrected
    /// later by the actual window bounds)
    pub fn logical_size_f32(&self) -> (f32, f32) {
        self.logical_size
            .map(|(w, h)| (w as f32, h as f32))
            .unwrap_or((
                self.width as f32 / self.scale,
                self.height as f32 / self.scale,
            ))
    }

    /// Constructor for unit tests in other modules (the normal path is
    /// [`capture_all_outputs`])
    #[cfg(test)]
    pub(crate) fn for_test(logical_pos: (i32, i32), scale: f32) -> Self {
        Self {
            output_name: "test-output".into(),
            logical_pos,
            logical_size: None,
            scale,
            transform: Transform::Normal,
            width: 1920,
            height: 1080,
            rgba: Vec::new(),
        }
    }
}

/// Capture through the selected backend, restoring temporary effects before
/// handing frames to the editor.
pub fn capture_all_outputs_with_effects(effects: &EffectsConfig) -> anyhow::Result<Vec<Capture>> {
    capture_with(&BACKEND, effects)
}

pub fn capture_all_outputs() -> anyhow::Result<Vec<Capture>> {
    capture_all_outputs_with_effects(&EffectsConfig::off())
}

pub fn probe_outputs() -> anyhow::Result<Vec<OutputInfo>> {
    BACKEND.outputs()
}

/// Validate frame metadata without scanning or copying pixel buffers.
pub fn capture_with(
    backend: &dyn DesktopBackend,
    effects: &EffectsConfig,
) -> anyhow::Result<Vec<Capture>> {
    let frames = backend.freeze(effects)?;
    anyhow::ensure!(!frames.is_empty(), "all output captures failed");
    for (i, frame) in frames.iter().enumerate() {
        let name = &frame.output_name;
        anyhow::ensure!(
            !name.is_empty() && !frames[..i].iter().any(|other| other.output_name == *name),
            "empty or duplicate output identity: {name:?}"
        );
        let bytes = (frame.width as usize)
            .checked_mul(frame.height as usize)
            .and_then(|n| n.checked_mul(4));
        anyhow::ensure!(
            !frame.rgba.is_empty() && bytes == Some(frame.rgba.len()),
            "invalid RGBA frame for {name}"
        );
        let (w, h) = frame.logical_size_f32();
        anyhow::ensure!(
            w.is_finite()
                && h.is_finite()
                && w > 0.
                && h > 0.
                && frame.scale.is_finite()
                && frame.scale > 0.,
            "invalid display geometry for {name}"
        );
    }
    Ok(frames)
}

#[cfg(test)]
pub(crate) struct Synthetic(pub fn() -> anyhow::Result<Vec<Capture>>);

#[cfg(test)]
impl DesktopBackend for Synthetic {
    fn freeze(&self, _: &EffectsConfig) -> anyhow::Result<Vec<Capture>> {
        (self.0)()
    }

    fn display_uuid(&self, name: &str) -> Option<Uuid> {
        Uuid::parse_str(name).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel() -> Capture {
        Capture {
            width: 1,
            height: 1,
            rgba: vec![1, 2, 3, 255],
            ..Capture::for_test((0, 0), 1.)
        }
    }

    #[test]
    fn metadata_only_backend_can_place_a_pin_without_screen_capture() {
        struct MetadataOnly;
        impl DesktopBackend for MetadataOnly {
            fn outputs(&self) -> anyhow::Result<Vec<OutputInfo>> {
                Ok(vec![OutputInfo {
                    name: "left".into(),
                    description: String::new(),
                    make: String::new(),
                    model: String::new(),
                    logical_pos: (-1280, 20),
                    physical_size: (1920, 1080),
                    logical_size: (1280, 720),
                    wl_scale: 2.,
                    transform: Transform::Rot90,
                    refresh_mhz: None,
                }])
            }

            fn freeze(&self, _: &EffectsConfig) -> anyhow::Result<Vec<Capture>> {
                Err(BackendError::Unsupported("screen capture").into())
            }

            fn display_uuid(&self, _: &str) -> Option<Uuid> {
                None
            }
        }

        let layout = DisplayGeometry::from(MetadataOnly.outputs().unwrap().remove(0));
        assert_eq!(layout.output_name, "left");
        assert_eq!(layout.logical_pos, (-1280, 20));
        assert_eq!(layout.logical_size, (1280., 720.));
        assert_eq!(layout.display_scale, 1.5);
        let err = capture_with(&MetadataOnly, &EffectsConfig::off())
            .err()
            .unwrap();
        assert_eq!(
            err.downcast_ref(),
            Some(&BackendError::Unsupported("screen capture"))
        );
    }

    #[test]
    fn backend_preserves_denial_and_independent_capability_errors() {
        let denied = Synthetic(|| Err(BackendError::PermissionDenied("capture").into()));
        let err = capture_with(&denied, &EffectsConfig::off()).err().unwrap();
        assert_eq!(
            err.downcast_ref(),
            Some(&BackendError::PermissionDenied("capture"))
        );
        assert_eq!(
            denied.outputs().unwrap_err().downcast_ref(),
            Some(&BackendError::Unsupported("display discovery"))
        );
    }

    #[test]
    fn backend_checks_layout_and_frame_storage_before_editing() {
        let valid = Synthetic(|| Ok(vec![pixel()]));
        assert_eq!(
            capture_with(&valid, &EffectsConfig::off()).unwrap()[0].rgba,
            [1, 2, 3, 255]
        );
        for invalid in [
            Synthetic(|| Ok(vec![])),
            Synthetic(|| Ok(vec![pixel(), pixel()])),
            Synthetic(|| {
                Ok(vec![Capture {
                    output_name: String::new(),
                    ..pixel()
                }])
            }),
            Synthetic(|| {
                Ok(vec![Capture {
                    logical_size: Some((0, 1)),
                    ..pixel()
                }])
            }),
            Synthetic(|| {
                Ok(vec![Capture {
                    scale: f32::NAN,
                    ..pixel()
                }])
            }),
            Synthetic(|| {
                Ok(vec![Capture {
                    width: u32::MAX,
                    height: u32::MAX,
                    ..pixel()
                }])
            }),
            Synthetic(|| {
                Ok(vec![Capture {
                    rgba: vec![0; 3],
                    ..pixel()
                }])
            }),
        ] {
            assert!(capture_with(&invalid, &EffectsConfig::off()).is_err());
        }
    }
}
