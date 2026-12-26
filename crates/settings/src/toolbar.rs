//! The toolbar row vocabulary: which controls exist, their stable
//! settings-file ids, and the factory row. Shared by the overlay's
//! toolbar, the placement math and the settings window's editor —
//! the file-format contract lives in the `id()` strings, so they are
//! never renamed (files exist in the wild).

/// One toggleable row-one button of the selection toolbar. Variant
/// order is the canonical order (the factory row, the settings
/// palette); [`ToolbarButton::id`] strings are the file format — never
/// rename one (files exist in the wild).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum ToolbarButton {
    Select,
    Rectangle,
    Ellipse,
    Line,
    Polyline,
    Arrow,
    Number,
    Pencil,
    Highlighter,
    Mosaic,
    Magnifier,
    Spotlight,
    Eraser,
    Text,
    Clear,
    Ocr,
    Qr,
    Save,
    Pin,
    Scroll,
    Record,
    #[cfg(target_os = "linux")]
    Collage,
    Cancel,
    Copy,
    Settings,
}

/// The row-one groups the settings palette groups buttons by (the
/// toolbar itself renders one flat sequence — the factory row's two
/// separators reproduce the two-cluster look).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolbarCluster {
    Tools,
    Actions,
    Confirm,
}

impl ToolbarButton {
    /// Every button, in factory/display order. The settings palette
    /// lists and the factory row both iterate this — one order
    /// everywhere.
    pub const ALL: [Self; 24 + cfg!(target_os = "linux") as usize] = [
        Self::Select,
        Self::Rectangle,
        Self::Ellipse,
        Self::Line,
        Self::Polyline,
        Self::Arrow,
        Self::Number,
        Self::Pencil,
        Self::Highlighter,
        Self::Mosaic,
        Self::Magnifier,
        Self::Spotlight,
        Self::Eraser,
        Self::Text,
        Self::Clear,
        Self::Ocr,
        Self::Qr,
        Self::Pin,
        Self::Scroll,
        Self::Record,
        #[cfg(target_os = "linux")]
        Self::Collage,
        Self::Save,
        Self::Copy,
        Self::Settings,
        Self::Cancel,
    ];

    /// Stable id for the settings file.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Select => "select",
            Self::Rectangle => "rectangle",
            Self::Ellipse => "ellipse",
            Self::Line => "line",
            Self::Polyline => "polyline",
            Self::Arrow => "arrow",
            Self::Number => "number",
            Self::Pencil => "pencil",
            Self::Highlighter => "highlighter",
            Self::Mosaic => "mosaic",
            Self::Magnifier => "magnifier",
            Self::Spotlight => "spotlight",
            Self::Eraser => "eraser",
            Self::Text => "text",
            Self::Clear => "clear",
            Self::Ocr => "ocr",
            Self::Qr => "qr",
            Self::Save => "save",
            Self::Pin => "pin",
            Self::Scroll => "scroll",
            Self::Record => "record",
            #[cfg(target_os = "linux")]
            Self::Collage => "collage",
            Self::Cancel => "cancel",
            Self::Copy => "copy",
            Self::Settings => "settings",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|b| b.id() == id)
    }

    /// Only commands that can return a marked crop to the collection may
    /// leave a round. Settings would silently abandon the current capture.
    pub fn allowed_in_collage(self) -> bool {
        match self {
            Self::Copy | Self::Save | Self::Pin | Self::Cancel => true,
            #[cfg(target_os = "linux")]
            Self::Collage => true,
            _ => self.cluster() == ToolbarCluster::Tools,
        }
    }

    /// Which palette group the button lists under.
    pub const fn cluster(self) -> ToolbarCluster {
        match self {
            Self::Select
            | Self::Rectangle
            | Self::Ellipse
            | Self::Line
            | Self::Polyline
            | Self::Arrow
            | Self::Number
            | Self::Pencil
            | Self::Highlighter
            | Self::Spotlight
            | Self::Magnifier
            | Self::Mosaic
            | Self::Eraser
            | Self::Text
            | Self::Clear => ToolbarCluster::Tools,
            Self::Ocr | Self::Qr | Self::Save | Self::Pin | Self::Scroll | Self::Record => {
                ToolbarCluster::Actions
            }
            #[cfg(target_os = "linux")]
            Self::Collage => ToolbarCluster::Actions,
            Self::Cancel | Self::Copy => ToolbarCluster::Confirm,
            // app-level, not selection-level — groups with the confirm
            // end of the bar and the palette's Actions section
            Self::Settings => ToolbarCluster::Confirm,
        }
    }
}

/// One slot of the configured toolbar row. A row is an ordered list of
/// these — the order IS the customization.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ToolbarItem {
    Button(ToolbarButton),
    /// The thin vertical group break. Any number may appear — grouping
    /// is the one layout concept the toolbar needs (a "flexible gap"
    /// variant was tried and dropped: the bar hugs its content, so a
    /// flexible gap can never flex — it was just a separator without
    /// the line).
    Separator,
    /// A user-defined custom action slot, serialized as `"custom:<id>"`.
    Custom(String),
}

impl ToolbarItem {
    /// Stable id for the settings file (same vocabulary as button ids).
    pub fn id(&self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Button(button) => std::borrow::Cow::Borrowed(button.id()),
            Self::Separator => std::borrow::Cow::Borrowed("separator"),
            Self::Custom(id) => std::borrow::Cow::Owned(format!(
                "{}{id}",
                super::custom_action::CUSTOM_TOOLBAR_PREFIX
            )),
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        if id == "separator" {
            return Some(Self::Separator);
        }
        if let Some(custom_id) = id.strip_prefix(super::custom_action::CUSTOM_TOOLBAR_PREFIX) {
            return super::custom_action::is_valid_custom_action_id(custom_id)
                .then(|| Self::Custom(custom_id.to_owned()));
        }
        ToolbarButton::from_id(id).map(Self::Button)
    }

    /// Human name for the drag ghost / palette chip of a layout item.
    pub fn layout_name(&self) -> Option<&'static str> {
        match self {
            Self::Separator => Some("Separator"),
            Self::Button(_) | Self::Custom(_) => None,
        }
    }
}

/// The factory row — the maintainer's preferred default (captured
/// from a live editor session): the tool cluster, then the action
/// group ending in Copy, then a group break before the gear-and-
/// cancel pair. A fresh install, "Reset to defaults" and legacy
/// `hidden`-format migration all land here.
pub const DEFAULT_ROW: [ToolbarItem; 24 + cfg!(target_os = "linux") as usize] = [
    ToolbarItem::Button(ToolbarButton::Rectangle),
    ToolbarItem::Button(ToolbarButton::Ellipse),
    ToolbarItem::Button(ToolbarButton::Line),
    ToolbarItem::Button(ToolbarButton::Polyline),
    ToolbarItem::Button(ToolbarButton::Arrow),
    ToolbarItem::Button(ToolbarButton::Number),
    ToolbarItem::Button(ToolbarButton::Pencil),
    ToolbarItem::Button(ToolbarButton::Highlighter),
    ToolbarItem::Button(ToolbarButton::Mosaic),
    ToolbarItem::Button(ToolbarButton::Magnifier),
    ToolbarItem::Button(ToolbarButton::Eraser),
    ToolbarItem::Button(ToolbarButton::Text),
    ToolbarItem::Button(ToolbarButton::Clear),
    ToolbarItem::Separator,
    ToolbarItem::Button(ToolbarButton::Ocr),
    ToolbarItem::Button(ToolbarButton::Qr),
    ToolbarItem::Button(ToolbarButton::Pin),
    ToolbarItem::Button(ToolbarButton::Scroll),
    ToolbarItem::Button(ToolbarButton::Record),
    #[cfg(target_os = "linux")]
    ToolbarItem::Button(ToolbarButton::Collage),
    ToolbarItem::Button(ToolbarButton::Save),
    ToolbarItem::Button(ToolbarButton::Copy),
    ToolbarItem::Separator,
    ToolbarItem::Button(ToolbarButton::Settings),
    ToolbarItem::Button(ToolbarButton::Cancel),
];

/// All valid ids, comma-joined for error messages.
pub(super) fn known_ids() -> String {
    let mut ids: Vec<&str> = ToolbarButton::ALL.iter().map(|b| b.id()).collect();
    ids.extend(["separator", "custom:<id>"]);
    ids.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Settings;

    #[test]
    fn item_ids_round_trip_and_are_unique() {
        let mut seen = std::collections::BTreeSet::new();
        for button in ToolbarButton::ALL {
            assert_eq!(ToolbarButton::from_id(button.id()), Some(button));
            assert!(seen.insert(button.id()), "duplicate id {}", button.id());
        }
        assert!(seen.insert("separator"), "duplicate id separator");
        assert_eq!(
            ToolbarItem::from_id("separator"),
            Some(ToolbarItem::Separator)
        );
        assert_eq!(ToolbarItem::from_id("translate"), None);
        // the dropped spacer variant degrades to a warning, not a load
        // failure (files written by the short-lived v1 editor)
        assert_eq!(ToolbarItem::from_id("spacer"), None);
    }

    #[test]
    fn factory_row_is_the_maintainer_default() {
        let row = Settings::default().row().to_vec();
        // Two group breaks. The gear and cancel always end the row.
        assert_eq!(row.len(), 24 + cfg!(target_os = "linux") as usize);
        assert_eq!(row[0], ToolbarItem::Button(ToolbarButton::Rectangle));
        assert_eq!(row[13], ToolbarItem::Separator);
        assert_eq!(row[row.len() - 3], ToolbarItem::Separator);
        assert_eq!(
            row[row.len() - 2],
            ToolbarItem::Button(ToolbarButton::Settings)
        );
        assert_eq!(
            *row.last().unwrap(),
            ToolbarItem::Button(ToolbarButton::Cancel)
        );
        // every button placed exactly once
        for button in ToolbarButton::ALL {
            assert_eq!(
                Settings::default().toolbar_visible(button),
                !matches!(button, ToolbarButton::Select | ToolbarButton::Spotlight)
            );
        }
        assert_eq!(Settings::default().row1_button_count(), row.len() - 2);
        assert_eq!(Settings::default().row1_separator_count(), 2);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn collage_row_preserves_configured_order_and_rejects_single_crop_actions() {
        use ToolbarButton as B;
        use ToolbarItem::{Button as button, Separator};
        let mut settings = Settings::default();
        assert_eq!(settings.keys()["collage"], "ctrl-j");
        assert!(!settings.image_editor_row().contains(&button(B::Collage)));
        assert!(!settings.pin_tool_row().contains(&button(B::Collage)));
        settings.set_row(vec![
            button(B::Ocr),
            Separator,
            button(B::Save),
            button(B::Qr),
            button(B::Collage),
            Separator,
            button(B::Record),
            button(B::Scroll),
            ToolbarItem::Custom("test".into()),
            Separator,
            button(B::Arrow),
            button(B::Copy),
            button(B::Pin),
            button(B::Cancel),
            Separator,
            button(B::Settings),
        ]);
        assert_eq!(
            settings.collage_editor_row(),
            vec![
                button(B::Save),
                button(B::Collage),
                Separator,
                button(B::Arrow),
                button(B::Copy),
                button(B::Pin),
                button(B::Cancel),
            ]
        );
    }

    #[test]
    fn row_order_controls_visibility_and_sequence() {
        let mut s = Settings::default();
        s.set_row(vec![
            ToolbarItem::Button(ToolbarButton::Copy),
            ToolbarItem::Button(ToolbarButton::Select),
            ToolbarItem::Separator,
        ]);
        assert!(s.toolbar_visible(ToolbarButton::Copy));
        assert!(!s.toolbar_visible(ToolbarButton::Save));
        assert_eq!(s.row1_button_count(), 2);
        assert_eq!(s.row1_separator_count(), 1);
        // an empty row is a valid "hide everything" toolbar
        s.set_row(Vec::new());
        assert_eq!(s.row1_button_count(), 0);
    }

    #[test]
    fn drops_reorder_and_insert_at_the_right_slot() {
        use ToolbarButton as B;
        let btn = |b: ToolbarButton| ToolbarItem::Button(b);
        let row = [btn(B::Copy), btn(B::Save), btn(B::Pin)];

        // palette insert at the front / middle / past-the-end (clamps)
        assert_eq!(
            Settings::apply_drop(btn(B::Ocr), &row, 0, None),
            [btn(B::Ocr), btn(B::Copy), btn(B::Save), btn(B::Pin)]
        );
        assert_eq!(
            Settings::apply_drop(btn(B::Ocr), &row, 2, None),
            [btn(B::Copy), btn(B::Save), btn(B::Ocr), btn(B::Pin)]
        );
        assert_eq!(
            Settings::apply_drop(btn(B::Ocr), &row, 99, None),
            [btn(B::Copy), btn(B::Save), btn(B::Pin), btn(B::Ocr)]
        );

        // reorder: slots are indexed against the displayed row — the
        // lifted item is already gone. Copy lifts → [Save, Pin]; the
        // gap between Save and Pin is slot 1
        assert_eq!(
            Settings::apply_drop(btn(B::Copy), &row, 1, Some(0)),
            [btn(B::Save), btn(B::Copy), btn(B::Pin)]
        );
        // drag Pin (slot 2) to the very front: Pin lifts → [Copy, Save],
        // slot 0 = before Copy
        assert_eq!(
            Settings::apply_drop(btn(B::Pin), &row, 0, Some(2)),
            [btn(B::Pin), btn(B::Copy), btn(B::Save)]
        );
        // drop back onto its own gap: Save lifts → [Copy, Pin], the
        // middle gap is slot 1 — no-op
        assert_eq!(
            Settings::apply_drop(btn(B::Save), &row, 1, Some(1)),
            row.to_vec()
        );
        // a stale source (row changed mid-drag) degrades to an insert
        assert_eq!(
            Settings::apply_drop(btn(B::Pin), &row, 0, Some(9)),
            [btn(B::Pin), btn(B::Copy), btn(B::Save), btn(B::Pin)]
        );

        // layout items stack: a second separator drops in fine
        let with_sep = [btn(B::Copy), ToolbarItem::Separator];
        assert_eq!(
            Settings::apply_drop(ToolbarItem::Separator, &with_sep, 2, None),
            [btn(B::Copy), ToolbarItem::Separator, ToolbarItem::Separator]
        );
    }

    #[test]
    fn pin_tool_row_tracks_configured_tools_without_capture_exits_or_orphaned_separators() {
        use ToolbarButton as B;
        let btn = ToolbarItem::Button;
        let mut s = Settings::default();
        s.set_row(vec![
            ToolbarItem::Separator,
            btn(B::Arrow),
            btn(B::Copy),
            ToolbarItem::Separator,
            btn(B::Save),
            btn(B::Rectangle),
            ToolbarItem::Separator,
            btn(B::Clear),
            ToolbarItem::Separator,
            btn(B::Cancel),
        ]);
        assert_eq!(
            s.pin_tool_row(),
            vec![
                btn(B::Arrow),
                ToolbarItem::Separator,
                btn(B::Rectangle),
                ToolbarItem::Separator,
                btn(B::Clear),
            ]
        );

        // When every annotation tool is removed from the row, fall back to all Tools.
        s.set_row(vec![btn(B::Copy), btn(B::Cancel)]);
        let fallback = s.pin_tool_row();
        assert!(!fallback.is_empty());
        assert!(fallback.iter().all(|item| matches!(
            item,
            ToolbarItem::Button(b) if b.cluster() == ToolbarCluster::Tools
        )));
    }
}
