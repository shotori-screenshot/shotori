# Settings, themes and input

Settings, pin history and OCR setup use `panel_window` in `panels.rs`.
It keeps the native window title and system buttons while NSH draws the
56-point header. The host appearance follows the palette at launch and
after settings edits so a light desktop can show legible controls over a
dark canvas. Check both directions with opposite desktop and app themes.

The settings heading stays outside the scroll view. The sidebar floats
12 points from the left, top and bottom edges with 18-point corners,
a theme border and, outside macOS, a card shadow when the palette supplies one. Only the sidebar has these margins so
the heading stays aligned with the native title bar. The top margin counts
toward the space reserved for left-side system buttons. On macOS the window
moves the native traffic lights into the card's top-left corner, 12 points
from its left edge and centered vertically in the same header, so the
rounded corner and border never cross a button. The 84-point window control
capsule stays centered above the 60-point rail, leaving 12 points on
each side. Both expand to the shared 232-point width. In private Sway, drag
the heading, collapse the sidebar and switch pages. The title should
follow the page and the toggle should stay clear of the system buttons.

`shotori settings` opens General. Its Language & motion group holds language
and reduced motion. Startup contains the login switch. `settings general`
selects this page (formerly an alias for Advanced). Use `settings advanced`
for diagnostics and maintenance. `settings appearance` opens system theme
following, the palette gallery and custom colors.

`panels/schema.rs` pairs each CLI page with its label and icon in `TABS`.
The sidebar searches translated page, group and control names plus the
palette and custom color headings. Presentation and storage stay separate.
General writes `capture.reduce_motion` in the capture table, and resetting
Capture preserves it. Appearance keeps its values in the theme file.
Test the routes with `navigation_matches_cli_order_and_separates_general_from_theme`
and `search_routes_language_startup_and_palette_to_their_pages`.

The Video page (`shotori settings video`, alias `record`) owns `[record]`.
Frame rate and duration accept exact integers on Save. Invalid values leave
the file unchanged. Keep the draft, mark its field and add a persistent
localized correction below it. Clear only that row's correction on a
valid edit. The editor still checks the on-disk original at Save.
`recording_drafts_keep_zero_duration_but_reject_zero_fps_and_bad_numbers`
checks both ranges and malformed drafts.
Cursor capture and grip visibility apply on toggle.
Resetting Capture preserves these preferences. Resetting Video restores
60 FPS, unlimited duration, visible cursor and an external drag handle.
See [recording](record.md) for the drag and pause lifecycle.

The sidebar, responsive theme previews and contrast-adjusted surfaces
live in `panels/preferences/sidebar.rs`, `panels/preferences.rs` and
`panels/palette.rs`. After a successful save the sidebar eases between
60 and 232 points over 180 ms with cubic ease-out. On macOS the layout
reserves at least 84 points for the controls. Two mirrored curves pinch the
sidebar below the stationary native buttons, then recede to leave a
12-point gap. The toggle moves down with the rail. Skip the cutout when
the host hides the controls. Check the join in both light and dark mode,
including a reversal during the pinch. Width, search
height and label opacity share one progress value. Reversing starts at
the displayed width. A hidden search field leaves the focus order but
keeps its query. The page stays mounted. Compare both directions and
reopen the window to verify persistence. Reduced motion skips the frames.

Copying a configuration path or diagnostic report and reloading from disk
show a single NSH toast over the settings pane. The editor reserves its
persistent status for errors because edit handlers check it for failure.
Each toast owns a two-second timer. The notice signal uses
`SignalEquals::Never` so copying twice replaces the timer even when the
message is identical. In a private Sway session, copy twice one second
apart, switch pages and check that the toast disappears two seconds after
the second click without shifting the page. A failed reload must leave a
readable error instead of a success confirmation.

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
and the Chinese and default website and documentation routes.

The toolbar editor claims a drag after four points of movement. Clicking
a current tile or dropping it anywhere in the Add buttons area hides it.
The remaining tiles close the gap as soon as the pointer leaves the strip.
Clicking a palette tile appends it. Dragging a
palette button or reusable separator into the strip reserves one extra slot and previews
insertion at the nearest gap. Existing tiles reorder at tile boundaries.
The responder stays on its original tile. A pointer-transparent root
overlay keeps the icon under the original grab point, including outside
the scroll viewport. Only the insertion gap snaps to a slot.
Neighbors ease into place over 105 ms unless reduced motion is enabled.
Hovering the palette or dragging across it reveals localized names beside
the icons. Width and opacity ease in and out over 160 ms, or change
immediately with reduced motion. The labels share the icon hit targets.
The hover state survives a save so dropping a tool keeps the names open
until the pointer leaves.

The editor measures the horizontal viewport in page coordinates and
tracks its scroll offset. Holding a drag within one tile of either edge
scrolls until the content ends. Each offset change recomputes the slot
even with a stationary pointer. Release inside the viewport commits
`Settings::apply_drop`. Cancellation or release outside both regions discards the
preview. Tests in `preferences/tools.rs` cover both reorder directions,
palette insertion, edge scrolling and cancellation bounds.

NSH handles switches,
sliders, color pickers, shortcut focus and folder selection.
Discrete choices use NSH Base `menu_button` with stable setting IDs.
On Linux, `linux::menu_tokens` maps the active palette to both NSH
appearance variants. Native menus use an opaque toolbar background so
controls below the popup cannot show through. The settings revision
effect refreshes the tokens even for changes between two dark palettes.
The desktop popup checks the persisted choice. A failed write leaves the
previous selection visible. The theme picker adds `color_eye_dropper`
only where the system can sample screen colors. On macOS the sidebar
uses AppKit's sidebar material.

The active section owns its scroll container. Changing sections creates
a fresh viewport. Theme changes, reloads and resets rebuild the content
inside that viewport so the same section keeps its scroll position.
Ordinary switches and default color choices update local signals after
a successful write. The switch track, thumb and checked state read the
same signal. Track colors ease over 95 ms and the thumb translates over
120 ms without changing layout. The motion preference itself switches
immediately. Either system or app reduced motion skips both transitions.
Search filters the navigation rows without remounting its
input or the page.

The current page and sidebar provide a scoped `PanelMotion` value from
the settings draft. After a successful change to `capture.reduce_motion`
the revision refreshes mounted controls. A failed write keeps the old
policy. Standalone History and OCR setup use the process preference.
`panels::command` shares Capsule pressure and cancellation while keeping
the standalone palette and target size. Custom actions reuse the same
switch as the main form. The interaction tables live in `docs/design/settings.md`.

Settings and History both call `page_frame` with the previous and
current destinations. Equal destinations suppress the entrance on first
mount and data refreshes. Each history tab reports its bounds to a
stationary tab strip. Only a change between measured tabs enables
horizontal travel. Refreshes, decoder responses and counts leave the
strip in place.

History shares the indeterminate track below while its active store
loads. Only a successful read exposes a count and cards. A read error
offers Retry in place. The [History window](pins.md) uses separate
workers for each tab and discards stale responses.

The OCR setup and model list share `download_track`. The polling task
publishes an optional percentage, with `None` before the worker knows
the file size. NSH takes 0–100 and a full-height indicator. Only the
indeterminate segment repeats, and it stays still with reduced motion.
The worker decides success. Neither reaching 100% nor cancelling a
request installs a component. A running row retains the Cancel action
even if another job finishes installing the shared runtime. Exercise
the unknown-size and cancellation paths in a private profile by holding
the cache lock before starting a transfer. The `panels::tests` cases
check unknown and oversized byte counts and both page directions.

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
external. Merge each inline action by ID, carrying unknown fields through a
rename and dropping them on deletion. The SVG picker validates the extension,
UTF-8, SVG marker and 256 KiB bound. The form owns the bytes until Save.
Only a successful commit retains the unique file under the icons directory.
Replacing or cancelling a draft leaves the directory alone.
The capture caches icons per editing session and falls back to a short
label when a file disappears. Tests in `panels/preferences/custom.rs` cover conflicts, reserved
keys, the icon set and a rename/delete round trip with an unknown table.
The export template preview uses the real filename formatter at 1920 × 1080.
The Export page also hosts `[history]` (`enabled`, off by default, and
`max_entries`, `1..=200`) for opt-in local screenshot history, kept separate
from `[export].save_on_copy` and `[pin].max_history`.
Preferences use NSH 0.11's single-path file dialogs. The export page
opens a folder, SVG import and OCR configuration open one file, and
creating an OCR template suggests `shotori-custom-ocr.toml` in the save
dialog. Cancellation leaves the previous value untouched. Dialog errors
appear in the editor status.

The model picker uses the existing per-model download worker and its
cancellation flag. Advanced links to the configuration files for fields
without a dedicated control. Path buttons show home-relative names and
copy absolute paths. Open and reload remain separate actions. The storage
bar shows the share of cached bytes for temporary files and OCR models,
not free disk space. Empty categories disable cleanup. Check cancellation
and confirmation against isolated cache directories. Diagnostics use the
selected desktop backend. The NSH collapsible respects reduced motion and
keeps the copy action available when closed.
Reset requires confirmation and uses the same in-memory merge as ordinary
edits. Page controls commit immediately except for explicit local drafts
such as Video numbers, the filename template and custom action forms.

The Launch at login switch reads the [OS registration](exits.md#launch-at-login)
when the window opens and regains focus. On macOS a registered item awaiting
consent stays removable and offers a button to open Login Items. Loading
`launch_at_login` from TOML never changes OS settings.

Opening the panel expands defaults in memory. Both startup and the editor
call `Settings::parse_document` with the real path and the proposed text.
Each save rechecks the adjacent `actions/` directory. A confirmed canvas
override remains a warning. Invalid assignments block publication and stay
visible for correction. Unreadable or structurally invalid TOML cannot be
merged safely. Localized messages stay in the window and the full diagnostic
goes to stderr.

Settings, theme and inline swatch writers take a shared directory lock
(`.settings.lock`) across rereading and replacement. Different swatch
edits can merge by slot. Conflicting slots, unrelated stale edits and
concurrent theme changes require reload. Stage and sync each changed file
in its destination directory. When both files change, prepare the previous
settings bytes before publishing either. If the theme rename fails, restore
those bytes or remove the newly created settings file. A rollback failure
triggers a reload and a partial-save message. Two renames cannot guarantee
atomicity across a crash. External editors can also ignore the lock.
Tests cover `read_only_theme_cannot_partially_reset_settings`,
`second_publish_failure_restores_original_bytes_or_absence` and
`simultaneous_swatch_writes_preserve_both_slots`.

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
Toolbar and keyboard commands share Session::act. The combined registry is
generated from the capture, selection and annotation groups. The keyboard
module handles unmodified Escape and Enter after text and menu routing.
Ctrl+Enter can invoke Save without accepting a polyline. Pin editing
uses the same configured annotation group, including Shift+H for Spotlight,
while capture-only actions stay unavailable. Test the exact command and
shape in configured_chords_reach_save_and_remapped_pin_tools.

On macOS the factory shortcuts for pin, OCR, QR and scroll are ⌥P, ⌥O,
⌥Q and ⌥L. The recorder uses the key code for Option symbols such as π
so the binding matches the letter the capture window receives.
Older editors wrote all defaults into `[keys]`. When the original capture
group is complete, `upgrade_macos_keys` replaces literal old defaults only
if the Option chord is free across built-ins, inline actions and drop-ins.
If an omitted exit's new chord is taken, use the free old chord instead.
Explicit duplicates still go through the usual validation.

Loading never writes the file. The expanded settings document carries
`macos_shortcuts_migrated = true` before the editor validates its first
change. Saving persists that marker so a user can rebind to Command.
Check partial tables and collisions in
`macos_partial_tables_and_drop_ins_keep_their_shortcuts`.

Linux adds the [collage](collage.md) button between Record and Save in
the factory row. Explicit toolbar lists keep their order. When
`keys.collage` is absent, `resolve_keys_with_custom` checks overrides,
inline actions and drop-in commands before claiming Ctrl+J. If occupied,
try Ctrl+Shift+J, Ctrl+Alt+J and Ctrl+Alt+Shift+J in order. If all are
taken, preserve an empty binding through save and reload. Explicit
duplicate assignments follow the existing warning and fallback rules.

The Windows and macOS shortcut page also edits [resident tray commands](exits.md)
in `[tray_keys]`. No chord is registered by default. Choosing an unbound
command creates a draft row until the user records a chord. Removing it
or pressing Backspace clears the binding. The recorder accepts
function keys or letters and digits with Ctrl or Alt, optionally with Shift.
Invalid and duplicate entries are disabled individually with a warning.
Round-trip tests cover defaults, clearing, aliases, duplicates and future IDs.

### Remembered picker state

The save directory and recording format live outside the settings file.
The shared reader accepts regular UTF-8 files up to 128 KiB for a path
and 16 bytes for a format. Missing state falls back quietly. Log I/O
and decoding failures, replace complete state atomically and surface
a failed directory reset. Check
`picker_state_distinguishes_missing_invalid_and_unremovable_entries`.

## From theme to pixels

`crates/theme/src/load.rs` selects a complete base palette and applies field
overrides through ColorKey. With system following enabled the light and
dark bases differ, while a flat override applies to both. For example, an
explicit dim opacity stays fixed during an appearance switch. Keep the
schema aligned with `docs/theme.example.toml`.

`crates/shotori-nsh/src/appearance.rs` leaves the host scheme on System
when following. NSH observes the Linux settings portal and the Windows
app appearance. A portal reply may arrive after the first frame. Static
styles carry both palette variants. Views computing derived colors read
the reactive host scheme, including when another window already selected
the same half. Pin menus use adaptive surfaces and text. Button glyphs
retint through the reactive image source, leaving press state, opacity and
the recording format chevron mounted. Keep pin textures mounted through
a change. Fixed palettes resolve to identical colors for either host
variant. Check the appearance tests and switch dark to light and back
with an open pin menu and the loupe against the edge of a screen.

### System palette

With no explicit base, the Mac gallery selects the System palette. Other
platforms retain Shotori Dark. Selecting the System tile clears the
relevant name. The light and dark tiles work independently when separate
palettes are enabled. Saving an unrelated edit or resetting the preferences
must preserve this distinction, even when a named base matches the default.

Before opening a window, `macos::refresh_appearance` reads AppKit window,
label, secondary label, accent and separator colors on the main thread.
`theme::native` keeps this snapshot and reapplies flat overrides after
each refresh. The settings window observes NSH appearance and accent
changes and asks NSH to follow the system for native controls. The
sidebar uses the system sidebar material. Grouped settings use subtle
separators and no card shadow. Named palettes retain their own surfaces.
A custom toolbar fill or border keeps the heavier toolbar treatment
and disables glass on pin popups.

Run `native_defaults_preserve_edits_and_named_halves` and
`defaults_round_trip_and_stale_writes_fail`. On a Mac, change the
system accent and appearance with Settings open, switch to a named
palette and back, edit dim opacity, then relaunch and verify the
selection. Check text contrast over light and dark captures with
Reduce Transparency both on and off.

## Interface and notification languages

The UI and notification processes read the same top-level `language`
setting. For example, `pt_BR.UTF-8` selects Portuguese in automatic mode,
while an explicit `ja` selects Japanese regardless of the desktop locale.
`i18n::system_language` matches the primary language after normalizing case,
separators and encoding suffixes. Chinese uses the explicit Hans or Hant
script first, then Traditional Chinese for Taiwan, Hong Kong and Macao,
and Simplified Chinese elsewhere. Unsupported system languages fall back
to English. An invalid explicit ID produces a settings warning and uses
automatic mode. OCR model selection is independent.

`Language::ALL` lists the choices documented in `docs/settings.example.toml`.
`crates/ui/src/labels.rs` presents each language in its own spelling.
The embedded `locales/ui.yml` table uses English fallback. The Shotori
key audit checks every language column and interpolation variable before
fallback can mask a missing translation. The i18n tests cover regional
variants, settings search and notification actions.

Run `cargo test -p settings`, `cargo test -p actions` and
`cargo test -p shotori-nsh` to cover persistence, parsing and event routing.
