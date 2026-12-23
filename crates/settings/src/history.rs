//! `[history]` settings: opt-in local cache for copied screenshots (issue #100).

use std::path::Path;

use serde::Deserialize;

pub const HISTORY_MAX_ENTRIES_MIN: u16 = 1;
pub const HISTORY_MAX_ENTRIES_MAX: u16 = 200;
pub const DEFAULT_HISTORY_MAX_ENTRIES: u16 = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistorySettings {
    /// Cache final cropped images after successful interactive copies. Off by default.
    pub enabled: bool,
    /// Maximum persisted entries in `$XDG_DATA_HOME/shotori/screenshot-history` (`1..=200`).
    pub max_entries: u16,
}

impl Default for HistorySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            max_entries: DEFAULT_HISTORY_MAX_ENTRIES,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct HistoryFile {
    enabled: Option<bool>,
    max_entries: Option<i64>,
}

impl HistoryFile {
    pub(super) fn resolve(self, path: &Path, errors: &mut Vec<String>) -> HistorySettings {
        let defaults = HistorySettings::default();
        let min = i64::from(HISTORY_MAX_ENTRIES_MIN);
        let max = i64::from(HISTORY_MAX_ENTRIES_MAX);
        let max_entries = match self.max_entries {
            None => defaults.max_entries,
            Some(v) if (min..=max).contains(&v) => v as u16,
            Some(v) => {
                errors.push(format!(
                    "{}: history.max_entries = {v} must be in {min}..={max} (using {})",
                    path.display(),
                    defaults.max_entries
                ));
                defaults.max_entries
            }
        };
        HistorySettings {
            enabled: self.enabled.unwrap_or(defaults.enabled),
            max_entries,
        }
    }
}

impl HistorySettings {
    pub(super) fn write_toml(
        &self,
        root: &mut toml::map::Map<String, toml::Value>,
        path: &Path,
    ) -> Result<(), String> {
        let section = root
            .entry("history")
            .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
        let Some(history) = section.as_table_mut() else {
            return Err(format!(
                "{}: [history] is not a table — refusing to overwrite",
                path.display()
            ));
        };
        history.insert("enabled".into(), toml::Value::from(self.enabled));
        history.insert(
            "max_entries".into(),
            toml::Value::from(i64::from(self.max_entries)),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    #[test]
    fn defaults_are_opt_in_and_bounded() {
        let settings = Settings::default();
        assert!(!settings.history().enabled);
        assert_eq!(settings.history().max_entries, DEFAULT_HISTORY_MAX_ENTRIES);
    }

    #[test]
    fn load_save_and_unknown_key_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(
            &path,
            "[history]\nenabled = true\nmax_entries = 120\nfuture_flag = \"keep\"\n",
        )
        .unwrap();

        let (mut loaded, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "{errors:?}");
        assert!(loaded.history().enabled);
        assert_eq!(loaded.history().max_entries, 120);

        loaded.history_mut().max_entries = 75;
        loaded.save(&path).unwrap();

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("future_flag = \"keep\""));
        let (reloaded, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "{errors:?}");
        assert!(reloaded.history().enabled);
        assert_eq!(reloaded.history().max_entries, 75);
    }

    #[test]
    fn invalid_max_entries_degrades_with_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "[history]\nenabled = true\nmax_entries = 0\n").unwrap();

        let (loaded, errors) = Settings::load(Some(&path));
        assert!(loaded.history().enabled);
        assert_eq!(loaded.history().max_entries, DEFAULT_HISTORY_MAX_ENTRIES);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("history.max_entries"));
    }
}
