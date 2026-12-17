# Settings, themes and input

Suppose a user changes the copy shortcut while an existing capture still
holds the old keymap. The settings window writes the edit to disk. The
next capture reads the new value. No running gesture changes meaning.

## What survives a save?

`src/model/settings/file.rs` deserializes known sections with defaults.
The settings editor preserves unknown keys and sections when writing the
merged TOML. Comments do not survive that round trip. This lets an older
binary edit a known value without deleting a newer section. Test malformed
input separately from unknown but valid TOML.

`model/settings.rs::current` returns an owned Arc snapshot. Keep the owner
alive while borrowing fields. Annotation palette changes use copy-on-write.
The settings window has a working copy and writes through to the file.
Capture, export, toolbar, annotation, custom action and OCR modules keep
their validation and defaults with the setting they own. Compare the
result with `docs/settings.example.toml`.

## From a shortcut to a handler

`actions.rs` ties stable settings IDs to action types. Runtime keystrokes
pass through `parse_keystroke` and `KeyBinding::load`. The recorder in
`ui/settings/keys.rs` handles conflicts including confirmation for canvas
overrides. A toolbar button dispatches the same action as its shortcut.
The focused window handles it. A text editor can own a keystroke while
it has focus, so testing only the parser misses dispatch errors.

## From theme to pixels

`ui/theme/load.rs` selects a complete base palette and applies field
overrides through ColorKey. With system following enabled the light and
dark bases differ, while a flat override applies to both. For example, an
explicit dim opacity stays fixed during an appearance switch. Keep the
schema aligned with `docs/theme.example.toml`.

The settings toplevel wraps its view in Root for regular window services
such as managed tooltips. Capture and pin layers use bare windows.
`locales/ui.yml` supplies English and Simplified Chinese text with English
fallback. `i18n/settings.rs` keeps translation on the presentation side of
the model boundary.

Run `cargo test model::settings`, `cargo test actions::` and
`cargo test ui::settings` to cover persistence, parsing and widget behavior.
