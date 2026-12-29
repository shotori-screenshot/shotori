//! Settings pages use the same persisted IDs and labels as the editor.
use super::{
    PAGE_ANNOTATION, PAGE_APPEARANCE, PAGE_CAPTURE, PAGE_EXPORT, PAGE_GENERAL, PAGE_KEYS,
    PAGE_NOTIFY, PAGE_OCR, PAGE_PIN, PAGE_VIDEO, SettingsPage, TAB_COUNT,
};
pub(super) const TABS: [(SettingsPage, &str, &str); TAB_COUNT] = [
    (
        SettingsPage::General,
        "settings.preferences.general",
        "settings",
    ),
    (
        SettingsPage::Appearance,
        "settings.preferences.appearance",
        "palette",
    ),
    (
        SettingsPage::Capture,
        "settings.preferences.capture",
        "scan",
    ),
    (
        SettingsPage::Annotation,
        "settings.preferences.annotation",
        "pencil",
    ),
    (SettingsPage::Export, "settings.preferences.export", "save"),
    (SettingsPage::Pin, "settings.preferences.pin", "pin"),
    (
        SettingsPage::Notifications,
        "settings.preferences.notifications",
        "bell",
    ),
    (SettingsPage::Keys, "settings.keys_page.title", "keyboard"),
    (SettingsPage::Ocr, "settings.ocr_page.title", "scan-text"),
    (SettingsPage::Video, "settings.preferences.video", "record"),
    (
        SettingsPage::Advanced,
        "settings.preferences.advanced",
        "sliders-horizontal",
    ),
    (SettingsPage::About, "settings.about.nav", "info"),
];

pub(super) struct Group {
    pub page: usize,
    pub heading: &'static str,
    pub rows: &'static [(&'static str, &'static str, &'static str)],
}
pub(super) const GROUPS: &[Group] = &[
    Group {
        page: PAGE_GENERAL,
        heading: "settings.general.group.interface",
        rows: &[
            ("language", "settings.general.language.label", ""),
            (
                "capture.reduce_motion",
                "settings.general.reduce_motion.title",
                "settings.general.reduce_motion.body",
            ),
        ],
    },
    Group {
        page: PAGE_GENERAL,
        heading: "settings.general.group.startup",
        rows: &[(
            "launch_at_login",
            "settings.general.launch_at_login.title",
            "settings.general.launch_at_login.body",
        )],
    },
    Group {
        page: PAGE_APPEARANCE,
        heading: "settings.appearance.group.theme",
        rows: &[(
            "follow_system",
            "settings.appearance.follow_system.title",
            "settings.appearance.follow_system.body",
        )],
    },
    Group {
        page: PAGE_CAPTURE,
        heading: "settings.capture.group.hud",
        rows: &[
            ("dim_opacity", "settings.appearance.dim_opacity", ""),
            (
                "capture.crosshair",
                "settings.capture.crosshair.title",
                "settings.capture.crosshair.body",
            ),
            (
                "capture.size_label",
                "settings.capture.size_label_row.title",
                "",
            ),
            (
                "capture.loupe",
                "settings.capture.loupe.title",
                "settings.capture.loupe.body",
            ),
            (
                "capture.loupe_on_select",
                "settings.capture.loupe_on_select.title",
                "settings.capture.loupe_on_select.body",
            ),
            (
                "capture.loupe_zoom",
                "settings.capture.loupe_zoom.title",
                "",
            ),
            (
                "capture.loupe_size",
                "settings.capture.loupe_size_row.title",
                "",
            ),
        ],
    },
    Group {
        page: PAGE_CAPTURE,
        heading: "settings.capture.group.behavior",
        rows: &[
            (
                "smart_region",
                "settings.general.smart_region.title",
                "settings.general.smart_region.body",
            ),
            #[cfg(target_os = "linux")]
            (
                "capture.a11y_region",
                "settings.capture.a11y_region.title",
                "settings.capture.a11y_region.body",
            ),
            (
                "capture.window_snap",
                "settings.capture.window_snap.title",
                "settings.capture.window_snap.body",
            ),
            (
                "capture.double_click_copy",
                "settings.capture.double_click_copy.title",
                "settings.capture.double_click_copy.body",
            ),
            (
                "capture.keep_open_after_copy",
                "settings.capture.keep_open_after_copy.title",
                "settings.capture.keep_open_after_copy.body",
            ),
            (
                "capture.keep_open_after_save",
                "settings.capture.keep_open_after_save.title",
                "settings.capture.keep_open_after_save.body",
            ),
            (
                "capture.right_click_cancel",
                "settings.capture.right_click_cancel.title",
                "settings.capture.right_click_cancel.body",
            ),
        ],
    },
    Group {
        page: PAGE_CAPTURE,
        heading: "settings.capture.group.scroll",
        rows: &[
            (
                "scroll.default_axis",
                "settings.scroll.default_axis.title",
                "",
            ),
            (
                "scroll.max_length",
                "settings.scroll.max_length.title",
                "settings.scroll.max_length.body",
            ),
            (
                "scroll.transparency_mode",
                "settings.scroll.transparency.title",
                "settings.scroll.transparency.body",
            ),
        ],
    },
    Group {
        page: PAGE_VIDEO,
        heading: "settings.capture.group.record",
        rows: &[
            (
                "record.fps",
                "settings.record.fps.title",
                "settings.record.fps.body",
            ),
            (
                "record.draggable",
                "settings.record.draggable.title",
                "settings.record.draggable.body",
            ),
            (
                "record.show_cursor",
                "settings.record.show_cursor.title",
                "settings.record.show_cursor.body",
            ),
            (
                "record.max_duration_secs",
                "settings.record.max_duration.title",
                "settings.record.max_duration.body",
            ),
        ],
    },
    Group {
        page: PAGE_ANNOTATION,
        heading: "settings.annotation.group.behavior",
        rows: &[
            (
                "annotation_auto_select",
                "settings.general.annotation_auto_select.title",
                "settings.general.annotation_auto_select.body",
            ),
            (
                "annotation.renumber_on_delete",
                "settings.general.renumber_on_delete.title",
                "settings.general.renumber_on_delete.body",
            ),
            (
                "annotation.smooth_pencil",
                "settings.annotation.smooth_pencil.title",
                "settings.annotation.smooth_pencil.body",
            ),
        ],
    },
    Group {
        page: PAGE_ANNOTATION,
        heading: "settings.annotation.group.colors",
        rows: &[
            (
                "annotation.default_color_index",
                "settings.annotation.default_color.title",
                "",
            ),
            (
                "annotation.highlighter_color_index",
                "settings.annotation.highlighter_color.title",
                "",
            ),
        ],
    },
    Group {
        page: PAGE_ANNOTATION,
        heading: "settings.annotation.group.shapes",
        rows: &[
            (
                "annotation.stroke_width",
                "settings.annotation.stroke_width.title",
                "",
            ),
            (
                "annotation.geometry_radius",
                "settings.annotation.geometry_radius.title",
                "",
            ),
            (
                "annotation.geometry_fill",
                "settings.annotation.geometry_fill.title",
                "",
            ),
            (
                "annotation.arrow_style",
                "settings.annotation.arrow_style.title",
                "",
            ),
        ],
    },
    Group {
        page: PAGE_ANNOTATION,
        heading: "settings.annotation.group.highlighter",
        rows: &[
            (
                "annotation.highlighter_width",
                "settings.annotation.highlighter_width.title",
                "",
            ),
            (
                "annotation.highlighter_blend",
                "settings.annotation.highlighter_blend.title",
                "",
            ),
        ],
    },
    Group {
        page: PAGE_ANNOTATION,
        heading: "settings.annotation.group.text_badge",
        rows: &[
            (
                "annotation.text_size",
                "settings.annotation.text_size.title",
                "",
            ),
            (
                "annotation.text_bold",
                "settings.annotation.text_bold.title",
                "",
            ),
            (
                "annotation.text_outline",
                "settings.annotation.text_outline.title",
                "settings.annotation.text_outline.body",
            ),
            (
                "annotation.text_wrap",
                "settings.general.text_wrap.title",
                "settings.general.text_wrap.body",
            ),
            (
                "annotation.number_size",
                "settings.annotation.number_size.title",
                "",
            ),
            (
                "annotation.number_format",
                "settings.annotation.number_format_row.title",
                "",
            ),
            (
                "annotation.number_fill",
                "settings.annotation.number_fill.title",
                "settings.annotation.number_fill.body",
            ),
        ],
    },
    Group {
        page: PAGE_ANNOTATION,
        heading: "settings.annotation.group.effects",
        rows: &[
            (
                "annotation.mosaic_strength",
                "settings.annotation.mosaic_strength.title",
                "",
            ),
            (
                "annotation.eraser_size",
                "settings.annotation.eraser_size.title",
                "",
            ),
            (
                "annotation.spotlight_opacity",
                "settings.annotation.spotlight_opacity.title",
                "",
            ),
            (
                "annotation.spotlight_ellipse",
                "settings.annotation.spotlight_ellipse.title",
                "",
            ),
            (
                "annotation.magnifier_zoom",
                "settings.annotation.magnifier_zoom.title",
                "",
            ),
            (
                "annotation.magnifier_ellipse",
                "settings.annotation.magnifier_ellipse.title",
                "",
            ),
            (
                "annotation.magnifier_shadow",
                "settings.annotation.magnifier_shadow.title",
                "",
            ),
        ],
    },
    Group {
        page: PAGE_EXPORT,
        heading: "settings.export.group.location",
        rows: &[
            (
                "export.auto_save",
                "settings.export.auto_save.title",
                "settings.export.auto_save.body",
            ),
            (
                "export.remember_last_dir",
                "settings.export.remember_last_dir.title",
                "settings.export.remember_last_dir.body",
            ),
            (
                "export.copy_on_save",
                "settings.export.copy_on_save.title",
                "settings.export.copy_on_save.body",
            ),
            (
                "export.save_on_copy",
                "settings.export.save_on_copy.title",
                "settings.export.save_on_copy.body",
            ),
            (
                "export.clipboard_file_uri",
                "settings.export.clipboard_file_uri.title",
                "settings.export.clipboard_file_uri.body",
            ),
        ],
    },
    Group {
        page: PAGE_EXPORT,
        heading: "settings.history.group",
        rows: &[
            (
                "history.enabled",
                "settings.history.enabled.title",
                "settings.history.enabled.body",
            ),
            (
                "history.max_entries",
                "settings.history.max_entries.title",
                "settings.history.max_entries.body",
            ),
        ],
    },
    Group {
        page: PAGE_EXPORT,
        heading: "settings.export.group.naming",
        rows: &[(
            "export.filename_template",
            "settings.export.filename_template.title",
            "",
        )],
    },
    Group {
        page: PAGE_EXPORT,
        heading: "settings.export.group.encoding",
        rows: &[
            (
                "export.format",
                "settings.export.format_row.title",
                "settings.export.format_row.body",
            ),
            (
                "export.png_compression",
                "settings.export.png_compression_row.title",
                "",
            ),
            (
                "export.jpeg_quality",
                "settings.export.jpeg_quality.title",
                "",
            ),
        ],
    },
    Group {
        page: PAGE_NOTIFY,
        heading: "settings.notify.group",
        rows: &[
            (
                "notify.enabled",
                "settings.notify.enabled.title",
                "settings.notify.enabled.body",
            ),
            (
                "notify.show_thumbnail",
                "settings.notify.show_thumbnail.title",
                "",
            ),
            ("notify.on_copy", "settings.notify.events.copy", ""),
            ("notify.on_save", "settings.notify.events.save", ""),
            ("notify.on_ocr", "settings.notify.events.ocr", ""),
            ("notify.on_qr", "settings.notify.events.qr", ""),
            (
                "notify.timeout_secs",
                "settings.notify.timeout_secs.title",
                "",
            ),
        ],
    },
    Group {
        page: PAGE_PIN,
        heading: "settings.pin.group",
        rows: &[
            ("pin.opacity", "settings.pin.opacity.title", ""),
            (
                "pin.double_click",
                "settings.pin.double_click_row.title",
                "",
            ),
            (
                "pin.zoom_modifier",
                "settings.pin.zoom_modifier_row.title",
                "",
            ),
            (
                "pin.opacity_modifier",
                "settings.pin.opacity_modifier_row.title",
                "",
            ),
            ("pin.zoom_step", "settings.pin.zoom_step.title", ""),
            ("pin.max_history", "settings.pin.max_history.title", ""),
            (
                "pin.snap_to_edge",
                "settings.pin.snap_to_edge.title",
                "settings.pin.snap_to_edge.body",
            ),
            (
                "pin.snap_to_pins",
                "settings.pin.snap_to_pins.title",
                if cfg!(target_os = "macos") {
                    "settings.pin.snap_to_pins.body_mac"
                } else {
                    "settings.pin.snap_to_pins.body"
                },
            ),
            ("pin.show_border", "settings.pin.show_border.title", ""),
            ("pin.shadow", "settings.pin.shadow.title", ""),
        ],
    },
    Group {
        page: PAGE_OCR,
        heading: "settings.ocr_page.group.models",
        rows: &[("ocr.model", "settings.ocr_page.group.models", "")],
    },
    Group {
        page: PAGE_OCR,
        heading: "settings.ocr_page.group.behavior",
        rows: &[
            (
                "ocr.assume_upright",
                "settings.ocr_page.upright.title",
                "settings.ocr_page.upright.body",
            ),
            (
                "ocr.join_lines",
                "settings.ocr_page.join_lines.title",
                "settings.ocr_page.join_lines.body",
            ),
        ],
    },
    #[cfg(any(windows, target_os = "macos"))]
    Group {
        page: PAGE_KEYS,
        heading: "settings.keys_page.tray",
        rows: &[
            ("tray_keys.capture", "tray.screenshot", ""),
            ("tray_keys.pin_clipboard", "tray.pin_clipboard", ""),
            ("tray_keys.restore_pin", "tray.restore_pin", ""),
            (
                "tray_keys.screenshot_history",
                "tray.screenshot_history",
                "",
            ),
            ("tray_keys.pin_history", "tray.pin_history", ""),
            ("tray_keys.settings", "tray.settings", ""),
            ("tray_keys.quit", "tray.quit", ""),
        ],
    },
    Group {
        page: PAGE_KEYS,
        heading: "settings.keys_page.group.custom",
        rows: &[
            ("keys.clear", "settings.keys_page.clear", ""),
            #[cfg(target_os = "linux")]
            ("keys.collage", "toolbar.collage", ""),
            ("keys.copy", "settings.keys_page.copy", ""),
            ("keys.delete", "settings.keys_page.delete", ""),
            ("keys.expand_bottom", "settings.keys_page.expand_bottom", ""),
            ("keys.expand_left", "settings.keys_page.expand_left", ""),
            ("keys.expand_right", "settings.keys_page.expand_right", ""),
            ("keys.expand_top", "settings.keys_page.expand_top", ""),
            ("keys.ocr", "settings.keys_page.ocr", ""),
            ("keys.pin", "settings.keys_page.pin", ""),
            ("keys.qr", "settings.keys_page.qr", ""),
            ("keys.redo", "settings.keys_page.redo", ""),
            ("keys.record", "settings.keys_page.record_video", ""),
            ("keys.save", "settings.keys_page.save", ""),
            ("keys.scroll", "settings.keys_page.scroll", ""),
            ("keys.select_screen", "settings.keys_page.select_screen", ""),
            ("keys.settings", "settings.keys_page.settings", ""),
            ("keys.shrink_bottom", "settings.keys_page.shrink_bottom", ""),
            ("keys.shrink_left", "settings.keys_page.shrink_left", ""),
            ("keys.shrink_right", "settings.keys_page.shrink_right", ""),
            ("keys.shrink_top", "settings.keys_page.shrink_top", ""),
            ("keys.tool_arrow", "settings.keys_page.tool_arrow", ""),
            ("keys.tool_ellipse", "settings.keys_page.tool_ellipse", ""),
            ("keys.tool_eraser", "settings.keys_page.tool_eraser", ""),
            (
                "keys.tool_highlighter",
                "settings.keys_page.tool_highlighter",
                "",
            ),
            ("keys.tool_line", "settings.keys_page.tool_line", ""),
            (
                "keys.tool_magnifier",
                "settings.keys_page.tool_magnifier",
                "",
            ),
            ("keys.tool_mosaic", "settings.keys_page.tool_mosaic", ""),
            ("keys.tool_number", "settings.keys_page.tool_number", ""),
            ("keys.tool_pencil", "settings.keys_page.tool_pencil", ""),
            ("keys.tool_polyline", "settings.keys_page.tool_polyline", ""),
            (
                "keys.tool_rectangle",
                "settings.keys_page.tool_rectangle",
                "",
            ),
            ("keys.tool_select", "settings.keys_page.tool_select", ""),
            (
                "keys.tool_spotlight",
                "settings.keys_page.tool_spotlight",
                "",
            ),
            ("keys.tool_text", "settings.keys_page.tool_text", ""),
            ("keys.undo", "settings.keys_page.undo", ""),
        ],
    },
];
