# Settings, themes and input

The NSH preferences window uses the groups in `panels/schema.rs`.
The schema separates a field's presentation page from its TOML section.
For example, the motion switch on Appearance writes `capture.reduce_motion`.
The sidebar, responsive theme previews and contrast-adjusted surfaces
live in `panels/preferences/sidebar.rs`, `panels/preferences.rs` and
`panels/palette.rs`. After a successful save the sidebar eases between
60 and 232 points over 180 ms using NSH display frames. Width, search
height and label opacity share one progress value. Reversing starts at
the displayed width. A hidden search field leaves the focus order but
keeps its query. The page stays mounted. Compare both directions and
reopen the window to verify persistence. Reduced motion skips the frames.

The gallery draws a miniature sidebar, text and accent button from each
built-in palette. The three-column grid wraps below 208 points per tile.
Only the preview scales on hover, and reduced motion skips this feedback.
Check long palette names with both sidebar widths and system following.

Section changes move a single selection background behind the buttons
over 175 ms. The buttons report local positions so filtering and the
bottom-aligned About row need no special offsets. If the selected row
is filtered out, hide the background. The new page enters from eight
points above or below over 150 ms. Initial mount, reselecting the same
page and editing settings do not replay the entrance. Check rapid changes
and reduced motion in a private compositor.

The About page centers its identity, links, technology credits and license
within the measured viewport. The viewport height is a minimum so short
windows can scroll. The links wrap independently of the diagnostic action,
which shares the Advanced page's copy operation. Check both sidebar widths
and both locales, including the Chinese website and documentation routes.

The toolbar editor keeps its input tiles stationary during sorting. After
four points of movement, the NSH responder freezes the original tile
origin in page coordinates. Only the icon children move, so the next
event cannot feed their visual offsets back into the drop calculation.
The dragged item previews its destination immediately. Neighbors ease
into their slots over 105 ms unless reduced motion is enabled. Release
inside the row commits `Settings::apply_drop`. A cancelled grab or release
outside the row discards the preview. Test both directions and the bounds
with `reorder_preview_matches_commit_and_cancels_outside_the_row`.

NSH handles switches,
sliders, color pickers, shortcut focus and folder selection.
Discrete choices use NSH Base `menu_button` with stable setting IDs.
The desktop popup checks the persisted choice. A failed write leaves the
previous selection visible. The theme picker adds `color_eye_dropper`
only where the system can sample screen colors. On macOS the sidebar
uses AppKit's sidebar material.

The active section owns its scroll container. Changing sections creates
a fresh viewport. Theme changes, reloads and resets rebuild the content
inside that viewport so the same section keeps its scroll position.
Ordinary switches and default color choices update local signals after
a successful write. The switch track, thumb and checked state read the
same signal. Track colors ease over 105 ms and the thumb translates over
120 ms without changing layout. The motion preference itself switches
immediately. Either system or app reduced motion skips both transitions.
Search filters the navigation rows without remounting its
input or the page.

Standalone settings and history windows on macOS install Capture and Dock
commands through NSH. Standard application, editing and window roles
come from NSH. Panel links and paths use `open_url` and `open_path`.
Failures surface in an alert. On Linux the diagnostics copy action still
uses the clipboard child so offers can outlive the window. Other desktop
hosts use NSH's text clipboard.

The reset, cache removal and history clearing commands use
`alert_dialog`. macOS presents an NSAlert. Linux and Windows use the
hosted dialog supplied by NSH. Only a resolved affirmative action can
run the operation. Escape, dismissal or a dialog error leaves data intact.
Test the confirmation in a private profile by cancelling, then selecting
a different language and verifying the saved setting.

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
without a dedicated control. Path buttons show home-relative names and
copy absolute paths. Open and reload remain separate actions. The storage
bar shows the share of cached bytes for temporary files and OCR models,
not free disk space. Empty categories disable cleanup. Check cancellation
and confirmation against isolated cache directories. Diagnostics use the
selected desktop backend. The NSH collapsible respects reduced motion and
keeps the copy action available when closed.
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
Inline edits patch one slot in the current TOML document. A long-lived
pin board must preserve changes saved by another window. A malformed
document stays untouched and the session keeps the local color.
The settings window keeps a working copy. Its color swatch and popover share
an NSH `ColorPicker` and commit through the document on change end.
Read both the picker's six-digit RGB and the serializer's eight-digit
opaque RGBA through `settings::color::opaque_hex` for every swatch.
Default drawing and highlighter colors bind by slot, even for duplicate colors.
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
