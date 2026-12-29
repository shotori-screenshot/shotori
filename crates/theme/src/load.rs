//! TOML theme settings. `base` picks a complete built-in palette
//! (surfaces and control states switch together by construction); any
//! other key is a single-field override on top of that base — the
//! Appearance editor writes this file, `--theme FILE` / the XDG
//! fallback read it.
//!
//! `follow_system = true` opts into a light/dark PAIR that tracks the
//! desktop appearance (`light` / `dark` name the two palettes; the
//! flat overrides and `dim_opacity` apply to both halves). It is
//! opt-in because the default deliberately stays one fixed palette:
//! pins outlive a system flip (see [`super`] module docs).
use super::{ColorKey, Theme};
use crate::WindowAppearance;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Every solid-color field is an optional hex override keyed by
/// [`ColorKey::key`] — serde sees flat fields, the `ColorKey` registry
/// is the one place that knows which strings exist.
#[derive(Clone, Deserialize, Serialize, Default, Debug, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeFile {
    pub base: Option<String>,
    pub dim_color: Option<String>,
    pub accent: Option<String>,
    pub pin_border: Option<String>,
    pub chip_bg: Option<String>,
    pub hint_text: Option<String>,
    pub btn_text: Option<String>,
    pub btn_hover_bg: Option<String>,
    pub toolbar_bg: Option<String>,
    pub toolbar_text: Option<String>,
    pub toolbar_border: Option<String>,
    pub toolbar_hover: Option<String>,
    pub toolbar_selected: Option<String>,
    pub swatch_border: Option<String>,
    pub dim_opacity: Option<f32>,
    /// Opt-in system-following pair (issue #66). While `true` the active
    /// palette is whichever of `light` / `dark` matches the desktop
    /// appearance, and `base` is ignored (kept for when following is
    /// switched off again). Off by default: a pin outlives a system
    /// flip, and the historical always-on pair recolored captures
    /// against their context (see [`super`] module docs).
    pub follow_system: bool,
    /// Palette while the desktop is light — a built-in name such as
    /// `shotori-light` (the default).
    pub light: Option<String>,
    /// Palette while the desktop is dark — `shotori-dark` by default.
    pub dark: Option<String>,
    /// DEPRECATED (2026-10): the swatch board moved to settings.toml
    /// (`[toolbar] colors`). Parsed so old files keep loading
    /// (deny_unknown_fields would reject them otherwise) but no longer
    /// applied — see the migration note in [`super::load::init`].
    pub annotation_colors: Option<Vec<String>>,
}

impl ThemeFile {
    /// The palette a follow pair uses on one side of the desktop
    /// appearance (`base` plays no part while following).
    pub fn half_base(&self, half: Half) -> &str {
        match half {
            Half::Light => self.light.as_deref().unwrap_or("shotori-light"),
            Half::Dark => self.dark.as_deref().unwrap_or("shotori-dark"),
        }
    }

    /// Set (or clear with `None`) one half of the follow pair — the
    /// Appearance editor's write path while following is on.
    pub fn set_half_base(&mut self, half: Half, name: Option<String>) {
        match half {
            Half::Light => self.light = name,
            Half::Dark => self.dark = name,
        }
    }

    /// The override for one color field, if set.
    pub fn color(&self, key: ColorKey) -> Option<&String> {
        match key {
            ColorKey::DimColor => self.dim_color.as_ref(),
            ColorKey::Accent => self.accent.as_ref(),
            ColorKey::PinBorder => self.pin_border.as_ref(),
            ColorKey::ChipBg => self.chip_bg.as_ref(),
            ColorKey::HintText => self.hint_text.as_ref(),
            ColorKey::BtnText => self.btn_text.as_ref(),
            ColorKey::BtnHoverBg => self.btn_hover_bg.as_ref(),
            ColorKey::ToolbarBg => self.toolbar_bg.as_ref(),
            ColorKey::ToolbarText => self.toolbar_text.as_ref(),
            ColorKey::ToolbarBorder => self.toolbar_border.as_ref(),
            ColorKey::ToolbarHover => self.toolbar_hover.as_ref(),
            ColorKey::ToolbarSelected => self.toolbar_selected.as_ref(),
            ColorKey::SwatchBorder => self.swatch_border.as_ref(),
        }
    }

    /// Set (or clear with `None`) one color override — the Appearance
    /// editor's write path.
    pub fn set_color(&mut self, key: ColorKey, hex_value: Option<String>) {
        let slot = match key {
            ColorKey::DimColor => &mut self.dim_color,
            ColorKey::Accent => &mut self.accent,
            ColorKey::PinBorder => &mut self.pin_border,
            ColorKey::ChipBg => &mut self.chip_bg,
            ColorKey::HintText => &mut self.hint_text,
            ColorKey::BtnText => &mut self.btn_text,
            ColorKey::BtnHoverBg => &mut self.btn_hover_bg,
            ColorKey::ToolbarBg => &mut self.toolbar_bg,
            ColorKey::ToolbarText => &mut self.toolbar_text,
            ColorKey::ToolbarBorder => &mut self.toolbar_border,
            ColorKey::ToolbarHover => &mut self.toolbar_hover,
            ColorKey::ToolbarSelected => &mut self.toolbar_selected,
            ColorKey::SwatchBorder => &mut self.swatch_border,
        };
        *slot = hex_value;
    }

    /// True when no field is overridden — the base palette alone.
    pub fn is_base_only(&self) -> bool {
        self.dim_color.is_none()
            && self.accent.is_none()
            && self.pin_border.is_none()
            && self.chip_bg.is_none()
            && self.hint_text.is_none()
            && self.btn_text.is_none()
            && self.btn_hover_bg.is_none()
            && self.toolbar_bg.is_none()
            && self.toolbar_text.is_none()
            && self.toolbar_border.is_none()
            && self.toolbar_hover.is_none()
            && self.toolbar_selected.is_none()
            && self.swatch_border.is_none()
            && self.dim_opacity.is_none()
            // annotation_colors is parsed for compatibility only — it
            // no longer counts as a theme override (see the field).
            && self.annotation_colors.is_none()
            && !self.follow_system
            && self.light.is_none()
            && self.dark.is_none()
    }
}

pub fn to_hex(v: u32) -> String {
    format!("#{v:08X}")
}
/// One side of the opt-in system-following pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Half {
    Light,
    Dark,
}

impl Half {
    /// The half a window appearance selects (vibrant variants follow
    /// their base appearance, like the pre-retirement pair did).
    pub fn for_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Half::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => Half::Light,
        }
    }

    /// The `theme.toml` key holding this half's palette name.
    pub fn key(self) -> &'static str {
        match self {
            Half::Light => "light",
            Half::Dark => "dark",
        }
    }
}

#[derive(Debug)]
pub enum Source {
    Default,
    BuiltIn(String),
    File(PathBuf),
}

/// One preinstalled community palette: the `theme.toml` / `--theme`
/// identifier plus what the Appearance editor's base selector shows
/// (a proper noun, displayed as-is in every locale).
pub struct BuiltIn {
    /// The `base` value / `--theme` name (kebab-case, no dot — `resolve`
    /// routes any value containing `.` or a slash to the file path).
    pub name: &'static str,
    /// Display name (proper noun).
    pub display: &'static str,
    palette: fn() -> Theme,
}

/// The selectable presets, in editor display order — community
/// palettes only. The shotori look (the orange dark/light pair) is
/// the selector's first row, not an entry here: it is a palette PAIR
/// following the system, not a fixed palette. The factory
/// `dark`/`light`/`high_contrast` and the legacy `auto` spelling are
/// not selectable anymore either but still resolve (in [`built_in`]
/// and [`ThemeFile::palettes`]) for old theme files.
pub const BUILT_INS: &[BuiltIn] = &[
    BuiltIn {
        name: "capsule-light",
        display: "Capsule Light",
        palette: Theme::capsule_light,
    },
    BuiltIn {
        name: "capsule-dark",
        display: "Capsule Dark",
        palette: Theme::capsule_dark,
    },
    BuiltIn {
        name: "catppuccin-frappe",
        display: "Catppuccin Frappé",
        palette: Theme::catppuccin_frappe,
    },
    BuiltIn {
        name: "catppuccin-macchiato",
        display: "Catppuccin Macchiato",
        palette: Theme::catppuccin_macchiato,
    },
    BuiltIn {
        name: "catppuccin-mocha",
        display: "Catppuccin Mocha",
        palette: Theme::catppuccin_mocha,
    },
    BuiltIn {
        name: "catppuccin-latte",
        display: "Catppuccin Latte",
        palette: Theme::catppuccin_latte,
    },
    BuiltIn {
        name: "dracula",
        display: "Dracula",
        palette: Theme::dracula,
    },
    BuiltIn {
        name: "gruvbox-dark",
        display: "Gruvbox Dark",
        palette: Theme::gruvbox_dark,
    },
    BuiltIn {
        name: "gruvbox-light",
        display: "Gruvbox Light",
        palette: Theme::gruvbox_light,
    },
    BuiltIn {
        name: "nord",
        display: "Nord",
        palette: Theme::nord,
    },
    BuiltIn {
        name: "rose-pine",
        display: "Rosé Pine",
        palette: Theme::rose_pine,
    },
    BuiltIn {
        name: "rose-pine-dawn",
        display: "Rosé Pine Dawn",
        palette: Theme::rose_pine_dawn,
    },
    BuiltIn {
        name: "tokyo-night",
        display: "Tokyo Night",
        palette: Theme::tokyo_night,
    },
    BuiltIn {
        name: "tokyo-night-day",
        display: "Tokyo Night Day",
        palette: Theme::tokyo_night_day,
    },
    BuiltIn {
        name: "solarized-light",
        display: "Solarized Light",
        palette: Theme::solarized_light,
    },
    BuiltIn {
        name: "github-light",
        display: "GitHub Light",
        palette: Theme::github_light,
    },
];

pub fn built_in(name: &str) -> Result<Theme, String> {
    // Hidden legacy names (2026-10): the factory palettes stopped being
    // selectable presets when the shotori pair became light/dark rows;
    // theme.toml files written by older editors still carry them, so
    // they keep resolving — silently, just not listed. `shotori` and
    // `auto` (the retired system-following pair) resolve to its dark
    // half in [`ThemeFile::palette`].
    let theme = match name {
        "shotori-dark" => Some(Theme::dark()),
        "shotori-light" => Some(Theme::light()),
        // hidden legacy spellings, kept resolvable for old theme.toml files
        "dark" => Some(Theme::dark()),
        "light" => Some(Theme::light()),
        "high_contrast" => Some(Theme::high_contrast()),
        _ => BUILT_INS
            .iter()
            .find(|built_in| built_in.name == name)
            .map(|built_in| (built_in.palette)()),
    };
    theme.ok_or_else(|| {
        let names = ["shotori-dark", "shotori-light"]
            .into_iter()
            .chain(BUILT_INS.iter().map(|b| b.name))
            .collect::<Vec<_>>()
            .join(" | ");
        i18n::t!("settings.config.unknown_theme", name = name, names = names).to_string()
    })
}

fn validate_opacity(value: f32) -> Result<(), String> {
    if (0.0..=1.0).contains(&value) {
        Ok(())
    } else {
        Err(i18n::t!("settings.config.opacity", value = value).to_string())
    }
}

pub(super) fn apply(theme: &mut Theme, file: &ThemeFile) -> Vec<String> {
    let mut errors = Vec::new();
    let mut accent_applied = false;
    for key in ColorKey::ALL {
        if let Some(value) = file.color(key) {
            match settings::color::opaque_hex(value.strip_prefix('#').unwrap_or(value)) {
                Ok(color) => {
                    key.set(theme, color);
                    accent_applied |= key == ColorKey::Accent;
                }
                Err(_) => errors.push(
                    i18n::t!(
                        "settings.config.invalid_color",
                        field = key.key(),
                        value = value
                    )
                    .to_string(),
                ),
            }
        }
    }
    // Derived tints: accent pulls pin_border along (the historical
    // single-knob behavior) unless pin_border is set explicitly, and
    // recolors toolbar_selected unless that was set explicitly — an
    // explicit override always wins over the derivation.
    if accent_applied && file.pin_border.is_none() {
        theme.pin_border = (theme.accent & 0xffffff00) | 0x99;
    }
    if let Some(value) = file.dim_opacity {
        match validate_opacity(value) {
            Ok(()) => theme.dim_opacity = value,
            Err(error) => errors.push(error),
        }
    }
    // annotation_colors: deprecated, parsed for compatibility and
    // reported by `init` — never applied here.
    if file.toolbar_selected.is_none() {
        theme.adapt_accent();
    }
    errors
}

impl ThemeFile {
    /// The resolved palette this file describes as ONE fixed theme from
    /// `base`: follow flags play no part here. The default (and the
    /// legacy `shotori` / `auto` spellings of the retired system-following
    /// pair) is `shotori-dark`; every other base is a fixed palette.
    /// Errors are the per-field override problems.
    pub fn palette(&self) -> (Theme, Vec<String>) {
        self.palette_from_base(
            self.base.as_deref().unwrap_or("shotori-dark"),
            Theme::dark(),
        )
    }

    /// Resolve `base` (a built-in name) to its base palette without flat
    /// overrides, falling back to `fallback` when the name is unknown.
    fn resolve_base(base: &str, fallback: Theme) -> (Theme, Option<String>) {
        if matches!(base, "shotori-dark" | "shotori" | "auto") {
            (Theme::dark(), None)
        } else {
            match built_in(base) {
                Ok(theme) => (theme, None),
                Err(error) => (fallback, Some(error)),
            }
        }
    }

    /// Resolve `base` (a built-in name) plus this file's flat overrides
    /// and `dim_opacity` — the one resolution path shared by the fixed
    /// palette and each half of the follow pair.
    fn palette_from_base(&self, base: &str, fallback: Theme) -> (Theme, Vec<String>) {
        let (mut theme, base_error) = Self::resolve_base(base, fallback);
        let mut errors = base_error.into_iter().collect::<Vec<_>>();
        errors.extend(apply(&mut theme, self));
        (theme, errors)
    }

    /// One half of the follow pair: its named palette under the same
    /// flat overrides (a custom `accent` shows in both appearances). An
    /// unknown name falls back to that half's own factory default so a
    /// broken `light` name never paints a light desktop dark.
    pub fn palette_for(&self, half: Half) -> (Theme, Vec<String>) {
        let fallback = match half {
            Half::Light => Theme::light(),
            Half::Dark => Theme::dark(),
        };
        self.palette_from_base(self.half_base(half), fallback)
    }

    /// Resolve both halves of the follow pair in one pass: each half
    /// reports its own unknown-base error independently, while flat
    /// override errors (`accent`, `dim_opacity`, …) are collected once
    /// rather than duplicated per half.
    pub fn pair(&self) -> (Theme, Theme, Vec<String>) {
        let (mut light, light_err) =
            Self::resolve_base(self.half_base(Half::Light), Theme::light());
        let (mut dark, dark_err) = Self::resolve_base(self.half_base(Half::Dark), Theme::dark());
        let mut errors = Vec::new();
        if let Some(err) = light_err {
            errors.push(err);
        }
        if let Some(err) = dark_err {
            errors.push(err);
        }
        errors.extend(apply(&mut light, self));
        drop(apply(&mut dark, self));
        (light, dark, errors)
    }

    /// The palette a window showing `appearance` must use: the matching
    /// half while following, else the fixed palette (which ignores the
    /// desktop, whatever it does).
    pub fn active(&self, appearance: WindowAppearance) -> (Theme, Vec<String>) {
        if self.follow_system {
            self.palette_for(Half::for_appearance(appearance))
        } else {
            self.palette()
        }
    }
}

pub fn load_file(path: &Path) -> Result<ThemeFile, String> {
    let text = fs::config_text(path).map_err(|e| {
        i18n::t!("settings.config.read", path = path.display(), detail = e).to_string()
    })?;
    toml::from_str(&text).map_err(|e| {
        i18n::t!(
            "settings.config.theme_file",
            path = path.display(),
            detail = e
        )
        .to_string()
    })
}

/// The Appearance editor's working copy: the config file if there is
/// one, else a blank base-only file. A MISSING file is the normal
/// first-run state (no error — the first edit creates it); only
/// unreadable or unparsable files travel back as errors, so the user
/// sees their broken file instead of silently editing a fresh one.
pub fn load_editable(path: Option<&Path>) -> (ThemeFile, Vec<String>) {
    match path {
        Some(path) if !path.exists() => (ThemeFile::default(), Vec::new()),
        Some(path) => match load_file(path) {
            Ok(mut file) => {
                // Keep the slider and the working copy in sync. A bad
                // override would otherwise block every unrelated edit.
                if let Some(value) = file.dim_opacity
                    && let Err(error) = validate_opacity(value)
                {
                    file.dim_opacity = None;
                    return (file, vec![error]);
                }
                (file, Vec::new())
            }
            Err(error) => (ThemeFile::default(), vec![error]),
        },
        None => (ThemeFile::default(), Vec::new()),
    }
}

/// Write the editing state back as `theme.toml` — only the overridden
/// keys are written (base + deltas), so the file stays a minimal,
/// human-editable diff against the base palette. The header says who
/// manages it; unknown keys cannot exist (`deny_unknown_fields`).
pub fn save(path: &Path, file: &ThemeFile) -> Result<(), String> {
    let text = serialize(file)?;
    fs::ConfigLock::acquire(path)
        .and_then(|lock| lock.write(path, &text))
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Prepare a complete theme for a joint settings and theme update.
pub fn serialize(file: &ThemeFile) -> Result<String, String> {
    let mut table = toml::Table::new();
    if let Some(base) = file
        .base
        .as_deref()
        .or((!cfg!(target_os = "macos")).then_some("shotori-dark"))
    {
        table.insert("base".into(), toml::Value::String(base.into()));
    }
    for key in ColorKey::ALL {
        if let Some(value) = file.color(key) {
            table.insert(key.key().into(), toml::Value::String(value.clone()));
        }
    }
    if let Some(opacity) = file.dim_opacity {
        validate_opacity(opacity)?;
        table.insert("dim_opacity".into(), toml::Value::Float(opacity as f64));
    }
    if file.follow_system {
        table.insert("follow_system".into(), toml::Value::Boolean(true));
    }
    // Keep any explicitly chosen pair halves even when following is
    // switched off, symmetric with keeping `base` while following is on:
    // toggling off and back on across restarts restores the user's pair,
    // while default halves stay implicit.
    for (half, name) in [(Half::Light, &file.light), (Half::Dark, &file.dark)] {
        if let Some(name) = name {
            table.insert(half.key().into(), toml::Value::String(name.clone()));
        }
    }
    if let Some(colors) = &file.annotation_colors {
        table.insert(
            "annotation_colors".into(),
            toml::Value::Array(colors.iter().cloned().map(toml::Value::String).collect()),
        );
    }
    let body = table.to_string();
    let text = format!(
        "# Shotori theme — managed by `shotori settings`; base + overrides.\n\
         # Omit base for the platform default, or choose a built-in palette; every other key is optional.\n{body}"
    );
    Ok(text)
}

pub fn config_path() -> Option<PathBuf> {
    // shared with the settings loader (one config dir, two files)
    settings::config_dir().map(|dir| dir.join("theme.toml"))
}

fn resolve(value: Option<&str>, config: Option<PathBuf>) -> (ThemeFile, Source, Vec<String>) {
    let path = match value {
        Some(value) if value.contains('/') || value.contains('\\') || value.contains('.') => {
            Some(PathBuf::from(value))
        }
        Some(value) => {
            return (
                ThemeFile {
                    base: Some(value.into()),
                    ..Default::default()
                },
                Source::BuiltIn(value.into()),
                Vec::new(),
            );
        }
        None => config,
    };
    match path {
        Some(path) => match load_file(&path) {
            Ok(file) => (file, Source::File(path), Vec::new()),
            Err(error) => (ThemeFile::default(), Source::File(path), vec![error]),
        },
        None => (ThemeFile::default(), Source::Default, Vec::new()),
    }
}

pub fn init(value: Option<&str>, no_config: bool) -> (ThemeFile, Source, Vec<String>) {
    let config = if no_config {
        None
    } else {
        config_path().filter(|p| p.exists())
    };
    let (file, source, mut errors) = resolve(value, config);
    // Migration note (2026-10): annotation_colors now lives in
    // settings.toml ([toolbar] colors). Old theme files that still
    // carry the key load fine — it is silently ignored so a theme file
    // shared between shotori versions keeps working; this note tells
    // the owner where the board is configured now.
    if file.annotation_colors.is_some() {
        eprintln!(
            "[shotori] theme: annotation_colors is no longer part of the theme \
             (moved to settings.toml [toolbar] colors); the key was ignored"
        );
    }
    let palette_errors = super::install(&file, WindowAppearance::default());
    errors.extend(palette_errors);
    (file, source, errors)
}

/// `--print-theme` output: source line, then one block per palette —
/// the fixed palette, or both halves of the follow pair under their
/// `[light appearance]` / `[dark appearance]` headings.
pub fn print_theme(
    file: &ThemeFile,
    source: &Source,
    out: &mut impl std::io::Write,
) -> std::io::Result<()> {
    let src = match source {
        #[cfg(target_os = "macos")]
        Source::Default => "default (System)".to_string(),
        #[cfg(not(target_os = "macos"))]
        Source::Default => "default (shotori-dark)".to_string(),
        Source::BuiltIn(n) => format!("built-in {n}"),
        Source::File(p) => p.display().to_string(),
    };
    writeln!(out, "shotori theme — source: {src}")?;
    #[cfg(target_os = "macos")]
    if (file.follow_system && (file.light.is_none() || file.dark.is_none()))
        || (!file.follow_system && file.base.is_none())
    {
        writeln!(
            out,
            "System colors resolve when a window opens. Unnamed palettes below show fallback values."
        )?;
    }
    if file.follow_system {
        writeln!(
            out,
            "follow_system = true; both halves of the pair are shown below"
        )?;
        for half in [Half::Light, Half::Dark] {
            writeln!(out, "[{} appearance]", half.key())?;
            print_palette(&file.palette_for(half).0, out)?;
        }
    } else {
        print_palette(&file.palette().0, out)?;
    }
    Ok(())
}

fn print_palette(theme: &Theme, out: &mut impl std::io::Write) -> std::io::Result<()> {
    for key in ColorKey::ALL {
        let color = to_hex(key.get(theme));
        match key {
            ColorKey::DimColor => writeln!(
                out,
                "dim            {color} @ opacity {:.2}",
                theme.dim_opacity
            )?,
            _ => writeln!(out, "{:<14} {color}", key.key())?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_dump_reports_short_writes() {
        let mut buf = [0; 64];
        let error = print_theme(
            &ThemeFile::default(),
            &Source::Default,
            &mut buf.as_mut_slice(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::WriteZero);
    }

    #[test]
    fn default_and_legacy_palettes() {
        // no base = shotori-dark, one fixed palette (the
        // system-following pair is retired)
        let (theme, errors) = ThemeFile::default().palette();
        assert!(errors.is_empty());
        assert_eq!(theme.toolbar_bg, Theme::dark().toolbar_bg);
        // dark/light/high_contrast are hidden legacy names now — files
        // written by older editors must keep resolving.
        for base in [
            "dark",
            "light",
            "high_contrast",
            "catppuccin-mocha",
            "shotori-light",
        ] {
            let file: ThemeFile = toml::from_str(&format!("base = {base:?}")).unwrap();
            let (theme, errors) = file.palette();
            assert!(errors.is_empty());
            assert_eq!(theme.toolbar_bg, built_in(base).unwrap().toolbar_bg);
        }
        // the legacy auto-pair spellings resolve to its dark half
        for base in ["shotori", "auto"] {
            let file: ThemeFile = toml::from_str(&format!("base = '{base}'")).unwrap();
            let (theme, errors) = file.palette();
            assert!(errors.is_empty(), "{base}");
            assert_eq!(theme.toolbar_bg, Theme::dark().toolbar_bg, "{base}");
        }
    }
    #[test]
    fn unknown_fields_are_still_rejected() {
        // A typo'd key must fail loudly (deny_unknown_fields) — the
        // days of silently ignoring surface overrides are over, they
        // are legal now and every key must be spelled right.
        for content in [
            "acccent = '#00FF00'",
            "base = 'dark'\ntollbar_bg = '#FAFAFC'",
        ] {
            assert!(toml::from_str::<ThemeFile>(content).is_err());
        }
    }
    #[test]
    fn surface_overrides_are_composable_now() {
        // The v2 contract: any subset of fields on any base — the
        // Appearance editor writes exactly this shape.
        let file: ThemeFile =
            toml::from_str("base = 'dark'\ntoolbar_bg = '#FAFAFC'\ntoolbar_text = '#30343B'")
                .unwrap();
        let (theme, errors) = file.palette();
        assert!(errors.is_empty());
        assert_eq!(theme.toolbar_bg, 0xFAFAFCFF);
        assert_eq!(theme.toolbar_text, 0x30343BFF);
    }
    #[test]
    fn invalid_values_preserve_readable_palettes() {
        let file: ThemeFile = toml::from_str(
            "base = 'missing'\naccent = '#FFFFFF00'\ndim_opacity = nan\nannotation_colors = ['#123456']",
        )
        .unwrap();
        let (theme, errors) = file.palette();
        // annotation_colors no longer reports (deprecated, ignored);
        // the other three bad values still do.
        assert_eq!(errors.len(), 3);
        assert_eq!(theme.accent, Theme::dark().accent);
        assert_eq!(theme.dim_opacity, 0.55);
    }
    #[test]
    fn invalid_opacity_is_reported_and_repaired_only_on_edit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.toml");
        for value in ["nan", "inf", "-0.1", "2.0"] {
            let src = format!("base = 'light'\ndim_opacity = {value}");
            std::fs::write(&path, &src).unwrap();
            let raw = load_file(&path).unwrap();
            assert!(save(&path, &raw).is_err());
            let (mut file, errors) = load_editable(Some(&path));
            assert_eq!(errors.len(), 1);
            assert_eq!(file.dim_opacity, None);
            assert_eq!(std::fs::read_to_string(&path).unwrap(), src);
            file.accent = Some("#123456".into());
            save(&path, &file).unwrap();
            assert_eq!(load_file(&path).unwrap(), file);
        }
    }

    #[test]
    fn toml_comments_palette_and_precedence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.toml");
        std::fs::write(&path, include_str!("../../../docs/theme.example.toml")).unwrap();
        assert!(load_file(&path).unwrap().palette().1.is_empty());
        std::fs::write(&path,"# theme\nbase = 'light'\naccent = '#123456'\ndim_opacity = 0.2\nannotation_colors = ['#111111', '#222222', '#333333', '#444444', '#555555', '#666666', '#777777']").unwrap();
        let (file, _, _errors) = resolve(None, Some(path.clone()));
        let (theme, _) = file.palette();
        assert_eq!(theme.accent, 0x123456FF);
        assert_eq!(theme.dim_opacity, 0.2);
        // annotation_colors parsed (old file shape) but no longer
        // applied by the theme — the board lives in settings now.
        let (file, _, _) = resolve(Some("dark"), Some(path));
        assert_eq!(file.palette().0.toolbar_bg, Theme::dark().toolbar_bg);
    }
    #[test]
    fn malformed_file_falls_back_without_partial_application() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.toml");
        // Invalid TOML syntax: the file never parses, resolve falls
        // back to the default file with the error attached.
        std::fs::write(&path, "base = 'light'\ntoolbar_text = ").unwrap();
        let (file, _, errors) = resolve(None, Some(path.clone()));
        assert_eq!(errors.len(), 1);
        let (theme, palette_errors) = file.palette();
        assert!(palette_errors.is_empty());
        assert_eq!(theme.toolbar_bg, Theme::dark().toolbar_bg);
        // A bad VALUE parses but applies nothing for that field —
        // resolve stays quiet (the file loaded), palette() reports
        // the per-field error.
        std::fs::write(&path, "base = 'light'\ntoolbar_text = 'whiteish'").unwrap();
        let (file, _, errors) = resolve(None, Some(path));
        assert!(errors.is_empty());
        let (theme, palette_errors) = file.palette();
        assert_eq!(palette_errors.len(), 1);
        assert!(palette_errors[0].contains("toolbar_text"));
        // the bad field left it at the base
        assert_eq!(theme.toolbar_text, Theme::light().toolbar_text);
    }
    #[test]
    fn explicit_overrides_beat_derivations() {
        // accent alone pulls pin_border and toolbar_selected along …
        let file: ThemeFile = toml::from_str("accent = '#123456'").unwrap();
        let (theme, _) = file.palette();
        assert_eq!(theme.accent, 0x123456FF);
        assert_eq!(theme.pin_border, 0x12345699);
        let mut derived = theme;
        derived.adapt_accent();
        assert_eq!(theme.toolbar_selected, derived.toolbar_selected);
        // … but an explicit value for a derived field wins. (Opaque
        // hex only — the file format has no alpha but the derived
        // pin tints carry one.)
        let file: ThemeFile = toml::from_str(
            "accent = '#123456'\npin_border = '#ABCDEFFF'\ntoolbar_selected = '#111111FF'",
        )
        .unwrap();
        let (theme, _) = file.palette();
        assert_eq!(theme.pin_border, 0xABCDEFFF);
        assert_eq!(theme.toolbar_selected, 0x111111FF);
    }
    #[test]
    fn save_round_trips_and_writes_only_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.toml");
        let file: ThemeFile = toml::from_str(
            "base = 'light'\naccent = '#123456'\ntoolbar_bg = '#202028'\ndim_opacity = 0.3",
        )
        .unwrap();
        save(&path, &file).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        // only overridden keys + base are written
        assert!(text.contains("base = \"light\""));
        assert!(text.contains("accent"));
        assert!(text.contains("toolbar_bg"));
        assert!(!text.contains("toolbar_text"));
        let reloaded = load_file(&path).unwrap();
        assert_eq!(reloaded, file);
        assert!(!reloaded.is_base_only());
        // base-only files round-trip too
        let file = ThemeFile::default();
        save(&path, &file).unwrap();
        let saved = load_file(&path).unwrap();
        assert!(saved.is_base_only());
        assert_eq!(saved.base.is_none(), cfg!(target_os = "macos"));
    }

    #[test]
    fn follow_pair_resolves_each_half_and_keeps_flat_overrides() {
        let file: ThemeFile =
            toml::from_str("follow_system = true\nlight = 'catppuccin-latte'\naccent = '#123456'")
                .unwrap();
        assert!(!file.is_base_only());
        assert_eq!(file.half_base(Half::Light), "catppuccin-latte");
        assert_eq!(file.half_base(Half::Dark), "shotori-dark");
        let (light, errors) = file.palette_for(Half::Light);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(
            light.toolbar_bg,
            built_in("catppuccin-latte").unwrap().toolbar_bg
        );
        let (dark, errors) = file.palette_for(Half::Dark);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(dark.toolbar_bg, Theme::dark().toolbar_bg);
        // a flat override is applied to both appearances (each half
        // then adapts it for contrast on its own surfaces)
        assert_ne!(light.accent, built_in("catppuccin-latte").unwrap().accent);
        assert_ne!(dark.accent, Theme::dark().accent);
        // `active` picks the half for the appearance (vibrant variants
        // follow their base appearance)
        for appearance in [WindowAppearance::Light, WindowAppearance::VibrantLight] {
            assert_eq!(file.active(appearance).0.toolbar_bg, light.toolbar_bg);
        }
        for appearance in [WindowAppearance::Dark, WindowAppearance::VibrantDark] {
            assert_eq!(file.active(appearance).0.toolbar_bg, dark.toolbar_bg);
        }
        // `base` plays no part while following
        let file = ThemeFile {
            base: Some("everforest-dark".into()),
            ..file
        };
        assert_eq!(
            file.active(WindowAppearance::Dark).0.toolbar_bg,
            dark.toolbar_bg
        );
        assert_eq!(
            file.active(WindowAppearance::Light).0.toolbar_bg,
            light.toolbar_bg
        );
    }

    #[test]
    fn fixed_palette_ignores_the_appearance() {
        let file: ThemeFile = toml::from_str("base = 'shotori-light'").unwrap();
        let fixed = file.palette().0.toolbar_bg;
        for appearance in [
            WindowAppearance::Light,
            WindowAppearance::Dark,
            WindowAppearance::VibrantLight,
            WindowAppearance::VibrantDark,
        ] {
            assert_eq!(file.active(appearance).0.toolbar_bg, fixed);
        }
        assert_eq!(fixed, Theme::light().toolbar_bg);
    }

    #[test]
    fn follow_pair_round_trips_and_preserves_halves_when_toggled_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.toml");
        let file = ThemeFile {
            base: Some("shotori-dark".into()),
            follow_system: true,
            light: Some("catppuccin-latte".into()),
            ..Default::default()
        };
        save(&path, &file).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("follow_system = true"));
        assert!(text.contains("light = \"catppuccin-latte\""));
        // the default half stays implicit
        assert!(!text.contains("dark ="));
        // `base` survives so switching following off restores it
        assert!(text.contains("base = \"shotori-dark\""));
        let reloaded = load_file(&path).unwrap();
        assert_eq!(reloaded, file);
        // switching following off drops `follow_system` while keeping
        // explicitly chosen halves so turning it back on later restores them
        let mut file = file;
        file.follow_system = false;
        save(&path, &file).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("follow_system"));
        assert!(text.contains("light = \"catppuccin-latte\""));
        assert!(!text.contains("dark ="));
        let reloaded = load_file(&path).unwrap();
        assert_eq!(reloaded, file);
        assert!(!reloaded.is_base_only());
        // while off, the active palette is still the fixed `base`
        assert_eq!(
            reloaded.active(WindowAppearance::Light).0.toolbar_bg,
            Theme::dark().toolbar_bg
        );
    }

    #[test]
    fn unknown_half_names_fall_back_to_their_own_side_and_flat_errors_do_not_duplicate() {
        let dark_bad: ThemeFile = toml::from_str("follow_system = true\ndark = 'nope'").unwrap();
        let (light, dark, errors) = dark_bad.pair();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("nope"), "{}", errors[0]);
        assert_eq!(dark.toolbar_bg, Theme::dark().toolbar_bg);
        assert_eq!(light.toolbar_bg, Theme::light().toolbar_bg);

        // a broken `light` name falls back to `Theme::light()`, never dark
        let light_bad: ThemeFile = toml::from_str("follow_system = true\nlight = 'nope'").unwrap();
        let (light, dark, errors) = light_bad.pair();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("nope"), "{}", errors[0]);
        assert_eq!(light.toolbar_bg, Theme::light().toolbar_bg);
        assert_eq!(dark.toolbar_bg, Theme::dark().toolbar_bg);

        // a single bad flat override reports once, not once per half
        let bad_override: ThemeFile =
            toml::from_str("follow_system = true\naccent = 'not-a-color'").unwrap();
        let (_, _, errors) = bad_override.pair();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("accent"), "{}", errors[0]);
    }

    #[test]
    fn every_preinstalled_base_resolves_and_round_trips() {
        for built in BUILT_INS {
            let direct = built_in(built.name).unwrap();
            // the same name through a theme file resolves to the same
            // palette (single palette, no auto pair, no errors)
            let file: ThemeFile = toml::from_str(&format!("base = '{}'", built.name)).unwrap();
            let (from_file, errors) = file.palette();
            assert!(errors.is_empty(), "{}", built.name);
            assert_eq!(from_file.toolbar_bg, direct.toolbar_bg, "{}", built.name);
            assert_eq!(from_file.accent, direct.accent, "{}", built.name);
            assert_eq!(
                from_file.toolbar_selected, direct.toolbar_selected,
                "{}",
                built.name
            );
        }
    }

    #[test]
    fn base_names_cannot_be_mistaken_for_paths() {
        // resolve() routes any value containing '.' or a slash to the
        // file-path branch — a name with one would be unreachable via
        // `--theme` and `base =`.
        for built in BUILT_INS {
            assert!(!built.name.contains(['.', '/', '\\']), "{}", built.name);
        }
    }

    #[test]
    fn preinstalled_palettes_are_pairwise_distinct() {
        // guards the copy-paste slip: two registry rows sharing one
        // palette (surface + accent identify a theme here)
        for (i, a) in BUILT_INS.iter().enumerate() {
            for b in &BUILT_INS[i + 1..] {
                let palette_a = built_in(a.name).unwrap();
                let palette_b = built_in(b.name).unwrap();
                assert!(
                    palette_a.toolbar_bg != palette_b.toolbar_bg
                        || palette_a.accent != palette_b.accent,
                    "{} and {} are the same palette",
                    a.name,
                    b.name
                );
            }
        }
    }

    #[test]
    fn preinstalled_selected_matches_the_accent_adaptation() {
        // apply() re-derives toolbar_selected via adapt_accent unless
        // the file overrides it — a built-in whose literal differs from
        // the derivation would render differently via `--theme name`
        // (the direct palette) vs base = "name" (a file load). The
        // literals ARE the derivation, by construction. The factory
        // trio is included even though it is no longer listed — `auto`
        // resolves through them.
        let palettes: Vec<(&str, Theme)> = BUILT_INS
            .iter()
            .map(|b| (b.name, built_in(b.name).unwrap()))
            .chain([
                ("shotori-dark", Theme::dark()),
                ("shotori-light", Theme::light()),
                ("dark", Theme::dark()),
                ("light", Theme::light()),
                ("high_contrast", Theme::high_contrast()),
            ])
            .collect();
        for (name, mut theme) in palettes {
            let selected = theme.toolbar_selected;
            theme.adapt_accent();
            assert_eq!(theme.toolbar_selected, selected, "{name}");
        }
    }

    #[test]
    fn unknown_base_error_lists_the_choices() {
        let error = match built_in("nope") {
            Ok(_) => panic!("unknown base resolved"),
            Err(error) => error,
        };
        assert!(error.contains("shotori-dark"));
        assert!(error.contains("shotori-light"));
        assert!(error.contains("catppuccin-mocha"));
        assert!(error.contains("tokyo-night"));
        // the hidden legacy names still resolve but are not advertised
        assert!(!error.contains("auto"));
        assert!(!error.contains("high_contrast"));
    }
}
