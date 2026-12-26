//! Shared values for floating controls. See docs/design/capsule.md.
//! Layout and hit targets stay with the model and its placement rules.
use nsh_core::prelude::*;
use ui::theme;

pub(crate) const LABEL: f32 = 12.;
const HINT_RADIUS: f32 = 7.;
pub(crate) const HINT: f32 = 11.5;
pub(crate) const RISE: f32 = 4.;

pub(crate) const PANEL_RADIUS: f32 = 14.;
pub(crate) const CONTROL_RADIUS: f32 = 8.;
pub(crate) const GLYPH: f32 = 18.;
pub(crate) const RESPONSE_MS: f32 = 120.;
pub(crate) const PRESS_SCALE: f32 = 0.91;

pub(crate) const ENTER_MS: f32 = 160.;
pub(crate) const SLIDE_MS: f32 = 150.;
pub(crate) const HOVER_MS: f32 = 95.;

// A spatial change (a selection or a list moving) has a different job
// from hover ink. Keep these roles distinct even at similar durations.
pub(crate) const SNAP_MS: f32 = 110.;
pub(crate) const REORDER_MS: f32 = 105.;
pub(crate) const NAVIGATION_MS: f32 = 175.;
pub(crate) const SIDEBAR_MS: f32 = 180.;
pub(crate) const NOTICE_MS: f32 = 85.;
pub(crate) const POPUP_MS: f32 = 110.;

fn motion_allowed(system_reduced: bool, app_reduced: bool) -> bool {
    !system_reduced && !app_reduced
}

/// The preferences window must honor the draft before it is saved.
pub(crate) fn enabled_for(app_reduced: bool) -> bool {
    motion_allowed(reduce_motion(), app_reduced)
}

pub(crate) fn enabled() -> bool {
    enabled_for(model::settings::current().capture().reduce_motion)
}

pub(crate) fn surface<T: Styled>(v: T) -> T {
    let t = theme::c();
    v.rounded(px(PANEL_RADIUS))
        .bg(rgba(t.capsule_surface()))
        .border_1()
        .border_color(rgba(t.capsule_border()))
        .shadow(floating_shadow())
}

pub(crate) fn hint(label: String) -> nsh_core::element::View {
    let t = theme::c();
    view()
        .px(px(9.))
        .py(px(4.))
        .rounded(px(HINT_RADIUS))
        .bg(rgba(t.capsule_sheet_surface()))
        .border_1()
        .border_color(rgba(t.capsule_border()))
        .shadow([shadow(3., 10., 0., 0x00000038)])
        .child(
            text(label)
                .text_size(px(HINT))
                .text_color(rgba(t.toolbar_text)),
        )
}

#[derive(Clone, Copy)]
pub(crate) enum ButtonStyle {
    Plain,
    /// The parent paints a travelling indicator behind the selected cell.
    Marked,
    /// Primary actions have the same ink as checked options but are momentary.
    Solid {
        selected: bool,
    },
}

impl ButtonStyle {
    pub fn ink(self) -> u32 {
        let t = theme::c();
        match self {
            Self::Solid { .. } => t.capsule_on_accent(),
            _ => t.toolbar_text,
        }
    }
}

/// The hit target, focus and activation stay on the Base button. PressUp
/// also fires when a gesture leaves or is cancelled. Only its child moves.
pub(crate) fn button(
    label: String,
    style: ButtonStyle,
    content: impl IntoElement,
) -> nsh_base::ButtonElement {
    let t = theme::c();
    let animate = enabled();
    let down = signal(false);
    let (selected, fill, hover) = match style {
        ButtonStyle::Plain => (false, 0, t.capsule_hover()),
        ButtonStyle::Marked => (true, 0, 0),
        ButtonStyle::Solid { selected } => (selected, t.accent, t.accent),
    };
    let content = view()
        .pointer_events(PointerEvents::None)
        .when(animate, |v| {
            v.transition_transform()
                .duration(RESPONSE_MS)
                .ease_bezier(0.2, 0.8, 0.3, 1.35)
                .scale(move || if down.get() { PRESS_SCALE } else { 1. })
        })
        .child(content);
    nsh_base::button()
        .accessibility_label(label)
        .selected(selected)
        .items_center()
        .justify_center()
        .rounded(px(CONTROL_RADIUS))
        .bg(rgba(fill))
        .when(animate, |v| {
            v.transition_colors()
                .duration(HOVER_MS)
                .ease_out()
                .on_press_down(move || down.set(true))
                .on_press_up(move || down.set(false))
        })
        .hover(move |s| s.bg(rgba(hover)))
        .when(matches!(style, ButtonStyle::Solid { .. }), |b| {
            b.hover(|s| s.opacity(0.9))
        })
        .active(|s| s.opacity(0.72))
        .disabled_style(|s| s.opacity(0.35))
        .child(content)
}

pub(crate) fn enter() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(ENTER_MS))
        .track(
            MotionChannel::Opacity,
            [Keyframe::new(0.35), Keyframe::new(1.)],
        )
        .track(
            MotionChannel::TranslateY,
            [Keyframe::new(RISE), Keyframe::new(0.)],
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

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::animation::{AnimationOp, Graph};

    #[test]
    fn either_preference_reduces_motion() {
        assert!(motion_allowed(false, false));
        for (system, app) in [(false, true), (true, false), (true, true)] {
            assert!(!motion_allowed(system, app));
        }
    }

    // Run the real NSH animation graph without a compositor or wall-clock sleeps.
    // A still screenshot of the last frame would also pass for a missing animation.
    fn play(spec: MotionSpec, channel: MotionChannel, from: f32, to: f32, reduced: bool) {
        let nodes = [2, 4, 6, 8, 10, 12, 14, 16, 18];
        let mut graph = Graph::default();
        let mut finished = Vec::new();
        for (track, value) in spec.start_values() {
            graph.apply(
                AnimationOp::CreateValue {
                    node: nodes[track.index()],
                    value,
                },
                &mut finished,
            );
        }
        let node = nodes[channel.index()];
        assert_eq!(graph.value(node), Some(from));
        graph.apply(
            AnimationOp::StartComposite {
                animation: 20,
                key: 22,
                spec: spec.composite(&nodes, reduced),
            },
            &mut finished,
        );
        for frame in 0..=24 {
            graph.tick(frame as f64 * 0.01, &mut finished);
            let value = graph.value(node).unwrap();
            if reduced || frame == 24 {
                assert_eq!(value, to);
            } else if frame == 8 {
                assert!(value > from.min(to) && value < from.max(to));
            }
        }
        assert!(!graph.is_animating());
    }

    #[test]
    fn entrance_and_marker_have_intermediate_frames_and_reach_rest() {
        for reduced in [false, true] {
            play(enter(), MotionChannel::Opacity, 0.35, 1., reduced);
            play(enter(), MotionChannel::TranslateY, 4., 0., reduced);
            for dx in [-42.5, 42.5] {
                play(slide(dx), MotionChannel::TranslateX, dx, 0., reduced);
            }
        }
    }
}
