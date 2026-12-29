//! Shotori application entry points. The binary assembles the native desktop,
//! editor and standalone windows. CLI commands and benchmarks share the
//! same capture, image and export paths as the editor.
//!
//! See docs/agents/architecture.md for the workspace dependency graph.

use i18n::_rust_i18n_try_translate;
pub mod bench;
pub mod commands;
#[cfg(feature = "perf")]
pub mod perf;

#[cfg(test)]
mod language_tests {
    use i18n::{set, t};
    #[test]
    fn child_entry_honors_the_settings_file_language() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("settings.toml"), "language = \"zh-CN\"\n").unwrap();
        set(
            model::settings::Settings::load(Some(&dir.path().join("settings.toml")))
                .0
                .language(),
        );
        let locale = rust_i18n::locale().to_string();
        let view = t!("notify.view_image").to_string();
        // restore before any assert can bail out and leak the override
        // into other tests
        rust_i18n::set_locale("en");
        assert_eq!(locale, "zh-CN");
        assert_eq!(view, "查看图片");
    }
}

#[cfg(test)]
mod key_audit {
    //! The table is resolved at runtime, so a typo'd key compiles fine
    //! and only surfaces as raw key text in the UI (the
    //! `notify.scroll.cross_screen` bug). These tests pin the yml and
    //! the source together, in both directions.

    use std::collections::BTreeSet;
    use std::path::{Path, PathBuf};

    /// Keys built with `format!` never appear as a `t!("…")` literal.
    /// Everything under these prefixes is exempt from the dead-key
    /// direction (they are still covered in the other direction: the
    /// literal fragments like `ocr.model.{}.label` must exist, which
    /// `every_t_literal_exists_in_yml` checks via the concrete ids
    /// used in tests).
    const DYNAMIC_PREFIXES: &[&str] = &["ocr.model."];

    /// Locale keys = every yml node whose children are the language
    /// columns. The file uses strict 2-space indentation with no
    /// block scalars, so an indentation walk is exact.
    fn yml_keys() -> BTreeSet<String> {
        let text = std::fs::read_to_string(yml_path()).unwrap();
        let mut keys = BTreeSet::new();
        // (indent, segment) path down to the current line
        let mut stack: Vec<(usize, String)> = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let Some((name, _value)) = trimmed.split_once(':') else {
                continue;
            };
            let indent = line.len() - trimmed.len();
            let name = name.trim();
            assert!(
                !matches!(
                    name.to_ascii_lowercase().as_str(),
                    "yes" | "no" | "on" | "off" | "true" | "false"
                ),
                "quote YAML boolean key {name}"
            );
            let name = name.trim_matches(['"', '\'']);
            while stack.last().is_some_and(|(d, _)| *d >= indent) {
                stack.pop();
            }
            // A language column closes its parent as a complete key.
            if i18n::Language::from_id(name).is_some_and(|l| l != i18n::Language::Auto) {
                if !stack.is_empty() {
                    keys.insert(
                        stack
                            .iter()
                            .map(|(_, s)| s.as_str())
                            .collect::<Vec<_>>()
                            .join("."),
                    );
                }
                continue;
            }
            stack.push((indent, name.to_string()));
        }
        keys
    }

    fn placeholders(value: &str) -> BTreeSet<&str> {
        value
            .split("%{")
            .skip(1)
            .map(|part| {
                part.split_once('}')
                    .unwrap_or_else(|| panic!("unclosed placeholder in {value}"))
                    .0
            })
            .collect()
    }

    #[test]
    fn localized_columns_preserve_placeholders() {
        let text = std::fs::read_to_string(yml_path()).unwrap();
        let expected: BTreeSet<_> = i18n::Language::ALL
            .into_iter()
            .filter(|language| *language != i18n::Language::Auto)
            .map(i18n::Language::id)
            .collect();
        let mut columns = std::collections::BTreeMap::<&str, &str>::new();
        for line in text.lines().chain(["end:"]) {
            let Some((name, value)) = line.trim_start().split_once(':') else {
                continue;
            };
            if value.trim().is_empty() {
                if !columns.is_empty() {
                    assert_eq!(
                        columns.keys().copied().collect::<BTreeSet<_>>(),
                        expected,
                        "{columns:?}"
                    );
                    for (locale, translation) in &columns {
                        assert_eq!(
                            placeholders(translation),
                            placeholders(columns["en"]),
                            "{locale}: {translation}"
                        );
                    }
                    columns.clear();
                }
            } else if expected.contains(name) {
                assert!(
                    columns.insert(name, value.trim()).is_none(),
                    "duplicate {line}"
                );
            }
        }
    }

    fn yml_path() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales/ui.yml")
    }

    /// Source-referenced keys, two sets:
    /// - `t_literals`: keys passed literally to `t!` (asserted to exist);
    /// - `dotted`: every dotted lowercase string literal anywhere
    ///   (covers keys built through `match`/tuple tables — the sidebar
    ///   section keys, the theme color labels).
    type References = (BTreeSet<String>, BTreeSet<String>);

    fn referenced() -> &'static References {
        static KEYS: std::sync::OnceLock<References> = std::sync::OnceLock::new();
        KEYS.get_or_init(|| {
            let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
            collect_rs(&src).unwrap_or_else(|err| panic!("locale source audit: {err:#}"))
        })
    }

    // Parse token trees, including the contents of other macros. A byte
    // prefix would confuse format! with t! and scan comments as code.
    fn scan(tokens: proc_macro2::TokenStream, keys: &mut References) {
        use proc_macro2::TokenTree;
        fn key(token: TokenTree) -> Option<String> {
            let TokenTree::Literal(literal) = token else {
                return None;
            };
            let raw = literal.to_string();
            if !raw.starts_with(['"', 'r']) {
                return None;
            }
            let value = syn::parse_str::<syn::LitStr>(&raw).ok()?.value();
            looks_like_key(&value).then_some(value)
        }
        let mut was_t = false;
        let mut macro_call = false;
        for token in tokens {
            let is_t = matches!(&token,TokenTree::Ident(name) if name=="t");
            let is_bang = matches!(&token,TokenTree::Punct(p) if p.as_char()=='!');
            match token {
                TokenTree::Group(group) => {
                    if macro_call
                        && let Some(literal) = group.stream().into_iter().next().and_then(key)
                    {
                        keys.0.insert(literal);
                    }
                    scan(group.stream(), keys);
                }
                TokenTree::Literal(_) => {
                    if let Some(literal) = key(token) {
                        keys.1.insert(literal);
                    }
                }
                _ => {}
            }
            macro_call = was_t && is_bang;
            was_t = is_t;
        }
    }

    /// Locale keys are lowercase dotted paths; anything else (format
    /// strings, hex colors, `{}` placeholders) is not a key candidate.
    fn looks_like_key(literal: &str) -> bool {
        !literal.is_empty()
            && literal.contains('.')
            && literal
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.')
    }

    fn collect_rs(root: &Path) -> anyhow::Result<References> {
        use anyhow::Context;
        let mut dirs = vec![root.to_path_buf()];
        let mut keys = References::default();
        while let Some(dir) = dirs.pop() {
            let entries = std::fs::read_dir(&dir).with_context(|| dir.display().to_string())?;
            for entry in entries {
                let entry = entry.with_context(|| dir.display().to_string())?;
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path)
                        .with_context(|| path.display().to_string())?;
                    let tokens = text
                        .parse()
                        .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
                    scan(tokens, &mut keys);
                }
            }
        }
        Ok(keys)
    }

    #[test]
    fn audit_distinguishes_macros_and_fails_on_unreadable_sources() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fixture.rs");
        std::fs::write(
            &file,
            r##"
            // t!("comment.key")
            format!("format.key");
            nested!(i18n::t! (r#"real.key"#));
            t!["other\u{2e}key"];
        "##,
        )
        .unwrap();
        let (calls, dotted) = collect_rs(dir.path()).unwrap();
        assert_eq!(
            calls,
            BTreeSet::from(["real.key".into(), "other.key".into()])
        );
        assert!(dotted.contains("format.key"));
        assert!(!dotted.contains("comment.key"));
        std::fs::write(&file, [0xff]).unwrap();
        assert!(
            collect_rs(dir.path())
                .unwrap_err()
                .to_string()
                .contains("fixture.rs")
        );
        assert!(collect_rs(&dir.path().join("missing")).is_err());
    }

    /// The fallback-degradation test above passes a deliberately
    /// absent key; exempt it from the exists check.
    const INTENTIONAL_MISSES: &[&str] = &["no.such.key"];

    #[test]
    fn every_t_literal_exists_in_yml() {
        let keys = yml_keys();
        let (t_literals, _) = referenced();
        let missing: Vec<&String> = t_literals
            .iter()
            .filter(|k| !keys.contains(*k) && !INTENTIONAL_MISSES.contains(&k.as_str()))
            .collect();
        assert!(
            missing.is_empty(),
            "t! keys with no yml entry (rust-i18n would print the raw key in the UI): {missing:?}"
        );
    }

    #[test]
    fn every_yml_key_is_referenced_somewhere() {
        let (_, dotted) = referenced();
        let dead: Vec<String> = yml_keys()
            .into_iter()
            .filter(|k| {
                !dotted.contains(k) && !DYNAMIC_PREFIXES.iter().any(|prefix| k.starts_with(prefix))
            })
            .collect();
        assert!(
            dead.is_empty(),
            "locale keys no source code references (delete them or fix the reference): {dead:?}"
        );
    }

    #[test]
    fn dynamic_model_keys_exist_for_every_offered_model() {
        // The whitelisted `ocr.model.*` family, expanded against the
        // real model list: each id must have all three columns.
        let keys = yml_keys();
        let expected_suffixes = [".label", ".langs", ".tier"];
        for model in model::settings::OcrModel::ALL {
            for suffix in expected_suffixes {
                let key = format!("ocr.model.{}{suffix}", model.id());
                assert!(keys.contains(&key), "missing locale key: {key}");
            }
        }
    }
}
