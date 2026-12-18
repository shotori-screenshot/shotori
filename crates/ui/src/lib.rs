//! Shared GPUI controls, canvas visuals and asset loading.
use i18n::_rust_i18n_try_translate;
pub mod color_picker;
pub mod e2e;
pub mod hud;
pub mod image_util;
pub mod labels;
pub mod palette;
pub mod text_editor;
pub mod text_input;
pub mod toolbar;

use gpui_kit::{App, WindowAppearance};
pub use theme;
/// Install the follow-pair half `appearance` shows (a fixed palette
/// ignores it) and align the component design system (the settings
/// shell — sidebar, dropdowns, popovers, scrollbars, everything reading
/// `cx.theme()`) with the ACTIVE shotori palette. The palette's
/// inherent appearance picks the mode: this is purely a palette→chrome
/// mapping (a light base like catppuccin-latte gets light chrome
/// regardless of the system setting). Called by every window when it
/// opens and on appearance flips (the overlay's inline swatch editor's
/// popover needs it too), and after every Appearance edit.
pub fn sync_theme_for(appearance: WindowAppearance, cx: &mut App) {
    theme::follow_system(appearance);
    sync_shell_palette(cx);
}

/// Preview the active palette throughout the editor with opaque surfaces.
pub fn sync_shell_palette(cx: &mut App) {
    palette::apply(cx, &theme::c());
}
