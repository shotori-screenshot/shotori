use super::*;
use crate::bar::render::shadow;
use nsh_core::color::Rgba;
/// Layered 3-tier tonal surfaces, hairlines, and elevation tokens for
/// `SettingsWindow`, derived from the active palette without changing
/// component base tokens.
#[derive(Clone)]
pub struct SettingsSurfaces {
    pub primary: Hsla,
    pub muted: Hsla,
    pub sidebar_bg: Hsla,
    pub sidebar_text: Hsla,
    pub canvas_bg: Hsla,
    pub card_bg: Hsla,
    pub selected_card_bg: Hsla,
    pub well_bg: Hsla,
    pub hairline: Hsla,
    pub divider: Hsla,
    pub pill_bg: Hsla,
    pub pill_hover: Hsla,
    pub card_shadow: Vec<BoxShadow>,
}

pub fn surfaces() -> SettingsSurfaces {
    let palette = theme::c();
    #[cfg(target_os = "macos")]
    if theme::uses_native() {
        let bg = color(palette.toolbar_bg);
        let fg = color(palette.toolbar_text);
        let accent = color(palette.accent);
        let line = color(palette.toolbar_border);
        let card =
            bg.blend(color(0xffffffff).opacity(if palette.is_dark() { 0.055 } else { 0.82 }));
        return SettingsSurfaces {
            primary: readable_color(accent, bg, 4.5),
            muted: readable_color(bg.blend(color(palette.hint_text)), bg, 4.5),
            sidebar_bg: bg,
            sidebar_text: fg,
            canvas_bg: bg,
            card_bg: card,
            selected_card_bg: card.blend(accent.opacity(0.14)),
            well_bg: card.blend(fg.opacity(0.045)),
            hairline: line,
            divider: line.opacity(0.7),
            pill_bg: card.blend(fg.opacity(0.05)),
            pill_hover: card.blend(fg.opacity(0.10)),
            card_shadow: Vec::new(),
        };
    }
    let dark = palette.is_dark();
    let background = color(palette.toolbar_bg).alpha(1.);
    let foreground = readable_color(color(palette.toolbar_text), background, 7.);

    let surface = background.blend(if dark {
        foreground.opacity(0.035)
    } else {
        color(0xFFFFFFFF).opacity(0.65)
    });
    let text_surface = if contrast(foreground, surface) < contrast(foreground, background) {
        surface
    } else {
        background
    };
    let muted = readable_color(color(palette.hint_text), text_surface, 4.5);
    let border = color(palette.toolbar_border).alpha(1.);
    let hover = color(palette.toolbar_hover).alpha(1.);
    let primary = readable_color(color(palette.accent), background, 4.5);

    let white = color(0xFFFF_FFFF);
    let black = color(0x0000_00FF);

    let canvas_bg = if dark {
        if relative_luminance(background) > 0.012 {
            background.blend(black.opacity(0.30))
        } else {
            color(0x0909_0CFF)
        }
    } else if relative_luminance(background) > 0.88 {
        background.blend(black.opacity(0.052))
    } else {
        background.blend(black.opacity(0.038))
    };

    let card_bg = if dark {
        background.blend(white.opacity(0.052))
    } else {
        surface.blend(white.opacity(0.90))
    };

    // Floating navigation island sits cleanly elevated above `canvas_bg`
    // rather than sunken into a dark side strip.
    let sidebar_bg = if dark {
        background.blend(white.opacity(0.026))
    } else {
        card_bg.blend(canvas_bg.opacity(0.28))
    };

    let sidebar_text = if contrast(foreground, sidebar_bg) >= 6.0 {
        foreground
    } else {
        readable_color(foreground, sidebar_bg, 6.0)
    };

    let well_bg = if dark {
        card_bg.blend(black.opacity(0.24))
    } else {
        card_bg.blend(black.opacity(0.042))
    };

    let hairline = border.opacity(if dark { 0.42 } else { 0.55 });
    let divider = border.opacity(if dark { 0.24 } else { 0.34 });
    // Controls sit directly on cards. Deriving the resting fill from the
    // canvas made fields disappear on light cards and almost vanish on dark.
    let pill_bg = card_bg.blend(foreground.opacity(if dark { 0.07 } else { 0.05 }));
    let pill_hover = hover.blend(foreground.opacity(if dark { 0.12 } else { 0.04 }));

    let card_shadow = if dark {
        vec![shadow(1., 2., 0., 0x28), shadow(4., 7., -1., 0x30)]
    } else {
        vec![shadow(1., 1.5, 0., 0x0a), shadow(4., 7., -1., 0x10)]
    };
    let selected_card_bg = card_bg.blend(primary.opacity(if dark { 0.14 } else { 0.10 }));
    SettingsSurfaces {
        primary,
        muted,
        sidebar_bg,
        sidebar_text,
        canvas_bg,
        card_bg,
        selected_card_bg,
        well_bg,
        hairline,
        divider,
        pill_bg,
        pill_hover,
        card_shadow,
    }
}
fn color(value: u32) -> Hsla {
    rgba(value).into()
}
fn readable_color(mut candidate: Hsla, background: Hsla, min_contrast: f32) -> Hsla {
    let white = color(0xFFFFFFFF);
    let black = color(0x000000FF);
    let target = if contrast(white, background) > contrast(black, background) {
        white
    } else {
        black
    };
    for _ in 0..16 {
        if contrast(candidate, background) >= min_contrast {
            return candidate;
        }
        candidate = candidate.blend(target.opacity(0.12));
    }
    target
}

fn relative_luminance(color: Hsla) -> f32 {
    let color: Rgba = color.into();
    let linear = |channel: f32| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

fn contrast(a: Hsla, b: Hsla) -> f32 {
    let a = relative_luminance(a);
    let b = relative_luminance(b);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
