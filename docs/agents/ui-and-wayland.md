# UI Surfaces, Wayland Layer-Shell, Theme & i18n

Read before modifying anything under `crates/ui/src/`, `crates/model/src/placement.rs`,
or `locales/ui.yml`.

The default `shotori` executable via `shotori-nsh` embeds Rust NSH views in native hosts.
See [Native Shell capture](../rfc/src/startup.md#native-shell-capture).
Linux workspace builds require GTK 4.14+ and gtk4-layer-shell 1.x development
files. Keep the native input adapters in `crates/shotori-nsh/src/{linux,windows,macos}.rs`
and the shared views in `canvas.rs` and `canvas/`. Use NSH Base controls and style their
parts from the active palette. Keep model geometry for the HUD and grip.
Route control gestures through `Session::route_control` and native text
input through `editing.rs`. Forward presses, motion and releases together.

## Native surfaces and input

NSH 0.11.1 supplies AppView and Canvas. The Linux host assigns the
Wayland surface role with gtk4-layer-shell before mapping the window.
Use GTK layer-shell only for Linux capture and floating views. Match
each monitor by connector, anchor capture to all four edges and include
reserved panel space. Windows uses a borderless topmost popup and
verifies its screen-space client bounds. AppKit uses a key-capable
borderless window and converts the global top edge into Cocoa coordinates.
All hosts must release overlays before a file picker starts.

Keep Linux [font setup](../rfc/src/startup.md) ahead of NSH engine startup.
For a new embedded host, use `linux::init_gtk`. Standalone panels must let
NSH initialize GTK. In private Sway with GTK 4.16+ and default settings,
run the ignored `panel_text_is_configured_before_activation_and_respects_manual_settings`
test. Check the bottom stroke of 通 in the Simplified Chinese General and
Notifications tabs, body and test button at 1×, 1.25× and 2× with GPU rendering.

GTK can deliver a scroll without coordinates. Use the shared Linux
pointer tracker for overlay and pin editing, subtracting the layer margins
before routing to NSH controls. Preserve discrete multi-step deltas and
ignore zero, horizontal and stop frames. Keep drag coordinates on the
original event, including those outside the surface.

Resizing a Canvas under the pointer can trigger another GTK motion at
the same coordinates. Keep the drag sample check in `Session::input`
so pencil smoothing advances only once. Preserve modifier changes and
always deliver the release.

Deliver background region analysis through `Action::RegionsReady` even
when the pointer is stationary. On Wayland, seed idle hover on GTK pointer
entry. Before the compositor sends a position there is no global pointer
query to fall back on. Keep window and smart candidates in the same
session hierarchy and freeze the candidate at press.

Keep the [initial screen choice](../rfc/src/selection.md#choosing-a-screen-from-the-keyboard)
separate from that hover. An exclusive grab can route keys to the last
overlay, and mapping it can generate a pointer enter on a different
overlay. Neither identifies the display that held keyboard focus.

Use `Session::input` for gestures. The press window can deliver negative
or out-of-range positions until release. Keep the pointer desktop-global
and use `bar.rs` for both painting and hit-testing. Capture RGBA bytes
can be shared directly with NSH. Preserve channel order and round each
edge independently for fractional scales.

On Linux, keep one fullscreen Top layer per populated output in
`linux/pin_surface.rs`. Keep fractional image rectangles in output space.
Use the same back-to-front list for the NSH rows in `canvas/pin_board.rs`,
reverse hit testing and the GTK input union. Exclude the focus glow.
Key `pin_board` rows only by pin ID so focus, lock and z-order changes never
remount `ImageSrc::rgba`, and stage replacement rasters in the hidden slot.
Zoom changes destination geometry while keeping the source raster fixed.

Keep pin actions in `pins.rs` and the unlock hit area aligned with the NSH
button using `pins::CHIP`. The pin's context menu and feedback badge use
`pins/popup.rs` in separate native surfaces. Keep the badge input-free.
Release menu input on dismissal and before dispatching a one-shot action.
Leave Linux window effects to the compositor. The custom NSH content
uses the brief pin menu and notice transitions in [Motion](../design/motion.md).
`linux/pin_edit.rs` owns the board's temporary exclusive annotation layer.
Omit the edited row from paint and input. Use its live image rectangle
for the anchor and `ScreenshotSession::render_pin` for
native-resolution export. Dismiss the layer before hiding or closing pins.
Input regions and native window movement belong
in the platform adapters. Scroll preview controls feed the existing capture
worker through `PreviewCommand`. Use `model::placement::scroll_deck` for
the panel and `scroll::Frame` for strip and grip geometry. Only the grip
takes input on the transparent layer. Redraw the GTK drawing area itself
when moving it. Invalidating only its parent can leave old strokes in the
new sample. Keep the sampling hold until the shared rectangle is updated.
Keep the grip available during vertical growth. The worker verifies overlap
after release. Use the fixed preview well as the clip for both NSH image
slots so a taller incoming frame cannot clear the visible image.
Keep rail motion local to the NSH responder. Use the same normalized
position for the thumb and clipped overview. Route releases, wheel
steps and Follow through `PreviewRequest` in input order. See the
[preview hand-off](../rfc/src/scroll.md#limits-and-preview).

On one Linux output, `linux/effects.rs` overlays a non-targetable GTK picture
for supported live effects. Keep all pointer dispatch at window level.
The GTK picture uses GSK with a cached selection. An independent snapshot
job returns exact pixels on release. See [performance checks](../canvas-performance.md).

Keep the crop handles independent of moving annotation handles. Update
the precision loupe through position signals while it stays visible.
Compare both integer and fractional pointer input on slow drags.

## Desktop controls

Use NSH `menu_button` for single-choice settings. In the capture and pin
toolbars use `desktop::popup_menu` for commands and discrete choices.
Keep overflow containing a slider or color palette in the editor so the
native pointer grab can span the gesture. Forward keys to an open system
menu, including Escape and Enter. Check both dismissal and selection.
On Linux keep panel and editor menus on `linux::menu_tokens`. Match the
editor root appearance to the palette too, or GTK checks can disappear
against a fixed dark palette on a light desktop.

Keep `panels/schema.rs` tabs in CLI `SettingsPage` order. General is the
default for language, reduced motion and login. Appearance holds the theme
controls. Route writes by TOML key even when the visible page differs.

Use `panels::panel_window` and `header` for standalone windows. NSH reserves
space for native buttons inside the title bar. Keep its drag region outside
the page scroll and sync the host appearance with the Shotori palette so
native buttons retain contrast. On macOS the settings window offsets its
traffic lights into the floating sidebar card; keep that offset derived from
the sidebar inset, header height and native button size. Check both GTK
decoration layouts.

Use `alert_dialog` for confirmations in standalone panels. Commit only
the affirmative action. Use `open_path`, `open_url` and `reveal_path`
from live NSH views. Keep detached child commands in `launcher`.
Standalone macOS panels own the application and Dock menus and use
NSH's accessory activation policy (no Dock tile). Explicit NSH windows
default to the platform quit mode, which on macOS leaves a windowless
process alive after the last window closes, so `panel_window()` sets
`QuitMode::LastWindowClosed`: closing the panel exits its process rather
than lingering invisibly and blocking a fresh tray launch through Launch
Services. Embedded capture views must leave those menus to their host.

## History

Use `try_entries` on each tab's own worker. Keep store locks, full PNG reads
and mutations off the panel thread. Only the current ready resource may
supply cards and count. A failed read offers Retry. Test tab switches with
one store locked and an unreadable index in a private profile.

## Floating controls

The Linux [collage strip](../rfc/src/collage.md) must release keyboard
focus to the underlying desktop. Arm the launcher's one-shot route to
`Action::Next` only on the mounted strip. Destroy it and synchronize GTK before
the next capture. Recreate it on monitor changes without discarding
the collection. Restrict surface input to the visible control. Keep grip
coordinates in the stationary output layer and thumbnail gestures local
to the NSH preview. Keep the full-size child mounted during disclosure.
Make only the footer and open detail interactive. Exclude their gap
and clear the hidden region immediately when closing.

Read [DESIGN.md](../../DESIGN.md) and the [control contracts](../design/controls.md)
for every visible feature. Build new floating rows with `capsule::surface`,
`capsule::button` and `capsule::hint`. Reuse the [motion roles](../design/motion.md)
and `capsule::enabled()`. Preferences consult `enabled_for` with their draft.

Follow the [Capsule design language](../design/capsule.md) for surface roles,
control states and motion. Keep hit rectangles in the existing model.
Check hover, press, release, cancellation and reduced motion in a private
compositor before changing the shared capture and pin toolbar.

## Recording

Share `record::Controller` and `canvas::record_bar` across native hosts.
Keep the commands and dropdown aligned with `model::placement`.
Initialize the bar and controller from the same last recording format.
A format change leaves capture running. Save and Copy share that choice.
Keep the GTK popover anchor inside the bar. GTK can reset an external
anchor to the window origin, covering the clock and entering the sample.
Choose its side from the current deck after any drag. A picker override
only changes that export. Use indeterminate progress during conversion.
Keep frame color, drag threshold, grip bounds and position in shared Rust.
AppKit uses nonactivating panels. Prefer outside placement, then another display.
On GTK, reveal overlapping controls at bottom center and auto-hide them
after two seconds away. Visible controls appear in the video.
In pointer mode the GTK recording frame takes input only on its external grip when
`record.draggable` is enabled. The laser button toggles crop input directly.
Keep timed laser strokes in `model::laser` and paint them inside the crop
in `linux/record_frame.rs` so MP4 and GIF share the recorded trail.
Use the existing recording tick through the final clearing repaint.
Keep keyboard focus on the desktop and restore grip input on toggle-off.
Use `canvas/live.rs` for the recording and scrolling decks. Never add a
native tooltip to a live control. Even a button below the selection can
cause a popup above it to enter the exported pixels. Keep guidance inline.
Wait for clipboard acknowledgement before closing the deck. Keep the
finished data available for retry. If the output shrinks, GTK can move
the deck over the old crop only after sampling stops. A keyboard-only
scroll session can then mount a centered panel on failure.
Use the sheet material, rim and toolbar ink for the GTK grip. Moving must
preserve the recording phase.
Drive drag updates from the GTK frame clock. Never wait for the worker in
the UI. Publish origins with compositor presentation timestamps. Use
`model::placement::move_record_frame` and `record_deck` together.
The Video page owns `[record]` and its reset independently of Capture.

## Themes and settings

On macOS refresh AppKit colors on the main thread before building NSH
roots. Preserve an absent theme base on save and reset. It selects the
system palette, including for each unnamed light or dark half. Keep
glass on controls so exported pixels and the pinned raster stay unchanged.

Keep color keys in `theme` and update [the example](../theme.example.toml).
Brush swatches are annotation configuration. Keep inline edits in
`bar/picker.rs` on the editor surface and route input through `Bar`.
Only the active swatch opens the picker. Preferences edit a draft,
validate the complete document and reject writes over concurrent edits.
See [settings](../rfc/src/settings.md) and `panels.rs`.

## Internationalization (`crates/i18n/src/lib.rs` & `locales/ui.yml`)

- **Zero inline UI copy**: every user-visible label, tooltip, placeholder,
  notification body, and status string belongs in `locales/ui.yml` with
  one entry per explicit `i18n::Language::ALL` locale, resolved through `i18n::t!("key")`.
- **Translation wiring**: `crates/i18n/src/lib.rs` embeds the shared locale
  table once. Keep its `include_str!` so Cargo rebuilds after a YAML edit.
  Consumers depend on `i18n` and `rust-i18n` and import
  `use i18n::_rust_i18n_try_translate;` at the crate root. The translation
  macro looks up this function in its caller. The key audit scans all crates.
- **YAML 1.1 boolean-key trap**: quote keys like `"on"`, `"off"`,
  `"yes"`, `"no"` in `locales/ui.yml` — unquoted YAML 1.1 parses `off:` as
  boolean `false`, silently breaking `t!("...off")` lookups (returning the
  raw key string in UI).
