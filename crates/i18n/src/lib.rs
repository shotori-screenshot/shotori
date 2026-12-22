//! # i18n: user-facing strings (`locales/ui.yml`, en + zh-CN)
//!
//! Shotori uses rust-i18n:
//! our table and the component library's table are separate, but the
//! active locale is process-global — one `set_locale` switches both.
//! The macro call below embeds `locales/` at compile time, so the
//! single-file deploy is unchanged.
//!
//! Lifecycle mirrors the theme/settings pickers: each process entry
//! resolves the language once at startup via [`set`].
//! The overlay is run-and-exit, so there is no live switch there; the
//! settings window may flip the locale live later (re-render is
//! enough — `t!` reads the global on every call).

// Embed one table. The translation proc macro resolves the lookup function
// in the calling crate, so each UI crate imports _rust_i18n_try_translate
// from here. This keeps the locale and translations shared across windows.
// Cargo does not track files read inside proc-macro expansion, so a
// locales/ui.yml edit alone would NOT rebuild — cargo run would
// silently embed the stale table (the "still shows {{}}" trap). The
// include below puts the file on cargo's dependency graph.
const _LOCALES_UI_YML: &str = include_str!("../../../locales/ui.yml");

rust_i18n::i18n!("../../locales", fallback = "en");

// The usual t! wrapper also expects a private macro in each consumer.
// Use the same non-minified translation expansion with our shared lookup.
pub use rust_i18n::_tr as t;

/// The UI language (settings.toml top-level `language` key). `Auto`
/// follows the system locale; the rest name a `locales/ui.yml` column.
/// Unknown values degrade to Auto with a load warning (same contract
/// as every other key).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Language {
    Auto,
    English,
    ChineseSimplified,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::Auto, Self::English, Self::ChineseSimplified];

    /// Stable id for the settings file (= the rust-i18n locale name,
    /// except Auto which defers to the system).
    pub const fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::English => "en",
            Self::ChineseSimplified => "zh-CN",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|l| l.id() == id)
    }
}

/// Search all shipped languages without switching the process locale.
pub fn search_matches(keys: &[&str], query: &str) -> bool {
    rust_i18n::available_locales!().iter().any(|locale| {
        keys.iter().any(|key| {
            crate::t!(*key, locale = locale.as_ref())
                .to_lowercase()
                .contains(query)
        })
    })
}

/// Map a language choice to a rust-i18n locale and install it.
fn apply(language: Language) {
    let locale = match language {
        Language::Auto => detect(),
        Language::English => "en",
        Language::ChineseSimplified => "zh-CN",
    };
    rust_i18n::set_locale(locale);
}

/// Install a language choice at runtime (the settings window's live
/// language switch). Callers refresh their windows afterwards — `t!`
/// resolves on every call, so a re-render picks the new locale up.
pub fn set(language: Language) {
    apply(language);
}

/// The system locale mapped onto a language we ship: any Chinese
/// variant (zh-CN, zh-TW, zh_HK, …) reads the simplified column for
/// now — the table carries one Chinese column; everything else falls
/// back to English. Splitting traditional Chinese out later is an
/// extra column, nothing structural.
fn detect() -> &'static str {
    if sys_locale::get_locale().is_some_and(|l| l.to_ascii_lowercase().starts_with("zh")) {
        "zh-CN"
    } else {
        "en"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `set_locale` is process-global and cargo runs tests in parallel —
    /// serialize the two locale-mutating tests against each other (and
    /// against any future one).
    static LOCALE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn embedded_keys_translate_and_missing_ones_degrade_to_the_key() {
        let _guard = LOCALE_LOCK.lock().unwrap();
        rust_i18n::set_locale("en");
        // The table must actually be embedded: a present key resolves,
        // an absent one returns itself (rust-i18n's fallback signal).
        assert_eq!(t!("notify.view_image").to_string(), "View image");
        // The notify child resolves this label at click time; a missing
        // key would surface as the raw key on the button.
        assert_eq!(t!("notify.open_text").to_string(), "Open text");
        // YAML 1.1 parsers read a bare `off:` as the boolean false —
        // rust-i18n must keep it a string key or this lookup degrades
        // to the raw key on the OCR page.
        assert!(
            t!("settings.ocr_page.custom.off")
                .to_string()
                .starts_with("Off —")
        );
        assert_eq!(t!("no.such.key").to_string(), "no.such.key");
    }

    #[test]
    fn configuration_and_shortcut_diagnostics_render_in_both_languages() {
        for (locale, capture, invalid, confirm) in [
            ("en", "Couldn’t capture screen", "Invalid", "again"),
            ("zh-CN", "截图失败", "无效", "再次"),
        ] {
            assert_eq!(t!("notify.capture_failed.title", locale = locale), capture);
            for key in [
                "settings.general.launch_at_login.body",
                "settings.general.launch_at_login.approval",
            ] {
                assert_ne!(t!(key, locale = locale), key);
            }
            let display = t!(
                "settings.advanced.diag.display",
                locale = locale,
                protocol = "Wayland"
            );
            assert!(
                display.starts_with("Wayland ") && !display.contains("%{"),
                "{display}"
            );
            let color = t!(
                "settings.config.invalid_color",
                locale = locale,
                field = "accent",
                value = "bad"
            );
            assert!(
                color.contains(invalid) && color.contains("accent") && color.contains("bad"),
                "{color}"
            );
            let warning = t!(
                "settings.keys_page.canvas_override",
                locale = locale,
                keys = "Ctrl+D"
            );
            assert!(
                warning.contains(confirm) && warning.contains("Ctrl+D"),
                "{warning}"
            );
        }
        for query in ["快捷键", "keybindings"] {
            assert!(super::search_matches(
                &["settings.search_terms.shortcut_group"],
                query
            ));
        }
    }

    #[test]
    fn interpolation_placeholders_substitute() {
        // rust-i18n 4 substitutes `%{var}` — a `{{var}}` literal in the
        // table renders raw (the "保存至 {{path}}" footer bug). Guard
        // the syntax: substituted in, no placeholder left behind.
        let _guard = LOCALE_LOCK.lock().unwrap();
        rust_i18n::set_locale("en");
        let line = t!("ocr.setup.both", model = "PP-OCRv5").to_string();
        assert!(line.contains("PP-OCRv5"), "{line}");
        assert!(!line.contains('{'), "{line}");
    }
}
