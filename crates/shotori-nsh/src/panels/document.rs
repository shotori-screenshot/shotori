//! Preferences operate on the original snapshot until the complete edit
//! passes the same validation as startup, including adjacent action files.
use super::*;

#[derive(Debug)]
pub(super) struct UserMessage(pub(super) String);

impl std::fmt::Display for UserMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for UserMessage {}

pub(super) fn feedback(err: &anyhow::Error, fallback: &str) -> String {
    eprintln!("shotori: preferences: {err:#}");
    err.downcast_ref::<UserMessage>()
        .map_or_else(|| i18n::t!(fallback).into_owned(), ToString::to_string)
}

fn problem(report: &settings::SettingsReport) -> Option<&'static str> {
    if !report.shortcuts.errors.is_empty() {
        Some("native_shell.invalid_shortcuts")
    } else if !report.errors.is_empty() {
        Some("native_shell.invalid_settings")
    } else {
        None
    }
}

// Keep rejected input visible for correction. Loading defaults over it would
// silently accept unrelated changes the next time the user clicks a switch.
fn restore_input(expanded: &mut toml::Table, input: toml::Table) {
    for (key, value) in input {
        if let Some(table) = expanded.get_mut(&key).and_then(toml::Value::as_table_mut)
            && let toml::Value::Table(original) = &value
        {
            restore_input(table, original.clone());
        } else {
            expanded.insert(key, value);
        }
    }
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::config_text(path) {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

fn stale() -> UserMessage {
    UserMessage(i18n::t!("native_shell.changed").into_owned())
}

// A palette edit can originate in a long-lived pin process. It is safe to
// replay individual slots, but arbitrary configuration edits require reload.
fn merge_swatches(
    path: &Path,
    before: Option<&str>,
    latest: &str,
    mut draft: toml::Table,
) -> Result<toml::Table> {
    let expanded = |raw: &str| -> Result<toml::Table> {
        let report = Settings::parse_document(path, raw).map_err(anyhow::Error::msg)?;
        ensure!(report.is_valid(), stale());
        report
            .settings
            .expanded_table(path, raw)
            .map_err(anyhow::Error::msg)
    };
    fn take_colors(table: &mut toml::Table) -> Result<Vec<toml::Value>> {
        let Some(toml::Value::Array(values)) = table
            .get_mut("toolbar")
            .and_then(toml::Value::as_table_mut)
            .and_then(|t| t.remove("colors"))
        else {
            return Err(stale().into());
        };
        ensure!(values.len() == settings::PALETTE, stale());
        Ok(values)
    }
    let mut base = expanded(before.unwrap_or_default())?;
    let mut current = expanded(latest)?;
    let previous = take_colors(&mut base)?;
    let saved = take_colors(&mut current)?;
    let mut colors = take_colors(&mut draft)?;
    ensure!(
        (current == base && saved != previous) || (draft == base && colors != previous),
        stale()
    );
    for ((value, old), new) in colors.iter_mut().zip(previous).zip(saved) {
        if *value == old {
            *value = new;
        } else {
            ensure!(new == old || *value == new, stale());
        }
    }
    if draft == base {
        draft = current;
    }
    draft
        .get_mut("toolbar")
        .and_then(toml::Value::as_table_mut)
        .context("missing toolbar")?
        .insert("colors".into(), toml::Value::Array(colors));
    Ok(draft)
}

#[derive(Clone)]
pub(super) struct Document {
    pub(super) problem: Option<&'static str>,
    pub(super) path: PathBuf,
    pub(super) before: Option<String>,
    pub(super) sections: Vec<String>,
    pub(super) theme_path: PathBuf,
    pub(super) theme_before: Option<String>,
    pub(super) palette: String,
}

impl Document {
    pub(super) fn set_value(&mut self, index: usize, key: &str, value: toml::Value) -> Result<()> {
        let mut table = toml::from_str::<toml::Table>(&self.sections[index])?;
        let slot = match key.split_once('.') {
            Some((group, name)) => table.get_mut(group).and_then(|t| t.get_mut(name)),
            None => table.get_mut(key),
        }
        .context("missing setting")?;
        ensure!(slot.type_str() == value.type_str(), "setting type mismatch");
        *slot = value;
        self.sections[index] = toml::to_string_pretty(&table)?;
        Ok(())
    }

    pub(super) fn load() -> Result<Self> {
        let path = settings::config_path().context("settings directory unavailable")?;
        let theme_path = load::config_path().context("theme directory unavailable")?;
        Self::open(path, theme_path)
    }

    fn sections(table: toml::Table) -> Result<Vec<String>> {
        let mut parts = vec![toml::Table::new(); SECTION_COUNT];
        for (k, v) in table {
            parts[page(&k)].insert(k, v);
        }
        Ok(parts
            .iter()
            .map(toml::to_string_pretty)
            .collect::<Result<Vec<_>, _>>()?)
    }
    pub(super) fn open(path: PathBuf, theme_path: PathBuf) -> Result<Self> {
        let before = read(&path)?;
        let theme_before = read(&theme_path)?;
        let raw = before.as_deref().unwrap_or_default();
        let report = Settings::parse_document(&path, raw).map_err(anyhow::Error::msg)?;
        let mut table = report
            .settings
            .expanded_table(&path, raw)
            .map_err(anyhow::Error::msg)?;
        let problem = problem(&report);
        if problem.is_some() {
            eprintln!(
                "shotori: settings: {:?} {:?}",
                report.errors, report.shortcuts.errors
            );
            restore_input(&mut table, toml::from_str(raw)?);
        }
        let sections = Self::sections(table)?;
        let palette = theme_before
            .clone()
            .unwrap_or_else(|| DEFAULT_PALETTE.into());
        Ok(Self {
            problem,
            path,
            before,
            sections,
            theme_path,
            theme_before,
            palette,
        })
    }

    pub(super) fn reset(&mut self) -> Result<()> {
        self.sections = Self::sections(
            Settings::default()
                .expanded_table(&self.path, self.before.as_deref().unwrap_or_default())
                .map_err(anyhow::Error::msg)?,
        )?;
        self.palette = DEFAULT_PALETTE.to_owned();
        Ok(())
    }

    pub(super) fn settings(&self) -> Result<Settings> {
        let raw = toml::to_string(&self.table()?)?;
        Ok(Settings::parse_document(&self.path, &raw)
            .map_err(anyhow::Error::msg)?
            .settings)
    }

    pub(super) fn modify(&mut self, edit: impl FnOnce(&mut Settings) -> Result<()>) -> Result<()> {
        self.modify_page(None, edit)
    }

    pub(super) fn modify_page(
        &mut self,
        reset: Option<usize>,
        edit: impl FnOnce(&mut Settings) -> Result<()>,
    ) -> Result<()> {
        let raw = toml::to_string(&self.table()?)?;
        let mut cfg = Settings::parse_document(&self.path, &raw)
            .map_err(anyhow::Error::msg)?
            .settings;
        let expanded = |cfg: &Settings| {
            Self::sections(
                cfg.expanded_table(&self.path, &raw)
                    .map_err(anyhow::Error::msg)?,
            )
        };
        let previous = expanded(&cfg)?;
        edit(&mut cfg)?;
        let mut next = expanded(&cfg)?;
        // A setter on another page must not replace invalid input with the
        // runtime fallback. Only a deliberate page reset can do that.
        for (i, part) in next.iter_mut().enumerate() {
            if Some(i) != reset && *part == previous[i] {
                part.clone_from(&self.sections[i]);
            }
        }
        self.sections = next;
        Ok(())
    }

    pub(super) fn table(&self) -> Result<toml::Table> {
        let mut all = toml::Table::new();
        for values in &self.sections {
            let section: toml::Table = toml::from_str(values)?;
            for (k, v) in section {
                ensure!(all.insert(k.clone(), v).is_none(), "duplicate setting {k}");
            }
        }
        Ok(all)
    }

    pub(super) fn save(&mut self) -> Result<()> {
        let mut draft = self.table()?;
        let palette: load::ThemeFile = toml::from_str(&self.palette)?;
        let (_, _, errors) = palette.pair();
        ensure!(errors.is_empty(), "{}", errors.join("\n"));
        let theme = (self.theme_before.as_deref().unwrap_or(DEFAULT_PALETTE) != self.palette)
            .then(|| load::serialize(&palette).map_err(anyhow::Error::msg))
            .transpose()?;
        let lock = fs::ConfigLock::acquire(&self.path)?;
        ensure!(read(&self.theme_path)? == self.theme_before, stale());
        let latest = read(&self.path)?;
        if latest != self.before {
            draft = merge_swatches(
                &self.path,
                self.before.as_deref(),
                latest.as_deref().ok_or_else(stale)?,
                draft,
            )
            .context(stale())?;
        }
        let body = toml::to_string_pretty(&draft)?;
        let sections = Self::sections(draft)?;
        let report = Settings::parse_document(&self.path, &body).map_err(anyhow::Error::msg)?;
        if let Some(key) = problem(&report) {
            return Err(anyhow::anyhow!(
                "settings: {:?} {:?}",
                report.errors,
                report.shortcuts.errors
            )
            .context(UserMessage(i18n::t!(key).into_owned())));
        }
        let settings = lock.stage(&self.path, &body)?;
        let palette = theme
            .as_deref()
            .map(|text| lock.stage(&self.theme_path, text))
            .transpose()?;
        // Unrelated editors need not take our lock. Recheck after staging.
        ensure!(
            read(&self.path)? == latest && read(&self.theme_path)? == self.theme_before,
            stale()
        );
        match palette {
            Some(file) => settings.commit_pair(file, latest.as_deref())?,
            None => settings.commit()?,
        }
        self.sections = sections;
        self.before = Some(body);
        self.problem = None;
        if let Some(text) = theme {
            self.theme_before = Some(text.clone());
            self.palette = text;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs as disk;

    #[test]
    fn settings_errors_show_localized_help_without_internal_paths() {
        let error = anyhow::anyhow!("reading /tmp/private/stale-draft.toml");
        let shown = feedback(&error, "native_shell.open_failed");
        assert!(!shown.contains("/tmp"));
        for key in [
            "native_shell.open_failed",
            "native_shell.invalid_shortcuts",
            "native_shell.invalid_settings",
            "native_shell.partial_save",
            "native_shell.save_failed",
        ] {
            let en = i18n::t!(key, locale = "en");
            let zh = i18n::t!(key, locale = "zh-CN");
            assert_ne!(en, key);
            assert_ne!(zh, en);
            assert!(zh.contains("设置") || zh.contains("快捷键"));
        }
        assert_eq!(
            feedback(&stale().into(), "native_shell.save_failed"),
            i18n::t!("native_shell.changed")
        );
    }

    #[test]
    fn read_only_theme_cannot_partially_reset_settings() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let theme = dir.path().join("theme.toml");
        let raw = "language='zh-CN'\n";
        let light = "base='shotori-light'\n";
        disk::write(&path, raw)?;
        disk::write(&theme, light)?;
        let mut doc = Document::open(path.clone(), theme.clone())?;
        doc.reset()?;
        let saved = theme.metadata()?.permissions();
        let mut permissions = saved.clone();
        permissions.set_readonly(true);
        disk::set_permissions(&theme, permissions)?;
        let result = doc.save();
        disk::set_permissions(&theme, saved)?;
        assert!(result.is_err());
        assert_eq!(disk::read_to_string(&path)?, raw);
        assert_eq!(disk::read_to_string(&theme)?, light);
        assert_eq!(doc.before.as_deref(), Some(raw));
        assert_eq!(doc.theme_before.as_deref(), Some(light));
        let reopened = Document::open(path.clone(), theme.clone())?;
        assert_eq!(reopened.table()?["language"].as_str(), Some("zh-CN"));
        doc.save()?;
        assert_eq!(
            Document::open(path, theme)?.table()?["language"].as_str(),
            Some("auto")
        );
        Ok(())
    }

    #[test]
    fn swatch_edits_merge_with_a_different_field_but_conflicting_edits_fail() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let theme = dir.path().join("theme.toml");
        let open = || Document::open(path.clone(), theme.clone());
        let mut first = open()?;
        let mut second = open()?;
        first.modify(|cfg| {
            cfg.set_swatch_color(1, 0x010203ff);
            Ok(())
        })?;
        second.set_value(PAGE_GENERAL, "language", "zh-CN".into())?;
        first.save()?;
        second.save()?;
        let after = open()?;
        assert_eq!(after.table()?["language"].as_str(), Some("zh-CN"));
        assert_eq!(after.settings()?.annotation_colors()[1], 0x010203ff);
        assert_eq!(second.settings()?.annotation_colors()[1], 0x010203ff);
        let mut conflicting = open()?;
        second.modify(|cfg| {
            cfg.set_swatch_color(1, 0x121314ff);
            Ok(())
        })?;
        conflicting.modify(|cfg| {
            cfg.set_swatch_color(1, 0x454647ff);
            Ok(())
        })?;
        second.save()?;
        assert!(conflicting.save().is_err());
        assert_eq!(open()?.settings()?.annotation_colors()[1], 0x121314ff);
        Ok(())
    }
}
