//! Normalized desktop frames and display discovery. The selected backend
//! owns native acquisition, orientation and display identity.

use crate::effects::EffectsConfig;
use std::borrow::Borrow;
use uuid::Uuid;

/// A generated label is useful within one snapshot but cannot identify
/// a display on a second connection, even if it resembles a real connector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputIdentity {
    Native,
    SessionOnly,
}

/// The only property needed to pair either a frozen frame or a pin layout
/// with a native display. Borrowed captures remain usable without copying.
pub trait DisplayTarget {
    fn native_name(&self) -> Option<&str>;
}

impl<C: Borrow<Capture>> DisplayTarget for C {
    fn native_name(&self) -> Option<&str> {
        let frame = self.borrow();
        (frame.identity == OutputIdentity::Native).then_some(frame.output_name.as_str())
    }
}

impl DisplayTarget for DisplayGeometry {
    fn native_name(&self) -> Option<&str> {
        (self.identity == OutputIdentity::Native).then_some(self.output_name.as_str())
    }
}

pub use super::BackendError;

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

pub use pixels::Transform;

/// Lightweight output metadata queried independently of capture
/// without copying any framebuffers (`shotori outputs`, `shotori pin <FILE>`).
#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    pub name: String,
    pub identity: OutputIdentity,
    pub description: String,
    pub make: String,
    pub model: String,
    pub logical_pos: (i32, i32),
    /// Physical size AFTER applying `transform` (matches [`Capture::width`] / [`Capture::height`])
    pub physical_size: (u32, u32),
    /// True logical size after fractional scale and transform
    pub logical_size: (i32, i32),
    /// Native fallback scale before fractional correction.
    pub native_scale: f32,
    pub transform: Transform,
    pub refresh_mhz: Option<i32>,
}

impl OutputInfo {
    /// Scale reported by the driver before accounting for logical geometry.
    pub fn native_scale(&self) -> f32 {
        self.native_scale
    }

    /// Effective physical-to-logical scale factor (e.g. `1.5` on a fractional HiDPI panel).
    pub fn effective_scale(&self) -> f32 {
        let lw = self.logical_size.0.max(1) as f32;
        if self.physical_size.0 > 0 {
            (self.physical_size.0 as f32 / lw).max(1.)
        } else {
            self.native_scale.max(1.)
        }
    }

    /// Compatibility adapter for callers that still require a geometry-only
    /// capture. New placement code should use [`DisplayGeometry`] directly.
    pub fn into_geometry_capture(self) -> Capture {
        Capture {
            output_name: self.name,
            identity: self.identity,
            logical_pos: self.logical_pos,
            logical_size: Some(self.logical_size),
            scale: self.native_scale,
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
    pub identity: OutputIdentity,
    pub logical_pos: (i32, i32),
    pub logical_size: (f32, f32),
    pub display_scale: f32,
}

impl From<OutputInfo> for DisplayGeometry {
    fn from(info: OutputInfo) -> Self {
        Self {
            display_scale: info.effective_scale(),
            output_name: info.name,
            identity: info.identity,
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
            identity: frame.identity,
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
    pub identity: OutputIdentity,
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
    /// [`capture_with`])
    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(logical_pos: (i32, i32), scale: f32) -> Self {
        Self {
            output_name: "test-output".into(),
            identity: OutputIdentity::Native,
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
        anyhow::ensure!(
            !frame.rgba.is_empty()
                && pixels::frame_matches(&frame.rgba, (frame.width, frame.height)),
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

#[cfg(any(test, feature = "test-support"))]
pub struct Synthetic(pub fn() -> anyhow::Result<Vec<Capture>>);

#[cfg(any(test, feature = "test-support"))]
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
                    identity: super::OutputIdentity::Native,
                    description: String::new(),
                    make: String::new(),
                    model: String::new(),
                    logical_pos: (-1280, 20),
                    physical_size: (1920, 1080),
                    logical_size: (1280, 720),
                    native_scale: 2.,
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
