//! Shared icon and shortcut metadata for the toolbar and settings editor.
use model::settings::ToolbarButton;
/// Row-one button metadata: ONE source for the bar's own construction
/// and the settings window's editor list — ids, labels, shortcuts and
/// icons cannot drift between the two views of the same toolbar.
/// Order is the display order (tool cluster, then actions, then the
/// confirm pair).
pub struct ButtonMeta {
    pub button: model::settings::ToolbarButton,
    /// Element/debug id (`tb-*`) — e2e probes rely on these.
    pub debug_id: &'static str,
    /// Translation key (`toolbar.*` in locales/ui.yml). Labels are
    /// locale-dependent; the key (and `debug_id`) stay stable.
    pub label_key: &'static str,
    /// Configurable keybinding id in `actions::CONFIGURABLE_KEYS` (`None` when fixed/none).
    pub key_id: Option<&'static str>,
    pub icon: &'static str,
}

pub const BUTTONS: [ButtonMeta; model::settings::ToolbarButton::ALL.len()] = [
    ButtonMeta {
        button: model::settings::ToolbarButton::Select,
        debug_id: "tb-select",
        label_key: "toolbar.select",
        key_id: Some("tool_select"),
        icon: include_str!("../../../assets/icons/select.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Rectangle,
        debug_id: "tb-rectangle",
        label_key: "toolbar.rectangle",
        key_id: Some("tool_rectangle"),
        icon: include_str!("../../../assets/icons/lucide/square.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Ellipse,
        debug_id: "tb-ellipse",
        label_key: "toolbar.ellipse",
        key_id: Some("tool_ellipse"),
        icon: include_str!("../../../assets/icons/lucide/circle.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Line,
        debug_id: "tb-line",
        label_key: "toolbar.line",
        key_id: Some("tool_line"),
        icon: include_str!("../../../assets/icons/lucide/slash.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Polyline,
        debug_id: "tb-polyline",
        label_key: "toolbar.polyline",
        key_id: Some("tool_polyline"),
        icon: include_str!("../../../assets/icons/lucide/waypoints.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Arrow,
        debug_id: "tb-arrow",
        label_key: "toolbar.arrow",
        key_id: Some("tool_arrow"),
        icon: include_str!("../../../assets/icons/lucide/arrow-up-right.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Number,
        debug_id: "tb-number",
        label_key: "toolbar.number",
        key_id: Some("tool_number"),
        icon: include_str!("../../../assets/icons/lucide/list-ordered.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Pencil,
        debug_id: "tb-pencil",
        label_key: "toolbar.pencil",
        key_id: Some("tool_pencil"),
        icon: include_str!("../../../assets/icons/lucide/pencil.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Highlighter,
        debug_id: "tb-highlighter",
        label_key: "toolbar.highlighter",
        key_id: Some("tool_highlighter"),
        icon: include_str!("../../../assets/icons/lucide/highlighter.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Mosaic,
        debug_id: "tb-mosaic",
        label_key: "toolbar.mosaic",
        key_id: Some("tool_mosaic"),
        icon: include_str!("../../../assets/icons/mosaic.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Magnifier,
        debug_id: "tb-magnifier",
        label_key: "toolbar.magnifier",
        key_id: Some("tool_magnifier"),
        icon: include_str!("../../../assets/icons/lucide/search.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Spotlight,
        debug_id: "tb-spotlight",
        label_key: "toolbar.spotlight",
        key_id: Some("tool_spotlight"),
        icon: include_str!("../../../assets/icons/lucide/sun.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Eraser,
        debug_id: "tb-eraser",
        label_key: "toolbar.eraser",
        key_id: Some("tool_eraser"),
        icon: include_str!("../../../assets/icons/lucide/eraser.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Text,
        debug_id: "tb-text",
        label_key: "toolbar.text",
        key_id: Some("tool_text"),
        icon: include_str!("../../../assets/icons/lucide/type.svg"),
    },
    ButtonMeta {
        // Wipes every placed mark in one undoable step (issue #15).
        // Lives at the end of the tool cluster — undo/redo are
        // keyboard-only, so this is the one history action with a
        // button. Lucide's plain Trash is the conventional "clear"
        // glyph (this bundle has no trash-2); an empty-canvas press
        // is a harmless no-op, like Delete.
        button: model::settings::ToolbarButton::Clear,
        debug_id: "tb-clear",
        label_key: "toolbar.clear",
        key_id: Some("clear"),
        icon: include_str!("../../../assets/icons/lucide/trash.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Ocr,
        debug_id: "tb-ocr",
        label_key: "toolbar.ocr",
        key_id: Some("ocr"),
        icon: include_str!("../../../assets/icons/lucide/scan-text.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Qr,
        debug_id: "tb-qr",
        label_key: "toolbar.qr",
        key_id: Some("qr"),
        icon: include_str!("../../../assets/icons/lucide/scan-qr-code.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Pin,
        debug_id: "tb-pin",
        label_key: "toolbar.pin",
        key_id: Some("pin"),
        icon: include_str!("../../../assets/icons/pin.svg"),
    },
    ButtonMeta {
        // own icon: no long-screenshot glyph in the Lucide whitelist
        // either (document + down arrow)
        button: model::settings::ToolbarButton::Scroll,
        debug_id: "tb-scroll",
        label_key: "toolbar.scroll",
        key_id: Some("scroll"),
        icon: include_str!("../../../assets/icons/scroll.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Record,
        debug_id: "tb-record",
        label_key: "toolbar.record",
        key_id: Some("record"),
        icon: include_str!("../../../assets/icons/record.svg"),
    },
    #[cfg(target_os = "linux")]
    ButtonMeta {
        button: model::settings::ToolbarButton::Collage,
        debug_id: "tb-collage",
        label_key: "toolbar.collage",
        key_id: Some("collage"),
        shortcut: "ctrl-j",
        icon: include_str!("../../../assets/icons/collage.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Save,
        debug_id: "tb-save",
        label_key: "toolbar.save",
        key_id: Some("save"),
        icon: include_str!("../../../assets/icons/lucide/save.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Copy,
        debug_id: "tb-copy",
        label_key: "toolbar.copy",
        key_id: Some("copy"),
        icon: include_str!("../../../assets/icons/lucide/copy.svg"),
    },
    ButtonMeta {
        // The visible entry into the settings editor. A regular
        // configurable button like every other: hiding it is a choice
        // (the tray menu and `shotori settings` remain as backstops).
        // Lucide's classic "settings" gear — the one every desktop
        // app uses; the chunkier cog variant reads poorly at 18px
        // (user-reported).
        button: model::settings::ToolbarButton::Settings,
        debug_id: "tb-settings",
        label_key: "toolbar.settings",
        key_id: Some("settings"),
        icon: include_str!("../../../assets/icons/lucide/settings.svg"),
    },
    ButtonMeta {
        button: model::settings::ToolbarButton::Cancel,
        debug_id: "tb-cancel",
        label_key: "toolbar.cancel",
        key_id: None,
        icon: include_str!("../../../assets/icons/lucide/x.svg"),
    },
];

/// The pressed state a button shows. Tool buttons light up from the
/// annotations state — `tool()` for the shape modes, `edit_kind()` for
/// the multi-variant ones (mosaic/eraser families, number, text); the
/// action cluster has no pressed state.
pub fn selected_state(
    button: model::settings::ToolbarButton,
    annotations: &annotation::Annotations,
) -> bool {
    use annotation::ShapeKind as K;
    use model::settings::ToolbarButton as B;
    let tool = annotations.tool();
    let edit = annotations.edit_kind();
    match button {
        B::Select => tool == Some(K::Select),
        B::Rectangle => tool == Some(K::Rectangle),
        B::Ellipse => tool == Some(K::Ellipse),
        B::Line => tool == Some(K::Line),
        B::Polyline => tool == Some(K::Polyline),
        B::Arrow => tool == Some(K::Arrow),
        B::Pencil => tool == Some(K::Pencil),
        B::Highlighter => tool == Some(K::Highlighter),
        B::Number => edit == Some(K::Number),
        B::Magnifier => edit == Some(K::Magnifier),
        B::Spotlight => edit == Some(K::Spotlight),
        B::Mosaic => matches!(edit, Some(K::Mosaic | K::Blur)),
        B::Eraser => edit == Some(K::Eraser),
        B::Text => edit == Some(K::Text),
        _ => false,
    }
}

/// The metadata entry for a button ([`BUTTONS`] covers every
/// `ToolbarButton` — enforced by test). Shared with the settings
/// editor's preview bar.
pub fn meta_for(button: model::settings::ToolbarButton) -> Option<&'static ButtonMeta> {
    BUTTONS.iter().find(|meta| meta.button == button)
}

impl ButtonMeta {
    /// The localized button name (settings palette, drag ghost).
    pub fn label(&self) -> std::borrow::Cow<'static, str> {
        // Eraser guidance names the modifier key: macOS calls Alt "Option",
        // so the hint must match the key cap on the user's keyboard.
        #[cfg(target_os = "macos")]
        if self.button == ToolbarButton::Eraser {
            return i18n::t!("toolbar.eraser_mac");
        }
        i18n::t!(self.label_key)
    }

    /// Resolve the live shortcut string from the user's configured `keys` map,
    /// falling back to the platform factory chord (`actions::factory_key`)
    /// when absent, formatted for this platform (Command/Option glyphs on macOS).
    pub fn shortcut_for(&self, keys: &std::collections::BTreeMap<String, String>) -> String {
        let Some(id) = self.key_id else {
            return String::new();
        };
        let Some(chord) = keys
            .get(id)
            .map(String::as_str)
            .or_else(|| actions::factory_key(id))
        else {
            return String::new();
        };
        if chord.is_empty() {
            return String::new();
        }
        let pretty = actions::pretty_keystroke(chord);
        if self.button == model::settings::ToolbarButton::Copy {
            format!("Enter / {pretty}")
        } else {
            pretty
        }
    }

    /// The tooltip / accessibility label ("Name · Shortcut") resolved against `keys`.
    pub fn tooltip_for(&self, keys: &std::collections::BTreeMap<String, String>) -> String {
        let sc = self.shortcut_for(keys);
        if sc.is_empty() {
            self.label().to_string()
        } else {
            format!("{} · {sc}", self.label())
        }
    }
}

pub fn icon(button: ToolbarButton) -> &'static str {
    meta_for(button).map_or("", |meta| meta.icon)
}
const MAX_CUSTOM_SVG_BYTES: u64 = 256 * 1024;
pub fn read_svg(path: &std::path::Path) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("svg"))
    {
        return Ok(None);
    }
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_CUSTOM_SVG_BYTES {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(MAX_CUSTOM_SVG_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= MAX_CUSTOM_SVG_BYTES && looks_like_svg(&bytes)).then_some(bytes))
}

pub fn looks_like_svg(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let lower = text.to_ascii_lowercase();
    lower.contains("<svg")
}

pub fn glyph(name: &str) -> &'static str {
    match name {
        "laser" => include_str!("../../../assets/icons/laser.svg"),
        "record" => include_str!("../../../assets/icons/record.svg"),
        "sparkles" => include_str!("../../../assets/icons/lucide/sparkles.svg"),
        "cloud-upload" => include_str!("../../../assets/icons/lucide/cloud-upload.svg"),
        "upload" => include_str!("../../../assets/icons/lucide/upload.svg"),
        "terminal" => include_str!("../../../assets/icons/lucide/terminal.svg"),
        "code" => include_str!("../../../assets/icons/lucide/code.svg"),
        "bot" => include_str!("../../../assets/icons/lucide/bot.svg"),
        "globe" => include_str!("../../../assets/icons/lucide/globe.svg"),
        "send" => include_str!("../../../assets/icons/lucide/send.svg"),
        "share-2" => include_str!("../../../assets/icons/lucide/share-2.svg"),
        "link" => include_str!("../../../assets/icons/lucide/link.svg"),
        "webhook" => include_str!("../../../assets/icons/lucide/webhook.svg"),
        "zap" => include_str!("../../../assets/icons/lucide/zap.svg"),
        "wand-sparkles" => include_str!("../../../assets/icons/lucide/wand-sparkles.svg"),
        "plug" => include_str!("../../../assets/icons/lucide/plug.svg"),
        "rocket" => include_str!("../../../assets/icons/lucide/rocket.svg"),
        "wrench" => include_str!("../../../assets/icons/lucide/wrench.svg"),
        "image" => include_str!("../../../assets/icons/lucide/image.svg"),
        "folder" => include_str!("../../../assets/icons/lucide/folder.svg"),
        "external-link" => include_str!("../../../assets/icons/lucide/external-link.svg"),
        "lock" => include_str!("../../../assets/icons/lucide/lock.svg"),
        "ellipsis" => include_str!("../../../assets/icons/lucide/ellipsis.svg"),
        "check" => include_str!("../../../assets/icons/lucide/check.svg"),
        "palette" => include_str!("../../../assets/icons/lucide/palette.svg"),
        "scan" => include_str!("../../../assets/icons/lucide/scan.svg"),
        "keyboard" => include_str!("../../../assets/icons/lucide/keyboard.svg"),
        "languages" => include_str!("../../../assets/icons/lucide/languages.svg"),
        "info" => include_str!("../../../assets/icons/lucide/info.svg"),
        "sliders-horizontal" => include_str!("../../../assets/icons/lucide/sliders-horizontal.svg"),
        "bell" => include_str!("../../../assets/icons/lucide/bell.svg"),
        "panel-left" => include_str!("../../../assets/icons/lucide/panel-left.svg"),
        "search" => include_str!("../../../assets/icons/lucide/search.svg"),
        "settings-2" => include_str!("../../../assets/icons/lucide/settings-2.svg"),
        "chevron-down" => include_str!("../../../assets/icons/lucide/chevron-down.svg"),
        "chevron-right" => include_str!("../../../assets/icons/lucide/chevron-right.svg"),
        "chevron-left" => include_str!("../../../assets/icons/lucide/chevron-left.svg"),
        "rotate-ccw" => include_str!("../../../assets/icons/lucide/rotate-ccw.svg"),
        "eye" => include_str!("../../../assets/icons/lucide/eye.svg"),
        "plus" => include_str!("../../../assets/icons/lucide/plus.svg"),
        "minus" => include_str!("../../../assets/icons/lucide/minus.svg"),
        "bold" => include_str!("../../../assets/icons/lucide/bold.svg"),
        "italic" => include_str!("../../../assets/icons/lucide/italic.svg"),
        "paint-bucket" => include_str!("../../../assets/icons/lucide/paint-bucket.svg"),
        "blend" => include_str!("../../../assets/icons/lucide/blend.svg"),
        "radius" => include_str!("../../../assets/icons/lucide/radius.svg"),
        "square-round-corner" => {
            include_str!("../../../assets/icons/lucide/square-round-corner.svg")
        }
        "circle-dashed" => include_str!("../../../assets/icons/lucide/circle-dashed.svg"),
        "paintbrush" => include_str!("../../../assets/icons/lucide/paintbrush.svg"),
        "spline" => include_str!("../../../assets/icons/lucide/spline.svg"),
        "type-outline" => include_str!("../../../assets/icons/lucide/type-outline.svg"),
        "type" => include_str!("../../../assets/icons/lucide/type.svg"),
        "copy" => include_str!("../../../assets/icons/lucide/copy.svg"),
        "pause" => include_str!("../../../assets/icons/lucide/pause.svg"),
        "play" => include_str!("../../../assets/icons/lucide/play.svg"),
        "x" => include_str!("../../../assets/icons/lucide/x.svg"),
        "scan-text" => include_str!("../../../assets/icons/lucide/scan-text.svg"),
        "save" => include_str!("../../../assets/icons/lucide/save.svg"),
        "pin" => include_str!("../../../assets/icons/lucide/pin.svg"),
        "settings" => include_str!("../../../assets/icons/lucide/settings.svg"),
        "arrow-left" => include_str!("../../../assets/icons/lucide/arrow-left.svg"),
        "arrow-right" => include_str!("../../../assets/icons/lucide/arrow-right.svg"),
        "arrow-down" => include_str!("../../../assets/icons/lucide/arrow-down.svg"),
        "message-square-text" => {
            include_str!("../../../assets/icons/lucide/message-square-text.svg")
        }
        "contrast" => include_str!("../../../assets/icons/lucide/contrast.svg"),
        "pencil" => include_str!("../../../assets/icons/lucide/pencil.svg"),
        "trash" => include_str!("../../../assets/icons/lucide/trash.svg"),
        _ => "",
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn every_button_has_an_embedded_icon() {
        for button in super::ToolbarButton::ALL {
            let svg = super::icon(button);
            assert!(svg.contains("<svg") && svg.contains("</svg>"));
        }
    }

    #[test]
    fn toolbar_shortcut_defaults_render_for_this_platform() {
        let keys = std::collections::BTreeMap::new();
        let copy = super::meta_for(model::settings::ToolbarButton::Copy)
            .expect("copy")
            .shortcut_for(&keys);
        let expected = if cfg!(target_os = "macos") {
            "Enter / ⌘C"
        } else {
            "Enter / Ctrl+C"
        };
        assert_eq!(copy, expected);
    }

    #[test]
    fn eraser_label_names_the_platform_modifier() {
        let label = super::meta_for(model::settings::ToolbarButton::Eraser)
            .expect("eraser")
            .label();
        let expected = if cfg!(target_os = "macos") {
            i18n::t!("toolbar.eraser_mac")
        } else {
            i18n::t!("toolbar.eraser")
        };
        assert_eq!(label, expected);
        if cfg!(target_os = "macos") {
            assert!(label.contains("Option"), "{label}");
        } else {
            assert!(label.contains("Alt"), "{label}");
        }
    }

    #[test]
    fn custom_svg_validation_rejects_corrupt_text() {
        assert!(super::looks_like_svg(b"<svg/>"));
        assert!(!super::looks_like_svg(b"not an icon"));
        assert!(!super::looks_like_svg(b"<svg>\xff"));
    }
}
