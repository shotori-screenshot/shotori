use geometry::*;
pub fn format_size_label(
    mode: model::settings::SizeLabelMode,
    local_size: Size<Pixels>,
    global_origin: Point<Pixels>,
    phys_scale: f32,
) -> Option<String> {
    use model::settings::SizeLabelMode;
    let lw = f32::from(local_size.width).round() as i32;
    let lh = f32::from(local_size.height).round() as i32;
    match mode {
        SizeLabelMode::Logical => Some(format!("{lw} × {lh}")),
        SizeLabelMode::Physical => {
            let pw = (f32::from(local_size.width) * phys_scale).round() as i32;
            let ph = (f32::from(local_size.height) * phys_scale).round() as i32;
            Some(format!("{pw} × {ph} px"))
        }
        SizeLabelMode::Bounds => {
            let gx = f32::from(global_origin.x).round() as i32;
            let gy = f32::from(global_origin.y).round() as i32;
            Some(format!("{gx}, {gy} · {lw} × {lh}"))
        }
        SizeLabelMode::Hidden => None,
    }
}

const LOUPE_GAP: f32 = 16.;

use model::geometry::clamp_to;

/// Where the loupe inset sits: offset `GAP + side/2` out along the
/// outward diagonal (away from the resized body — never over the point
/// being placed), clamped into the window so it never leaves the
/// output being magnified. When the outward side of an axis has no
/// room (the point is near that screen edge), that axis FLIPS to hang
/// the inset on the inward side instead of letting the clamp drag it
/// back over the point — inward covers the dimmed resized body, never
/// the edge content being aligned to.
pub fn loupe_frame_sized(
    focus: Point<Pixels>,
    outward: (f32, f32),
    ws: Size<Pixels>,
    side: f32,
) -> Bounds<Pixels> {
    let half = side / 2.;
    let reach = half + LOUPE_GAP;
    let (fx, fy) = (f32::from(focus.x), f32::from(focus.y));
    let fits = |dir: f32, at: f32, win: f32| {
        let lo = at + dir * reach - half;
        lo >= 0. && lo + side <= win
    };
    let dx = if fits(outward.0, fx, f32::from(ws.width)) {
        outward.0
    } else {
        -outward.0
    };
    let dy = if fits(outward.1, fy, f32::from(ws.height)) {
        outward.1
    } else {
        -outward.1
    };
    let l = fx + dx * reach - half;
    let t = fy + dy * reach - half;
    Bounds::new(
        point(
            px(clamp_to(l, 0., f32::from(ws.width) - side)),
            px(clamp_to(t, 0., f32::from(ws.height) - side)),
        ),
        size(px(side), px(side)),
    )
}
