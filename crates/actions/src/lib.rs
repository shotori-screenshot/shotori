//! Shortcut vocabulary shared by configuration and native keyboard hosts.
use std::collections::BTreeMap;
use std::path::Path;

/// All system-wide bindings are opt-in.
pub const TRAY_KEYS: &[&str] = &[
    "capture",
    "pin_clipboard",
    "restore_pin",
    "screenshot_history",
    "pin_history",
    "settings",
    "quit",
];

pub fn default_tray_keys() -> BTreeMap<String, String> {
    TRAY_KEYS
        .iter()
        .map(|&id| (id.into(), String::new()))
        .collect()
}

/// A global binding consumes input even while another app has focus.
pub fn tray_chord(source: &str) -> Option<String> {
    let chord = normalized_chord(source)?;
    let parsed = parse_keystroke(&chord).ok()?;
    let m = parsed.modifiers;
    let key = parsed.key.as_str();
    let function = key.starts_with('f') && key.len() > 1;
    let modified = m.control || m.alt;
    let simple = key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric();
    (!m.function && !m.platform && (function || (modified && simple))).then_some(chord)
}

/// Capture & exit shortcuts: `(settings id, factory keystroke)`, in display order.
pub const CAPTURE_KEYS: &[(&str, &str)] = &[
    ("copy", "ctrl-c"),
    ("save", "ctrl-s"),
    ("pin", "ctrl-p"),
    ("ocr", "ctrl-o"),
    ("qr", "ctrl-q"),
    // Fold the selection into a long screenshot as the
    // user scrolls it (plain keys are all annotation tools, hence ctrl-l)
    ("scroll", "ctrl-l"),
    ("record", "ctrl-r"),
    #[cfg(target_os = "linux")]
    ("collage", "ctrl-j"),
    ("select_screen", "ctrl-a"),
    // the conventional accelerator; the toolbar's gear button
    // dispatches the same action
    ("settings", "ctrl-,"),
];

/// Annotation tool & canvas-editing shortcuts: `(settings id, factory keystroke)`.
pub const ANNOTATION_KEYS: &[(&str, &str)] = &[
    ("tool_select", "v"),
    ("tool_rectangle", "r"),
    ("tool_ellipse", "e"),
    ("tool_line", "l"),
    ("tool_polyline", "p"),
    ("tool_arrow", "a"),
    ("tool_number", "n"),
    ("tool_pencil", "b"),
    ("tool_highlighter", "h"),
    ("tool_mosaic", "m"),
    ("tool_magnifier", "g"),
    ("tool_spotlight", "shift-h"),
    ("tool_eraser", "d"),
    ("tool_text", "t"),
    ("undo", "ctrl-z"),
    ("redo", "ctrl-y"),
    ("delete", "delete"),
    ("clear", "ctrl-shift-delete"),
];

/// Selection fine-tuning shortcuts: `(settings id, factory keystroke)`.
/// One edge per binding — the arrow picks the edge, the modifier the
/// direction — following the Snipaste/PixPin "corresponding boundary"
/// convention (Ctrl+→ pushes the RIGHT edge out by 1 px). Shrink rides
/// on Ctrl+Shift rather than bare Shift because Shift+arrows already
/// nudge the whole selection by 10 px (fixed, see
/// the canvas fallback), and that muscle memory must survive.
pub const SELECTION_KEYS: &[(&str, &str)] = &[
    ("expand_left", "ctrl-left"),
    ("shrink_left", "ctrl-shift-left"),
    ("expand_right", "ctrl-right"),
    ("shrink_right", "ctrl-shift-right"),
    ("expand_top", "ctrl-up"),
    ("shrink_top", "ctrl-shift-up"),
    ("expand_bottom", "ctrl-down"),
    ("shrink_bottom", "ctrl-shift-down"),
];

/// Every configurable overlay command: `(settings id, shared
/// factory keystroke)`, in display order (`CAPTURE_KEYS`, `SELECTION_KEYS`,
/// then `ANNOTATION_KEYS`). The settings page lists these; settings.toml
/// `[keys]` overrides entries by id. macOS replaces the exit family's
/// shared Command chords with Option through [`factory_key`]. `escape`
/// (quit the overlay) and `enter` (secondary copy) stay fixed conventions
/// and are deliberately not listed — the escape hatch must survive every
/// rebinding, and the recorder refuses both anyway ([`RESERVED_KEYS`]).
pub const CONFIGURABLE_KEYS: &[(&str, &str)] = &{
    let groups = [CAPTURE_KEYS, SELECTION_KEYS, ANNOTATION_KEYS];
    let mut keys = [("", ""); CAPTURE_KEYS.len() + SELECTION_KEYS.len() + ANNOTATION_KEYS.len()];
    let mut group = 0;
    let mut pos = 0;
    while group < groups.len() {
        let mut index = 0;
        while index < groups[group].len() {
            keys[pos] = groups[group][index];
            pos += 1;
            index += 1;
        }
        group += 1;
    }
    keys
};

/// Keystrokes the shortcut editor refuses (the overlay's
/// muscle-memory keys): escape must keep quitting the overlay — and is
/// what cancels a recording — and enter stays the secondary copy
/// trigger. Bare modifier presses never reach this check (the recorder
/// waits them out while a chord is being typed).
pub const RESERVED_KEYS: &[&str] = &["escape", "enter"];

/// macOS factory keystrokes for the exits whose Command form belongs
/// to AppKit's standard menus: ⌘O Open, ⌘P Print, ⌘Q Quit, plus ⌘L.
/// The Option family replaces them so the overlay never steals a
/// system convention; every other factory chord is shared.
#[cfg(any(test, target_os = "macos"))]
const MACOS_KEYS: &[(&str, &str)] = &[
    ("pin", "alt-p"),
    ("ocr", "alt-o"),
    ("qr", "alt-q"),
    ("scroll", "alt-l"),
];

fn shared_factory_key(id: &str) -> Option<&'static str> {
    CONFIGURABLE_KEYS
        .iter()
        .find(|(key, _)| *key == id)
        .map(|(_, key)| *key)
}

/// Older settings writers expanded every default into the file. A partial
/// table, an alias such as "cmd-p", or a chord saved by the new editor is
/// an explicit choice. Only upgrade the literal defaults in a legacy set.
#[cfg(any(test, target_os = "macos"))]
pub fn upgrade_macos_keys<'a>(
    keys: &mut BTreeMap<String, String>,
    custom: impl Iterator<Item = &'a str>,
    migrated: bool,
) {
    // Match the capture group written before recording shipped. Using the
    // current registry here would stop matching old files as we add actions.
    let legacy = !migrated
        && [
            "copy",
            "save",
            "pin",
            "ocr",
            "qr",
            "scroll",
            "select_screen",
            "settings",
        ]
        .iter()
        .all(|id| keys.contains_key(*id));
    if !legacy && MACOS_KEYS.iter().all(|(id, _)| keys.contains_key(*id)) {
        return;
    }
    let claimed: std::collections::BTreeSet<_> = keys
        .iter()
        .filter(|(id, _)| shared_factory_key(id).is_some())
        .filter_map(|(_, chord)| normalized_chord(chord))
        .chain(custom.filter_map(normalized_chord))
        .collect();
    for &(id, option) in MACOS_KEYS {
        let Some(command) = shared_factory_key(id) else {
            continue;
        };
        match keys.get(id) {
            Some(key) if legacy && key == command && !claimed.contains(option) => {
                keys.insert(id.to_owned(), option.to_owned());
            }
            // Even a profile with no [keys] can have an actions/ manifest.
            // Keep the old default available unless both choices are taken.
            None if claimed.contains(option) && !claimed.contains(command) => {
                keys.insert(id.to_owned(), command.to_owned());
            }
            _ => {}
        }
    }
}

/// Platform factory keystroke for `id`: Option chords for the exit
/// family on macOS, the shared table elsewhere.
pub fn factory_key(id: &str) -> Option<&'static str> {
    #[cfg(target_os = "macos")]
    if let Some(&(_, key)) = MACOS_KEYS.iter().find(|(key, _)| *key == id) {
        return Some(key);
    }
    shared_factory_key(id)
}

pub fn default_keys() -> BTreeMap<String, String> {
    CONFIGURABLE_KEYS
        .iter()
        .map(|&(id, shared)| {
            let factory = factory_key(id).unwrap_or(shared);
            (id.to_owned(), factory.to_owned())
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub platform: bool,
    pub function: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keystroke {
    pub modifiers: Modifiers,
    pub key: String,
}
#[derive(Debug)]
pub struct InvalidKeystrokeError;

pub fn parse_keystroke(source: &str) -> Result<Keystroke, InvalidKeystrokeError> {
    let mut m = Modifiers::default();
    let normalized = source.to_lowercase();
    let mut key = normalized.as_str();
    while key != "-"
        && let Some((head, tail)) = key.split_once('-')
    {
        let flag = match head {
            // The AppKit host accepts Command and Control for the same
            // accelerator. Collapse aliases before detecting collisions.
            "ctrl" | "control" | "secondary" => &mut m.control,
            "cmd" | "super" if cfg!(target_os = "macos") => &mut m.control,
            "alt" | "option" => &mut m.alt,
            "super" | "cmd" | "win" => &mut m.platform,
            "shift" => &mut m.shift,
            "fn" => &mut m.function,
            _ => return Err(InvalidKeystrokeError),
        };
        if *flag {
            return Err(InvalidKeystrokeError);
        }
        *flag = true;
        key = tail;
    }
    if key.is_empty() || key.contains(char::is_whitespace) {
        return Err(InvalidKeystrokeError);
    }
    Ok(Keystroke::from_event(key, m))
}
impl Keystroke {
    /// Match the settings recorder and native hosts even when one reports a
    /// shifted punctuation glyph and another reports the unmodified key.
    pub fn from_event(key: &str, modifiers: Modifiers) -> Self {
        let lowered = key.to_lowercase();
        let key = match lowered.as_str() {
            " " => "space",
            "arrowleft" => "left",
            "arrowright" => "right",
            "arrowup" => "up",
            "arrowdown" => "down",
            "return" | "kp_enter" => "enter",
            "iso_left_tab" => "tab",
            "page_up" => "pageup",
            "page_down" => "pagedown",
            "{" if modifiers.shift => "[",
            "}" if modifiers.shift => "]",
            "+" if modifiers.shift => "=",
            "_" if modifiers.shift => "-",
            "<" if modifiers.shift => ",",
            ">" if modifiers.shift => ".",
            other => other,
        };
        Self {
            key: key.to_owned(),
            modifiers,
        }
    }
}

pub fn keystroke_releases(chord: &str, keystroke: &Keystroke) -> bool {
    parse_keystroke(chord).is_ok_and(|parsed| parsed.key == keystroke.key)
}
pub fn keystroke_valid(keystroke: &str) -> bool {
    normalized_chord(keystroke).is_some()
}

pub fn normalized_chord(source: &str) -> Option<String> {
    let parsed = parse_keystroke(source).ok()?;
    // Native sessions receive Ctrl (including Command on macOS), Alt and
    // Shift. A binding requiring an unreported modifier can never fire.
    if parsed.modifiers.function || parsed.modifiers.platform {
        return None;
    }
    let key = parsed.key.as_str();
    let valid = key.chars().count() == 1
        || key.strip_prefix('f').is_some_and(|n| {
            !n.starts_with(['0', '+']) && n.parse::<u8>().is_ok_and(|i| (1..=24).contains(&i))
        })
        || matches!(
            key,
            "escape"
                | "enter"
                | "space"
                | "tab"
                | "backspace"
                | "delete"
                | "insert"
                | "home"
                | "end"
                | "pageup"
                | "pagedown"
                | "up"
                | "down"
                | "left"
                | "right"
                | "menu"
        );
    valid.then(|| canonical_chord(&parsed))
}

/// Canonical stored form of a captured chord (`"ctrl-alt-p"`).
pub fn canonical_chord(keystroke: &Keystroke) -> String {
    let mut chord = String::new();
    let m = &keystroke.modifiers;
    if m.control {
        chord.push_str("ctrl-");
    }
    if m.alt {
        chord.push_str("alt-");
    }
    if m.platform {
        chord.push_str("super-");
    }
    if m.shift {
        chord.push_str("shift-");
    }
    if m.function {
        chord.push_str("fn-");
    }
    chord.push_str(&keystroke.key);
    chord
}

/// Resolve the user's `[keys]` overrides against the factory defaults.
/// Unknown ids, unparseable keystrokes, reserved keys and duplicate
/// bindings all degrade to the default with a warning — the same
/// contract as unknown toolbar ids (a hand-edit, or a file written by
/// a different shotori version, never bricks the shortcuts).
pub fn resolve_keys(
    path: &Path,
    overrides: &BTreeMap<String, String>,
    errors: &mut Vec<String>,
) -> BTreeMap<String, String> {
    let mut issues = KeyDiagnostics::default();
    let keys = resolve_keys_with_custom(path, overrides, std::iter::empty(), &mut issues);
    errors.extend(issues.errors);
    errors.extend(issues.warnings);
    keys
}

/// A canvas override is intentional after confirmation. A rejected binding
/// must stay editable and must never be silently written back as its fallback.
#[derive(Default, Debug)]
pub struct KeyDiagnostics {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Consider custom commands when choosing a new shortcut for older profiles.
/// Existing explicit bindings still use the normal conflict resolution below.
pub fn resolve_keys_with_custom<'a>(
    path: &Path,
    overrides: &BTreeMap<String, String>,
    custom: impl Iterator<Item = &'a str>,
    issues: &mut KeyDiagnostics,
) -> BTreeMap<String, String> {
    let KeyDiagnostics { errors, warnings } = issues;
    let mut keys = default_keys();
    let mut valid = Vec::new();
    for (id, keystroke) in overrides {
        let Some(&(static_id, shared)) = CONFIGURABLE_KEYS.iter().find(|(k, _)| *k == id) else {
            warnings.push(format!(
                "{}: unknown shortcut {id:?} (skipped; known ids: {})",
                path.display(),
                known_key_ids()
            ));
            continue;
        };
        let factory = factory_key(static_id).unwrap_or(shared);
        // If every alternative was taken during migration, a saved empty
        // binding keeps the toolbar action available without stealing a key.
        if static_id == "collage" && keystroke.is_empty() {
            valid.push((static_id, String::new(), factory));
            continue;
        }
        let Some(keystroke) = normalized_chord(keystroke) else {
            errors.push(format!(
                "{}: shortcut {id} = {keystroke:?} is not a valid keystroke (using {factory:?})",
                path.display()
            ));
            continue;
        };
        if RESERVED_KEYS.contains(&keystroke.as_str()) {
            errors.push(format!(
                "{}: shortcut {id} = {keystroke:?} is reserved (using {factory:?})",
                path.display()
            ));
            continue;
        }
        valid.push((static_id, keystroke, factory));
    }
    if cfg!(target_os = "linux") && !overrides.contains_key("collage") {
        // Ctrl+J was available to both built-ins and custom commands before
        // collage shipped. Claim only a free chord, including for drop-ins
        // installed without a settings file.
        let claimed: std::collections::BTreeSet<_> = valid
            .iter()
            .map(|(_, chord, _)| chord.clone())
            .chain(custom.filter_map(normalized_chord))
            .collect();
        if claimed.contains("ctrl-j") {
            let alternate = ["ctrl-shift-j", "ctrl-alt-j", "ctrl-alt-shift-j"]
                .into_iter()
                .find(|chord| !claimed.contains(*chord))
                .unwrap_or_default();
            valid.push(("collage", alternate.to_owned(), "ctrl-j"));
        }
    }
    // A rejected override reclaims its factory key, which may invalidate
    // an earlier override. Recheck until stable so cycles (swaps) still work.
    loop {
        let mut claimed = BTreeMap::new();
        for &(id, shared) in CONFIGURABLE_KEYS {
            if !valid.iter().any(|(vid, _, _)| *vid == id) {
                let factory = factory_key(id).unwrap_or(shared);
                claimed.insert(factory.to_owned(), id);
            }
        }
        let before = valid.len();
        valid.retain(|(id, chord, factory)| {
            if let Some(other) = claimed.get(chord) {
                errors.push(format!(
                    "{}: shortcuts {id} and {other} share {chord:?} — {id} keeps {factory:?}",
                    path.display()
                ));
                return false;
            }
            claimed.insert(chord.clone(), *id);
            true
        });
        if valid.len() == before {
            break;
        }
    }
    for (id, chord, _) in valid {
        if shadows_canvas_key(&chord) {
            warnings.push(format!(
                "{}: shortcut {id} overrides canvas binding {chord:?}",
                path.display()
            ));
        }
        keys.insert(id.to_owned(), chord);
    }
    keys
}

/// Human-facing chord: `"ctrl-,"` → `"Ctrl+,"`, `"alt-escape"` →
/// `"Alt+Esc"`. Parses first so the `-` key (`"ctrl--"`) splits right.
/// On macOS the primary accelerator is Command, shown with the native
/// menu glyphs in Apple's order (`⌥⇧⌘`).
pub fn pretty_keystroke(keystroke: &str) -> String {
    let Ok(parsed) = parse_keystroke(keystroke) else {
        return keystroke.to_owned();
    };
    let m = &parsed.modifiers;
    if cfg!(target_os = "macos") {
        let mut text = String::new();
        if m.alt {
            text.push('⌥');
        }
        if m.shift {
            text.push('⇧');
        }
        if m.control {
            text.push('⌘');
        }
        if m.platform {
            text.push_str("Super");
        }
        if m.function {
            text.push_str("Fn");
        }
        text.push_str(&pretty_key(&parsed.key));
        return text;
    }
    let mut parts: Vec<String> = Vec::new();
    if m.control {
        parts.push("Ctrl".into());
    }
    if m.alt {
        parts.push("Alt".into());
    }
    if m.platform {
        parts.push("Super".into());
    }
    if m.shift {
        parts.push("Shift".into());
    }
    if m.function {
        parts.push("Fn".into());
    }
    parts.push(pretty_key(&parsed.key));
    parts.join("+")
}

fn pretty_key(key: &str) -> String {
    match key {
        "escape" => "Esc".into(),
        "space" => "Space".into(),
        "pageup" => "PageUp".into(),
        "pagedown" => "PageDown".into(),
        single if single.chars().count() == 1 => single.to_uppercase(),
        other => {
            let mut c = other.chars();
            match c.next() {
                Some(first) => first.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        }
    }
}

/// All valid shortcut ids, comma-joined for error messages.
fn known_key_ids() -> String {
    CONFIGURABLE_KEYS
        .iter()
        .map(|(id, _)| *id)
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn shadows_canvas_key(chord: &str) -> bool {
    matches!(
        chord,
        "left"
            | "right"
            | "up"
            | "down"
            | "shift-left"
            | "shift-right"
            | "shift-up"
            | "shift-down"
            | "ctrl-d"
            | "ctrl-]"
            | "ctrl-["
            | "ctrl-shift-]"
            | "ctrl-shift-["
            | "["
            | "]"
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registry_groups_and_aliases() {
        let grouped: Vec<_> = CAPTURE_KEYS
            .iter()
            .chain(SELECTION_KEYS.iter())
            .chain(ANNOTATION_KEYS.iter())
            .copied()
            .collect();
        assert_eq!(
            grouped.as_slice(),
            CONFIGURABLE_KEYS,
            "CAPTURE_KEYS + SELECTION_KEYS + ANNOTATION_KEYS must match CONFIGURABLE_KEYS"
        );

        assert_eq!(
            normalized_chord("secondary-Shift-X").as_deref(),
            Some("ctrl-shift-x")
        );
        assert!(normalized_chord("ctrl-ctrl-x").is_none());
        assert!(normalized_chord("f24").is_some());
        for invalid in ["f0", "f25", "f01", "ctrl-f+1"] {
            assert!(normalized_chord(invalid).is_none());
        }
        assert_eq!(normalized_chord("ctrl--").as_deref(), Some("ctrl--"));
        #[cfg(target_os = "macos")]
        {
            assert_eq!(pretty_keystroke("ctrl-,"), "⌘,");
            assert_eq!(pretty_keystroke("shift-h"), "⇧H");
            assert_eq!(pretty_keystroke("ctrl-shift-delete"), "⇧⌘Delete");
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert_eq!(pretty_keystroke("ctrl-,"), "Ctrl+,");
            assert_eq!(pretty_keystroke("shift-h"), "Shift+H");
            assert_eq!(pretty_keystroke("ctrl-shift-delete"), "Ctrl+Shift+Delete");
        }
    }

    #[test]
    fn recorded_modifiers_and_key_names_match_native_events() {
        for (key, chord) in [
            ("H", "shift-h"),
            ("ArrowUp", "shift-up"),
            ("{", "shift-["),
            ("Enter", "shift-enter"),
        ] {
            let stroke = Keystroke::from_event(
                key,
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            );
            assert_eq!(canonical_chord(&stroke), chord);
            assert_eq!(normalized_chord(chord).as_deref(), Some(chord));
        }
        assert!(normalized_chord("fn-h").is_none());
        #[cfg(not(target_os = "macos"))]
        assert!(normalized_chord("super-h").is_none());
    }

    #[test]
    fn resolve_applies_overrides_and_degrades_garbage() {
        let mut overrides = default_keys();
        overrides.insert("copy".into(), "ctrl-b".into());
        overrides.insert("save".into(), "not a key!!".into());
        overrides.insert("legacy".into(), "ctrl-1".into()); // unknown id
        overrides.insert("ocr".into(), "escape".into()); // reserved
        let mut errors = Vec::new();
        let keys = resolve_keys(Path::new("s.toml"), &overrides, &mut errors);
        assert_eq!(keys.get("copy").unwrap(), "ctrl-b");
        assert_eq!(keys.get("save").unwrap(), "ctrl-s", "invalid → default");
        assert_eq!(
            keys.get("ocr").unwrap(),
            factory_key("ocr").unwrap(),
            "reserved → default"
        );
        assert_eq!(
            keys.get("pin").unwrap(),
            factory_key("pin").unwrap(),
            "untouched → default"
        );
        assert_eq!(errors.len(), 3, "one warning per degraded entry");
    }

    #[test]
    fn resolve_rejects_two_commands_on_one_keystroke_and_allows_swaps() {
        let mut overrides = default_keys();
        overrides.insert("save".into(), "ctrl-c".into()); // copy keeps ctrl-c
        let mut errors = Vec::new();
        let keys = resolve_keys(Path::new("s.toml"), &overrides, &mut errors);
        assert_eq!(keys.get("save").unwrap(), "ctrl-s");
        assert_eq!(errors.len(), 1);

        // Partial table clashing with an untouched default also warns & degrades
        let mut partial = std::collections::BTreeMap::new();
        partial.insert("save".into(), "ctrl-c".into());
        let mut errors = Vec::new();
        let keys = resolve_keys(Path::new("s.toml"), &partial, &mut errors);
        assert_eq!(keys.get("save").unwrap(), "ctrl-s");
        assert_eq!(errors.len(), 1);

        // Swapping two commands cleanly works without false-positive clash
        let mut swap = std::collections::BTreeMap::new();
        swap.insert("copy".into(), "ctrl-s".into());
        swap.insert("save".into(), "ctrl-c".into());
        let mut errors = Vec::new();
        let keys = resolve_keys(Path::new("s.toml"), &swap, &mut errors);
        assert_eq!(keys.get("copy").unwrap(), "ctrl-s");
        assert_eq!(keys.get("save").unwrap(), "ctrl-c");
        assert!(errors.is_empty(), "unexpected swap errors: {errors:?}");
    }

    #[test]
    fn canvas_conflicts_warn_without_disabling_aliases_or_explicit_overrides() {
        for chord in ["left", "shift-down", "ctrl-d", "[", "shift-ctrl-]"] {
            let mut errors = Vec::new();
            let keys = resolve_keys(
                Path::new("s.toml"),
                &[("copy".into(), chord.into())].into(),
                &mut errors,
            );
            assert_eq!(errors.len(), 1, "{chord}");
            assert!(super::shadows_canvas_key(&keys["copy"]));
        }
        for chord in [
            "backspace",
            "ctrl-shift-z",
            "ctrl-shift-backspace",
            "alt-left",
        ] {
            assert!(!super::shadows_canvas_key(chord));
        }
    }

    #[test]
    fn rejected_overrides_reclaim_their_factory_chords() {
        let mut errors = Vec::new();
        let pin_factory = factory_key("pin").expect("pin factory");
        let keys = resolve_keys(
            Path::new("s.toml"),
            &[
                ("copy".into(), "ctrl-s".into()),
                ("save".into(), pin_factory.into()),
            ]
            .into(),
            &mut errors,
        );
        assert_eq!(keys, default_keys());
        assert_eq!(errors.len(), 2);
    }

    #[test]
    fn every_factory_keystroke_parses_and_is_free_of_reserved_clashes() {
        let keys = default_keys();
        for (id, keystroke) in &keys {
            assert!(keystroke_valid(keystroke), "{id}: factory {keystroke:?}");
            assert!(
                !RESERVED_KEYS.contains(&keystroke.as_str()),
                "{id}: factory {keystroke:?} is reserved"
            );
        }
        // and no two factories collide with each other
        let unique: std::collections::BTreeSet<_> = keys.values().collect();
        assert_eq!(unique.len(), keys.len());
    }

    #[test]
    fn exit_defaults_and_explicit_command_bindings_are_distinct() {
        let mut overrides = BTreeMap::new();
        for (id, letter) in [("pin", "p"), ("ocr", "o"), ("qr", "q"), ("scroll", "l")] {
            let modifier = if cfg!(target_os = "macos") {
                "alt"
            } else {
                "ctrl"
            };
            let expected = format!("{modifier}-{letter}");
            assert_eq!(factory_key(id), Some(expected.as_str()));
            assert_eq!(default_keys()[id], expected);
            overrides.insert(id.to_owned(), format!("ctrl-{letter}"));
        }
        let mut errors = Vec::new();
        let keys = resolve_keys(Path::new("s.toml"), &overrides, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        for (id, value) in overrides {
            assert_eq!(keys[&id], value);
        }
    }

    #[test]
    fn macos_upgrade_preserves_aliases_explicit_keys_and_claimed_options() {
        let mut keys: BTreeMap<String, String> = CONFIGURABLE_KEYS
            .iter()
            .map(|&(id, chord)| (id.to_owned(), chord.to_owned()))
            .collect();
        let original = keys.clone();
        upgrade_macos_keys(&mut keys, std::iter::empty(), false);
        for &(id, value) in MACOS_KEYS {
            assert_eq!(keys[id], value);
        }

        let mut saved = original.clone();
        upgrade_macos_keys(&mut saved, std::iter::empty(), true);
        assert_eq!(saved, original);

        let mut legacy = original;
        legacy.insert("save".into(), "Option-P".into());
        legacy.insert("qr".into(), "cmd-q".into());
        upgrade_macos_keys(&mut legacy, ["ALT-o"].into_iter(), false);
        assert_eq!(legacy["save"], "Option-P");
        assert_eq!(legacy["pin"], "ctrl-p");
        assert_eq!(legacy["ocr"], "ctrl-o");
        assert_eq!(legacy["qr"], "cmd-q");
        assert_eq!(legacy["scroll"], "alt-l");
        let mut errors = Vec::new();
        legacy.insert("qr".into(), "ctrl-q".into());
        let resolved = resolve_keys(Path::new("s.toml"), &legacy, &mut errors);
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(resolved["pin"], "ctrl-p");
        assert_eq!(resolved["save"], "alt-p");
    }

    #[test]
    fn macos_partial_tables_and_drop_ins_keep_their_shortcuts() {
        let mut explicit: BTreeMap<_, _> = MACOS_KEYS
            .iter()
            .map(|&(id, _)| (id.to_owned(), shared_factory_key(id).unwrap().to_owned()))
            .collect();
        let original = explicit.clone();
        upgrade_macos_keys(&mut explicit, std::iter::empty(), false);
        assert_eq!(explicit, original);

        let mut keys = BTreeMap::from([
            ("pin".into(), "ctrl-p".into()),
            ("save".into(), "alt-o".into()),
        ]);
        upgrade_macos_keys(&mut keys, ["option-q"].into_iter(), false);
        assert_eq!(keys["pin"], "ctrl-p");
        assert_eq!(keys["ocr"], "ctrl-o");
        assert_eq!(keys["qr"], "ctrl-q");
        assert!(!keys.contains_key("scroll"));
    }

    #[test]
    fn selection_keys_never_collide_with_the_fixed_nudge_arrows() {
        // Plain and Shift-modified arrows belong to the fixed selection
        // nudge (the canvas fallback); a configurable binding
        // registered later would silently shadow them and turn a 10 px
        // move into a 1 px resize.
        for (id, keystroke) in SELECTION_KEYS.iter().copied() {
            let bare = ["left", "right", "up", "down"];
            assert!(
                !bare.contains(&keystroke)
                    && !bare.iter().any(|k| keystroke == format!("shift-{k}")),
                "{id}: factory {keystroke:?} shadows the nudge arrows"
            );
        }
    }

    #[test]
    fn keystroke_releases_matches_main_key_even_after_modifiers_lift() {
        // the overlay's key-up hook closes the undo gesture with this:
        // both releasing the full chord and releasing the main key after
        // lifting Ctrl/Alt/Shift must match, while unrelated keys do not.
        for (id, chord) in SELECTION_KEYS
            .iter()
            .copied()
            .chain([("rebound", "alt-l"), ("rebound_shift", "ctrl-shift-h")])
        {
            let full = parse_keystroke(chord).expect("chords parse");
            assert!(keystroke_releases(chord, &full), "{id}: full chord");
            let mut bare = full.clone();
            bare.modifiers = Default::default();
            assert!(
                keystroke_releases(chord, &bare),
                "{id}: main key released after modifiers lifted"
            );
            let mut other_key = full;
            other_key.key = "x".into();
            assert!(
                !keystroke_releases(chord, &other_key),
                "{id}: unrelated key must not match"
            );
        }
        assert!(
            !keystroke_releases("ctrl-alt-oops-", &Keystroke::default()),
            "garbage chord"
        );
    }

    #[test]
    fn actions_module_remains_dependency_free_within_crate() {
        let source = include_str!("lib.rs");
        let prod = source.split("#[cfg(test)]").next().unwrap_or(source);
        let forbidden = concat!("crate", "::");
        for (line_no, line) in prod.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            assert!(
                !code.contains(forbidden),
                "actions.rs:{}: unexpected crate dependency `{line}`",
                line_no + 1
            );
        }
    }
}
