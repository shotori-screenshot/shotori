# Settings, themes and input

The NSH preferences window provides switches for common flags and a TOML editor for every section. Opening it expands
defaults in a temporary directory. Saving validates all sections and
the theme, checks both originals for concurrent edits, then replaces the
settings file and saves a changed theme separately. A failed theme write
can follow a successful settings write. Test with
`defaults_round_trip_and_stale_writes_fail`.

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

`crates/actions/src/lib.rs` maps stable settings IDs to default chords.
`parse_keystroke` validates modifiers and `normalized_chord` canonicalizes
their order. The NSH session gives active text input first refusal, then
resolves configured shortcuts and custom actions before canvas fallbacks.
Toolbar and keyboard commands share `Session::act`.

## From theme to pixels

`crates/theme/src/load.rs` selects a complete base palette and applies field
overrides through ColorKey. With system following enabled the light and
dark bases differ, while a flat override applies to both. For example, an
explicit dim opacity stays fixed during an appearance switch. Keep the
schema aligned with `docs/theme.example.toml`.

`locales/ui.yml` supplies English and Simplified Chinese text with English
fallback. `crates/ui/src/labels.rs` keeps translation on the presentation side of
the model boundary.

Run `cargo test -p settings`, `cargo test -p actions` and
`cargo test -p shotori-nsh` to cover persistence, parsing and event routing.
