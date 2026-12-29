//! # Persistent user settings (`~/.config/shotori/settings.toml`)
//!
//! Everything a user can configure that is not a color (colors live in
//! `theme.toml` — see `theme::load`). v1: the selection
//! toolbar's row-one layout — WHICH controls show and in WHAT order,
//! edited by dragging in the settings window (`shotori settings`).
//! v2: the OCR model set and an "assume upright text" speed toggle.
//!
//! Lifecycle mirrors the theme: loaded once at startup ([`init`]) and
//! read everywhere via [`current`]. The screenshot overlay is a
//! run-and-exit process, so there is deliberately no live reload —
//! the settings window writes straight through to the file, and the
//! NEXT capture picks the change up. A half-edited or wedged editor
//! can therefore never corrupt a running session.
//!
//! Unknown ids and unknown sections are tolerated, not fatal: a file
//! written by a NEWER shotori (extra buttons, extra sections) degrades
//! to the subset this binary understands, and [`Settings::save`]
//! round-trips the unknown parts so the editor never eats keys it does
//! not know about.
//!
//! Layout: this module is the file format and the process-global —
//! struct, load/save, [`current`]/[`init`]. The id vocabularies live
//! in children, re-exported so every `settings::ToolbarButton`-style
//! path keeps working: [`toolbar`] (row items + the factory row) and
//! [`ocr`] (the model-set table).

use ::system::{DirectoryBackend, System};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, RwLock};

use ::annotation::text::TextWrap;
use serde::Deserialize;

mod annotation;
mod capture;
pub mod color;
mod custom_action;
mod export;
mod file;
pub use file::SettingsReport;
mod history;
mod ocr;
mod toolbar;

pub use annotation::{
    ARROW_STYLES, HIGHLIGHT_BLENDS, NUMBER_FORMATS, arrow_style_id, highlight_blend_id,
    number_format_id,
};
pub use capture::{
    CaptureSettings, LOUPE_ZOOM_MAX, LOUPE_ZOOM_MIN, LoupeSize, NotifySettings, PinDoubleClick,
    PinOpacityModifier, PinSettings, PinWheelAction, PinZoomModifier, RecordSettings,
    ScrollAxisSetting, ScrollSettings, ScrollTransparencyMode, SizeLabelMode,
    resolve_pin_wheel_action,
};
pub use custom_action::{
    ACTIONS_SUBDIR, BUILTIN_ICON_IDS, CUSTOM_TOOLBAR_PREFIX, CustomAction, CustomActionInput,
    CustomActionOrigin, CustomActionOutput, CustomActionSource, DEFAULT_TIMEOUT_SECS, ICONS_SUBDIR,
    MAX_TIMEOUT_SECS, MIN_TIMEOUT_SECS, actions_dir, icons_dir, is_valid_custom_action_id,
    slugify_custom_action_id,
};
pub use export::{
    DEFAULT_FILENAME_TEMPLATE, DEFAULT_SAVE_DIR_DISPLAY, ExportFormat, ExportSettings,
    PngCompression, clear_last_save_dir, expand_tilde_path, read_last_save_dir,
    validate_filename_template, write_last_save_dir,
};
pub use history::{
    DEFAULT_HISTORY_MAX_ENTRIES, HISTORY_MAX_ENTRIES_MAX, HISTORY_MAX_ENTRIES_MIN, HistorySettings,
};
pub use ocr::{DEFAULT_OCR_MODEL, OcrModel};
pub use toolbar::{DEFAULT_ROW, ToolbarButton, ToolbarCluster, ToolbarItem};

/// Settings file name inside the config dir (see [`config_dir`]).
pub const FILE_NAME: &str = "settings.toml";

pub use ::annotation::defaults::AnnotationSettings;
pub use ::annotation::defaults::{DEFAULT_ANNOTATION_COLORS, PALETTE, PALETTE_NAMES};

pub use i18n::Language;

/// Helper processes need the configured locale without installing global settings.
pub fn load_language(no_config: bool) -> Language {
    if no_config {
        Language::Auto
    } else {
        Settings::load(config_path().as_deref()).0.language()
    }
}

/// User settings. Default = the factory row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    row: Vec<ToolbarItem>,
    ocr_model: OcrModel,
    /// Assume text lines are upright and skip the orientation
    /// classifier — screenshots almost always are, so this trades a
    /// rare rotated-line fixup for one inference stage less.
    ocr_assume_upright: bool,
    /// Join multi-line OCR text with spaces instead of hard newlines.
    ocr_join_lines: bool,
    /// Path to a user-written rapidocr TOML config (`[ocr]
    /// custom_config`). When set it overrides the curated model
    /// dropdown entirely — the engine is built from this file instead
    /// of a registry set. Normalized to None when absent or blank.
    ocr_custom_config: Option<String>,
    /// UI language (`language` top-level key; Auto = system locale).
    language: Language,
    /// Settings-window sidebar collapsed (written through on every
    /// toggle; the next `shotori settings` restores the rail).
    sidebar_collapsed: bool,
    /// Requested tray startup at login. Only an explicit settings toggle
    /// changes registration, so loading a config cannot override OS consent.
    launch_at_login: bool,
    /// Pixel-based smart region selection (hover outline, click snap,
    /// wheel hierarchy over detector candidates). Off = every selection
    /// is drawn by hand. Compositor window snapping is a different
    /// layer and stays available via `capture.window_snap`.
    smart_region: bool,
    /// Select a new mark for immediate movement and style edits.
    annotation_auto_select: bool,
    capture: CaptureSettings,
    export: ExportSettings,
    history: HistorySettings,
    annotation: AnnotationSettings,
    notify: NotifySettings,
    pin: PinSettings,
    scroll: ScrollSettings,
    record: RecordSettings,
    /// The annotation swatch board (`[toolbar] colors`) — the brush
    /// colors the overlay's row two offers. See [`PALETTE`].
    annotation_colors: [u32; PALETTE],
    /// The configurable shortcut keystrokes, resolved: factory
    /// defaults with the file's `[keys]` overrides applied (see
    /// `actions::CONFIGURABLE_KEYS` for the id list).
    keys: std::collections::BTreeMap<String, String>,
    tray_keys: std::collections::BTreeMap<String, String>,
    /// User-defined custom toolbar actions (inline `[[custom_actions]]` in
    /// `settings.toml` followed by drop-in manifests in `<config_dir>/actions/`).
    custom_actions: Vec<CustomAction>,
    // Only needed between a rename and serialization. Matching by array
    // position would transfer future fields to the wrong action after a move.
    renamed_actions: std::collections::BTreeMap<String, String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            row: DEFAULT_ROW.to_vec(),
            ocr_model: DEFAULT_OCR_MODEL,
            ocr_assume_upright: false,
            ocr_join_lines: false,
            ocr_custom_config: None,
            language: Language::Auto,
            sidebar_collapsed: false,
            launch_at_login: false,
            smart_region: true,
            annotation_auto_select: true,
            capture: CaptureSettings::default(),
            export: ExportSettings::default(),
            history: HistorySettings::default(),
            annotation: AnnotationSettings::default(),
            notify: NotifySettings::default(),
            pin: PinSettings::default(),
            scroll: ScrollSettings::default(),
            record: RecordSettings::default(),
            annotation_colors: DEFAULT_ANNOTATION_COLORS,
            keys: actions::default_keys(),
            tray_keys: actions::default_tray_keys(),
            custom_actions: Vec::new(),
            renamed_actions: Default::default(),
        }
    }
}

impl Settings {
    /// Commit a drop into preview slot `slot` (slot i sits before row
    /// item i as DISPLAYED during the drag — i.e. after the lifted
    /// item has left the flow; the editor hides the carried item, so
    /// what the gap-preview showed is exactly what this lands). `from`
    /// = `Some(src)` reorders an item already on the row (`src` is the
    /// ORIGINAL index); `None` inserts a palette item against the
    /// full row.
    pub fn apply_drop(
        item: ToolbarItem,
        row: &[ToolbarItem],
        slot: usize,
        from: Option<usize>,
    ) -> Vec<ToolbarItem> {
        let mut row = row.to_vec();
        let item = match from {
            Some(src) if src < row.len() => row.remove(src),
            _ => item,
        };
        row.insert(slot.min(row.len()), item);
        row
    }
    /// The configured row, in display order.
    pub fn row(&self) -> &[ToolbarItem] {
        &self.row
    }

    /// Install a new row (the settings editor's commits; rows built by
    /// the editor are valid by construction — sanitization happens at
    /// load time).
    pub fn set_row(&mut self, row: Vec<ToolbarItem>) {
        self.row = row;
    }

    /// The selected OCR model set (default: [`DEFAULT_OCR_MODEL`]).
    pub fn ocr_model(&self) -> OcrModel {
        self.ocr_model
    }

    pub fn set_ocr_model(&mut self, model: OcrModel) {
        self.ocr_model = model;
    }

    /// Whether the orientation classifier is skipped (upright text
    /// assumed). Kept alongside the model: together they decide which
    /// files the OCR engine needs.
    pub fn ocr_assume_upright(&self) -> bool {
        self.ocr_assume_upright
    }

    pub fn set_ocr_assume_upright(&mut self, assume: bool) {
        self.ocr_assume_upright = assume;
    }

    /// Join multi-line OCR text with spaces instead of hard newlines.
    pub fn ocr_join_lines(&self) -> bool {
        self.ocr_join_lines
    }

    pub fn set_ocr_join_lines(&mut self, join: bool) {
        self.ocr_join_lines = join;
    }

    /// The user's custom rapidocr config path (`[ocr] custom_config`),
    /// when active. Raw (un-expanded `~`); the engine side resolves it
    /// — see `ocr::custom_config_from`.
    pub fn ocr_custom_config(&self) -> Option<&str> {
        self.ocr_custom_config.as_deref()
    }

    /// Set the custom config path; None or blank turns the feature
    /// off. Trimmed so trailing newlines from editors don't leak into
    /// the saved file.
    pub fn set_ocr_custom_config(&mut self, path: Option<String>) {
        self.ocr_custom_config = path.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());
    }

    /// The UI language (default Auto = follow the system).
    pub fn language(&self) -> Language {
        self.language
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    /// Settings-window sidebar collapsed (persisted; absent = expanded).
    pub fn sidebar_collapsed(&self) -> bool {
        self.sidebar_collapsed
    }

    pub fn set_sidebar_collapsed(&mut self, collapsed: bool) {
        self.sidebar_collapsed = collapsed;
    }

    /// Whether Shotori registers itself to start at login (default off).
    pub fn launch_at_login(&self) -> bool {
        self.launch_at_login
    }

    pub fn set_launch_at_login(&mut self, enabled: bool) {
        self.launch_at_login = enabled;
    }

    /// Whether pixel-based smart region selection is enabled (default on).
    pub fn smart_region(&self) -> bool {
        self.smart_region
    }

    pub fn semantic_regions(&self) -> bool {
        cfg!(target_os = "linux") && self.capture.a11y_region
    }

    pub fn set_smart_region(&mut self, enabled: bool) {
        self.smart_region = enabled;
    }

    /// Whether a placed annotation selects itself (default on).
    pub fn annotation_auto_select(&self) -> bool {
        self.annotation_auto_select
    }

    pub fn set_annotation_auto_select(&mut self, enabled: bool) {
        self.annotation_auto_select = enabled;
    }

    pub fn annotation_renumber_on_delete(&self) -> bool {
        self.annotation.renumber_on_delete
    }

    pub fn set_annotation_renumber_on_delete(&mut self, enabled: bool) {
        self.annotation.renumber_on_delete = enabled;
    }

    pub fn annotation_text_wrap(&self) -> TextWrap {
        self.annotation.text_wrap
    }

    pub fn set_annotation_text_wrap(&mut self, mode: TextWrap) {
        self.annotation.text_wrap = mode;
    }

    pub fn capture(&self) -> &CaptureSettings {
        &self.capture
    }

    pub fn capture_mut(&mut self) -> &mut CaptureSettings {
        &mut self.capture
    }

    pub fn export(&self) -> &ExportSettings {
        &self.export
    }

    pub fn export_mut(&mut self) -> &mut ExportSettings {
        &mut self.export
    }

    pub fn history(&self) -> &HistorySettings {
        &self.history
    }

    pub fn history_mut(&mut self) -> &mut HistorySettings {
        &mut self.history
    }

    pub fn new_annotations(&self) -> ::annotation::Annotations {
        ::annotation::Annotations::from_defaults(
            &self.annotation,
            self.annotation_auto_select,
            self.annotation_colors,
        )
    }

    pub fn annotation(&self) -> &AnnotationSettings {
        &self.annotation
    }

    pub fn annotation_mut(&mut self) -> &mut AnnotationSettings {
        &mut self.annotation
    }

    pub fn notify(&self) -> &NotifySettings {
        &self.notify
    }

    pub fn notify_mut(&mut self) -> &mut NotifySettings {
        &mut self.notify
    }

    pub fn pin(&self) -> &PinSettings {
        &self.pin
    }

    pub fn pin_mut(&mut self) -> &mut PinSettings {
        &mut self.pin
    }

    pub fn scroll(&self) -> &ScrollSettings {
        &self.scroll
    }

    pub fn scroll_mut(&mut self) -> &mut ScrollSettings {
        &mut self.scroll
    }

    pub fn record(&self) -> &RecordSettings {
        &self.record
    }

    pub fn record_mut(&mut self) -> &mut RecordSettings {
        &mut self.record
    }

    /// Restore capture and scroll preferences to factory defaults without
    /// altering `reduce_motion` (which lives on the General page) or the
    /// custom toolbar button order.
    pub fn reset_capture_defaults(&mut self) {
        let reduce_motion = self.capture.reduce_motion;
        self.smart_region = true;
        self.capture = CaptureSettings {
            reduce_motion,
            ..CaptureSettings::default()
        };
        self.scroll = ScrollSettings::default();
    }

    /// Restore all OCR preferences to factory defaults.
    pub fn reset_ocr_defaults(&mut self) {
        self.ocr_model = DEFAULT_OCR_MODEL;
        self.ocr_assume_upright = false;
        self.ocr_join_lines = false;
        self.ocr_custom_config = None;
    }

    /// Restore all annotation preferences and palette swatches to factory defaults.
    pub fn reset_annotation_defaults(&mut self) {
        self.annotation_auto_select = true;
        self.annotation = AnnotationSettings::default();
        self.annotation_colors = DEFAULT_ANNOTATION_COLORS;
    }

    /// Update one palette swatch in memory.
    pub fn set_swatch_color(&mut self, ix: usize, rgba: u32) {
        if ix < PALETTE {
            self.annotation_colors[ix] = rgba | 0xFF;
        }
    }

    /// The resolved shortcut keystrokes (id → keystroke, defaults
    /// included). The settings editor reads this to render the key
    /// caps; the overlay binds from it at startup.
    pub fn keys(&self) -> &std::collections::BTreeMap<String, String> {
        &self.keys
    }

    pub fn tray_keys(&self) -> &std::collections::BTreeMap<String, String> {
        &self.tray_keys
    }

    /// Rebind one configurable command (the shortcut recorder; the id
    /// and keystroke were validated against the registry before this).
    pub fn set_key(&mut self, id: &str, keystroke: String) {
        self.keys.insert(id.to_owned(), keystroke);
    }

    /// Restore a single shortcut to its factory keystroke.
    pub fn reset_key(&mut self, id: &str) {
        if let Some(&(_, factory)) = actions::CONFIGURABLE_KEYS.iter().find(|&&(k, _)| k == id) {
            self.keys.insert(id.to_owned(), factory.to_owned());
        }
    }

    /// Restore every shortcut to its factory keystroke.
    pub fn reset_keys(&mut self) {
        self.keys = actions::default_keys();
        self.tray_keys = actions::default_tray_keys();
    }

    /// All loaded custom toolbar actions (inline `settings.toml` actions
    /// followed by drop-in actions from `<config_dir>/actions/`).
    pub fn custom_actions(&self) -> &[CustomAction] {
        &self.custom_actions
    }

    /// Look up one custom action by its stable slug id.
    pub fn custom_action(&self, id: &str) -> Option<&CustomAction> {
        self.custom_actions.iter().find(|a| a.id == id)
    }

    /// Insert or update an inline custom action (if `old_id` differs from
    /// `action.id`, renames any matching `ToolbarItem::Custom` slot in `row`).
    pub fn upsert_custom_action(&mut self, old_id: Option<&str>, action: CustomAction) {
        if let Some(prev) = old_id
            && prev != action.id
        {
            for item in &mut self.row {
                if matches!(item, ToolbarItem::Custom(id) if id == prev) {
                    *item = ToolbarItem::Custom(action.id.clone());
                }
            }
            let original = self
                .renamed_actions
                .remove(prev)
                .unwrap_or_else(|| prev.to_owned());
            if original != action.id {
                self.renamed_actions.insert(action.id.clone(), original);
            }
            self.custom_actions.retain(|a| a.id != prev);
        }
        if let Some(slot) = self
            .custom_actions
            .iter_mut()
            .find(|a| a.id == action.id && !a.origin.is_drop_in())
        {
            *slot = action;
        } else {
            // Keep inline actions ahead of drop-in actions so ordering stays stable.
            let insert_at = self
                .custom_actions
                .iter()
                .position(|a| a.origin.is_drop_in())
                .unwrap_or(self.custom_actions.len());
            self.custom_actions.insert(insert_at, action);
        }
    }

    /// Delete an inline custom action and remove its slot from the toolbar row.
    pub fn remove_custom_action(&mut self, id: &str) {
        self.renamed_actions.remove(id);
        self.custom_actions
            .retain(|a| !(a.id == id && !a.origin.is_drop_in()));
        self.row
            .retain(|item| !matches!(item, ToolbarItem::Custom(cid) if cid == id));
    }

    /// Set or clear a custom action's shortcut (inline actions only).
    pub fn set_custom_action_shortcut(&mut self, id: &str, shortcut: Option<String>) {
        if let Some(action) = self
            .custom_actions
            .iter_mut()
            .find(|a| a.id == id && !a.origin.is_drop_in())
        {
            action.shortcut = shortcut
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
        }
    }

    /// Re-scan `<config_dir>/actions/` for drop-in manifests without touching
    /// inline actions or the toolbar row.
    pub fn reload_drop_in_actions(&mut self, config_dir: &Path) -> Vec<String> {
        self.custom_actions.retain(|a| !a.origin.is_drop_in());
        let inline_ids: std::collections::BTreeSet<String> =
            self.custom_actions.iter().map(|a| a.id.clone()).collect();
        let mut errors = Vec::new();
        let dir = custom_action::actions_dir(config_dir);
        let drop_ins = custom_action::discover_drop_in(&dir, &inline_ids, &mut errors);
        self.custom_actions.extend(drop_ins);
        let settings_path = config_dir.join(FILE_NAME);
        let mut issues = actions::KeyDiagnostics::default();
        custom_action::validate_shortcuts(
            &mut self.custom_actions,
            &self.keys,
            &settings_path,
            &mut issues,
        );
        errors.extend(issues.errors);
        errors.extend(issues.warnings);
        errors
    }

    /// A button shows iff it has a slot in the row; hidden buttons
    /// keep their keyboard shortcuts.
    pub fn toolbar_visible(&self, button: ToolbarButton) -> bool {
        self.row.contains(&ToolbarItem::Button(button))
    }

    /// Row composition stats for the placement width basis (see
    /// `model::placement::row1_basis`). Missing/unresolved custom action slots
    /// are skipped by the renderer, so they are excluded from the count too.
    pub fn row1_button_count(&self) -> usize {
        self.row
            .iter()
            .filter(|item| match item {
                ToolbarItem::Button(_) => true,
                ToolbarItem::Custom(id) => self.custom_action(id).is_some(),
                ToolbarItem::Separator => false,
            })
            .count()
    }

    pub fn row1_separator_count(&self) -> usize {
        self.row
            .iter()
            .filter(|item| matches!(item, ToolbarItem::Separator))
            .count()
    }

    /// The annotation tools row used when editing a floating pin: follows the
    /// user's configured `ToolbarCluster::Tools` items and separators in
    /// order, dropping exit/capture actions and falling back to all `Tools`
    /// items if the user hid every annotation tool.
    pub fn pin_tool_row(&self) -> Vec<ToolbarItem> {
        let mut filtered: Vec<ToolbarItem> = Vec::new();
        let mut has_button = false;
        for item in &self.row {
            match item {
                ToolbarItem::Button(b) if b.cluster() == ToolbarCluster::Tools => {
                    filtered.push(item.clone());
                    has_button = true;
                }
                ToolbarItem::Separator => {
                    if !filtered.is_empty()
                        && !matches!(filtered.last(), Some(ToolbarItem::Separator))
                    {
                        filtered.push(ToolbarItem::Separator);
                    }
                }
                ToolbarItem::Button(_) | ToolbarItem::Custom(_) => {}
            }
        }
        if matches!(filtered.last(), Some(ToolbarItem::Separator)) {
            filtered.pop();
        }
        if !has_button {
            return ToolbarButton::ALL
                .into_iter()
                .filter(|b| b.cluster() == ToolbarCluster::Tools)
                .map(ToolbarItem::Button)
                .collect();
        }
        filtered
    }

    /// The toolbar row used when annotating a standalone cached image (no live
    /// desktop): preserves the user's configured tools, exports and custom
    /// actions while omitting live-screen-only exits.
    pub fn image_editor_row(&self) -> Vec<ToolbarItem> {
        self.editor_row(|item| match item {
            ToolbarItem::Button(ToolbarButton::Scroll | ToolbarButton::Record) => false,
            #[cfg(target_os = "linux")]
            ToolbarItem::Button(ToolbarButton::Collage) => false,
            ToolbarItem::Custom(id) => self.custom_action(id).is_some(),
            _ => true,
        })
    }

    /// Preserve toolbar order while excluding actions that export a single
    /// crop, including custom commands that may request unmarked pixels.
    pub fn collage_editor_row(&self) -> Vec<ToolbarItem> {
        self.editor_row(|item| matches!(item, ToolbarItem::Button(b) if b.allowed_in_collage()))
    }

    fn editor_row(&self, include: impl Fn(&ToolbarItem) -> bool) -> Vec<ToolbarItem> {
        let mut filtered: Vec<ToolbarItem> = Vec::with_capacity(self.row.len());
        for item in &self.row {
            match item {
                ToolbarItem::Separator => {
                    if !filtered.is_empty()
                        && !matches!(filtered.last(), Some(ToolbarItem::Separator))
                    {
                        filtered.push(ToolbarItem::Separator);
                    }
                }
                _ if include(item) => filtered.push(item.clone()),
                _ => {}
            }
        }
        if matches!(filtered.last(), Some(ToolbarItem::Separator)) {
            filtered.pop();
        }
        filtered
    }

    /// Drop a button's duplicate slots (keep the first — a button
    /// dispatches one action, listing it twice is a hand-edit typo)
    /// and report each drop.
    fn sanitize(row: Vec<ToolbarItem>) -> (Vec<ToolbarItem>, Vec<String>) {
        let mut seen_buttons = std::collections::BTreeSet::new();
        let mut seen_custom = std::collections::BTreeSet::new();
        let mut clean = Vec::with_capacity(row.len());
        let mut errors = Vec::new();
        for (position, item) in row.into_iter().enumerate() {
            match &item {
                ToolbarItem::Button(button) if !seen_buttons.insert(*button) => {
                    errors.push(format!(
                        "duplicate toolbar button {} at position {} (kept the first)",
                        button.id(),
                        position
                    ));
                    continue;
                }
                ToolbarItem::Custom(id) if !seen_custom.insert(id.clone()) => {
                    errors.push(format!(
                        "duplicate custom toolbar action {} at position {} (kept the first)",
                        id, position
                    ));
                    continue;
                }
                _ => {}
            }
            clean.push(item);
        }
        (clean, errors)
    }

    /// The annotation swatch board ([`PALETTE`] colors, opaque).
    pub fn annotation_colors(&self) -> &[u32; PALETTE] {
        &self.annotation_colors
    }
}

/// The user's config dir (`$XDG_CONFIG_HOME/shotori`, else
/// `~/.config/shotori`). Shared by the tray/settings writers
/// and settings loaders so the two files can never disagree about
/// where the config dir is.
pub fn config_dir() -> Option<PathBuf> {
    System::config()
}

/// Where settings.toml lives, if a config dir is resolvable at all.
pub fn config_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join(FILE_NAME))
}

// Readers own their snapshot, so changing a swatch cannot invalidate
// outstanding borrows or retain obsolete settings for the process lifetime.
static ACTIVE: LazyLock<RwLock<Arc<Settings>>> =
    LazyLock::new(|| RwLock::new(Arc::new(Settings::default())));

/// The overlay path: update the ACTIVE annotation board in-process
/// and write the file through. A failed save keeps the in-memory edit
/// (the running session keeps the color; the next capture falls back
/// to whatever the file says) and reports on stderr.
pub fn set_annotation_color(ix: usize, color: u32) {
    if ix >= PALETTE {
        return;
    }
    let snapshot = {
        let mut active = ACTIVE.write().unwrap_or_else(|e| e.into_inner());
        Arc::make_mut(&mut active).set_swatch_color(ix, color);
        Arc::clone(&active)
    };
    if let Some(path) = config_path()
        && let Err(e) = file::save_swatch(&path, ix, snapshot.annotation_colors())
    {
        eprintln!("[shotori] settings: {e}");
    }
}

/// Install a settings value as the process's active one.
fn install(settings: Settings) {
    *ACTIVE.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(settings);
}

/// Snapshot the active settings without holding a lock across UI or I/O.
pub fn current() -> Arc<Settings> {
    Arc::clone(&ACTIVE.read().unwrap_or_else(|e| e.into_inner()))
}

/// Startup pickup: read the config file (unless `--no-config`), report
/// problems to stderr like the theme loader does, install the result.
pub fn init(no_config: bool) {
    let path = (!no_config).then(config_path).flatten();
    let (settings, errors) = Settings::load(path.as_deref());
    for error in &errors {
        eprintln!("[shotori] settings: {error}");
    }
    install(settings);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_missing_file_is_factory_silently() {
        let (s, errors) = Settings::load(Some(Path::new("/nonexistent/shotori/settings.toml")));
        assert_eq!(s, Settings::default());
        assert!(errors.is_empty());
    }

    #[test]
    fn load_reads_the_ordered_row_and_skips_unknown_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            "[toolbar]\nitems = [\"copy\", \"bogus\", \"separator\", \"save\"]\n",
        )
        .unwrap();
        let (s, errors) = Settings::load(Some(&path));
        assert_eq!(
            s.row(),
            &[
                ToolbarItem::Button(ToolbarButton::Copy),
                ToolbarItem::Separator,
                ToolbarItem::Button(ToolbarButton::Save),
            ]
        );
        assert_eq!(errors.len(), 1, "the unknown id must be reported");
        assert!(errors[0].contains("bogus"));
        assert!(
            errors[0].contains("separator"),
            "known ids are listed in the error"
        );
    }

    #[test]
    fn load_dedupes_repeated_buttons_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "[toolbar]\nitems = [\"copy\", \"copy\", \"save\"]\n").unwrap();
        let (s, errors) = Settings::load(Some(&path));
        assert_eq!(s.row1_button_count(), 2);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("duplicate"));
    }

    #[test]
    fn legacy_hidden_files_keep_working() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            "[toolbar]\nhidden = [\"pin\", \"scroll\", \"bogus\"]\n",
        )
        .unwrap();
        let (s, errors) = Settings::load(Some(&path));
        assert!(!s.toolbar_visible(ToolbarButton::Pin));
        assert!(!s.toolbar_visible(ToolbarButton::Scroll));
        assert!(s.toolbar_visible(ToolbarButton::Copy));
        // factory order otherwise, both separators intact
        assert_eq!(
            s.row1_button_count(),
            Settings::default().row1_button_count() - 2
        );
        assert_eq!(s.row1_separator_count(), 2);
        assert_eq!(errors.len(), 1, "unknown hidden id reported");
    }

    #[test]
    fn oversized_settings_are_never_overwritten_with_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let size = ::fs::MAX_CONFIG_BYTES + 1;
        std::fs::File::create(&path).unwrap().set_len(size).unwrap();
        let (settings, errors) = Settings::load(Some(&path));
        assert!(!errors.is_empty());
        assert!(settings.save(&path).is_err());
        assert_eq!(path.metadata().unwrap().len(), size);
    }

    #[test]
    fn load_corrupt_file_falls_back_with_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "not [ toml").unwrap();
        let (s, errors) = Settings::load(Some(&path));
        assert_eq!(s, Settings::default());
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join(FILE_NAME);
        let mut s = Settings::default();
        s.set_row(vec![
            ToolbarItem::Button(ToolbarButton::Pin),
            ToolbarItem::Separator,
            ToolbarItem::Button(ToolbarButton::Eraser),
        ]);
        s.save(&path).expect("save must create parent dirs");
        let (back, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert_eq!(back, s);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[toolbar]"));
        assert!(text.contains("\"separator\""));
    }

    #[test]
    fn text_wrapping_round_trips_without_replacing_other_annotation_preferences() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "[annotation]\nfuture_preference = true\n").unwrap();
        let mut settings = Settings::default();
        for mode in TextWrap::ALL {
            settings.set_annotation_text_wrap(mode);
            settings.save(&path).unwrap();
            let (loaded, errors) = Settings::load(Some(&path));
            assert!(errors.is_empty(), "{errors:?}");
            assert_eq!(loaded.annotation_text_wrap(), mode);
            let saved: toml::Value =
                toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
            assert_eq!(
                saved["annotation"]["future_preference"].as_bool(),
                Some(true)
            );
        }
    }

    #[test]
    fn renumbering_preference_round_trips_without_changing_text_wrapping() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.toml");
        let mut settings = Settings::default();
        assert!(!settings.annotation_renumber_on_delete());
        settings.set_annotation_text_wrap(TextWrap::Character);
        settings.set_annotation_renumber_on_delete(true);
        settings.save(&path).unwrap();
        let (loaded, warnings) = Settings::load(Some(&path));
        assert!(warnings.is_empty());
        assert!(loaded.annotation_renumber_on_delete());
        assert_eq!(loaded.annotation_text_wrap(), TextWrap::Character);
    }

    #[test]
    fn unknown_text_wrapping_keeps_other_valid_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            "smart_region = false\n[annotation]\ntext_wrap = \"future-mode\"\n",
        )
        .unwrap();
        let (loaded, errors) = Settings::load(Some(&path));
        assert!(!loaded.smart_region());
        assert_eq!(loaded.annotation_text_wrap(), TextWrap::Word);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("annotation.text_wrap"));
    }

    #[test]
    fn save_rejects_non_table_annotation_preferences_without_writing() {
        for section in [
            "annotation",
            "capture",
            "export",
            "notify",
            "pin",
            "scroll",
            "record",
            "ocr",
            "toolbar",
            "keys",
            "tray_keys",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(FILE_NAME);
            let original = format!("{section} = true\n");
            std::fs::write(&path, &original).unwrap();
            assert!(
                Settings::default().save(&path).is_err(),
                "non-table {section} must be rejected"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        }
    }

    #[test]
    fn tray_keys_are_independent_and_preserve_future_commands() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        assert!(
            Settings::default()
                .tray_keys()
                .values()
                .all(String::is_empty)
        );
        std::fs::write(&path, "[tray_keys]\ncapture = ''\npin_clipboard = 'Alt-Control-P'\nsettings = 'ctrl-alt-p'\nquit = 'a'\nfuture = 'f3'").unwrap();
        let (mut cfg, errors) = Settings::load(Some(&path));
        assert_eq!(errors.len(), 2);
        assert_eq!(cfg.tray_keys()["pin_clipboard"], "ctrl-alt-p");
        for id in ["capture", "settings", "quit"] {
            assert_eq!(cfg.tray_keys()[id], "");
        }
        cfg.save(&path).unwrap();
        assert!(std::fs::read_to_string(&path).unwrap().contains("future"));
        assert_eq!(Settings::load(Some(&path)).0.tray_keys(), cfg.tray_keys());
        cfg.reset_keys();
        assert_eq!(cfg.tray_keys(), &actions::default_tray_keys());
    }

    #[test]
    fn keys_round_trip_and_per_entry_degrade() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut s = Settings::default();
        s.set_key("copy", "ctrl-b".into());
        s.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[keys]"));
        let (back, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert_eq!(back, s);

        // Hand-edited file: the valid override applies; the invalid
        // keystroke and the unknown id each warn and degrade.
        std::fs::write(
            &path,
            "[keys]\ncopy = \"ctrl-b\"\nsave = \"oops\"\nlegacy = \"ctrl-1\"\n",
        )
        .unwrap();
        let (back, errors) = Settings::load(Some(&path));
        assert_eq!(back.keys().get("copy").unwrap(), "ctrl-b");
        assert_eq!(back.keys().get("save").unwrap(), "ctrl-s");
        assert_eq!(errors.len(), 2);
    }

    #[test]
    fn save_preserves_unknown_keys_entries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "[keys]\nfuture_id = \"ctrl-9\"\n").unwrap();
        Settings::default().save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("future_id"), "unknown ids survive a save");
    }

    #[test]
    fn save_preserves_unknown_keys_and_drops_legacy_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            "[toolbar]\nhidden = [\"pin\"]\n[future_section]\nlanguage = \"de\"\n",
        )
        .unwrap();
        Settings::default().save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("future_section"),
            "unknown sections must survive an edit: {text}"
        );
        assert!(
            !text.contains("hidden"),
            "the legacy key must not survive next to items: {text}"
        );
        assert!(text.contains("items"));
    }

    #[test]
    fn language_ids_round_trip_and_default_is_auto() {
        for language in Language::ALL {
            assert_eq!(Language::from_id(language.id()), Some(language));
        }
        assert_eq!(Language::from_id("unknown"), None);
        assert_eq!(Settings::default().language(), Language::Auto);

        // file round trip + unknown degradation
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut s = Settings::default();
        for language in Language::ALL {
            s.set_language(language);
            s.save(&path).unwrap();
            let (back, errors) = Settings::load(Some(&path));
            assert!(errors.is_empty());
            assert_eq!(back.language(), language);
        }

        std::fs::write(&path, "language = \"klingon\"\n").unwrap();
        let (s, errors) = Settings::load(Some(&path));
        assert_eq!(s.language(), Language::Auto);
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("klingon"));
    }

    #[test]
    fn ocr_settings_round_trip_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut s = Settings::default();
        s.set_ocr_model(OcrModel::Ppocrv5EnMobile);
        s.set_ocr_assume_upright(true);
        s.save(&path).unwrap();
        let (back, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert_eq!(back.ocr_model(), OcrModel::Ppocrv5EnMobile);
        assert!(back.ocr_assume_upright());
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("[ocr]"));
        assert!(text.contains("ppocrv5-en-mobile"));
    }

    #[test]
    fn custom_config_round_trips_and_blank_is_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);

        // absent key = off
        let (fresh, _) = Settings::load(Some(&dir.path().join("nonexistent.toml")));
        assert_eq!(fresh.ocr_custom_config(), None);

        // set → survives a save/load cycle verbatim (trailing spaces
        // from hand edits are trimmed, not preserved)
        let mut s = Settings::default();
        s.set_ocr_custom_config(Some("~/models/ocr.toml  ".into()));
        assert_eq!(s.ocr_custom_config(), Some("~/models/ocr.toml"));
        s.save(&path).unwrap();
        let (back, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert_eq!(back.ocr_custom_config(), Some("~/models/ocr.toml"));

        // blank in the file = off, silently (a deliberate hand edit,
        // not a problem to warn about)
        std::fs::write(&path, "[ocr]\ncustom_config = \"  \"\n").unwrap();
        let (blank, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert_eq!(blank.ocr_custom_config(), None);

        // turning it off in the editor removes the key instead of
        // leaving an empty string behind
        let mut off = back.clone();
        off.set_ocr_custom_config(None);
        off.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("custom_config"), "{text}");
    }

    #[test]
    fn sidebar_collapse_round_trips_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut s = Settings::default();
        s.set_sidebar_collapsed(true);
        s.save(&path).unwrap();
        let (back, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert!(back.sidebar_collapsed());
        // the factory default is expanded, and an absent key loads as
        // expanded (preference files written before the key existed)
        assert!(!Settings::default().sidebar_collapsed());
        let (fresh, _) = Settings::load(Some(&dir.path().join("nonexistent.toml")));
        assert!(!fresh.sidebar_collapsed());
    }

    #[test]
    fn smart_region_round_trips_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut s = Settings::default();
        assert!(s.smart_region());
        s.set_smart_region(false);
        s.save(&path).unwrap();
        let (back, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert!(!back.smart_region());
        assert!(back.capture().a11y_region);
        s.capture_mut().a11y_region = false;
        s.save(&path).unwrap();
        let (disabled, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert!(!disabled.capture().a11y_region);
        assert!(disabled.capture().window_snap);
        // The factory default is enabled, and an absent key (a
        // preference file written before the key existed) loads as
        // enabled — turning the feature off is an explicit act.
        assert!(Settings::default().smart_region());
        let (fresh, _) = Settings::load(Some(&dir.path().join("nonexistent.toml")));
        assert!(fresh.smart_region());
    }

    #[test]
    fn launch_at_login_round_trips_and_defaults_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut s = Settings::default();
        assert!(!s.launch_at_login());
        s.set_launch_at_login(true);
        s.save(&path).unwrap();
        let (back, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert!(back.launch_at_login());
        let (fresh, _) = Settings::load(Some(&dir.path().join("nonexistent.toml")));
        assert!(!fresh.launch_at_login());
    }

    #[test]
    fn annotation_auto_select_round_trips_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut s = Settings::default();
        assert!(s.annotation_auto_select());
        s.set_annotation_auto_select(true);
        s.save(&path).unwrap();
        let (back, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert!(back.annotation_auto_select());
        // The factory default is off (the shipped select-tool
        // behavior), and an absent key (a preference file written
        // before the key existed) loads as off too.
        let (fresh, _) = Settings::load(Some(&dir.path().join("nonexistent.toml")));
        assert!(fresh.annotation_auto_select());
    }

    #[test]
    fn unknown_ocr_model_degrades_to_the_default_with_a_warning() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            "[ocr]\nmodel = \"ppocrv4-en-mobile\"\nassume_upright = true\n",
        )
        .unwrap();
        let (s, errors) = Settings::load(Some(&path));
        assert_eq!(s.ocr_model(), DEFAULT_OCR_MODEL);
        // the toggle is independent of the model id — it survives
        assert!(s.ocr_assume_upright());
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("ppocrv4-en-mobile"));
    }

    #[test]
    fn ocr_save_preserves_unknown_keys_in_the_section() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, "[ocr]\nmodel = \"ppocrv6-tiny\"\ntext_score = 0.7\n").unwrap();
        let mut s = Settings::default();
        s.set_ocr_model(OcrModel::Ppocrv6Medium);
        s.save(&path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("text_score"),
            "unknown [ocr] keys must survive an edit: {text}"
        );
        assert!(text.contains("ppocrv6-medium"));
    }

    #[test]
    fn annotation_colors_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut s = Settings::default();
        s.annotation_colors[2] = 0x123456FF;
        s.save(&path).unwrap();
        let (loaded, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert_eq!(loaded.annotation_colors[2], 0x123456FF);
        // untouched swatches keep the factory values
        assert_eq!(loaded.annotation_colors[0], DEFAULT_ANNOTATION_COLORS[0]);
    }

    #[test]
    fn inline_swatch_preserves_newer_settings_and_rejects_corrupt_documents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let mut current = Settings::default();
        current.set_swatch_color(1, 0x112233ff);
        current.save(&path).unwrap();
        let mut stale = Settings::default();
        stale.set_swatch_color(2, 0xaabbcc00);
        file::save_swatch(&path, 2, stale.annotation_colors()).unwrap();
        let (saved, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty());
        assert_eq!(saved.annotation_colors()[1..3], [0x112233ff, 0xaabbccff]);
        std::fs::write(&path, "[broken").unwrap();
        assert!(file::save_swatch(&path, 2, stale.annotation_colors()).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "[broken");
    }

    #[test]
    fn bad_annotation_colors_degrade_to_the_factory_board() {
        for body in [
            // wrong count
            "[toolbar]\ncolors = [\"#111111\"]\n",
            // not hex
            "[toolbar]\ncolors = [\"red\", \"#FF8A32\", \"#FFD43B\", \"#40C878\", \"#409CFF\", \"#222222\", \"#FFFFFF\"]\n",
            // translucent — exported PNGs must be solid
            "[toolbar]\ncolors = [\"#FF454580\", \"#FF8A32\", \"#FFD43B\", \"#40C878\", \"#409CFF\", \"#222222\", \"#FFFFFF\"]\n",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(FILE_NAME);
            std::fs::write(&path, body).unwrap();
            let (loaded, errors) = Settings::load(Some(&path));
            assert_eq!(loaded.annotation_colors, DEFAULT_ANNOTATION_COLORS);
            assert_eq!(errors.len(), 1, "body: {body}");
        }
    }

    #[test]
    fn expanded_sections_round_trip_and_degrade_invalid_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);

        let mut s = Settings::default();
        s.capture_mut().window_snap = false;
        s.capture_mut().crosshair = true;
        s.capture_mut().size_label = SizeLabelMode::Bounds;
        assert!(!s.capture().loupe_on_select);
        s.capture_mut().loupe = false;
        s.capture_mut().loupe_on_select = true;
        s.capture_mut().loupe_zoom = 6;
        s.capture_mut().loupe_size = LoupeSize::Large;
        s.capture_mut().keep_open_after_copy = true;
        s.capture_mut().keep_open_after_save = true;
        s.capture_mut().double_click_copy = true;
        s.capture_mut().right_click_cancel = true;
        s.capture_mut().reduce_motion = true;

        s.export_mut().set_save_dir(Some("~/Desktop/Shots".into()));
        s.export_mut().auto_save = true;
        s.export_mut().remember_last_dir = true;
        s.export_mut()
            .set_filename_template("Shot_%Y%m%d_{w}x{h}")
            .unwrap();
        s.export_mut().format = ExportFormat::Jpeg;
        s.export_mut().png_compression = PngCompression::Best;
        s.export_mut().jpeg_quality = 82;
        s.export_mut().copy_on_save = true;
        s.export_mut().save_on_copy = true;
        s.export_mut().clipboard_file_uri = true;

        s.annotation_mut().default_color_index = 4;
        s.annotation_mut().highlighter_color_index = 1;
        s.annotation_mut().stroke_width = 7;
        s.annotation_mut().highlighter_width = 36;
        s.annotation_mut().highlighter_blend = ::annotation::HighlightBlend::Translucent;
        s.annotation_mut().mosaic_strength = 28;
        s.annotation_mut().eraser_size = 48;
        s.annotation_mut().text_size = 36;
        s.annotation_mut().number_size = 44;
        s.annotation_mut().number_fill = false;
        s.annotation_mut().number_format = ::annotation::NumberFormat::Roman;
        s.annotation_mut().arrow_style = ::annotation::ArrowStyle::Filled;
        s.annotation_mut().smooth_pencil = false;
        s.annotation_mut().spotlight_opacity = 70;
        s.annotation_mut().spotlight_ellipse = true;
        s.annotation_mut().magnifier_zoom = 4;
        s.annotation_mut().magnifier_ellipse = true;
        s.annotation_mut().magnifier_shadow = true;
        s.annotation_mut().geometry_radius = 12;
        s.annotation_mut().geometry_fill = true;
        s.annotation_mut().text_bold = true;
        s.annotation_mut().text_outline = true;

        s.notify_mut().enabled = false;
        s.notify_mut().on_copy = false;
        s.notify_mut().on_save = true;
        s.notify_mut().on_ocr = false;
        s.notify_mut().on_qr = false;
        s.notify_mut().show_thumbnail = false;
        s.notify_mut().timeout_secs = 5;

        s.pin_mut().zoom_modifier = PinZoomModifier::Ctrl;
        s.pin_mut().opacity_modifier = PinOpacityModifier::Alt;
        s.pin_mut().zoom_step = 20;
        s.pin_mut().opacity = 80;
        s.pin_mut().double_click = PinDoubleClick::Collapse;
        s.pin_mut().show_border = false;
        s.pin_mut().shadow = false;
        s.pin_mut().snap_to_edge = true;
        s.pin_mut().snap_to_pins = false;
        s.pin_mut().max_history = 120;

        s.scroll_mut().default_axis = ScrollAxisSetting::Horizontal;
        s.scroll_mut().max_length = 45_000;
        s.scroll_mut().transparency_mode = ScrollTransparencyMode::Custom;
        s.scroll_mut()
            .set_enter_command(Some("  swaymsg blur disable  ".into()));
        s.scroll_mut()
            .set_exit_command(Some("swaymsg blur enable".into()));
        assert_eq!(
            s.scroll().enter_command.as_deref(),
            Some("swaymsg blur disable")
        );
        s.set_ocr_join_lines(true);

        s.save(&path).unwrap();
        let (back, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "round-trip errors: {errors:?}");
        assert_eq!(back, s);

        // Clearing optional save_dir and scroll custom commands removes the keys
        let mut reset_dir = back.clone();
        reset_dir.export_mut().set_save_dir(None);
        reset_dir.scroll_mut().set_enter_command(Some("   ".into()));
        reset_dir.scroll_mut().set_exit_command(None);
        reset_dir.save(&path).unwrap();
        let saved_text = std::fs::read_to_string(&path).unwrap();
        assert!(!saved_text.contains("save_dir"));
        assert!(!saved_text.contains("enter_command"));
        assert!(!saved_text.contains("exit_command"));

        // Blank custom commands in a hand-edited file normalize to None silently
        std::fs::write(
            &path,
            "[scroll]\ntransparency_mode = \"off\"\nenter_command = \"  \"\nexit_command = \"\"\n",
        )
        .unwrap();
        let (blank_cmds, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "blank command warnings: {errors:?}");
        assert_eq!(
            blank_cmds.scroll().transparency_mode,
            ScrollTransparencyMode::Off
        );
        assert!(blank_cmds.scroll().enter_command.is_none());
        assert!(blank_cmds.scroll().exit_command.is_none());

        // Out-of-range and unknown enum values degrade per-field with warnings
        std::fs::write(
            &path,
            "[capture]\nsize_label = \"nope\"\nloupe_zoom = 99\n\
             [export]\nformat = \"bmp\"\njpeg_quality = 0\nfilename_template = \"../bad\"\n\
             [annotation]\nstroke_width = 99\ndefault_color_index = 20\ngeometry_radius = 99\n\
             [notify]\ntimeout_secs = 99\n\
             [pin]\nzoom_step = 1\nzoom_modifier = \"super\"\nopacity_modifier = \"hyper\"\nopacity = 5\ndouble_click = \"explode\"\nmax_history = 999\n\
             [scroll]\nmax_length = 100\ndefault_axis = \"diagonal\"\ntransparency_mode = \"magic\"\n",
        )
        .unwrap();
        let (degraded, errors) = Settings::load(Some(&path));
        assert_eq!(degraded, Settings::default());
        assert_eq!(errors.len(), 18, "errors: {errors:?}");

        // Loupe zoom upper bound (16) is accepted; 1 and 17 degrade to default.
        std::fs::write(&path, "[capture]\nloupe_zoom = 16\n").unwrap();
        let (maxed, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "errors: {errors:?}");
        assert_eq!(maxed.capture().loupe_zoom, LOUPE_ZOOM_MAX);
        for bad in [1, 17] {
            std::fs::write(&path, format!("[capture]\nloupe_zoom = {bad}\n")).unwrap();
            let (fallback, errors) = Settings::load(Some(&path));
            assert_eq!(fallback.capture().loupe_zoom, 3);
            assert_eq!(errors.len(), 1, "bad={bad}: {errors:?}");
        }
    }

    #[test]
    fn reset_helpers_preserve_cross_page_fields_and_single_keys() {
        let mut s = Settings::default();
        s.capture_mut().reduce_motion = true;
        s.capture_mut().crosshair = true;
        s.capture_mut().loupe_on_select = true;
        s.capture_mut().double_click_copy = true;
        s.set_smart_region(false);
        s.scroll_mut().max_length = 50_000;
        s.scroll_mut().transparency_mode = ScrollTransparencyMode::Custom;
        s.scroll_mut().set_enter_command(Some("echo on".into()));
        s.scroll_mut().set_exit_command(Some("echo off".into()));
        s.record_mut().fps = 120;
        s.record_mut().show_cursor = false;
        s.record_mut().max_duration_secs = 90;
        s.reset_capture_defaults();
        assert!(
            s.capture().reduce_motion,
            "reduce_motion belongs to General and must survive Capture reset"
        );
        assert!(!s.capture().crosshair);
        assert!(!s.capture().loupe_on_select);
        assert!(!s.capture().double_click_copy);
        assert!(s.smart_region());
        assert_eq!(s.scroll().max_length, 20_000);
        assert_eq!(s.scroll().transparency_mode, ScrollTransparencyMode::Auto);
        assert!(s.scroll().enter_command.is_none());
        assert!(s.scroll().exit_command.is_none());
        assert_eq!(s.record().fps, 120);
        assert!(!s.record().show_cursor);
        assert_eq!(s.record().max_duration_secs, 90);

        s.set_key("copy", "ctrl-shift-c".into());
        s.set_key("save", "ctrl-shift-s".into());
        s.reset_key("copy");
        assert_eq!(s.keys().get("copy").map(String::as_str), Some("ctrl-c"));
        assert_eq!(
            s.keys().get("save").map(String::as_str),
            Some("ctrl-shift-s")
        );

        s.set_ocr_model(OcrModel::Ppocrv6Medium);
        s.set_ocr_assume_upright(true);
        s.set_ocr_join_lines(true);
        s.set_ocr_custom_config(Some("~/custom.toml".into()));
        s.reset_ocr_defaults();
        assert_eq!(s.ocr_model(), DEFAULT_OCR_MODEL);
        assert!(!s.ocr_assume_upright());
        assert!(!s.ocr_join_lines());
        assert!(s.ocr_custom_config().is_none());
    }

    #[test]
    fn record_settings_parse_validate_and_preserve_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");

        let (defaults, errs) = Settings::load(Some(&path));
        assert!(errs.is_empty());
        assert_eq!(defaults.record().fps, 60);
        assert!(defaults.record().show_cursor);
        assert!(defaults.record().draggable);
        assert_eq!(defaults.record().max_duration_secs, 0);

        std::fs::write(
            &path,
            "[record]\nfps = 30\nshow_cursor = false\nmax_duration_secs = 120\nfuture_knob = \"keep\"\n",
        )
        .unwrap();
        let (mut loaded, errs) = Settings::load(Some(&path));
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(loaded.record().fps, 30);
        assert!(!loaded.record().show_cursor);
        assert_eq!(loaded.record().max_duration_secs, 120);

        loaded.record_mut().draggable = false;
        loaded.record_mut().fps = 120;
        loaded.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("future_knob = \"keep\""), "{saved}");
        let (reloaded, errs) = Settings::load(Some(&path));
        assert!(errs.is_empty(), "{errs:?}");
        assert_eq!(reloaded.record().fps, 120);
        assert!(!reloaded.record().draggable);
        assert!(!reloaded.record().show_cursor);
        assert_eq!(reloaded.record().max_duration_secs, 120);

        std::fs::write(&path, "[record]\nfps = 999\nmax_duration_secs = -5\n").unwrap();
        let (bad, errs) = Settings::load(Some(&path));
        assert_eq!(bad.record().fps, 60);
        assert_eq!(bad.record().max_duration_secs, 0);
        assert_eq!(errs.len(), 2, "{errs:?}");
    }

    #[test]
    fn example_settings_file_parses_cleanly_to_factory_defaults() {
        let path = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/settings.example.toml"
        ));
        let (loaded, errors) = Settings::load(Some(path));
        assert!(
            errors.is_empty(),
            "example file had load errors: {errors:?}"
        );
        assert_eq!(loaded, Settings::default());
    }

    #[test]
    fn custom_actions_round_trip_with_toolbar_items_and_drop_in_separation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        let drop_in_dir = actions_dir(dir.path()).join("r2");
        std::fs::create_dir_all(&drop_in_dir).unwrap();
        std::fs::write(
            drop_in_dir.join("action.toml"),
            "name = \"R2 Drop-In\"\nicon = \"icon.svg\"\ncommand = \"./upload.sh\"\nshortcut = \"alt-r\"\n",
        )
        .unwrap();

        let mut s = Settings::default();
        s.upsert_custom_action(
            None,
            CustomAction {
                id: "picgo".into(),
                name: "Upload PicGo".into(),
                icon: "cloud-upload".into(),
                command: "picgo upload \"$SHOTORI_IMAGE_PATH\"".into(),
                working_dir: None,
                input: CustomActionInput::File,
                source: CustomActionSource::Annotated,
                output: CustomActionOutput::CopyText,
                close_overlay: true,
                timeout_secs: 45,
                shortcut: Some("ctrl-u".into()),
                origin: CustomActionOrigin::Settings,
            },
        );
        s.set_row(vec![
            ToolbarItem::Button(ToolbarButton::Copy),
            ToolbarItem::Custom("picgo".into()),
            ToolbarItem::Custom("r2".into()),
            ToolbarItem::Custom("missing".into()),
        ]);
        // Only resolved custom actions count toward row1_button_count (before reload, "r2" isn't loaded yet).
        assert_eq!(s.row1_button_count(), 2);

        s.save(&path).unwrap();
        let raw_saved = std::fs::read_to_string(&path).unwrap();
        assert!(raw_saved.contains("[[custom_actions]]"));
        assert!(raw_saved.contains("\"custom:picgo\""));

        let (mut loaded, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "errors: {errors:?}");
        assert_eq!(loaded.custom_actions().len(), 2);
        assert_eq!(loaded.custom_action("picgo").unwrap().timeout_secs, 45);
        assert!(loaded.custom_action("r2").unwrap().origin.is_drop_in());
        // Copy + picgo + r2 = 3 resolved buttons ("missing" excluded from width basis).
        assert_eq!(loaded.row1_button_count(), 3);

        // Saving again must NOT duplicate drop-in actions into settings.toml.
        loaded.save(&path).unwrap();
        let saved_again = std::fs::read_to_string(&path).unwrap();
        assert!(!saved_again.contains("R2 Drop-In"));

        // Removing an inline custom action also cleans its slot out of the toolbar row.
        loaded.remove_custom_action("picgo");
        assert!(loaded.custom_action("picgo").is_none());
        assert!(!loaded.row().contains(&ToolbarItem::Custom("picgo".into())));
    }

    #[test]
    fn retired_capture_effect_does_not_affect_scroll_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        std::fs::write(
            &path,
            r#"[capture]
disable_transparency = true
window_snap = false
future_option = 123
[scroll]
transparency_mode = "custom"
enter_command = "begin"
exit_command = "end"
"#,
        )
        .unwrap();
        let (settings, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "{errors:?}");
        assert!(!settings.capture().window_snap);
        assert_eq!(
            settings.scroll().transparency_mode,
            ScrollTransparencyMode::Custom
        );
        assert_eq!(settings.scroll().enter_command.as_deref(), Some("begin"));
        assert_eq!(settings.scroll().exit_command.as_deref(), Some("end"));
        settings.save(&path).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("disable_transparency"));
        assert!(saved.contains("future_option = 123"));
        assert_eq!(Settings::load(Some(&path)).0, settings);
    }
}
