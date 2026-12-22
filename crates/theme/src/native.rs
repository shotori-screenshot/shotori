//! AppKit supplies semantic colors on the main thread. Keep the resolved
//! values here so NSH components can read them on any rendering thread.
use super::{Theme, ThemeFile, WindowAppearance, alpha, load, set};
use std::sync::RwLock;

#[derive(Default)]
struct State {
    file: ThemeFile,
    system: Option<Theme>,
    active: bool,
}
static STATE: RwLock<Option<State>> = RwLock::new(None);

pub fn unnamed(file: &ThemeFile, half: Option<load::Half>) -> bool {
    match half {
        None => file.base.is_none(),
        Some(load::Half::Light) => file.light.is_none(),
        Some(load::Half::Dark) => file.dark.is_none(),
    }
}

pub fn active() -> bool {
    STATE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|s| s.active)
}

pub fn material() -> bool {
    STATE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|s| s.active && s.file.toolbar_bg.is_none() && s.file.toolbar_border.is_none())
}

pub fn preview() -> Theme {
    STATE
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|s| s.system)
        .unwrap_or_else(Theme::light)
}

fn resolve(state: &mut State, appearance: WindowAppearance) {
    let file = &state.file;
    let half = file
        .follow_system
        .then(|| load::Half::for_appearance(appearance));
    state.active = unnamed(file, half);
    if state.active
        && let Some(mut palette) = state.system
    {
        // install already reported invalid overrides on the portable palette.
        drop(load::apply(&mut palette, file));
        set(palette);
    }
}

pub(super) fn install(file: &ThemeFile, appearance: WindowAppearance) {
    let mut guard = STATE.write().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(State::default);
    state.file = file.clone();
    resolve(state, appearance);
}

pub fn refresh(appearance: WindowAppearance, [bg, fg, hint, accent, border]: [u32; 5]) {
    super::follow_system(appearance);
    let mut palette = match load::Half::for_appearance(appearance) {
        load::Half::Dark => Theme::dark(),
        load::Half::Light => Theme::light(),
    };
    palette.toolbar_bg = bg;
    palette.toolbar_text = fg;
    palette.toolbar_border = border;
    // Capsule hover replaces alpha, so give it an already composited fill.
    let mix = |shift: u32| (((bg >> shift) & 255) * 9 + ((fg >> shift) & 255)) / 10;
    palette.toolbar_hover = (mix(24) << 24) | (mix(16) << 16) | (mix(8) << 8) | 255;
    palette.hint_text = hint;
    palette.accent = accent;
    palette.pin_border = alpha(accent, 153);
    palette.btn_text = fg;
    palette.btn_hover_bg = alpha(fg, 24);
    palette.chip_bg = alpha(bg, 230);
    palette.adapt_accent();
    let mut guard = STATE.write().unwrap_or_else(|e| e.into_inner());
    let state = guard.get_or_insert_with(State::default);
    state.system = Some(palette);
    resolve(state, appearance);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{c, lock_global_for_test, reinstall};
    #[test]
    fn native_defaults_preserve_edits_and_named_halves() {
        let _guard = lock_global_for_test();
        let light = [0xfafafaff, 0x111111ff, 0x555555ff, 0x007affff, 0x00000024];
        let mut file = ThemeFile::default();
        crate::install(&file, WindowAppearance::Light);
        refresh(WindowAppearance::Light, light);
        assert!(active());
        assert_eq!(c().accent, light[3]);
        assert_eq!(preview().toolbar_text, light[1]);
        file.accent = Some("#123456".into());
        file.dim_opacity = Some(0.32);
        reinstall(&file);
        assert_eq!(c().pin_border, 0x12345699);
        assert_eq!(c().dim_opacity, 0.32);
        assert!(material());
        file.toolbar_bg = Some("#abcdef".into());
        reinstall(&file);
        assert!(!material());
        assert_eq!(c().toolbar_bg, 0xabcdefff);
        file.toolbar_bg = None;
        file.base = Some("shotori-dark".into());
        reinstall(&file);
        assert!(!active());
        assert_eq!(c().toolbar_bg, Theme::dark().toolbar_bg);
        file.follow_system = true;
        file.dark = Some("nord".into());
        reinstall(&file);
        assert!(active());
        refresh(
            WindowAppearance::Dark,
            [0x222222ff, 0xffffffff, 0xaaaaaaff, 0xff0000ff, 0xffffff24],
        );
        assert!(!active());
        assert_eq!(c().toolbar_bg, Theme::nord().toolbar_bg);
        refresh(WindowAppearance::Light, light);
        assert_eq!(c().toolbar_bg, light[0]);
        *STATE.write().unwrap() = None;
        crate::install(&ThemeFile::default(), WindowAppearance::Light);
    }
}
