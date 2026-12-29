//! Settings TOML schema, tolerant loading and preservation of unknown keys.

use super::*;

/// The subset of the file this version understands. Unknown keys are
/// ignored on load (forward compat) and preserved on save.
#[derive(Deserialize, Default)]
#[serde(default)]
struct File {
    toolbar: ToolbarFile,
    ocr: OcrFile,
    capture: capture::CaptureFile,
    export: export::ExportFile,
    history: history::HistoryFile,
    annotation: annotation::AnnotationFile,
    notify: capture::NotifyFile,
    pin: capture::PinFile,
    scroll: capture::ScrollFile,
    record: capture::RecordFile,
    /// Per-command keystroke overrides (`[keys]`, id → keystroke —
    /// see `actions::CONFIGURABLE_KEYS`). Absent = all factory.
    keys: Option<std::collections::BTreeMap<String, String>>,
    /// Old writers expanded all Command defaults. Once saved on macOS,
    /// the same spelling may be a deliberate rebind in the editor.
    #[cfg(target_os = "macos")]
    macos_shortcuts_migrated: bool,
    tray_keys: toml::Table,
    /// Inline user-defined custom toolbar actions (`[[custom_actions]]`).
    custom_actions: Vec<custom_action::CustomActionFile>,
    /// Top-level UI language, using the stable IDs from `Language`.
    language: Option<String>,
    /// Settings-window sidebar collapsed (`sidebar_collapsed`,
    /// absent = expanded).
    sidebar_collapsed: Option<bool>,
    /// Register the app to start at login (`launch_at_login`,
    /// absent = off). The OS login item is applied by the settings
    /// window; the key only remembers the requested state.
    launch_at_login: Option<bool>,
    /// Smart region selection on/off (`smart_region`, absent = on —
    /// preference files written before the key existed keep the
    /// shipped behavior).
    smart_region: Option<bool>,
    /// Auto-select an annotation on placement (absent = on).
    annotation_auto_select: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ToolbarFile {
    /// The ordered row (current format). Absent → fall back to
    /// `hidden` (the pre-ordering format), then the factory row.
    items: Option<Vec<String>>,
    /// Legacy visibility-only format: factory row minus these ids.
    hidden: Vec<String>,
    /// The annotation swatch board, as #RRGGBBAA hex strings (exactly
    /// [`PALETTE`] of them, opaque). Absent → the factory board.
    colors: Option<Vec<String>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct OcrFile {
    /// Rapidocr registry name of the model set (see [`OcrModel::id`]).
    model: Option<String>,
    /// Skip the text-line orientation classifier (screenshots are
    /// upright); absent = false.
    assume_upright: Option<bool>,
    /// Join recognized lines with spaces instead of hard newlines.
    join_lines: Option<bool>,
    /// User-written rapidocr TOML config overriding the curated
    /// dropdown; absent or blank = off. Existence is NOT checked at
    /// load — the file may sit on a mount that is not up yet, and a
    /// stale path must not poison every other setting's load.
    custom_config: Option<String>,
}

/// The runtime uses all fallbacks. Editors must preserve rejected values until
/// they can be corrected, and may save confirmed canvas overrides.
pub struct SettingsReport {
    pub settings: Settings,
    pub errors: Vec<String>,
    pub shortcuts: actions::KeyDiagnostics,
}

impl SettingsReport {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty() && self.shortcuts.errors.is_empty()
    }
}

impl Settings {
    /// Load from `path` (missing file → factory row, silently). Errors
    /// are returned, never fatal: a broken file must not take the
    /// screenshot session down with it.
    pub fn load(path: Option<&Path>) -> (Self, Vec<String>) {
        let Some(path) = path else {
            return (Self::default(), Vec::new());
        };
        let text = match ::fs::config_text(path) {
            Ok(text) => text,
            // A clean install may have drop-in shortcuts before the first save.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return (Self::default(), vec![format!("{}: {e}", path.display())]),
        };
        match Self::parse_document(path, &text) {
            Ok(mut report) => {
                report.errors.extend(report.shortcuts.errors);
                report.errors.extend(report.shortcuts.warnings);
                (report.settings, report.errors)
            }
            Err(e) => (Self::default(), vec![e]),
        }
    }

    /// Resolve a snapshot or proposed edit against the real adjacent actions/
    /// directory. Reading the path again would validate the previous version.
    pub fn parse_document(path: &Path, text: &str) -> Result<SettingsReport, String> {
        let file: File = toml::from_str(text).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut errors = Vec::new();
        let row = if let Some(items) = file.toolbar.items {
            let mut row = Vec::with_capacity(items.len());
            for id in items {
                match ToolbarItem::from_id(&id) {
                    Some(item) => row.push(item),
                    None => errors.push(format!(
                        "{}: unknown toolbar item {id:?} (skipped; known ids: {})",
                        path.display(),
                        toolbar::known_ids()
                    )),
                }
            }
            row
        } else if !file.toolbar.hidden.is_empty() {
            // Legacy `hidden` files (visibility-only customization):
            // factory row minus the hidden buttons — order untouched.
            let mut hidden = std::collections::BTreeSet::new();
            for id in file.toolbar.hidden {
                match ToolbarButton::from_id(&id) {
                    Some(button) => {
                        hidden.insert(button);
                    }
                    None => errors.push(format!(
                        "{}: unknown toolbar button {id:?} (skipped)",
                        path.display()
                    )),
                }
            }
            DEFAULT_ROW
                .into_iter()
                .filter(|item| !matches!(item, ToolbarItem::Button(b) if hidden.contains(b)))
                .collect()
        } else {
            DEFAULT_ROW.to_vec()
        };
        let (row, sanitize_errors) = Self::sanitize(row);
        errors.extend(sanitize_errors);
        // [ocr]: an unknown model id (hand-edit, or a file written by a
        // newer/older shotori) degrades to the default with a warning —
        // same contract as unknown toolbar ids.
        let ocr_model = match file.ocr.model.as_deref() {
            None => DEFAULT_OCR_MODEL,
            Some(id) => match OcrModel::from_id(id) {
                Some(model) => model,
                None => {
                    errors.push(format!(
                        "{}: unknown OCR model {id:?} (using {})",
                        path.display(),
                        DEFAULT_OCR_MODEL.id()
                    ));
                    DEFAULT_OCR_MODEL
                }
            },
        };
        let ocr_assume_upright = file.ocr.assume_upright.unwrap_or(false);
        let ocr_join_lines = file.ocr.join_lines.unwrap_or(false);
        // [ocr] custom_config: blank means off (a hand-edited "" should
        // not wedge the engine into a missing-filename error).
        let ocr_custom_config = file
            .ocr
            .custom_config
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        // [toolbar] colors: the swatch board. Same degrade contract as
        // every other field — any problem (wrong count, bad hex,
        // translucent color) falls back to the factory board with a
        // warning, never a fatal error.
        let mut annotation_colors = DEFAULT_ANNOTATION_COLORS;
        if let Some(colors) = &file.toolbar.colors {
            match parse_palette(colors) {
                Ok(parsed) => annotation_colors = parsed,
                Err(e) => errors.push(format!(
                    "{}: toolbar colors: {e} (using the factory board)",
                    path.display()
                )),
            }
        }
        // Top-level language: unknown value (hand-edit, newer shotori)
        // degrades to Auto with a warning.
        let language = match file.language.as_deref() {
            None => Language::Auto,
            Some(id) => match Language::from_id(id) {
                Some(language) => language,
                None => {
                    errors.push(format!(
                        "{}: unknown language {id:?} (using auto)",
                        path.display()
                    ));
                    Language::Auto
                }
            },
        };
        let capture = file.capture.resolve(path, &mut errors);
        let export = file.export.resolve(path, &mut errors);
        let history = file.history.resolve(path, &mut errors);
        let annotation = file.annotation.resolve(path, &mut errors);
        let notify = file.notify.resolve(path, &mut errors);
        let pin = file.pin.resolve(path, &mut errors);
        let scroll = file.scroll.resolve(path, &mut errors);
        let record = file.record.resolve(path, &mut errors);
        let mut shortcuts = actions::KeyDiagnostics::default();
        let mut tray_keys = actions::default_tray_keys();
        let mut claimed = std::collections::BTreeSet::new();
        for &id in actions::TRAY_KEYS {
            let raw = file.tray_keys.get(id).map_or(Some(""), toml::Value::as_str);
            let chord = match raw.and_then(actions::tray_chord) {
                None if raw == Some("") => String::new(),
                Some(key) if claimed.insert(key.clone()) => key,
                _ => {
                    shortcuts.errors.push(format!(
                        "{}: invalid or duplicate tray_keys.{id} (disabled)",
                        path.display()
                    ));
                    String::new()
                }
            };
            tray_keys.insert(id.into(), chord);
        }
        let mut custom_actions =
            custom_action::resolve_inline(file.custom_actions, path, &mut errors);
        if let Some(dir) = path.parent() {
            let inline_ids: std::collections::BTreeSet<String> =
                custom_actions.iter().map(|a| a.id.clone()).collect();
            let drop_ins = custom_action::discover_drop_in(
                &custom_action::actions_dir(dir),
                &inline_ids,
                &mut errors,
            );
            custom_actions.extend(drop_ins);
        }
        let overrides = file.keys.unwrap_or_default();
        let custom_keys = custom_actions.iter().filter_map(|a| a.shortcut.as_deref());
        #[cfg(target_os = "macos")]
        let overrides = {
            let mut keys = overrides;
            actions::upgrade_macos_keys(
                &mut keys,
                custom_keys.clone(),
                file.macos_shortcuts_migrated,
            );
            keys
        };
        let keys = actions::resolve_keys_with_custom(path, &overrides, custom_keys, &mut shortcuts);
        custom_action::validate_shortcuts(&mut custom_actions, &keys, path, &mut shortcuts);
        Ok(SettingsReport {
            settings: Self {
                row,
                ocr_model,
                ocr_assume_upright,
                ocr_join_lines,
                ocr_custom_config,
                language,
                sidebar_collapsed: file.sidebar_collapsed.unwrap_or(false),
                launch_at_login: file.launch_at_login.unwrap_or(false),
                smart_region: file.smart_region.unwrap_or(true),
                annotation_auto_select: file.annotation_auto_select.unwrap_or(true),
                capture,
                export,
                history,
                annotation,
                notify,
                pin,
                scroll,
                record,
                annotation_colors,
                keys,
                tray_keys,
                custom_actions,
                renamed_actions: Default::default(),
            },
            errors,
            shortcuts,
        })
    }

    /// Keep unknown sections and keys. An unreadable original cannot safely
    /// be merged. Comments do not survive a TOML value round trip.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let lock =
            ::fs::ConfigLock::acquire(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let raw = match ::fs::config_text(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let table = self.expanded_table(path, &raw)?;
        write_document(&lock, path, &toml::Value::Table(table))
    }

    /// Expand known fields without creating a scratch file or changing the
    /// base directory used for adjacent action manifests.
    pub fn expanded_table(&self, path: &Path, raw: &str) -> Result<toml::Table, String> {
        let mut doc: toml::Table =
            toml::from_str(raw).map_err(|e| format!("{}: {e}", path.display()))?;
        let table = &mut doc;
        let items = toml::Value::Array(
            self.row
                .iter()
                .map(|item| toml::Value::from(item.id().into_owned()))
                .collect(),
        );
        {
            let toolbar = table
                .entry("toolbar")
                .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
            let Some(toolbar) = toolbar.as_table_mut() else {
                return Err(format!(
                    "{}: [toolbar] is not a table — refusing to overwrite",
                    path.display()
                ));
            };
            toolbar.remove("hidden");
            toolbar.insert("items".into(), items);
            let colors = toml::Value::Array(
                self.annotation_colors
                    .iter()
                    .map(|c| toml::Value::from(format!("#{c:08X}")))
                    .collect(),
            );
            toolbar.insert("colors".into(), colors);
        }
        table.insert("language".into(), toml::Value::from(self.language.id()));
        table.remove("ui_style");
        table.insert(
            "sidebar_collapsed".into(),
            toml::Value::from(self.sidebar_collapsed),
        );
        table.insert(
            "launch_at_login".into(),
            toml::Value::from(self.launch_at_login),
        );
        table.insert("smart_region".into(), toml::Value::from(self.smart_region));
        table.insert(
            "annotation_auto_select".into(),
            toml::Value::from(self.annotation_auto_select),
        );
        self.capture.write_toml(table, path)?;
        self.export.write_toml(table, path)?;
        self.history.write_toml(table, path)?;
        super::annotation::write_toml(&self.annotation, table, path)?;
        self.notify.write_toml(table, path)?;
        self.pin.write_toml(table, path)?;
        self.scroll.write_toml(table, path)?;
        self.record.write_toml(table, path)?;
        {
            let ocr = table
                .entry("ocr")
                .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
            let Some(ocr) = ocr.as_table_mut() else {
                return Err(format!(
                    "{}: [ocr] is not a table — refusing to overwrite",
                    path.display()
                ));
            };
            ocr.insert("model".into(), toml::Value::from(self.ocr_model.id()));
            ocr.insert(
                "assume_upright".into(),
                toml::Value::from(self.ocr_assume_upright),
            );
            ocr.insert("join_lines".into(), toml::Value::from(self.ocr_join_lines));
            // custom_config: written only when active; removed when off so
            // turning the feature off in the editor does not leave a stale
            // path behind (the file keeps unknown keys, this one is ours).
            match &self.ocr_custom_config {
                Some(path) => {
                    ocr.insert("custom_config".into(), toml::Value::from(path.as_str()));
                }
                None => {
                    ocr.remove("custom_config");
                }
            }
        }
        // The editor reparses this expanded document before writing it.
        // Mark it here so even the very first edit can restore Command.
        #[cfg(target_os = "macos")]
        table.insert(
            "macos_shortcuts_migrated".into(),
            toml::Value::Boolean(true),
        );
        // [keys]: overwrite the known ids, keep unknown ones (the same
        // forward-compat contract as every other section)
        for (section, bindings) in [("keys", &self.keys), ("tray_keys", &self.tray_keys)] {
            let keys = table
                .entry(section)
                .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
            let Some(keys) = keys.as_table_mut() else {
                return Err(format!(
                    "{}: [{section}] is not a table — refusing to overwrite",
                    path.display()
                ));
            };
            for (id, keystroke) in bindings {
                keys.insert(id.clone(), toml::Value::from(keystroke.as_str()));
            }
        }
        custom_action::write_toml(&self.custom_actions, &self.renamed_actions, table);
        Ok(doc)
    }
}

// A pin board can outlive several settings windows. Patch only its edited
// slot in the current document, never save a stale snapshot over newer keys.
pub(super) fn save_swatch(path: &Path, ix: usize, colors: &[u32; PALETTE]) -> Result<(), String> {
    let lock = ::fs::ConfigLock::acquire(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut doc: toml::Table = match ::fs::config_text(path) {
        Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => toml::Table::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let toolbar = doc
        .entry("toolbar")
        .or_insert_with(|| toml::Value::Table(Default::default()))
        .as_table_mut()
        .ok_or("invalid toolbar table")?;
    let slots = toolbar
        .entry("colors")
        .or_insert_with(|| {
            toml::Value::Array(
                colors
                    .iter()
                    .map(|c| toml::Value::from(format!("#{c:08X}")))
                    .collect(),
            )
        })
        .as_array_mut()
        .filter(|v| v.len() == PALETTE)
        .ok_or("invalid toolbar palette")?;
    slots[ix] = toml::Value::from(format!("#{:08X}", colors[ix]));
    write_document(&lock, path, &toml::Value::Table(doc))
}

fn write_document(lock: &::fs::ConfigLock, path: &Path, doc: &toml::Value) -> Result<(), String> {
    let body = toml::to_string(doc).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = format!(
        "# Shotori settings — managed by `shotori settings`; unknown keys are preserved.\n{body}"
    );
    lock.write(path, &text)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Parse the `[toolbar] colors` array: exactly [`PALETTE`] opaque hex
/// colors (#RRGGBB or #RRGGBBAA with AA=FF — exported PNGs must be
/// solid). Unlike legacy theme files, palette entries require '#'.
fn parse_palette(colors: &[String]) -> Result<[u32; PALETTE], String> {
    if colors.len() != PALETTE {
        return Err(format!(
            "expected exactly {PALETTE} colors, got {}",
            colors.len()
        ));
    }
    let mut parsed = DEFAULT_ANNOTATION_COLORS;
    for (i, color) in colors.iter().enumerate() {
        parsed[i] = color
            .strip_prefix('#')
            .ok_or_else(|| format!("{color:?}: expected #RRGGBB or #RRGGBBAA"))
            .and_then(crate::color::opaque_hex)
            .map_err(|e| format!("swatch {} ({:?}): {e}", i + 1, PALETTE_NAMES[i]))?;
    }
    Ok(parsed)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn collage_default_preserves_legacy_shortcuts_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE_NAME);
        let actions = actions_dir(dir.path());
        std::fs::create_dir_all(&actions).unwrap();
        std::fs::write(
            actions.join("test.toml"),
            "command = 'true'\nshortcut = 'Control-J'\n",
        )
        .unwrap();
        let (cfg, errors) = Settings::load(Some(&file));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(cfg.keys()["collage"], "ctrl-shift-j");
        assert_eq!(
            cfg.custom_action("test").unwrap().shortcut.as_deref(),
            Some("ctrl-j")
        );

        std::fs::write(&file, "[keys]\nsave = 'shift-ctrl-j'\n").unwrap();
        let (cfg, errors) = Settings::load(Some(&file));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(cfg.keys()["save"], "ctrl-shift-j");
        assert_eq!(cfg.keys()["collage"], "ctrl-alt-j");
        cfg.save(&file).unwrap();
        let (loaded, errors) = Settings::load(Some(&file));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(loaded.keys(), cfg.keys());
        assert_eq!(loaded.custom_actions(), cfg.custom_actions());
    }

    #[test]
    fn collage_default_moves_for_explicit_keys_but_explicit_duplicates_still_warn() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE_NAME);
        std::fs::write(&file, "[keys]\ncopy = 'secondary-j'\n").unwrap();
        let (cfg, errors) = Settings::load(Some(&file));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(cfg.keys()["copy"], "ctrl-j");
        assert_eq!(cfg.keys()["collage"], "ctrl-shift-j");

        let custom = "[[custom_actions]]\nid = 'test'\ncommand = 'true'\nshortcut = 'ctrl-j'\n";
        std::fs::write(&file, custom).unwrap();
        let (cfg, errors) = Settings::load(Some(&file));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(cfg.keys()["collage"], "ctrl-shift-j");
        assert_eq!(
            cfg.custom_action("test").unwrap().shortcut.as_deref(),
            Some("ctrl-j")
        );

        std::fs::write(&file, format!("{custom}[keys]\ncollage = 'ctrl-j'\n")).unwrap();
        let (cfg, errors) = Settings::load(Some(&file));
        assert_eq!(errors.len(), 1);
        assert_eq!(cfg.keys()["collage"], "ctrl-j");
        assert!(cfg.custom_action("test").unwrap().shortcut.is_none());
    }

    #[test]
    fn fully_bound_j_leaves_collage_on_the_toolbar_only() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE_NAME);
        std::fs::write(&file, "[keys]\ncopy = 'ctrl-j'\nsave = 'ctrl-shift-j'\npin = 'ctrl-alt-j'\nocr = 'ctrl-alt-shift-j'\n").unwrap();
        let (cfg, errors) = Settings::load(Some(&file));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(cfg.keys()["copy"], "ctrl-j");
        assert_eq!(cfg.keys()["collage"], "");
        cfg.save(&file).unwrap();
        let (loaded, errors) = Settings::load(Some(&file));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(loaded.keys(), cfg.keys());
    }
}

#[cfg(test)]
mod concurrent_writes {
    use super::*;

    #[test]
    fn simultaneous_swatch_writes_preserve_both_slots() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for (slot, value) in [(0, 0x123456ff), (1, 0x654321ff)] {
                let (barrier, path) = (&barrier, &path);
                scope.spawn(move || {
                    let (mut cfg, errors) = Settings::load(Some(path));
                    assert!(errors.is_empty());
                    cfg.set_swatch_color(slot, value);
                    barrier.wait();
                    save_swatch(path, slot, cfg.annotation_colors()).unwrap();
                });
            }
        });
        let (cfg, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(&cfg.annotation_colors()[..2], &[0x123456ff, 0x654321ff]);
    }
}
