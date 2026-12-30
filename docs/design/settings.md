# Settings, History and OCR setup

[Capsule](capsule.md) · [Foundations](foundations.md) · [Controls](controls.md) · [Motion](motion.md) · [Settings implementation and persistence](../rfc/src/settings.md)

Standalone windows give people space to read, compare and edit. Keep a
stable header, one clear working area and a way to recover from a failed
action. Use the same command names, icon meanings and interaction states
as the floating editor. Grouped forms and image grids have their own
spacing and surfaces.

**Current** dimensions below are nominal logical points from the linked
Rust views. They describe starting sizes. **Review** rules are acceptance
criteria for new and changed UI. **Legacy** notes identify existing gaps
and should not be used as precedent.

## Window shell

Use [`launch`, `panel_window` and `header`](../../crates/shotori-nsh/src/panels.rs).
Start each panel with its localized native title. NSH draws a 56-point
title bar with system controls. Reserve their measured insets before
placing page content. Leave a drag region outside the scroll view.
Clicking a tab, field or header action must never begin a window drag.

| Surface | Current initial size | Stable elements | Scrollable area |
| --- | --- | --- | --- |
| Settings | 1120 × 780 | Navigation, page title, persistent error status | Active page, with its own scroll position |
| History | 960 × 660 | Title, tabs, count, actions, error status | Wrapping image grid or empty state |
| OCR setup | 540 × 280 | Title, required components, privacy message, cancellation and download controls | Status text, including long failure details |

The standalone process exits on its last window closing. Keep title
controls legible after an appearance change, including a light app on
a dark desktop and the inverse. Leave platform menus and window controls
under host management.

- **Linux.** Let NSH initialize GTK for a standalone window. Prepare fonts
  before activation. Use [the shared menu tokens](../../crates/shotori-nsh/src/linux.rs)
  for both appearance variants. Refresh on palette changes even when two
  consecutive palettes are both dark. Test left and right title controls.
- **macOS.** Refresh AppKit appearance on the main thread. Accessory
  activation allows focus without adding a Dock tile. Settings and History
  install application and Dock commands. Keep system application, edit
  and window roles. System colors use the native sidebar material and
  grouped cards without an added shadow. Preserve selected named palettes.
- **Windows.** Keep the host's native controls, appearance and desktop
  shortcuts. Check title insets and field alignment after a DPI change.
  Do not assume GTK decoration widths. Confirm real window behavior on
  the platform where the change lands.

## Surfaces and type

Use [`SettingsSurfaces`](../../crates/shotori-nsh/src/panels/palette.rs)
for page content. These colors adapt to the active palette. Verify the
result on its actual background, including overrides and native material.

| Role | Placement |
| --- | --- |
| `canvas_bg` | Continuous window background behind cards and navigation. Keep empty space quiet. |
| `sidebar_bg`, `card_bg` | Navigation and groups of related rows. Apply `card_shadow` once at the group boundary. |
| `well_bg` | Recessed regions such as search, image wells, segmented choices and help text. |
| `hairline`, `divider` | Outer one-point edge and the quieter separator between rows. Avoid a full border per row. |
| `pill_bg`, `pill_hover` | Interactive field backing and transient hover. Preserve the selected marker. |
| `selected_card_bg`, `primary` | Current page, choice or active model. Pair color with position, a check or a text cue. |
| `sidebar_text`, `muted` | Primary reading text and secondary explanation. Keep errors at reading contrast. |

Use platform UI type and NSH presets. At default NSH sizing, `text_xl`
is 20 on 28, `text_sm` is 14 on 20 and `text_xs` is 12 on 16. Use
semibold `text_xl` for page titles, regular `text_sm` for rows, menu
values and button text, muted `text_xs` for group labels and metadata.
Use monospace selectively for literal paths and technical values. Keep
the exposed path copyable in full when its display is shortened.

**Review.** Allow longer translations and increased text size to grow a
row or move its control to a second line. Keep the visual reading order
and Tab order aligned. Give every field an accessible name. Never rely
solely on a placeholder, icon, color or hover hint. Reserve room for the
focus outline, the longest value and the native control buttons. Inspect
CJK baselines, descenders and the last line after wrapping.

## Settings layout

[Window](../../crates/shotori-nsh/src/panels/preferences.rs) · [Pages](../../crates/shotori-nsh/src/panels/preferences/pages.rs) · [Theme preview](../../crates/shotori-nsh/src/panels/preferences/appearance.rs) · [Sidebar](../../crates/shotori-nsh/src/panels/preferences/sidebar.rs) · [Page schema](../../crates/shotori-nsh/src/panels/schema.rs)

| Part | Current geometry | Review |
| --- | --- | --- |
| Sidebar | 12 inset on left, top and bottom, 18 radius, 1 rim, 11 horizontal padding. Width 232 open and 60 collapsed. On macOS center the collapsed rail below the 84-point window controls. | Keep the macOS window buttons centered vertically in the 56-point header with 12 points to either side when collapsed. The collapsed controls sit in a 32-point capsule with a 12-point gap above the rail. Check toggle access during the pinch and on reversal. |
| Toggle and search | 34 square toggle with 16 glyph. Search occupies 208 × 28 inside a 40-high slot, radius 9 and 14 glyph. | Keep the query on collapse. Remove the hidden field from keyboard navigation. |
| Navigation | Rows 36 high, 4 gap, radius 10, horizontal inset 10, gap 10, 16 glyph. About follows flexible space. | One selection background sits behind the labels. Filtering can hide the selected row without changing the page. |
| Header and page | 32 horizontal insets. Title and body share a centered maximum width of 840. Body starts 12 below the header, groups are 20 apart, bottom space 40. | Keep the page heading outside the scroll container. A shorter window must still reach the last control. |
| Group | A muted heading above a card with 18 horizontal padding, rim 1 and radius 16, or 12 in native appearance. | Use one heading per related set. Keep dividers within the card. |
| Standard row | Height 55, or 48 in native appearance. Leading label, optional 14-point info glyph, flexible spacer and trailing field. Help well up to 340 wide, radius 8. | Align trailing controls by type. Long explanations and validation deserve their own readable lines. |

At the default width, an open sidebar leaves up to
`1120 − 12 − 232 − 64 = 812` points before additional host reservations.
A collapsed sidebar leaves more room, but the page stops growing at 840.
Use the measured viewport when wrapping. Title controls, scrollbars and
font scale can reduce usable space.

**Legacy.** Standard rows have fixed heights. Keep explicit accessible
names on custom inputs, including when the value replaces a placeholder.
Check narrow widths, text scaling and focus when extending these rows. Fix collisions at the layout level. Do not reduce the font size to
make a translation fit.

## Commands and editable controls

- Use the shared `panels::button` for a text action, `icon_button` for
  a compact command and `pill` for changing content. Each delegates to
  `capsule::pressable`. Give plain actions an 8-point radius and a
  stationary focus outline 2 points wide. Text commands use 12 points of
  horizontal padding and 8 vertical. A filled primary action uses the
  accent with its contrasting ink. Avoid filling more than one primary
  action in a row.
- Derive resting fields from the **card**. Blend in 7% foreground for
  dark and 5% for light. At hover blend 12% or 4% respectively into the
  theme hover color. Native cards use 5% and 10% foreground. Preserve
  separate track, check, selected tile and keyboard focus indicators.
- Hover changes color over 95 ms. Hold dims to 72% and compresses the
  content to 91% with the 120 ms pressure curve. A long row moves only
  the glyph or preview. The drag responder keeps control of toolbar
  tiles. Release outside restores the content without activation. Keep
  the immediate dimming, disabled state and checks under reduced motion.
- Use the same 36 × 20 switch for ordinary settings and custom action
  options. The 16-point thumb travels 16 points in 120 ms. A menu keeps
  its native popup and compresses its chevron. Swatch checks fade in
  place for 95 ms so transitioning between duplicate colors still marks
  the accepted slot. Open a custom action form with the 160 ms entrance.
  Cancel immediately. Validation failures preserve the draft.
- The diagnostics disclosure uses a 160 ms chevron and NSH's clipped
  reveal with a 160 ms spring response for the variable-height rows.
  The disclosure reports its expanded state even with motion reduced.

## Navigation and feedback

1. **Open.** Start on General or the requested [CLI page](../../crates/cli/src/lib.rs).
   Show the title and current selection immediately. Initial mounting and
   reselecting the current page have no page entrance.
2. **Switch.** Move the single selection background between measured
   visible rows over 175 ms. The incoming page travels from 8 points below
   for a later page or above for an earlier one, with opacity 65% to full
   over 150 ms. Keep the title, sidebar and system buttons stationary.
   Give the new page a fresh scroll viewport.
3. **Filter or resize.** Match localized titles, group names and labels.
   Suppress travel when a row's layout changes or the starting row is
   missing. A filtered-out selection hides its marker. Preserve the
   current page, scroll position, search caret and query while typing.
4. **Collapse or reverse.** Persist the target first. Over 180 ms, ease
   the real width between 60 and 232 and the search slot between 0 and
   40. Labels fade after 35% of expansion. On reversal start at the
   visible width. Keep the moving toggle's hit area aligned with it.
5. **Change a value.** Read the current settings document's motion
   preference together with the system preference. Skip transitions if
   either requests reduced motion. Keep the active scroll container when
   a palette, reset or reload replaces its contents. The motion preference
   itself always changes immediately.
6. **Report a result.** A small confirmation uses one accessible toast
   centered 24 points above the bottom of the content pane. It settles
   from 97% scale in 85 ms. Repeating
   the same message restarts its two-second lifetime. A page change
   cannot make an old timeout dismiss a newer message. Use persistent
   status for failures. Keep the page and controls in place.

Use the [field contracts](controls.md) for switches, inputs and menus.
Navigation is the only reason to replay a page transition. With motion
off, keep the same final indicator, thumb position and visible status.
For surface-specific timing see [motion](motion.md).

## Page responsibilities

Keep the [schema](../../crates/shotori-nsh/src/panels/schema.rs) and
`SettingsPage` in the same order. Route storage by TOML path even when
the visible page differs. The right column names a concrete check for
each section.

| Page | Content and decisions | Review |
| --- | --- | --- |
| General | Language, reduced motion and startup. The motion switch writes `capture.reduce_motion`. Login state comes from the OS. | Change language and check title, menu and search results. On macOS, show a path to approval where needed. Refresh registration on focus return. |
| Appearance | Follow system, light and dark choices, palette gallery and custom overrides. | Switch between two dark palettes, then light. Check native menu checks and text. On macOS preserve an unnamed System choice for each half. |
| Capture | Toolbar order, [custom actions](../../crates/shotori-nsh/src/panels/preferences/custom.rs), dim opacity, loupe, selection and scrolling. | Preserve the motion preference and Video values on Capture reset. Show Linux accessibility service status separately from the user's requested setting. |
| Annotation | Drawing behavior, swatches, default color slots and tool parameters. | Select two equal colors in different slots. The selected slot remains distinct. Reopen and draw to verify the saved setting. |
| Export | Folder, naming, formats, copy and screenshot history. | Preview the filename with the actual 1920 × 1080 example formatter. Cancel a folder picker. Keep screenshot retention independent of backup and pin history. |
| Pin | Pin behavior, zoom, opacity and pin history. | Toggle a switch near the bottom and adjust the zoom step. Keep the same scroll position and reopen to check persistence. |
| Notifications | Notification behavior, timeout and test action. | Try a test in an isolated environment. Preserve other settings on page reset. |
| Keys | Local bindings and optional Windows or macOS tray bindings. | Reject reserved and duplicate chords. Test a canvas override twice, Escape during recording, local reset and removal of a global binding. |
| OCR | Runtime, model selection, download and custom configuration. | Keep selected and downloaded states separate. Test missing runtime, cancel, retry and invalid configuration. |
| Video | Frame rate, maximum duration, cursor and grip. | Save an exact integer, reject out-of-range text and check the unlimited-duration value. Reset only `[record]`. |
| Advanced | Config paths, reload, cache use, diagnostics and factory reset. | Copy the full path, open the file, then reload explicitly. Cancel cleanup and reset against an isolated profile. |
| About | Identity, version, project links, technology credits, diagnostics and license. | Narrow the window, check paired link wrapping and the localized documentation destination. Keep all actions reachable. |

### Specialized layouts

- **Palette gallery.** A tile is at least 208 wide and 58 high with
  radius 14, 10 between tiles and up to three columns. Its 48 × 36
  miniature shows the candidate's colors. Its label and 20-point checked
  disc belong to the current UI. The miniature alone scales to 107%
  over 120 ms on hover. The tile color uses 95 ms. This preview exception
  stays out of ordinary command buttons. For three tiles reserve at least
  `3 × 208 + 2 × 10 = 644` usable points.
- **[Toolbar editor](../../crates/shotori-nsh/src/panels/preferences/tools.rs).**
  Use a 32-point pitch and 4-point padding. At four points of movement
  claim a drag, keep the responder mounted and let the floating icon
  follow the grab directly. Shift neighbors over 105 ms. Reveal palette
  names over 160 ms. Use tile boundaries for reorder and nearest gaps for
  insertion. The Add area also accepts removal. An outside drop cancels.
  Keep click-to-add and click-to-remove routes.
- **[Custom actions](../../crates/shotori-nsh/src/panels/preferences/custom.rs).**
  Align the form's 156-point labels with the fields. Separate the command,
  input source, destination and shortcut. Surface validation errors before
  dismissing the form. A renamed action keeps its toolbar position.
  If its icon disappears, preserve a short readable label.
- **[Advanced](../../crates/shotori-nsh/src/panels/preferences/advanced.rs).**
  Present paths relative to home where possible. Copy the absolute path.
  The storage bar compares cached categories. Label their sizes and
  disable cleanup for empty categories. Keep diagnostic copy available
  when details are closed. Separate reset from routine maintenance and
  require affirmative confirmation.
- **[About](../../crates/shotori-nsh/src/panels/preferences/about.rs).**
  Center a column up to 528 wide with 32 vertical padding and a minimum
  height equal to the viewport. Use a 96-point logo, 28-point identity
  and wrapping 34-high project links with 14-point glyphs. Allow vertical
  scrolling in short windows. Share the diagnostic action with Advanced.

### Worked review · a setting with a failed save

The [Video controls](../../crates/shotori-nsh/src/panels/preferences/controls.rs)
use explicit Save for 1–240 FPS and 0–86,400 seconds. Zero duration means
unlimited. Enter 241 FPS. Keep the typed text for correction and leave
disk unchanged. Then correct it to 60 and change the temporary settings
file externally before saving. The panel must refuse the stale write.
Explain the problem and keep reload reachable. After a successful reload,
change the field again, save and reopen the page.

**Current.** The document validates proposed settings and the theme.
A failed second write restores the original settings. If recovery also
fails, show a persistent partial-save message and reload both files.
Confirm that a read-only theme leaves the language unchanged after a
failed reset. Invalid video fields retain the typed number.
Reveal a correction below the row and mark the field with a one-point
edge. Keep the error through subsequent invalid edits. Clear it when a
valid draft replaces the bad value. Saving is still explicit.

## History

[Grid, card actions and thumbnail worker](../../crates/shotori-nsh/src/panels/history.rs)

Keep Screenshots and Pins in one window with separate stores, counts,
empty states and clear actions. `shotori history` defaults to Screenshots.
`shotori history pins` opens Pins. Switching tabs resets the visible error.
Display a count only after the active request succeeds. Preserve the native drag area.

- **Header.** Nest two 8-radius buttons inside a 10-radius well. Keep a
  visible border and fill on the active choice. Measure the heading
  *after* the native controls take space. At 620 usable points or more
  place quick actions in the heading. At 619 move them below it. Truncate
  the secondary count before losing a tab or action. Keep only one copy
  of each action in the focus order.
- **Actions.** Both tabs have refresh, open folder and clear. Screenshots
  links to Export settings. Pins adds pin from clipboard and on Linux,
  unlock all. Confirm bulk clearing with the active tab's scope. Escape,
  dismissal or a dialog error preserves both stores.
- **Grid.** Wrap 272-wide cards with radius 14. Clip only the 148-high
  image well at radius 9. Fit the whole thumbnail inside, keeping its
  aspect ratio. Keep the dimensions, timestamp, optional pin label and
  actions outside the clip. Long captures may leave empty space at the
  sides. Reserve the same geometry while loading or after a failed decode.
- **Images.** One sequential worker sends up to two queued results with
  thumbnails bounded to 320 physical pixels on the longest side. Loading
  a thumbnail should never move the next target or replay the grid's
  entrance. Keep full-resolution commands attached to their entry ID.
- **Card actions.** Screenshot cards offer annotate, copy, save, pin and
  remove. Pin cards offer restore, copy, save and remove. The context menu
  reveals the backing file. Current icon actions use 30-point squares,
  radius 8 and 16-point glyphs. Removing a single item acts immediately.
  Preserve a logical focus destination after deletion and reload.
- **Loading.** Keep tabs available. Show the localized loading label and
  a 180 × 4 indeterminate track. As in OCR setup, a quarter-width segment
  travels out and back in 1200 ms or stays centered with reduced motion.
  Hide stale cards and counts. Enable Clear only
  for a loaded, nonempty list with no card action in progress.
- **Empty.** Distinguish disabled screenshot retention from
  enabled but empty history. Offer the settings route when disabled.
  Keep the empty pin explanation specific to pins.
- **Failed.** Keep the heading, show folder guidance and offer Retry
  in place. Never display a zero count for a failed read. A failed
  thumbnail leaves its well and reports an error while other entries
  continue loading.

The active tab exposes its selected state. One measured marker slides
behind the labels over 150 ms. Resizing or an unknown origin settles the
marker immediately. The incoming grid shares the settings page transition.
Reselecting a tab, refreshing the grid, deleting an item and receiving
thumbnails do not replay it. Focus, hover and press feedback stay on
the actual buttons.

## OCR setup and interrupted work

[Standalone setup](../../crates/shotori-nsh/src/panels.rs) · [Per-model controls](../../crates/shotori-nsh/src/panels/preferences/controls.rs)

Present the actual missing component, model, or both. Explain local
processing and the required download before starting. Keep the privacy
text, status and action row distinct. Align Cancel before Download at
the trailing edge. Allow long status messages to scroll.

| State | Standalone setup | Settings model list |
| --- | --- | --- |
| Ready to start | Show the appropriate prompt. Start on explicit acceptance. | Distinguish the runtime row from model rows. Selection and installed state remain independent. |
| Running | Disable another start, keep Cancel reachable, show a 5-point progress track and component status. | Replace Download with Cancel. Show a 4-point track for the active job. |
| Failure | Restore the ability to start, keep the error readable. | Keep the row, show the error and allow retry. |
| Completion | Close after verified success. Cancel requests cancellation and exits without marking success. | Mark the installed component ready and disable redundant download. |

Both windows use the same progress track. Reveal it once per job with
the 160 ms entrance. Use the NSH 0–100 percentage range and full track
height. For unknown totals, show one quarter-width segment travelling
out and back over 1200 ms. Under reduced motion, keep it centered.
Remove that segment when a known size arrives or the job ends. A retry
starts with an unknown total. The model choice retains its check apart
from the button reporting download status.

Current polling intervals are 120 ms for setup and 180 ms for the model
list. These are worker sampling intervals. Keep them separate from
animation timing. Unknown transfer size needs honest status. Completion
must come from the worker. Test cancellation, no network and retry with
controlled fixtures. A UI review need not download real model data.

## Verification before handoff

Run `cargo test -p shotori-nsh panels::` for navigation, persistence,
drag policy, shortcut and validation tests. Then follow the
[isolated window procedure](../headless-e2e.md#reviewing-the-settings-window).
Use only synthetic histories, paths and diagnostic data in evidence.

1. Capture the default window, a narrow view and a short view. Test 1×,
   1.25× and 2× where available. Compare both palettes, opposite system
   appearance and both decoration layouts. Inspect long labels and the
   bottom stroke of 通 in Chinese. Check scroll reachability and Tab order.
2. Record intermediate frames of page changes, a reversed sidebar toggle,
   a switch and the changed control. Repeat with reduced motion. Verify
   no movement on a same-page edit. Include a keyboard or cancellation
   path and a failed action.
3. For History, resize across the measured 620-point threshold, switch
   tabs while synthetic thumbnails load and test a corrupt item.
   Confirm that a canceled clear leaves both counts intact.
4. Report the platform, scale, locale, palette, motion settings, actions,
   observed result and any missing coverage. A still image documents
   layout. Include a burst or short clip for changes to motion.
