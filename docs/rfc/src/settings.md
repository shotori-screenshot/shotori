# Settings, themes and input

The NSH preferences window uses the groups in `panels/schema.rs`.
The schema separates a field's presentation page from its TOML section.
For example, the motion switch on Appearance writes `capture.reduce_motion`.
The sidebar, three-column theme previews and contrast-adjusted surfaces
live in `panels/preferences.rs` and `panels/palette.rs`.
The toolbar editor uses `Settings::apply_drop`. NSH handles switches,
sliders, selects, color pickers, shortcut focus and folder selection.
Capture includes the dim-opacity slider and the inline action editor.
The editor calls the typed action setters before saving. Renames update
toolbar references, deletion removes them and drop-in manifests stay
external. The SVG picker validates the extension, UTF-8, SVG marker and
256 KiB bound before copying into a unique file under the icons directory.
The capture caches icons per editing session and falls back to a short
label when a file disappears. Tests in `panels/preferences/custom.rs` cover conflicts, reserved
keys, the icon set and a rename/delete round trip with an unknown table.
The export template preview uses the real filename formatter at 1920 × 1080.
The OCR page opens or creates a custom model configuration using NSH
file dialogs. Cancelling a picker leaves the previous path alone.

The model picker uses the existing per-model download worker and its
cancellation flag. Advanced links to the configuration files for fields
without a dedicated control. Diagnostics use the selected desktop backend.
Reset requires confirmation and runs the normal merge in a scratch
directory to preserve unknown settings before validation and writing.

Opening the panel expands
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
