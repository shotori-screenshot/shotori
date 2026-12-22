//! # i18n: user-facing strings (`locales/ui.yml`)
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
    ChineseTraditional,
    Japanese,
    Korean,
    Spanish,
    French,
    German,
    Portuguese,
    Russian,
}

impl Language {
    pub const ALL: [Self; 11] = [
        Self::Auto,
        Self::English,
        Self::ChineseSimplified,
        Self::ChineseTraditional,
        Self::Japanese,
        Self::Korean,
        Self::Spanish,
        Self::French,
        Self::German,
        Self::Portuguese,
        Self::Russian,
    ];

    /// Stable id for the settings file (= the rust-i18n locale name,
    /// except Auto which defers to the system).
    pub const fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::English => "en",
            Self::ChineseSimplified => "zh-CN",
            Self::ChineseTraditional => "zh-TW",
            Self::Japanese => "ja",
            Self::Korean => "ko",
            Self::Spanish => "es",
            Self::French => "fr",
            Self::German => "de",
            Self::Portuguese => "pt",
            Self::Russian => "ru",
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
        Language::Auto => system_language(&sys_locale::get_locale().unwrap_or_default()).id(),
        explicit => explicit.id(),
    };
    rust_i18n::set_locale(locale);
}

/// Install a language choice at runtime (the settings window's live
/// language switch). Callers refresh their windows afterwards — `t!`
/// resolves on every call, so a re-render picks the new locale up.
pub fn set(language: Language) {
    apply(language);
}

/// Accept POSIX and BCP 47 locale names. An explicit Chinese script
/// takes precedence over the region, including on mixed-script systems.
fn system_language(locale: &str) -> Language {
    let locale = locale
        .split(['.', '@'])
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let mut parts = locale.split(['-', '_']);
    let primary = parts.next().unwrap_or_default();
    if primary == "zh" {
        let mut traditional = false;
        for part in parts {
            match part {
                "hans" => return Language::ChineseSimplified,
                "hant" => return Language::ChineseTraditional,
                "tw" | "hk" | "mo" => traditional = true,
                _ => {}
            }
        }
        return if traditional {
            Language::ChineseTraditional
        } else {
            Language::ChineseSimplified
        };
    }
    Language::from_id(primary)
        .filter(|l| *l != Language::Auto)
        .unwrap_or(Language::English)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_locales_respect_script_region_and_fallback() {
        for (locale, expected) in [
            ("zh_HK.UTF-8", "zh-TW"),
            ("zh-Hant-CN", "zh-TW"),
            ("zh-Hans-TW", "zh-CN"),
            ("zh", "zh-CN"),
            ("zh-MO", "zh-TW"),
            ("pt_BR.UTF-8", "pt"),
            ("es-419", "es"),
            ("FR_ca", "fr"),
            ("zhxxx", "en"),
            ("auto", "en"),
            ("", "en"),
            ("C", "en"),
        ] {
            assert_eq!(system_language(locale).id(), expected, "{locale}");
        }
    }

    #[test]
    fn every_language_has_localized_settings_and_notification_actions() {
        for language in Language::ALL {
            if matches!(language, Language::Auto | Language::English) {
                continue;
            }
            for key in [
                "settings.general.language.system",
                "notify.view_image",
                "notify.open_text",
            ] {
                let text = t!(key, locale = language.id());
                assert_ne!(text, key);
                assert_ne!(text, t!(key, locale = "en"), "{language:?}: {key}");
            }
        }
        assert!(search_matches(
            &["settings.general.language.system"],
            "systemsprache"
        ));
    }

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
