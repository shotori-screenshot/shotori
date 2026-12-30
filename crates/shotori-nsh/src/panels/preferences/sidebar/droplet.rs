//! Separate the native controls from the centered navigation rail.
use super::*;
use nsh_core::canvas::{FillRule, Num::Const, Path, PathOp};

const GAP: f32 = 12.;
const RADIUS: f32 = 14.;
const HEIGHT: f32 = 2. * RADIUS + GAP;
const TOP: f32 = HEADER_HEIGHT - 2. * ISLAND_INSET - RADIUS;

fn separation(progress: f32) -> f32 {
    (1. - progress / 0.65).max(0.)
}

pub(super) fn clearance(progress: f32) -> f32 {
    if cfg!(target_os = "macos") {
        GAP * separation(progress)
    } else {
        0.
    }
}

const CONTACT: f32 = 0.72;
const JOIN: f32 = TOP + HEIGHT * 0.5;
const RAIL_INSET: f32 = (84. - 60.) * 0.5;

fn release(split: f32) -> f32 {
    ((split - CONTACT) / (1. - CONTACT)).max(0.)
}

pub(super) fn inset(progress: f32) -> f32 {
    if nsh_core::element::desktop::title_bar().left.0 > 0. {
        RAIL_INSET * release(separation(progress))
    } else {
        0.
    }
}

pub(super) fn background(progress: Signal<f32>, p: &SettingsSurfaces) -> impl IntoElement {
    // Meet at the center of the pinch. The rail only narrows after contact,
    // when the cutout already covers the join between the two materials.
    let material = || {
        let mut backdrop = nsh_core::MacOsBackdrop::default();
        backdrop.material = nsh_core::MacOsBackdropMaterial::Sidebar;
        let tint = if theme::native_material() { 0.10 } else { 0.58 };
        view()
            .absolute()
            .macos_backdrop(Some(backdrop))
            .bg(p.sidebar_bg.opacity(tint))
            .border_1()
            .border_color(p.hairline)
    };
    let controls = material()
        .left_0()
        .right_0()
        .top_0()
        .h(px(JOIN))
        .border_b(px(0.))
        .rounded_tl(px(ISLAND_RADIUS))
        .rounded_tr(px(ISLAND_RADIUS));
    let rail = material()
        .top(px(JOIN))
        .bottom_0()
        .left(move || px(inset(progress.get())))
        .right(move || px(inset(progress.get())))
        .border_t(px(0.))
        .rounded_bl(px(ISLAND_RADIUS))
        .rounded_br(px(ISLAND_RADIUS));
    view()
        .absolute()
        .left_0()
        .right_0()
        .top_0()
        .bottom_0()
        .pointer_events(PointerEvents::None)
        .child(controls)
        .child(rail)
        .child(cutout(progress, p))
}

fn cutout(progress: Signal<f32>, p: &SettingsSurfaces) -> impl IntoElement {
    let (bg, rim) = (p.canvas_bg, p.hairline);
    canvas(move || {
        let progress = progress.get();
        let area = nsh_core::element::desktop::title_bar();
        if area.left.0 <= 0. || separation(progress) == 0. {
            return Painter::new();
        }
        paint(width(progress), separation(progress), bg, rim)
    })
    .absolute()
    .left_0()
    .top(px(TOP))
    .w(move || px(width(progress.get())))
    .h(px(HEIGHT))
    .pointer_events(PointerEvents::None)
}

fn paint(w: f32, split: f32, bg: Hsla, rim: Hsla) -> Painter {
    let mut painter = Painter::new()
        .fill_color(bg)
        .stroke_color(rim)
        .line_width(1.);
    let pinch = (split / CONTACT).min(1.);
    let release = release(split);
    let reach = w * 0.5 * pinch;
    let r = RADIUS * pinch;
    let tip = HEIGHT * 0.5 - GAP * 0.5 * release;
    if release > 0. {
        // Cover the shared antialiased edge at fractional window widths.
        painter = painter.fill_rect(reach - 1., tip, 2., HEIGHT - 2. * tip);
    }
    // Trace the upper and lower lip of each bite. After contact the tips
    // retreat vertically. Only the fill spans the new gap, never the rim.
    for (edge, dir) in [(0., 1.), (w, -1.)] {
        let x = |d| Const(edge + dir * d);
        // Scale the lower lip about the center so its ends follow the rail.
        let lower = |d: f32| x(d + RAIL_INSET * release * (1. - 2. * d / w));
        let y = Const;
        let bend = (reach - r).min(12.);
        let shoulder = tip - (tip - RADIUS) * 0.65;
        let mut outline = vec![
            PathOp::MoveTo(x(0.), y(0.)),
            PathOp::CubicTo([
                x(0.),
                y(0.55 * RADIUS),
                x(0.45 * r),
                y(RADIUS),
                x(r),
                y(RADIUS),
            ]),
            PathOp::CubicTo([
                x(reach - bend),
                y(RADIUS),
                x(reach),
                y(shoulder),
                x(reach),
                y(tip),
            ]),
            PathOp::MoveTo(lower(reach), y(HEIGHT - tip)),
            PathOp::CubicTo([
                lower(reach),
                y(HEIGHT - shoulder),
                lower(reach - bend),
                y(HEIGHT - RADIUS),
                lower(r),
                y(HEIGHT - RADIUS),
            ]),
            PathOp::CubicTo([
                lower(0.45 * r),
                y(HEIGHT - RADIUS),
                lower(0.),
                y(HEIGHT - 0.55 * RADIUS),
                lower(0.),
                y(HEIGHT),
            ]),
        ];
        let stroke: Path = outline.clone().into();
        outline[3] = PathOp::LineTo(x(reach), y(HEIGHT - tip));
        outline.push(PathOp::LineTo(x(0.), y(HEIGHT)));
        let fill: Path = outline.into();
        painter = painter
            .fill_path(&fill, FillRule::NonZero)
            .stroke_path(&stroke);
    }
    painter
}

#[cfg(test)]
mod tests {
    use super::*;
    use nsh_core::canvas::CanvasOp;

    #[test]
    fn neck_closes_before_the_lips_pull_apart() {
        let cut = |split, x, y| {
            let drawing = paint(84., split, rgba(0xffffffff).into(), rgba(0).into()).finish();
            drawing.ops.iter().any(|op| match op {
                CanvasOp::Fill(Some(path), rule) => {
                    Painter::new().path_contains(path, point(px(x), px(y)), *rule)
                }
                _ => false,
            })
        };
        assert_eq!(separation(1.), 0.);
        assert_eq!(separation(0.), 1.);
        assert_eq!(release(CONTACT), 0.);
        assert_eq!(84. - 2. * RAIL_INSET * release(separation(0.)), 60.);
        for x in [10., 74.] {
            assert!(cut(1., x, HEIGHT - 1.));
        }
        for x in [14., 70.] {
            assert!(!cut(1., x, HEIGHT - 1.));
        }
        for x in [2., 82.] {
            assert!(cut(0.5, x, HEIGHT / 2.));
        }
        for x in [40., 44.] {
            assert!(!cut(0.5, x, HEIGHT / 2.));
            assert!(!cut(0.72, x, RADIUS + 1.));
            assert!(cut(1., x, RADIUS + 1.));
            assert!(cut(1., x, HEIGHT - RADIUS - 1.));
            assert!(!cut(1., x, RADIUS - 1.));
        }
    }
}
