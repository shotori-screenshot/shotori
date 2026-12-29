//! Shared values for floating controls. See docs/design/capsule.md.
//! Layout and hit targets stay with the model and its placement rules.
use nsh_core::prelude::*;
#[cfg(test)]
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
pub(crate) const PENDING_MS: f32 = 1200.;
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
    v.rounded(px(PANEL_RADIUS))
        .bg(crate::appearance::ink(|t| t.capsule_surface()))
        .border_1()
        .border_color(crate::appearance::ink(|t| t.capsule_border()))
        .shadow(floating_shadow())
}

pub(crate) fn hint(label: String) -> nsh_core::element::View {
    view()
        .px(px(9.))
        .py(px(4.))
        .rounded(px(HINT_RADIUS))
        .bg(crate::appearance::ink(|t| t.capsule_sheet_surface()))
        .border_1()
        .border_color(crate::appearance::ink(|t| t.capsule_border()))
        .shadow([shadow(3., 10., 0., 0x00000038)])
        .child(
            text(label)
                .text_size(px(HINT))
                .text_color(crate::appearance::ink(|t| t.toolbar_text)),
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
    /// Retint the image source without replacing the button or its motion owner.
    pub fn glyph(self, svg: impl AsRef<str> + 'static, size: f32) -> nsh_core::element::Image {
        image(move || {
            let color = format!("#{:06x}", self.ink() >> 8);
            nsh_core::element::ImageSrc::svg_markup(&svg.as_ref().replace("currentColor", &color))
        })
        .size(px(size))
    }

    pub fn ink(self) -> u32 {
        let t = crate::appearance::current();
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
    let selected = matches!(
        style,
        ButtonStyle::Marked | ButtonStyle::Solid { selected: true }
    );
    let fill = crate::appearance::ink(|t| match style {
        ButtonStyle::Solid { .. } => t.accent,
        _ => 0,
    });
    let hover = crate::appearance::ink(|t| match style {
        ButtonStyle::Plain => t.capsule_hover(),
        ButtonStyle::Marked => 0,
        ButtonStyle::Solid { .. } => t.accent,
    });
    pressable(enabled(), content)
        .accessibility_label(label)
        .selected(selected)
        .rounded(px(CONTROL_RADIUS))
        .bg(fill)
        .hover(move |s| s.bg(hover))
        .when(matches!(style, ButtonStyle::Solid { .. }), |b| {
            b.hover(|s| s.opacity(0.9))
        })
}

/// Native groups (picker tabs, swatches) already own press handling.
pub(crate) fn press_child<T: Styled>(v: T) -> T {
    press_transition(v).group_active(|s| s.scale(PRESS_SCALE))
}

fn press_transition<T: Styled>(v: T) -> T {
    v.transition_transform()
        .duration(RESPONSE_MS)
        .ease_bezier(0.2, 0.8, 0.3, 1.35)
}

pub(crate) fn pressable(animate: bool, content: impl IntoElement) -> nsh_base::ButtonElement {
    let down = signal(false);
    let content = view()
        .pointer_events(PointerEvents::None)
        .when(animate, |v| {
            press_transition(v).scale(move || if down.get() { PRESS_SCALE } else { 1. })
        })
        .child(content);
    nsh_base::button()
        .items_center()
        .justify_center()
        .when(animate, |v| {
            v.transition_colors()
                .duration(HOVER_MS)
                .ease_out()
                .on_press_down(move || down.set(true))
                .on_press_up(move || down.set(false))
        })
        .active(|s| s.opacity(0.72))
        .disabled_style(|s| s.opacity(0.35))
        .child(content)
}

/// A static, centered segment distinguishes unknown work from a 0% transfer.
pub(crate) fn pending_segment(
    bar: nsh_core::element::View,
    track: f32,
    animate: bool,
) -> nsh_core::element::View {
    let width = (track * 0.25).max(24.).min(track);
    let travel = track - width;
    let bar = bar.w(px(width));
    if animate && travel > 0. {
        bar.bind_motion(&motion().entering(pending(travel)))
    } else {
        bar.translate_x(px(travel * 0.5))
    }
}

/// One traversal in each direction. Mount only while the total is unknown.
fn pending(travel: f32) -> MotionSpec {
    MotionSpec::new(
        KeyframeTiming::new(PENDING_MS)
            .easing(Easing::Bezier(0.42, 0., 0.58, 1.))
            .iterations(None),
    )
    .track(
        MotionChannel::TranslateX,
        [Keyframe::new(0.), Keyframe::new(travel), Keyframe::new(0.)],
    )
}

/// Native frames leave no spare space for a rise beyond the lower rim.
pub(crate) fn enter_in_place() -> MotionSpec {
    MotionSpec::new(KeyframeTiming::new(ENTER_MS))
        .track(
            MotionChannel::Opacity,
            [Keyframe::new(0.35), Keyframe::new(1.)],
        )
        .track(
            MotionChannel::Scale,
            [Keyframe::new(0.97), Keyframe::new(1.)],
        )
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

    // DESIGN.md exposes a small YAML projection to design tools. Check the
    // published roles against their actual owners so a retune cannot leave
    // the default examples behind. Preserve full names across light and dark.
    #[test]
    fn design_tokens_match_the_runtime_roles() {
        use model::placement::{BAR_PAD, BTN_GAP, BTN_SIZE, ROW_GAP, ROW_H, TOOLBAR_GAP};
        use std::collections::BTreeMap;

        let doc = include_str!("../../../DESIGN.md");
        let mut fields = BTreeMap::new();
        let mut path = Vec::new();
        for line in doc.lines().skip(1).take_while(|s| *s != "---") {
            let (key, value) = line.trim().split_once(':').unwrap();
            path.truncate((line.len() - line.trim_start().len()) / 2);
            path.push(key);
            if !value.is_empty() {
                assert!(
                    fields
                        .insert(path.join("."), value.trim().trim_matches('"'))
                        .is_none()
                );
            }
        }
        for (base, t) in [
            ("dark", theme::Theme::dark()),
            ("light", theme::Theme::light()),
        ] {
            for (name, rgba) in [
                ("accent", t.accent),
                ("panel", t.toolbar_bg),
                ("ink", t.toolbar_text),
                ("rim", t.toolbar_border),
                ("hover", t.toolbar_hover),
            ] {
                assert_eq!(
                    fields[&format!("colors.{base}.{name}")],
                    format!("#{:06X}", rgba >> 8)
                );
            }
        }
        for (name, value) in [
            ("rounded.panel", PANEL_RADIUS),
            ("rounded.control", CONTROL_RADIUS),
            ("rounded.hint", HINT_RADIUS),
            ("typography.command.fontSize", LABEL),
            ("typography.hint.fontSize", HINT),
            ("spacing.command-gap", BTN_GAP),
            ("spacing.panel-padding", BAR_PAD),
            ("spacing.row-gap", ROW_GAP),
            ("spacing.selection-gap", TOOLBAR_GAP),
            ("spacing.inset", (ROW_H - BTN_SIZE) / 2.),
            ("components.command.width", BTN_SIZE),
            ("components.command.height", BTN_SIZE),
            ("components.toolbar.height", ROW_H),
        ] {
            assert_eq!(fields[name], format!("{value}px"), "{name}");
        }
        for (name, ms) in [
            ("hover", HOVER_MS),
            ("press", RESPONSE_MS),
            ("enter", ENTER_MS),
            ("pending", PENDING_MS),
            ("slide", SLIDE_MS),
            ("notice", NOTICE_MS),
            ("popup", POPUP_MS),
            ("reorder", REORDER_MS),
            ("navigation", NAVIGATION_MS),
            ("sidebar", SIDEBAR_MS),
            ("snap", SNAP_MS),
        ] {
            assert_eq!(
                fields[&format!("motion.{name}.duration")],
                format!("{ms}ms"),
                "{name}"
            );
        }
    }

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
    fn pending_reports_a_repeating_round_trip_instead_of_a_percentage() {
        let spec = pending(150.);
        assert_eq!(spec.timing.iterations, None);
        assert_eq!(spec.timing.duration_ms, PENDING_MS);
        assert_eq!(
            spec.tracks,
            vec![(
                MotionChannel::TranslateX,
                vec![Keyframe::new(0.), Keyframe::new(150.), Keyframe::new(0.)]
            )]
        );
    }

    #[test]
    fn entrance_and_marker_have_intermediate_frames_and_reach_rest() {
        for reduced in [false, true] {
            play(enter_in_place(), MotionChannel::Scale, 0.97, 1., reduced);
            play(enter_in_place(), MotionChannel::Opacity, 0.35, 1., reduced);
            play(enter(), MotionChannel::Opacity, 0.35, 1., reduced);
            play(enter(), MotionChannel::TranslateY, 4., 0., reduced);
            for dx in [-42.5, 42.5] {
                play(slide(dx), MotionChannel::TranslateX, dx, 0., reduced);
            }
        }
    }
}
