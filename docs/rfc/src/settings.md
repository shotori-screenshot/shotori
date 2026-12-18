# Settings, themes and input

The NSH preferences window provides switches for common flags and a TOML editor for every section. Opening it expands
defaults in a temporary directory. Saving validates all sections and
the theme, checks both originals for concurrent edits, then replaces the
settings file and saves a changed theme separately. A failed theme write
can follow a successful settings write. Test with
`defaults_round_trip_and_stale_writes_fail`. The individual GPUI controls
described below remain in the `settings_ui` workspace package.

Suppose a user changes the copy shortcut while an existing capture still
holds the old keymap. The settings window writes the edit to disk. The
next capture reads the new value. No running gesture changes meaning.

## What survives a save?

`crates/settings/src/file.rs` deserializes known sections with defaults.
The settings editor preserves unknown keys and sections when writing the
merged TOML. Comments do not survive that round trip. This lets an older
binary edit a known value without deleting a newer section. Test malformed
input separately from unknown but valid TOML.

`crates/settings/src/lib.rs::current` returns an owned Arc snapshot. Keep the owner
alive while borrowing fields. Annotation palette changes use copy-on-write.
The settings window has a working copy and writes through to the file.
Capture, export, toolbar, annotation, custom action and OCR modules keep
their validation and defaults with the setting they own. Compare the
result with `docs/settings.example.toml`.

## From a shortcut to a handler

`crates/actions/src/lib.rs` ties stable settings IDs to action types. Runtime keystrokes
pass through `parse_keystroke` and `KeyBinding::load`. The recorder in
`crates/settings_ui/src/keys.rs` handles conflicts including confirmation for canvas
overrides. A toolbar button dispatches the same action as its shortcut.
The focused window handles it. A text editor can own a keystroke while
it has focus, so testing only the parser misses dispatch errors.

## From theme to pixels

`crates/theme/src/load.rs` selects a complete base palette and applies field
overrides through ColorKey. With system following enabled the light and
dark bases differ, while a flat override applies to both. For example, an
explicit dim opacity stays fixed during an appearance switch. Keep the
schema aligned with `docs/theme.example.toml`.

The settings toplevel wraps its view in Root for regular window services
such as managed tooltips. Capture and pin layers use bare windows.
`locales/ui.yml` supplies English and Simplified Chinese text with English
fallback. `crates/ui/src/labels.rs` keeps translation on the presentation side of
the model boundary.

Run `cargo test -p settings`, `cargo test -p actions` and
`cargo test -p settings_ui` to cover persistence, parsing and widget behavior.

## From each control to disk

Start at `crates/settings_ui/src/shell.rs` for the page routing. The files in
the table are relative to `crates/settings_ui/src/`. Keys without a section
belong at the top of `settings.toml`. A row with a section lists its
members. See `docs/settings.example.toml` for serialized values and
`crates/settings/src/file.rs` for validation on load.

| Page and source | Controls | Stored keys |
| --- | --- | --- |
| Appearance · `appearance.rs` | Language and motion | `language`, `capture.reduce_motion` |
| Appearance · `appearance.rs`, `theme_cards.rs` | System following, base palettes, color overrides | Separate `theme.toml`, including `follow_system`. See `docs/theme.example.toml` |
| Sidebar · `lib.rs` | Collapse or expand | `sidebar_collapsed` |
| Capture · `capture_page.rs` | Region candidates, window detection, compositor effects | `smart_region`, `capture.window_snap`, `capture.disable_transparency` |
| Capture | Pointer aids and label units | `[capture]` crosshair, size_label, loupe, loupe_on_select, loupe_zoom, loupe_size |
| Capture | Completion and mouse actions | `[capture]` keep_open_after_copy, keep_open_after_save, double_click_copy, right_click_cancel |
| Capture | Backdrop opacity | `dim_opacity` in `theme.toml` |
| Capture | Scroll direction, length and effects | `[scroll]` default_axis, max_length, transparency_mode, enter_command, exit_command |
| Capture · `toolbar_editor.rs`, `custom_actions.rs` | Ordered toolbar and inline commands | `toolbar.items`, `[[custom_actions]]`. Commands discovered in the actions directory have their own files |
| Annotation · `annotation_page.rs` | Selection after drawing, palette indices | `annotation_auto_select`, `annotation.default_color_index`, `annotation.highlighter_color_index`. The palette entries live in `toolbar.colors` |
| Annotation | Strokes, geometry and highlighting | `[annotation]` stroke_width, arrow_style, smooth_pencil, geometry_radius, geometry_fill, highlighter_width, highlighter_blend |
| Annotation | Labels and numbering | `[annotation]` text_size, text_wrap, text_bold, text_outline, number_size, number_fill, number_format, renumber_on_delete |
| Annotation | Filters, eraser and emphasis | `[annotation]` mosaic_strength, eraser_size, spotlight_opacity, spotlight_ellipse, magnifier_zoom, magnifier_ellipse, magnifier_shadow |
| Export · `export_page.rs` | Destination and naming | `[export]` auto_save, save_dir, remember_last_dir, filename_template |
| Export | Encoding and copy behavior | `[export]` format, png_compression, jpeg_quality, copy_on_save, save_on_copy, clipboard_file_uri |
| Desktop · `desktop_page.rs` | Notifications | `[notify]` enabled, on_copy, on_save, on_ocr, on_qr, show_thumbnail, timeout_secs |
| Desktop | Pin gestures and initial state | `[pin]` zoom_modifier, opacity_modifier, zoom_step, opacity, double_click |
| Desktop | Pin appearance, magnetism and history | `[pin]` show_border, shadow, snap_to_edge, snap_to_pins, max_history |
| OCR · `ocr.rs` | Model cards, orientation, joining lines, custom pipeline | `[ocr]` model, assume_upright, join_lines, custom_config. Downloaded files are cache state |
| Keys · `keys.rs` | Action recorder | `[keys]` keyed by action ID. Inline custom actions store their own `shortcut` |
| Advanced and About · `advanced.rs`, `about.rs` | Reload, reset, diagnostics and links | Commands. No corresponding page section is written |

### What happens when a control changes?

For example, the loupe slider rounds its input and clamps it to 2 through
8. The scroll length slider uses 2,000 through 100,000. A changed value
updates the editor's working copy and calls `SettingsWindow::persist`.
The method reports a missing configuration directory or failed save in
the window. A changed control alone cannot prove the file was written.
The toolbar also retires its drag state on commit.

Resetting Capture restores smart regions, capture defaults and scroll
defaults. It preserves reduced motion because Appearance owns that
control. If a dim override existed, the reset clears it and applies the
theme separately. Reload reads both files, reapplies language and palette,
and resynchronizes controls. A factory reset starts from defaults for both
files. Check these paths with `cargo test --workspace reset_helpers_preserve`,
`cargo test --workspace every_settings_page_renders`, `cargo test --workspace search_auto_navigates`
and `cargo test --workspace custom_actions_render_on_capture`.
