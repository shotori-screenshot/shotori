//! Shared button vocabulary, shortcuts, icons and selection state.

use super::*;

/// Where a row-one button's glyph comes from: the bundled Lucide
/// whitelist, or shotori's own `assets/icons` SVG for the concepts
/// Lucide has no glyph for (see [`OwnIcons`]).
#[derive(Clone, Copy)]
pub(crate) enum ButtonIcon {
    Kit(IconName),
    Own(&'static str),
}

impl ButtonIcon {
    pub(crate) fn svg(self) -> Svg {
        self.svg_colored(theme::c().toolbar_text)
    }

    pub(crate) fn svg_for(self, selected: bool) -> Svg {
        self.svg_colored(icon_tint(selected))
    }

    fn svg_colored(self, color: u32) -> Svg {
        match self {
            Self::Kit(name) => svg().path(name.path()),
            Self::Own(path) => svg().path(path),
        }
        .size(px(18.))
        .text_color(rgba(color))
    }
}

/// Row-one button metadata: ONE source for the bar's own construction
/// and the settings window's editor list — ids, labels, shortcuts and
/// icons cannot drift between the two views of the same toolbar.
/// Order is the display order (tool cluster, then actions, then the
/// confirm pair).
pub(crate) struct ButtonMeta {
    pub(crate) button: crate::model::settings::ToolbarButton,
    /// Element/debug id (`tb-*`) — e2e probes rely on these.
    pub(crate) debug_id: &'static str,
    /// Translation key (`toolbar.*` in locales/ui.yml). Labels are
    /// locale-dependent; the key (and `debug_id`) stay stable.
    pub(crate) label_key: &'static str,
    /// Configurable keybinding id in `actions::CONFIGURABLE_KEYS` (`None` when fixed/none).
    pub(crate) key_id: Option<&'static str>,
    /// Factory shortcut hint ("" when the button has none).
    pub(crate) shortcut: &'static str,
    pub(crate) icon: ButtonIcon,
}

pub(crate) const BUTTONS: [ButtonMeta; crate::model::settings::ToolbarButton::ALL.len()] = [
    ButtonMeta {
        // The select tool — first, the Figma position: selection is a
        // mode you enter, never a side effect of drawing (2026-10-06
        // flip). Own icon: Lucide's mouse-pointer isn't in
        // gpui-kit-assets' compiled set.
        button: crate::model::settings::ToolbarButton::Select,
        debug_id: "tb-select",
        label_key: "toolbar.select",
        key_id: Some("tool_select"),
        shortcut: "V",
        icon: ButtonIcon::Own("icons/select.svg"),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Rectangle,
        debug_id: "tb-rectangle",
        label_key: "toolbar.rectangle",
        key_id: Some("tool_rectangle"),
        shortcut: "R",
        icon: ButtonIcon::Kit(IconName::Square),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Ellipse,
        debug_id: "tb-ellipse",
        label_key: "toolbar.ellipse",
        key_id: Some("tool_ellipse"),
        shortcut: "E",
        icon: ButtonIcon::Kit(IconName::Circle),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Line,
        debug_id: "tb-line",
        label_key: "toolbar.line",
        key_id: Some("tool_line"),
        shortcut: "L",
        icon: ButtonIcon::Kit(IconName::Slash),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Polyline,
        debug_id: "tb-polyline",
        label_key: "toolbar.polyline",
        key_id: Some("tool_polyline"),
        shortcut: "P",
        icon: ButtonIcon::Kit(IconName::Waypoints),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Arrow,
        debug_id: "tb-arrow",
        label_key: "toolbar.arrow",
        key_id: Some("tool_arrow"),
        shortcut: "A",
        icon: ButtonIcon::Kit(IconName::ArrowUpRight),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Number,
        debug_id: "tb-number",
        label_key: "toolbar.number",
        key_id: Some("tool_number"),
        shortcut: "N",
        icon: ButtonIcon::Kit(IconName::ListOrdered),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Pencil,
        debug_id: "tb-pencil",
        label_key: "toolbar.pencil",
        key_id: Some("tool_pencil"),
        shortcut: "B",
        icon: ButtonIcon::Kit(IconName::Pencil),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Highlighter,
        debug_id: "tb-highlighter",
        label_key: "toolbar.highlighter",
        key_id: Some("tool_highlighter"),
        shortcut: "H",
        icon: ButtonIcon::Kit(IconName::Highlighter),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Mosaic,
        debug_id: "tb-mosaic",
        label_key: "toolbar.mosaic",
        key_id: Some("tool_mosaic"),
        shortcut: "M",
        icon: ButtonIcon::Own("icons/mosaic.svg"),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Magnifier,
        debug_id: "tb-magnifier",
        label_key: "toolbar.magnifier",
        key_id: Some("tool_magnifier"),
        shortcut: "G",
        icon: ButtonIcon::Kit(IconName::Search),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Spotlight,
        debug_id: "tb-spotlight",
        label_key: "toolbar.spotlight",
        key_id: Some("tool_spotlight"),
        shortcut: "Shift+H",
        icon: ButtonIcon::Kit(IconName::Sun),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Eraser,
        debug_id: "tb-eraser",
        label_key: "toolbar.eraser",
        key_id: Some("tool_eraser"),
        shortcut: "D",
        icon: ButtonIcon::Kit(IconName::Eraser),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Text,
        debug_id: "tb-text",
        label_key: "toolbar.text",
        key_id: Some("tool_text"),
        shortcut: "T",
        icon: ButtonIcon::Kit(IconName::Type),
    },
    ButtonMeta {
        // Wipes every placed mark in one undoable step (issue #15).
        // Lives at the end of the tool cluster — undo/redo are
        // keyboard-only, so this is the one history action with a
        // button. Lucide's plain Trash is the conventional "clear"
        // glyph (this bundle has no trash-2); an empty-canvas press
        // is a harmless no-op, like Delete.
        button: crate::model::settings::ToolbarButton::Clear,
        debug_id: "tb-clear",
        label_key: "toolbar.clear",
        key_id: Some("clear"),
        shortcut: "Ctrl+Shift+Del",
        icon: ButtonIcon::Kit(IconName::Trash),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Ocr,
        debug_id: "tb-ocr",
        label_key: "toolbar.ocr",
        key_id: Some("ocr"),
        shortcut: "Ctrl+O",
        icon: ButtonIcon::Kit(IconName::ScanText),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Qr,
        debug_id: "tb-qr",
        label_key: "toolbar.qr",
        key_id: Some("qr"),
        shortcut: "Ctrl+Q",
        icon: ButtonIcon::Kit(IconName::ScanQrCode),
    },
    ButtonMeta {
        // own icon: the gpui-kit asset whitelist (`icon_assets!`) does
        // not bundle a pin, and IconName::Pin would render an empty
        // slot — same situation as the mosaic icon
        button: crate::model::settings::ToolbarButton::Pin,
        debug_id: "tb-pin",
        label_key: "toolbar.pin",
        key_id: Some("pin"),
        shortcut: "Ctrl+P",
        icon: ButtonIcon::Own("icons/pin.svg"),
    },
    ButtonMeta {
        // own icon: no long-screenshot glyph in the Lucide whitelist
        // either (document + down arrow)
        button: crate::model::settings::ToolbarButton::Scroll,
        debug_id: "tb-scroll",
        label_key: "toolbar.scroll",
        key_id: Some("scroll"),
        shortcut: "Ctrl+L",
        icon: ButtonIcon::Own("icons/scroll.svg"),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Save,
        debug_id: "tb-save",
        label_key: "toolbar.save",
        key_id: Some("save"),
        shortcut: "Ctrl+S",
        icon: ButtonIcon::Kit(IconName::Save),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Copy,
        debug_id: "tb-copy",
        label_key: "toolbar.copy",
        key_id: Some("copy"),
        shortcut: "Enter / Ctrl+C",
        icon: ButtonIcon::Kit(IconName::Copy),
    },
    ButtonMeta {
        // The visible entry into the settings editor. A regular
        // configurable button like every other: hiding it is a choice
        // (the tray menu and `shotori settings` remain as backstops).
        // Lucide's classic "settings" gear — the one every desktop
        // app uses; the chunkier cog variant reads poorly at 18px
        // (user-reported).
        button: crate::model::settings::ToolbarButton::Settings,
        debug_id: "tb-settings",
        label_key: "toolbar.settings",
        key_id: Some("settings"),
        shortcut: "Ctrl+,",
        icon: ButtonIcon::Kit(IconName::Settings),
    },
    ButtonMeta {
        button: crate::model::settings::ToolbarButton::Cancel,
        debug_id: "tb-cancel",
        label_key: "toolbar.cancel",
        key_id: None,
        shortcut: "",
        icon: ButtonIcon::Kit(IconName::X),
    },
];

/// Shared commands for toolbar buttons. Explicit close is unconditional;
/// Escape has a separate action for finishing the current interaction.
pub(super) fn action_for(
    button: crate::model::settings::ToolbarButton,
) -> Box<dyn gpui_kit::Action> {
    use crate::model::settings::ToolbarButton as B;
    match button {
        B::Select => Box::new(ToggleSelect),
        B::Rectangle => Box::new(ToggleRectangle),
        B::Ellipse => Box::new(ToggleEllipse),
        B::Line => Box::new(ToggleLine),
        B::Polyline => Box::new(TogglePolyline),
        B::Arrow => Box::new(ToggleArrow),
        B::Number => Box::new(ToggleNumber),
        B::Pencil => Box::new(TogglePencil),
        B::Highlighter => Box::new(ToggleHighlighter),
        B::Mosaic => Box::new(ToggleMosaic),
        B::Magnifier => Box::new(ToggleMagnifier),
        B::Spotlight => Box::new(ToggleSpotlight),
        B::Eraser => Box::new(ToggleEraser),
        B::Text => Box::new(ToggleText),
        B::Clear => Box::new(ClearAnnotations),
        B::Ocr => Box::new(OcrSelection),
        B::Qr => Box::new(QrSelection),
        B::Save => Box::new(SaveSelection),
        B::Pin => Box::new(PinSelection),
        B::Scroll => Box::new(ScrollSelection),
        B::Cancel => Box::new(QuitOverlay),
        B::Copy => Box::new(CopySelection),
        B::Settings => Box::new(crate::actions::OpenSettings),
    }
}

/// The pressed state a button shows. Tool buttons light up from the
/// annotations state — `tool()` for the shape modes, `edit_kind()` for
/// the multi-variant ones (mosaic/eraser families, number, text); the
/// action cluster has no pressed state.
pub(super) fn selected_state(
    button: crate::model::settings::ToolbarButton,
    annotations: &crate::annotation::Annotations,
) -> bool {
    use crate::annotation::ShapeKind as K;
    use crate::model::settings::ToolbarButton as B;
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
pub(crate) fn meta_for(
    button: crate::model::settings::ToolbarButton,
) -> Option<&'static ButtonMeta> {
    BUTTONS.iter().find(|meta| meta.button == button)
}

impl ButtonMeta {
    /// The localized button name (settings palette, drag ghost).
    pub(crate) fn label(&self) -> std::borrow::Cow<'static, str> {
        crate::i18n::t!(self.label_key)
    }

    /// Resolve the live shortcut string from the user's configured `keys` map,
    /// falling back to the factory `shortcut` when absent.
    pub(crate) fn shortcut_for(&self, keys: &std::collections::BTreeMap<String, String>) -> String {
        let Some(id) = self.key_id else {
            return self.shortcut.to_string();
        };
        let Some(chord) = keys.get(id) else {
            return self.shortcut.to_string();
        };
        let pretty = crate::actions::pretty_keystroke(chord);
        if self.button == crate::model::settings::ToolbarButton::Copy {
            format!("Enter / {pretty}")
        } else {
            pretty
        }
    }

    /// The tooltip / accessibility label ("Name · Shortcut") resolved against `keys`.
    pub(crate) fn tooltip_for(&self, keys: &std::collections::BTreeMap<String, String>) -> String {
        let sc = self.shortcut_for(keys);
        if sc.is_empty() {
            self.label().to_string()
        } else {
            format!("{} · {sc}", self.label())
        }
    }
}
