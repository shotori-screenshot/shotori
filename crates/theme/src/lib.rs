//! # Shotori theme system
//!
//! Every visual constant of the overlay lives here, grouped into a
//! [`Theme`] struct instead of loose constants, so the look can be
//! swapped as a whole. Resolution order (see [`load`]):
//!
//! 1. a built-in palette — `shotori-dark` (the default, the orange
//!    dark chips since v0.1) or `shotori-light`, plus the preinstalled
//!    community palettes registered in [`load::BUILT_INS`] (Catppuccin,
//!    Dracula, Gruvbox, Nord, Rosé Pine, Tokyo Night, Solarized, GitHub)
//! 2. an optional TOML settings file — `--theme <file>` or the XDG
//!    config fallback (`~/.config/shotori/theme.toml`)
//!
//! The theme is installed once at startup ([`set`]) and read everywhere
//! ([`c`]). By default a theme is ONE fixed palette: the old dark/light
//! pair that followed the system appearance was retired as the default
//! because pins outlive a system flip (a mid-session swap recolored
//! captures against their context), and the legacy `shotori` / `auto`
//! base spellings still load, resolving to the dark half. Issue #66
//! brought the pair back as an explicit opt-in (`follow_system = true`
//! in `theme.toml`): both halves are resolved once ([`install`]) and
//! every window installs the half matching its own appearance when it
//! opens and on every flip ([`follow_system`]) — a capture always
//! matches the desktop it was taken on, and a fixed palette still
//! never changes look mid-session.
//!
//! Colors are `u32` in the `0xRRGGBBAA` layout (e.g. the orange
//! accent is `0xFF6A00FF`).

use i18n::_rust_i18n_try_translate;
use std::sync::RwLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WindowAppearance {
    #[default]
    Light,
    Dark,
    VibrantLight,
    VibrantDark,
}

pub mod load;
use load::ThemeFile;

/// The complete visual vocabulary of the overlay. One struct so a theme
/// is a value: build it, override it, ship it.
///
/// The annotation swatch board is NOT here: it is toolbar
/// configuration (which brush colors exist), living in
/// [`settings`] — the built-in palettes never disagreed
/// on it, and theming a user's customized board on top would be
/// surprising. Swatch chrome (the outline color) stays: that IS
/// appearance.
#[derive(Clone, Copy)]
pub struct Theme {
    /// Dim layer OUTSIDE the selection: color at full opacity + strength.
    /// What gets painted is [`Theme::dim`] (color with alpha applied).
    pub dim_color: u32,
    /// Dim strength, 0.0 (clear) .. 1.0 (solid). Default dark: 0.55.
    pub dim_opacity: f32,
    /// Accent color: selection border, focused controls, OCR chip border.
    pub accent: u32,
    /// Pin window border when unfocused (used by the `pin` branch).
    pub pin_border: u32,

    /// Hint bar / chip background (OCR setup dialog).
    pub chip_bg: u32,
    /// Hint bar / chip text.
    pub hint_text: u32,
    /// Legacy chip button text (kept for theme.toml backwards compatibility).
    pub btn_text: u32,
    /// Legacy button hover background (kept for theme.toml backwards compatibility).
    pub btn_hover_bg: u32,

    /// Floating annotation toolbar. dark uses dark surfaces (the
    /// historical near-white toolbar clashed with the dark chrome).
    pub toolbar_bg: u32,
    pub toolbar_text: u32,
    pub toolbar_border: u32,
    pub toolbar_hover: u32,
    pub toolbar_selected: u32,
    /// Swatch outline: needs contrast against BOTH the toolbar and the
    /// swatch fill (a #222222 swatch on a dark toolbar is invisible
    /// without it), so it does not simply reuse `toolbar_border`.
    pub swatch_border: u32,
}

impl Theme {
    /// The default look since v0.1 — dark chips over a 55% dim.
    /// (`toolbar_selected` is the exact `adapt_accent` derivation —
    /// every load path re-derives it, the literal just keeps direct
    /// `Theme::dark()` users in sync with them.)
    pub const fn dark() -> Self {
        Self {
            dim_color: 0x000000FF,
            dim_opacity: 0.55,
            accent: 0xFF6A00FF,
            pin_border: 0xFF6A0099,
            chip_bg: 0x16161DE6,
            hint_text: 0xAAAAAAFF,
            btn_text: 0xEEEEEEFF,
            btn_hover_bg: 0xFFFFFF26,
            toolbar_bg: 0x202028FF,
            toolbar_text: 0xE8E8EEFF,
            toolbar_border: 0x3E3E4CFF,
            toolbar_hover: 0x2C2C3AFF,
            toolbar_selected: 0x3A2823FF,
            swatch_border: 0xFFFFFF38,
        }
    }

    /// Light chips for bright wallpapers: same accent, softer surfaces.
    /// Toolbar fields are spelled out (not inherited): dark owns dark
    /// surfaces since the white-toolbar fix, inheritance would leak them.
    pub const fn light() -> Self {
        Self {
            chip_bg: 0xFAFAFCE6,
            hint_text: 0x30343BFF,
            btn_text: 0x30343BFF,
            btn_hover_bg: 0x00000014,
            pin_border: 0x30343B99,
            toolbar_bg: 0xFAFAFCFF,
            toolbar_text: 0x30343BFF,
            toolbar_border: 0xC3C7CEFF,
            toolbar_hover: 0xEAEDF2FF,
            toolbar_selected: 0xFAE8DDFF,
            swatch_border: 0x00000026,
            ..dark_const()
        }
    }

    /// Maximum-contrast UI copy: pure black chips, white text, hard borders.
    pub const fn high_contrast() -> Self {
        Self {
            chip_bg: 0x000000FA,
            hint_text: 0xFFFFFFFF,
            btn_text: 0xFFFFFFFF,
            toolbar_bg: 0xFFFFFFFF,
            toolbar_text: 0x000000FF,
            toolbar_border: 0x000000FF,
            toolbar_hover: 0xD9D9D9FF,
            toolbar_selected: 0xFFEDE0FF,
            swatch_border: 0x00000059,
            ..dark_const()
        }
    }

    // ── Preinstalled community palettes ────────────────────────────────────
    // Mapping conventions (kept uniform across the set so a new palette
    // is mechanical): `toolbar_*` surfaces come from the source's
    // background/surface ramp (hover = one step lighter than bg,
    // border = two steps), `chip_bg` = the darkest step at the usual
    // 0xE6 alpha, text roles from the fg/subtext ramp, `accent` = the
    // palette's signature color, `pin_border` = accent at 0x99 (the
    // historical single-knob tint), `toolbar_selected` = accent mixed
    // 12% into toolbar_bg (the `adapt_accent` ratio), `swatch_border` =
    // the fg ramp at 0x38/0x26 alpha like the factory rows. Alphas are
    // baked in as literals — the theme.toml format cannot express them
    // (opaque hex only), which is why these are code palettes, not
    // embedded TOML files.

    /// Capsule Dark — dark frosted HUD surfaces with vivid blue (`#0A84FF`).
    pub fn capsule_dark() -> Self {
        Self {
            dim_color: 0x000000FF,
            dim_opacity: 0.42,
            accent: 0x0A84FFFF,
            pin_border: 0x0A84FF99,
            chip_bg: 0x1C1C1EE6,
            hint_text: 0x98989DFF,
            btn_text: 0xF5F5F7FF,
            btn_hover_bg: 0xFFFFFF1F,
            toolbar_bg: 0x242426FF,
            toolbar_text: 0xF5F5F7FF,
            toolbar_border: 0x48484AFF,
            toolbar_hover: 0x363638FF,
            toolbar_selected: 0x202F40FF,
            swatch_border: 0xFFFFFF33,
        }
    }

    /// Capsule Light — light frosted elevated surfaces with vivid blue (`#007AFF`).
    pub fn capsule_light() -> Self {
        Self {
            dim_color: 0x000000FF,
            dim_opacity: 0.38,
            accent: 0x007AFFFF,
            pin_border: 0x007AFF99,
            chip_bg: 0xF5F5F7E6,
            hint_text: 0x6E6E73FF,
            btn_text: 0x1D1D1FFF,
            btn_hover_bg: 0x00000012,
            toolbar_bg: 0xF5F5F7FF,
            toolbar_text: 0x1D1D1FFF,
            toolbar_border: 0xD2D2D7FF,
            toolbar_hover: 0xE8E8EDFF,
            toolbar_selected: 0xD7E6F7FF,
            swatch_border: 0x00000024,
        }
    }

    /// Catppuccin Frappé — the lightest of Catppuccin's dark flavors.
    pub fn catppuccin_frappe() -> Self {
        Self {
            dim_color: 0x232634FF,
            dim_opacity: 0.55,
            accent: 0xCA9EE6FF,
            pin_border: 0xCA9EE699,
            chip_bg: 0x292C3CE6,
            hint_text: 0xA5ADCEFF,
            btn_text: 0xC6D0F5FF,
            btn_hover_bg: 0x51576D4D,
            toolbar_bg: 0x303446FF,
            toolbar_text: 0xC6D0F5FF,
            toolbar_border: 0x51576DFF,
            toolbar_hover: 0x414559FF,
            toolbar_selected: 0x424059FF,
            swatch_border: 0x8993B259,
        }
    }

    /// Catppuccin Macchiato — Catppuccin's middle dark flavor.
    pub fn catppuccin_macchiato() -> Self {
        Self {
            dim_color: 0x181926FF,
            dim_opacity: 0.55,
            accent: 0xC6A0F6FF,
            pin_border: 0xC6A0F699,
            chip_bg: 0x1E2030E6,
            hint_text: 0xA5ADCBFF,
            btn_text: 0xCAD3F5FF,
            btn_hover_bg: 0x494D644D,
            toolbar_bg: 0x24273AFF,
            toolbar_text: 0xCAD3F5FF,
            toolbar_border: 0x494D64FF,
            toolbar_hover: 0x363A4FFF,
            toolbar_selected: 0x373550FF,
            swatch_border: 0x8087A259,
        }
    }

    /// Catppuccin Mocha — Catppuccin's darkest flavor.
    pub fn catppuccin_mocha() -> Self {
        Self {
            dim_color: 0x11111BFF,
            dim_opacity: 0.55,
            accent: 0xCBA6F7FF,
            pin_border: 0xCBA6F799,
            chip_bg: 0x181825E6,
            hint_text: 0xA6ADC8FF,
            btn_text: 0xCDD6F4FF,
            btn_hover_bg: 0x45475A4D,
            toolbar_bg: 0x1E1E2EFF,
            toolbar_text: 0xCDD6F4FF,
            toolbar_border: 0x45475AFF,
            toolbar_hover: 0x313244FF,
            toolbar_selected: 0x322E46FF,
            swatch_border: 0x9399B259,
        }
    }

    /// Catppuccin Latte — Catppuccin's light flavor (dim stays dark,
    /// like the factory light palette: dimming bright wallpapers).
    pub fn catppuccin_latte() -> Self {
        Self {
            dim_color: 0x000000FF,
            dim_opacity: 0.55,
            accent: 0x8839EFFF,
            pin_border: 0x8839EF99,
            chip_bg: 0xE6E9EFE6,
            hint_text: 0x6C6F85FF,
            btn_text: 0x4C4F69FF,
            btn_hover_bg: 0x00000014,
            toolbar_bg: 0xEFF1F5FF,
            toolbar_text: 0x4C4F69FF,
            toolbar_border: 0xBCC0CCFF,
            toolbar_hover: 0xE6E9EFFF,
            toolbar_selected: 0xE2DAF4FF,
            swatch_border: 0x00000026,
        }
    }

    /// Dracula — `toolbar_selected` and friends follow the standard
    /// accent-into-background mix; hint is the canonical comment color
    /// lightened just enough to clear 4.5:1 on the chip.
    pub fn dracula() -> Self {
        Self {
            dim_color: 0x21222CFF,
            dim_opacity: 0.55,
            accent: 0xBD93F9FF,
            pin_border: 0xBD93F999,
            chip_bg: 0x21222CE6,
            hint_text: 0x8B95CCFF,
            btn_text: 0xF8F8F2FF,
            btn_hover_bg: 0xF8F8F21F,
            toolbar_bg: 0x282A36FF,
            toolbar_text: 0xF8F8F2FF,
            toolbar_border: 0x44475AFF,
            toolbar_hover: 0x363948FF,
            toolbar_selected: 0x39364DFF,
            swatch_border: 0xF8F8F238,
        }
    }

    /// Gruvbox Dark — warm surfaces, the yellow as the accent (the
    /// factory orange default would read as "still shotori dark").
    pub fn gruvbox_dark() -> Self {
        Self {
            dim_color: 0x1D2021FF,
            dim_opacity: 0.55,
            accent: 0xFABD2FFF,
            pin_border: 0xFABD2F99,
            chip_bg: 0x1D2021E6,
            hint_text: 0xA89984FF,
            btn_text: 0xEBDBB2FF,
            btn_hover_bg: 0xFBF1C71A,
            toolbar_bg: 0x282828FF,
            toolbar_text: 0xEBDBB2FF,
            toolbar_border: 0x504945FF,
            toolbar_hover: 0x3C3836FF,
            toolbar_selected: 0x413928FF,
            swatch_border: 0xFBF1C738,
        }
    }

    /// Gruvbox Light — the warm light ramp, gruvbox blue as the accent
    /// (the dark flavor's yellow would vanish on these surfaces).
    pub fn gruvbox_light() -> Self {
        Self {
            dim_color: 0x000000FF,
            dim_opacity: 0.55,
            accent: 0x076678FF,
            pin_border: 0x07667899,
            chip_bg: 0xFBF1C7E6,
            hint_text: 0x7C6F64FF,
            btn_text: 0x3C3836FF,
            btn_hover_bg: 0x3C38361A,
            toolbar_bg: 0xFBF1C7FF,
            toolbar_text: 0x3C3836FF,
            toolbar_border: 0xD5C4A1FF,
            toolbar_hover: 0xEBDBB2FF,
            toolbar_selected: 0xDDE0BDFF,
            swatch_border: 0x3C383638,
        }
    }

    /// Nord — frost accent over nord0 surfaces; the chip steps one
    /// shade darker than the toolbar for depth (both canonical nord0
    /// would leave the OCR dialog flat against the toolbar).
    pub fn nord() -> Self {
        Self {
            dim_color: 0x2E3440FF,
            dim_opacity: 0.55,
            accent: 0x88C0D0FF,
            pin_border: 0x88C0D099,
            chip_bg: 0x242933E6,
            hint_text: 0x81A1C1FF,
            btn_text: 0xE5E9F0FF,
            btn_hover_bg: 0xD8DEE921,
            toolbar_bg: 0x2E3440FF,
            toolbar_text: 0xE5E9F0FF,
            toolbar_border: 0x434C5EFF,
            toolbar_hover: 0x3B4252FF,
            toolbar_selected: 0x384451FF,
            swatch_border: 0xE5E9F038,
        }
    }

    /// Rosé Pine — love as the accent over the surface ramp.
    pub fn rose_pine() -> Self {
        Self {
            dim_color: 0x191724FF,
            dim_opacity: 0.55,
            accent: 0xEB6F92FF,
            pin_border: 0xEB6F9299,
            chip_bg: 0x191724E6,
            hint_text: 0x908CAAFF,
            btn_text: 0xE0DEF4FF,
            btn_hover_bg: 0xE0DEF41A,
            toolbar_bg: 0x1F1D2EFF,
            toolbar_text: 0xE0DEF4FF,
            toolbar_border: 0x403D52FF,
            toolbar_hover: 0x26233AFF,
            toolbar_selected: 0x37263AFF,
            swatch_border: 0xE0DEF438,
        }
    }

    /// Rosé Pine Dawn — the light flavor; dim stays black like every
    /// light palette here (dimming bright wallpapers, not darkening them).
    pub fn rose_pine_dawn() -> Self {
        Self {
            dim_color: 0x000000FF,
            dim_opacity: 0.55,
            accent: 0xB4637AFF,
            pin_border: 0xB4637A99,
            chip_bg: 0xFAF4EDE6,
            hint_text: 0x797593FF,
            btn_text: 0x575279FF,
            btn_hover_bg: 0x5752791A,
            toolbar_bg: 0xFFFAF3FF,
            toolbar_text: 0x575279FF,
            toolbar_border: 0xDFDAD9FF,
            toolbar_hover: 0xF2E9E1FF,
            toolbar_selected: 0xF6E7E4FF,
            swatch_border: 0x57527926,
        }
    }

    /// Tokyo Night — the blue accent over its deep navy ramp.
    pub fn tokyo_night() -> Self {
        Self {
            dim_color: 0x16161EFF,
            dim_opacity: 0.55,
            accent: 0x7AA2F7FF,
            pin_border: 0x7AA2F799,
            chip_bg: 0x16161EE6,
            hint_text: 0x737AA2FF,
            btn_text: 0xC0CAF5FF,
            btn_hover_bg: 0xC0CAF521,
            toolbar_bg: 0x1A1B26FF,
            toolbar_text: 0xC0CAF5FF,
            toolbar_border: 0x3B4261FF,
            toolbar_hover: 0x292E42FF,
            toolbar_selected: 0x252B3FFF,
            swatch_border: 0xC0CAF538,
        }
    }

    /// Tokyo Night Day — the light flavor; half-step hover between the
    /// background and the highlight ramp, comment gray for hints.
    pub fn tokyo_night_day() -> Self {
        Self {
            dim_color: 0x000000FF,
            dim_opacity: 0.55,
            accent: 0x2E7DE9FF,
            pin_border: 0x2E7DE999,
            chip_bg: 0xE1E2E7E6,
            hint_text: 0x848CB5FF,
            btn_text: 0x3760BFFF,
            btn_hover_bg: 0x3760BF21,
            toolbar_bg: 0xE1E2E7FF,
            toolbar_text: 0x3760BFFF,
            toolbar_border: 0xC4C8DAFF,
            toolbar_hover: 0xD2D5E0FF,
            toolbar_selected: 0xCBD5E7FF,
            swatch_border: 0x3760BF38,
        }
    }

    /// Solarized Light — base3 canvas, base01 text, the classic blue
    /// accent; base1 doubles as both hint and border (canonical colors
    /// only — the ramp has no in-between step to soften it with).
    pub fn solarized_light() -> Self {
        Self {
            dim_color: 0x000000FF,
            dim_opacity: 0.55,
            accent: 0x268BD2FF,
            pin_border: 0x268BD299,
            chip_bg: 0xEEE8D5E6,
            hint_text: 0x93A1A1FF,
            btn_text: 0x586E75FF,
            btn_hover_bg: 0x586E7514,
            toolbar_bg: 0xFDF6E3FF,
            toolbar_text: 0x586E75FF,
            toolbar_border: 0x93A1A1FF,
            toolbar_hover: 0xEEE8D5FF,
            toolbar_selected: 0xE3E9E0FF,
            swatch_border: 0x586E7526,
        }
    }

    /// GitHub Light — Primer's canvas ramp: white toolbar, subtle
    /// surfaces, the default blue accent.
    pub fn github_light() -> Self {
        Self {
            dim_color: 0x000000FF,
            dim_opacity: 0.55,
            accent: 0x0969DAFF,
            pin_border: 0x0969DA99,
            chip_bg: 0xF6F8FAE6,
            hint_text: 0x59636EFF,
            btn_text: 0x1F2328FF,
            btn_hover_bg: 0x1F232814,
            toolbar_bg: 0xFFFFFFFF,
            toolbar_text: 0x1F2328FF,
            toolbar_border: 0xD0D7DEFF,
            toolbar_hover: 0xF6F8FAFF,
            toolbar_selected: 0xE1EDFAFF,
            swatch_border: 0x1F232826,
        }
    }

    /// Accent tint stays within the active surface palette. Never import a
    /// background from another appearance when only the accent changes.
    pub fn adapt_accent(&mut self) {
        let bg = self.toolbar_bg.to_be_bytes();
        let accent = self.accent.to_be_bytes();
        let tint = |i: usize| ((bg[i] as u32 * 88 + accent[i] as u32 * 12) / 100) as u8;
        self.toolbar_selected = u32::from_be_bytes([tint(0), tint(1), tint(2), 255]);
    }

    #[cfg(test)]
    pub fn selected_text(&self) -> u32 {
        if contrast(self.accent, self.toolbar_selected) >= 4.5 {
            self.accent
        } else {
            self.toolbar_text
        }
    }

    /// The dim layer quad color: `dim_color` with `dim_opacity` baked in
    /// (this is what `rgba()` wants at the call sites).
    pub fn dim(&self) -> u32 {
        let a = (self.dim_opacity.clamp(0., 1.) * 255.).round() as u32;
        (self.dim_color & 0xFFFFFF00) | a.min(0xFF)
    }

    /// The palette's inherent appearance: dark surfaces → dark. The
    /// settings shell picks the design-system mode from this, so a
    /// fixed light base (e.g. catppuccin-latte) gets light component
    /// chrome even on a dark system.
    pub fn is_dark(&self) -> bool {
        luminance(self.toolbar_bg) < 0.5
    }

    /// Translucent frosted surface fill for floating capsules (toolbar,
    /// dimension pill, scroll deck).
    pub fn capsule_surface(&self) -> u32 {
        alpha(self.toolbar_bg, if self.is_dark() { 0xE6 } else { 0xEB })
    }

    /// Slightly denser frosted material for modal sheets, popovers and menus.
    pub fn capsule_sheet_surface(&self) -> u32 {
        alpha(self.toolbar_bg, if self.is_dark() { 0xF2 } else { 0xF5 })
    }

    /// Hairline rim border for Capsule-style frosted surfaces.
    pub fn capsule_border(&self) -> u32 {
        alpha(
            self.toolbar_border,
            if self.is_dark() { 0x8C } else { 0xA8 },
        )
    }

    /// Soft pill hover state for Capsule-style controls.
    pub fn capsule_hover(&self) -> u32 {
        alpha(self.toolbar_hover, 0xD8)
    }

    /// Preserve the Capsule inks where they meet 4.5:1. Near the
    /// crossover neither white nor charcoal suffices, but black does.
    pub fn capsule_on_accent(&self) -> u32 {
        let bg = luminance(self.accent);
        if contrast_ratio(1., bg) >= 4.5 {
            0xFFFFFFFF
        } else if contrast_ratio(luminance(0x1D1D1FFF), bg) >= 4.5 {
            0x1D1D1FFF
        } else {
            0x000000FF
        }
    }
}

/// `..dark()` spelled for const fn (struct-update syntax is not const).
const fn dark_const() -> Theme {
    Theme::dark()
}

/// One addressable solid-color field of [`Theme`] — the registry the
/// Appearance editor and `theme.toml` both speak. Labels, file keys
/// and accessors come from here and nowhere else, so the picker grid
/// and the save format cannot drift apart. The derived
/// fields (accent → pin_border tint, `adapt_accent` → toolbar_selected
/// tint) live in `load::apply`'s override logic, not here.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ColorKey {
    DimColor,
    Accent,
    PinBorder,
    ChipBg,
    HintText,
    BtnText,
    BtnHoverBg,
    ToolbarBg,
    ToolbarText,
    ToolbarBorder,
    ToolbarHover,
    ToolbarSelected,
    SwatchBorder,
}

impl ColorKey {
    pub const ALL: [Self; 13] = [
        Self::DimColor,
        Self::Accent,
        Self::PinBorder,
        Self::ChipBg,
        Self::HintText,
        Self::BtnText,
        Self::BtnHoverBg,
        Self::ToolbarBg,
        Self::ToolbarText,
        Self::ToolbarBorder,
        Self::ToolbarHover,
        Self::ToolbarSelected,
        Self::SwatchBorder,
    ];

    /// Resolve at render time so changing the UI language also updates
    /// the color editor; serialized theme keys remain language-independent.
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        let key = match self {
            Self::DimColor => "settings.appearance.colors.dim_color",
            Self::Accent => "settings.appearance.colors.accent",
            Self::PinBorder => "settings.appearance.colors.pin_border",
            Self::ChipBg => "settings.appearance.colors.chip_bg",
            Self::HintText => "settings.appearance.colors.hint_text",
            Self::BtnText => "settings.appearance.colors.btn_text",
            Self::BtnHoverBg => "settings.appearance.colors.btn_hover_bg",
            Self::ToolbarBg => "settings.appearance.colors.toolbar_bg",
            Self::ToolbarText => "settings.appearance.colors.toolbar_text",
            Self::ToolbarBorder => "settings.appearance.colors.toolbar_border",
            Self::ToolbarHover => "settings.appearance.colors.toolbar_hover",
            Self::ToolbarSelected => "settings.appearance.colors.toolbar_selected",
            Self::SwatchBorder => "settings.appearance.colors.swatch_border",
        };
        i18n::t!(key)
    }

    /// The `theme.toml` key (stable — files outlive binaries).
    pub fn key(self) -> &'static str {
        match self {
            Self::DimColor => "dim_color",
            Self::Accent => "accent",
            Self::PinBorder => "pin_border",
            Self::ChipBg => "chip_bg",
            Self::HintText => "hint_text",
            Self::BtnText => "btn_text",
            Self::BtnHoverBg => "btn_hover_bg",
            Self::ToolbarBg => "toolbar_bg",
            Self::ToolbarText => "toolbar_text",
            Self::ToolbarBorder => "toolbar_border",
            Self::ToolbarHover => "toolbar_hover",
            Self::ToolbarSelected => "toolbar_selected",
            Self::SwatchBorder => "swatch_border",
        }
    }

    pub fn get(self, theme: &Theme) -> u32 {
        match self {
            Self::DimColor => theme.dim_color,
            Self::Accent => theme.accent,
            Self::PinBorder => theme.pin_border,
            Self::ChipBg => theme.chip_bg,
            Self::HintText => theme.hint_text,
            Self::BtnText => theme.btn_text,
            Self::BtnHoverBg => theme.btn_hover_bg,
            Self::ToolbarBg => theme.toolbar_bg,
            Self::ToolbarText => theme.toolbar_text,
            Self::ToolbarBorder => theme.toolbar_border,
            Self::ToolbarHover => theme.toolbar_hover,
            Self::ToolbarSelected => theme.toolbar_selected,
            Self::SwatchBorder => theme.swatch_border,
        }
    }

    pub fn set(self, theme: &mut Theme, color: u32) {
        match self {
            Self::DimColor => theme.dim_color = color,
            Self::Accent => theme.accent = color,
            Self::PinBorder => theme.pin_border = color,
            Self::ChipBg => theme.chip_bg = color,
            Self::HintText => theme.hint_text = color,
            Self::BtnText => theme.btn_text = color,
            Self::BtnHoverBg => theme.btn_hover_bg = color,
            Self::ToolbarBg => theme.toolbar_bg = color,
            Self::ToolbarText => theme.toolbar_text = color,
            Self::ToolbarBorder => theme.toolbar_border = color,
            Self::ToolbarHover => theme.toolbar_hover = color,
            Self::ToolbarSelected => theme.toolbar_selected = color,
            Self::SwatchBorder => theme.swatch_border = color,
        }
    }
}

/// Replaceable on purpose: the settings window's Appearance editor
/// writes the working theme here on every change, live-previewing the
/// next capture's palette in its own chrome. (The overlay process is
/// short-lived and never edits; it installs once at startup.)
static ACTIVE: RwLock<Theme> = RwLock::new(Theme::dark());

/// The active palette. By value: the theme became replaceable (see
/// [`set`]) and a reference into the lock cannot outlive the read —
/// every field is `Copy`, so handing the struct out is free.
pub fn c() -> Theme {
    *ACTIVE
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn set(theme: Theme) {
    *ACTIVE
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = theme;
}

/// The opt-in system-following pair, `(light, dark)`, resolved once per
/// load. `None` = one fixed palette (the default), and desktop flips
/// are ignored.
static PAIR: RwLock<Option<(Theme, Theme)>> = RwLock::new(None);

/// The desktop appearance the pair was last resolved with — every
/// window reports its own at creation and on each flip, so this is the
/// freshest answer available to code without a window (the Appearance
/// editor re-installing an edited file). Only meaningful while a pair
/// is installed.
static APPEARANCE: RwLock<WindowAppearance> = RwLock::new(WindowAppearance::Light);

// A named palette must win over AppKit materials even if its current
// RGB values happen to match the defaults. Preserve each half separately.
#[cfg(any(target_os = "macos", test))]
static NATIVE_PINS: RwLock<[bool; 2]> = RwLock::new([true, true]);

#[cfg(any(target_os = "macos", test))]
pub fn native_pin_style() -> bool {
    let dark = load::Half::for_appearance(current_appearance()) == load::Half::Dark;
    NATIVE_PINS.read().unwrap_or_else(|e| e.into_inner())[usize::from(dark)]
}

/// Resolve a whole `theme.toml` and install it: a fixed palette
/// replaces [`ACTIVE`] and forgets any pair; a follow pair is stored and
/// the half `appearance` selects is installed. Before the first window
/// exists the appearance is only a guess (`WindowAppearance::default()`)
/// — every window re-resolves its own at creation, so nothing is ever
/// painted with the wrong half.
pub fn install(file: &ThemeFile, appearance: WindowAppearance) -> Vec<String> {
    #[cfg(any(target_os = "macos", test))]
    {
        let system = file.toolbar_bg.is_none()
            && file.toolbar_text.is_none()
            && file.toolbar_border.is_none()
            && file.toolbar_selected.is_none()
            && file.toolbar_hover.is_none()
            && file.hint_text.is_none()
            && file.accent.is_none();
        *NATIVE_PINS.write().unwrap_or_else(|e| e.into_inner()) = if file.follow_system {
            [
                system && file.light.is_none(),
                system && file.dark.is_none(),
            ]
        } else {
            [system && file.base.is_none(); 2]
        };
    }
    if file.follow_system {
        let (light, dark, errors) = file.pair();
        *PAIR
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((light, dark));
        follow_system(appearance);
        errors
    } else {
        *PAIR
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        let (theme, errors) = file.palette();
        set(theme);
        errors
    }
}

/// Whether a follow pair is currently installed.
#[cfg(test)]
pub fn follows_system() -> bool {
    PAIR.read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some()
}

/// Serializes unit/widget tests that mutate the process-global theme
/// (`ACTIVE`, `PAIR`, `APPEARANCE`) so parallel test threads cannot
/// clobber one another mid-assertion.
#[cfg(any(test, feature = "test-support"))]
pub fn lock_global_for_test() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Install the half of the follow pair that `appearance` shows. Called
/// for every window when it opens and whenever the desktop flips; a
/// fixed palette has no pair, so the flip changes nothing — the
/// property the retirement of the always-on pair protected.
pub fn follow_system(appearance: WindowAppearance) {
    *APPEARANCE
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = appearance;
    if let Some((light, dark)) = *PAIR.read().unwrap_or_else(|poisoned| poisoned.into_inner()) {
        set(
            if load::Half::for_appearance(appearance) == load::Half::Dark {
                dark
            } else {
                light
            },
        );
    }
}

/// The appearance the theme was last resolved with.
pub fn current_appearance() -> WindowAppearance {
    *APPEARANCE
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Re-install a freshly edited file with the appearance the theme was
/// last resolved for (the settings editor's write path, which has no
/// window at hand).
pub fn reinstall(file: &ThemeFile) -> Vec<String> {
    install(file, current_appearance())
}

/// Re-tint a palette token. Theme colours are `0xRRGGBBAA` (alpha in the
/// LOW byte — see `--print-theme`), so the wash keeps the RGB and swaps
/// the alpha byte: hairlines and card backgrounds are shades of the
/// palette that already exists, not new palette entries. One copy here
/// (it used to be duplicated in settings.rs and scroll_bar/panel.rs).
pub fn alpha(color: u32, alpha: u8) -> u32 {
    (color & 0xffff_ff00) | u32::from(alpha)
}

/// WCAG relative luminance of an 0xRRGGBB(A) color.
fn luminance(color: u32) -> f32 {
    let rgb = color.to_be_bytes();
    let linear = |i: usize| {
        let v = rgb[i] as f32 / 255.;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    linear(0) * 0.2126 + linear(1) * 0.7152 + linear(2) * 0.0722
}

#[cfg(test)]
fn contrast(a: u32, b: u32) -> f32 {
    contrast_ratio(luminance(a), luminance(b))
}

fn contrast_ratio(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_material_respects_named_palettes_and_color_overrides() {
        let _guard = lock_global_for_test();
        let mut file = ThemeFile::default();
        assert!(install(&file, WindowAppearance::Dark).is_empty());
        assert!(native_pin_style());
        file.base = Some("dracula".into());
        assert!(install(&file, WindowAppearance::Light).is_empty());
        assert!(!native_pin_style());
        file.follow_system = true;
        file.dark = Some("nord".into());
        assert!(install(&file, WindowAppearance::Light).is_empty());
        assert!(native_pin_style());
        follow_system(WindowAppearance::Dark);
        assert!(!native_pin_style());
        file.accent = Some("#ffeeaa".into());
        assert!(install(&file, WindowAppearance::Light).is_empty());
        assert!(!native_pin_style());
        assert!(install(&ThemeFile::default(), WindowAppearance::default()).is_empty());
    }

    #[test]
    fn follow_pair_installs_the_half_per_appearance() {
        let _guard = lock_global_for_test();
        let file: ThemeFile =
            toml::from_str("follow_system = true\nlight = 'shotori-light'").unwrap();
        assert!(install(&file, WindowAppearance::Dark).is_empty());
        assert!(follows_system());
        assert_eq!(current_appearance(), WindowAppearance::Dark);
        assert_eq!(c().toolbar_bg, Theme::dark().toolbar_bg);
        // a flip swaps the active half
        follow_system(WindowAppearance::Light);
        assert_eq!(c().toolbar_bg, Theme::light().toolbar_bg);
        // the editor's reinstall keeps the last appearance
        assert!(reinstall(&file).is_empty());
        assert_eq!(c().toolbar_bg, Theme::light().toolbar_bg);
        // a fixed palette forgets the pair and ignores flips
        let fixed: ThemeFile = toml::from_str("base = 'shotori-light'").unwrap();
        assert!(install(&fixed, WindowAppearance::Dark).is_empty());
        assert!(!follows_system());
        assert_eq!(c().toolbar_bg, Theme::light().toolbar_bg);
        follow_system(WindowAppearance::Dark);
        assert_eq!(c().toolbar_bg, Theme::light().toolbar_bg);
        // restore the factory state for the other tests in this process
        assert!(install(&ThemeFile::default(), WindowAppearance::Light).is_empty());
        assert_eq!(c().toolbar_bg, Theme::dark().toolbar_bg);
    }

    #[test]
    fn broken_follow_half_reports_without_breaking_the_other() {
        let _guard = lock_global_for_test();
        let file: ThemeFile = toml::from_str("follow_system = true\ndark = 'nope'").unwrap();
        let errors = install(&file, WindowAppearance::Dark);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("nope"), "{}", errors[0]);
        // the broken dark half falls back to the dark default
        assert_eq!(c().toolbar_bg, Theme::dark().toolbar_bg);
        follow_system(WindowAppearance::Light);
        assert_eq!(c().toolbar_bg, Theme::light().toolbar_bg);
        // a broken light half falls back to the light default, and a flat
        // override error is reported once rather than twice
        let light_bad: ThemeFile =
            toml::from_str("follow_system = true\nlight = 'nope'\naccent = 'bad'").unwrap();
        let errors = install(&light_bad, WindowAppearance::Light);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert_eq!(c().toolbar_bg, Theme::light().toolbar_bg);
        assert!(install(&ThemeFile::default(), WindowAppearance::Light).is_empty());
    }

    #[test]
    fn palette_appearance_drives_the_shell_mode() {
        // `is_dark` picks the design-system mode for the settings
        // shell (sync_shell_palette): every dark base must read dark,
        // every light base light — a fixed light base must not inherit
        // dark chrome from a dark system.
        let darks = [
            Theme::dark(),
            Theme::capsule_dark(),
            Theme::catppuccin_frappe(),
            Theme::catppuccin_macchiato(),
            Theme::catppuccin_mocha(),
            Theme::dracula(),
            Theme::gruvbox_dark(),
            Theme::nord(),
            Theme::rose_pine(),
            Theme::tokyo_night(),
        ];
        let lights = [
            Theme::light(),
            Theme::capsule_light(),
            Theme::high_contrast(),
            Theme::catppuccin_latte(),
            Theme::gruvbox_light(),
            Theme::rose_pine_dawn(),
            Theme::tokyo_night_day(),
            Theme::solarized_light(),
            Theme::github_light(),
        ];
        for theme in darks {
            assert!(theme.is_dark(), "{:08X}", theme.toolbar_bg);
        }
        for theme in lights {
            assert!(!theme.is_dark(), "{:08X}", theme.toolbar_bg);
        }
    }

    #[test]
    fn custom_accents_keep_all_control_text_readable() {
        for mut theme in [Theme::dark(), Theme::light(), Theme::high_contrast()] {
            for accent in [
                0xFFFFFFFF, 0x000000FF, 0xFF6A00FF, 0x00FF00FF, 0x202028FF, 0x0A84FFFF, 0x808080FF,
                0x777777FF,
            ] {
                theme.accent = accent;
                theme.adapt_accent();
                assert!(contrast(theme.selected_text(), theme.toolbar_selected) >= 4.5);
                assert!(contrast(theme.capsule_on_accent(), theme.accent) >= 4.5);
                assert!(contrast(theme.toolbar_text, theme.toolbar_bg) >= 4.5);
                assert!(contrast(theme.toolbar_text, theme.toolbar_hover) >= 4.5);
            }
        }
    }

    /// dark().dim() must equal the original hard-coded DIM constant.
    #[test]
    fn dark_dim_matches_legacy_constant() {
        assert_eq!(Theme::dark().dim(), 0x0000008C);
    }

    #[test]
    fn dim_opacity_clamps() {
        let mut t = Theme::dark();
        t.dim_opacity = -1.;
        assert_eq!(t.dim() & 0xFF, 0);
        t.dim_opacity = 2.;
        assert_eq!(t.dim() & 0xFF, 0xFF);
        t.dim_opacity = 0.;
        assert_eq!(t.dim(), 0x00000000);
    }
}
