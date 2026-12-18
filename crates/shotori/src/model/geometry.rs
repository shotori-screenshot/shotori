//! Geometry shared by pins, selections and HUD placement.

/// An oversized object cannot fit. Anchor it at the near edge instead
/// of passing inverted bounds to f32::clamp.
pub fn clamp_to(v: f32, lo: f32, hi: f32) -> f32 {
    if lo <= hi { v.clamp(lo, hi) } else { lo }
}
