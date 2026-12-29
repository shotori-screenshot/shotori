//! NSH already observes the XDG Settings portal and Windows app theme.
//! Let the host resolve the system scheme. Forcing our provisional palette
//! onto the window would hide later desktop changes from dark().
use nsh_core::{
    element::{AdaptiveColor, dark},
    platform::Appearance,
    prelude::rgba,
};
use ui::theme::{self, Theme, WindowAppearance};

pub(super) fn scheme() -> Appearance {
    resolve_scheme(theme::uses_native() || theme::follows_system(), theme::c())
}

fn resolve_scheme(system: bool, fallback: Theme) -> Appearance {
    if system {
        Appearance::System
    } else if fallback.is_dark() {
        Appearance::Dark
    } else {
        Appearance::Light
    }
}

/// Only call within a mounted NSH view. Reactive readers track this
/// environment value even if a sibling already installed the new half.
pub(super) fn current() -> Theme {
    if theme::follows_system() {
        let host = if dark() {
            WindowAppearance::Dark
        } else {
            WindowAppearance::Light
        };
        if host != theme::current_appearance() {
            #[cfg(not(target_os = "macos"))]
            theme::follow_system(host);
            #[cfg(target_os = "macos")]
            crate::macos::refresh_appearance();
        }
    }
    theme::c()
}

/// Let NSH update static styles without replacing stateful controls, image
/// decoders, or the owner of a pointer grab.
pub(super) fn ink(role: impl Fn(Theme) -> u32) -> AdaptiveColor {
    // An unnamed AppKit half uses semantic colors, not the portable
    // default of the same brightness.
    let pair = if theme::uses_native() {
        None
    } else {
        theme::installed_pair()
    };
    adaptive(pair, theme::c(), role)
}

fn adaptive(
    pair: Option<(Theme, Theme)>,
    fallback: Theme,
    role: impl Fn(Theme) -> u32,
) -> AdaptiveColor {
    let (light, dark) = pair.unwrap_or((fallback, fallback));
    AdaptiveColor::new(rgba(role(light)), rgba(role(dark)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provisional_palette_must_not_override_the_desktop() {
        for fallback in [Theme::light(), Theme::dark()] {
            assert_eq!(resolve_scheme(true, fallback), Appearance::System);
            let pair = (Theme::light(), Theme::dark());
            let ink = adaptive(Some(pair), fallback, |t| t.pin_border);
            assert_ne!(ink.light, ink.dark);
            assert_eq!(ink.light, rgba(pair.0.pin_border).into());
            assert_eq!(ink.dark, rgba(pair.1.pin_border).into());
        }
    }

    #[test]
    fn fixed_palettes_ignore_both_host_variants() {
        for (palette, scheme) in [
            (Theme::light(), Appearance::Light),
            (Theme::dark(), Appearance::Dark),
        ] {
            assert_eq!(resolve_scheme(false, palette), scheme);
            let ink = adaptive(None, palette, |t| t.toolbar_bg);
            assert_eq!(ink.light, ink.dark);
            assert_eq!(ink.light, rgba(palette.toolbar_bg).into());
        }
    }
}
