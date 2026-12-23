//! Shared values for floating controls. See docs/design/capsule.md.
//! Layout and hit targets stay with the model and its placement rules.
use nsh_core::prelude::*;

pub(crate) const PANEL_RADIUS: f32 = 14.;
pub(crate) const CONTROL_RADIUS: f32 = 8.;
pub(crate) const GLYPH: f32 = 18.;
pub(crate) const RESPONSE_MS: f32 = 120.;
pub(crate) const PRESS_SCALE: f32 = 0.91;

pub(crate) const ENTER_MS: f32 = 160.;
pub(crate) const SLIDE_MS: f32 = 150.;
pub(crate) const HOVER_MS: f32 = 95.;

pub(crate) fn enabled() -> bool {
    !reduce_motion() && !model::settings::current().capture().reduce_motion
}

pub(crate) fn enter() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(ENTER_MS))
        .track(
            MotionChannel::Opacity,
            [Keyframe::new(0.35), Keyframe::new(1.)],
        )
        .track(
            MotionChannel::TranslateY,
            [Keyframe::new(4.), Keyframe::new(0.)],
        )
}

pub(crate) fn slide(dx: f32) -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(SLIDE_MS)).track(
        MotionChannel::TranslateX,
        [Keyframe::new(dx), Keyframe::new(0.)],
    )
}

pub(crate) fn shadow(y: f32, blur: f32, spread: f32, color: u32) -> BoxShadow {
    BoxShadow {
        offset_y: Points(y),
        blur: Points(blur),
        spread: Points(spread),
        color: rgba(color).into(),
        ..Default::default()
    }
}

pub(crate) fn floating_shadow() -> [BoxShadow; 2] {
    [
        shadow(1., 3., 0., 0x00000026),
        shadow(6., 14., -3., 0x00000033),
    ]
}
