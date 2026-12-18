//! Shared headless appearance and settings overrides.
use gpui_kit::*;
use std::sync::LazyLock;

pub static APPEARANCE: LazyLock<Option<WindowAppearance>> =
    LazyLock::new(
        || match std::env::var("SHOTORI_DEBUG_APPEARANCE").as_deref() {
            Ok("dark") => Some(WindowAppearance::Dark),
            Ok("light") => Some(WindowAppearance::Light),
            _ => None,
        },
    );
pub fn window_appearance(window: &Window) -> WindowAppearance {
    (*APPEARANCE).unwrap_or_else(|| window.appearance())
}

pub struct SettingsScene {
    pub page: Option<String>,
    pub color: Option<(String, bool)>,
    pub custom_colors: bool,
    pub recording: Option<String>,
    pub query: String,
    pub font: Option<f32>,
}

pub static SETTINGS: LazyLock<SettingsScene> = LazyLock::new(|| {
    let color = std::env::var("SHOTORI_DEBUG_SETTINGS_COLOR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(|value| {
            let (key, tab) = value.split_once(':').unwrap_or((&value, "palette"));
            (key.to_owned(), tab == "hsla")
        });
    SettingsScene {
        page: std::env::var("SHOTORI_DEBUG_SETTINGS_PAGE").ok(),
        custom_colors: color.is_some()
            || std::env::var("SHOTORI_DEBUG_SETTINGS_CUSTOM_COLORS").as_deref() == Ok("1"),
        color,
        recording: std::env::var("SHOTORI_DEBUG_SETTINGS_RECORDING")
            .ok()
            .filter(|id| actions::CONFIGURABLE_KEYS.iter().any(|(key, _)| key == id)),
        query: std::env::var("SHOTORI_DEBUG_SETTINGS_QUERY").unwrap_or_default(),
        font: std::env::var("SHOTORI_DEBUG_SETTINGS_FONT")
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite() && (12.0..=24.0).contains(value)),
    }
});

/// Inspect the lower part of a settings page on a seat without input.
pub fn debug_settings_scroll(scroll: &ScrollHandle) {
    if let Some(offset) = std::env::var("SHOTORI_DEBUG_SETTINGS_SCROLL")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|v| v.is_finite())
    {
        scroll.set_offset(point(px(0.), px(-offset.max(0.))));
    }
}
