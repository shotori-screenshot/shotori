# Keeping a pin on screen

The NSH host reads a prepared scene and records new pins in the shared
history. Drag to move, scroll to resize and hold Ctrl while scrolling to
change opacity. Ctrl+C copies, Ctrl+S saves and Escape closes the pin.
A process-local `PinManager` groups pins by native output name. Each
group tracks one feedback owner weakly. A new notice retires the previous
owner's badge on that output. Dragging or nudging dismisses the moving
pin's feedback without waiting for the expiry timer. Test ownership with
`only_the_current_pin_owns_feedback_on_each_output`.
The Linux board polls for additions, restore, visibility and close requests.
For a [collage](collage.md), `pin_with_ready` releases the source buffers
and undo history once the existing owner accepts the pin or the new
board adds it successfully. Setup errors leave the draft available.
Replacing the executable leaves the existing board in charge of new
images until it exits. Close all pins before comparing installed builds.
Windows opens a topmost popup per process. At full opacity NSH presents
the image through DirectComposition. A separate Win32 layer would leave
the popup invisible until the global alpha call succeeds. `pin_style`
requests that layer only for reduced opacity, temporary hiding during OCR
setup or pointer pass-through. Unlocking at full opacity removes it.
`popup_style` preserves `WS_VISIBLE` when reapplying the physical bounds,
so a nudge or zoom keeps a visible pin on screen and an editor can still
keep its owner hidden.

On Windows, pin a selection from the toolbar and repeat with Ctrl+P.
After the overlays close, drag the pin over another window, nudge it,
zoom, reduce opacity and restore it to 100%. Toggle click-through and
unlock at the corner. Check the image stays visible and movable after
unlocking. The Windows style tests cover the flag transitions only.

The unified History window (`shotori history` for Copied, `shotori history pins`
or `shotori pin --history` for Pins) lists saved entries in separate tabs backed
by separate private stores so copied captures never crowd out pins. Both tabs
use 272-point cards, with a sequential worker decoding previews at up to
320 pixels per side. Copy, save, pin, annotate and restore read the original
item; re-copying from history does not duplicate entries, and saving a copied
screenshot always opens the native picker (`save_dialog::save_as`). The
clear action requires confirmation through NSH and only clears the active tab.
A history card resolves an edited pin's current file by ID before calling
`reveal_path`. The thumbnail worker also resolves by ID if an edit retired
the original PNG. Check `existing_pin_card_follows_a_replaced_raster_until_deleted`.
Failures go to the history status field. AppKit uses a floating window. The Wayland driver selects a display-specific
socket path for pins. The lock, listener and peer streams are shared with
[recording](record.md) in `unix_system::ipc`. macOS enables that transport
only for recording and keeps pin ownership process-local.

The history window shares the [panel header](settings.md) with settings
and OCR setup. Resize history across 620 points of usable header width
after system controls and padding. Quick actions move together
to the wrapping action row below that threshold. A store failure keeps a
draggable header above the error.

Each tab runs its list reads and card file operations on a dedicated
worker with one queued slot. A slow lock on one store cannot prevent a
switch to the other. The NSH resource owns the latest request and drops
the previous reply channel on refresh or navigation. Queued work with a
closed receiver can be skipped. A transaction already running can finish.
Check the page revision before posting a thumbnail, dialog or action
result. The native picker stays on the UI thread.

Use `try_entries` to distinguish an unavailable index from an empty store.
Only the ready state exposes its count and cards. Disable Clear while
loading, after an error or at zero entries. Retry starts a fresh read.
Check `browser_lists_distinguish_an_empty_store_from_an_inaccessible_index`
and `blocked_history_read_does_not_hold_the_other_tab_or_replay_stale_work`.

An OCR request keeps the pin frame on its worker. When components are
missing, a re-executed `--ocr-setup` process owns the confirmation window
on its main thread. The owner temporarily yields input and hides behind
the dialog, then restores its opacity on all exit paths. Only successful
setup resumes recognition. Cancelling
discards the request and leaves the pin open. No pixels cross into setup.

## Floating controls

The image sends a context request in local logical coordinates.
`pins/popup.rs` supplies the NSH view shared by all hosts. The top strip
contains transforms, annotation, filters, collapse and click-through.
Reset shows the zoom relative to the expanded base. Opacity steps keep
the menu open. The stepper and the pin use the same clamp. Each step
disables at its own endpoint and updates the visible value only after
queueing the command succeeds. Other commands release the input guard
before dispatch.
The lower rows use the same bindings as the pin, with a separate restore
button beside history. Editing and click-through suppress the menu.

The host owns the panel separately from the raster. `model::pin::popup_origin`
flips the menu at the right and bottom edges. The badge centers above the
pin with an eight-point gap, then falls below or inside the output. The
badge has no input region, does not inherit image opacity and remains
readable at 5% zoom. Only the menu takes keyboard input. Escape, an outside
press or owner teardown closes it.
On GTK, the layer window clears both light and dark AppView
theme backgrounds under rounded corners. Compare all four outer pixels
against the scene before opening at both 1x and 2x.

NSH scales a newly mounted menu or badge from 97% to full size over
110 or 85 ms respectively. The menu and unlock chip share Capsule's
95 ms hover and 120 ms pressure feedback. Menu glyphs compress inside
fixed targets. Checked filters and the collapsed thumbnail retain solid
accent. With system or app reduced motion, opacity still signals a
press and selection stays visible. Check consecutive frames when opening
the menu and compare final bounds in both modes. Run
`cargo test -p shotori-nsh pins::popup::tests` for scale interpolation,
wheel-burst reuse, endpoint behavior and command delivery.

- GTK uses overlay-layer windows on the matched monitor. A transparent
  backing surface catches outside presses on that output. Paint its clear
  buffer so the compositor maps it. The compositor owns visual effects.
  The temporary editor takes exclusive keyboard input after popup dismissal.
- Win32 uses owned topmost popups, a nonactivating layered badge and the
  nearest monitor's work area. The menu requests the NSH system backdrop.
- AppKit attaches an NSPanel to the image and uses the screen's visible
  frame. Refresh [system colors](settings.md#system-palette) before building
  each popup. Unnamed palettes request lightly tinted glass with a blur
  fallback unless the user set a toolbar fill or border.
  A named light or dark half stays in effect for its appearance.

Verify `pin_popups_use_display_limits_instead_of_the_image_clip` and
`opacity_keeps_the_menu_and_other_actions_release_input_first`. For a
desktop pass, shrink a pin to 5%, open the menu, adjust opacity twice,
reset zoom, dismiss outside, then annotate and cancel with Escape.

## Transparent edit canvas

`session/pin_layer.rs` builds a transparent preview at display density.
Its only pixel source is the pin. The selection spans the output, but
toolbar placement uses the visible pin geometry, preferring below or
above it. At commit the original pixels are copied without resampling,
including any part clipped by the display edges. The union of the pin
and committed ink bounds determines transparent expansion. Each added
edge rounds outward at source density. A 64-megapixel allocation limit
rejects oversized frames before allocation, important for a 5% pin.
Check clipped inputs and fractional density in
`pin_layer_keeps_clipped_source_pixels_and_rejects_invalid_sizes`.

## Focus and input on Linux

The first pin on each output creates a transparent Top layer anchored to
all four edges, with on-demand keyboard focus and exclusive zone −1.
The board releases it after the last pin on that output closes. There is
no surface on unused outputs. The output owns a back-to-front list and
passes its latest snapshot to `canvas/pin_board.rs` through a one-slot
channel. Rows are keyed solely by pin ID so moves, zooms, focus switches,
z-order raises and lock toggles keep the loaded GDK texture mounted.
Replacement rasters from transforms, filters, collapse and committed
annotations decode in a hidden back slot at their target size while the
visible slot holds its matching bounds until `on_load` swaps it forward.
Verify slot retention and coalescing with
`cargo test -p shotori-nsh canvas::pin_board::tests`.

GTK installs the union of integer image rectangles, excluding hidden
owners and reducing locked images to their unlock chips. Presses search
the same rectangles in reverse paint order. Raising the hit row changes
both visual order and keyboard targeting. When the layer has focus,
`pin.shadow` enables an accent glow on the front unlocked image. The
95 ms focus transition affects only the shadows. Move, resize and
texture replacement remain synchronous with the current ready frame.
To verify, overlap two pins, activate the lower one, then click through
its glow onto the other image. Check both the overlap color and glow.

## Device pixel alignment on Linux

Layer-shell accepts integer logical margins and extents. At 2x, a
1142 × 1099 capture needs 571 × 549.5 logical points. Stretching it to
an integer window height interpolates every row. A half-point origin
can also move the entire image by one device pixel.

Keep fractional positions and extents inside the fullscreen surface.
`model::pin::native_rect` recovers source pixel edges at the capture
ratio and projects native crops onto the Wayland scale in 120ths.
Round each edge independently for the compositor input region.
Run `integral_output_width_does_not_change_the_native_pin_extent`.
For a compositor check at 2x, pin a textured background with
`SHOTORI_DEBUG_SELECTION=104.5,37.5,571,549.5` and
`SHOTORI_DEBUG_ACTION=pin`. Compare the output before and after.
Only the two-pixel border inside the physical rectangle starting at
(209, 75) may change. With the border disabled require identical frames
and confirm the history entry has the expected raster and bounds.

## Image operations

Quarter turns swap the image dimensions. Flips and rotations reuse the model's
pixel transforms. Grayscale and inversion keep the unfiltered pixels
until both effects are disabled. Copy and save use the displayed image.

## Temporary annotation layer

Only the temporary
editor mounts the annotation toolbar, stroke preview, eraser ring and text field.
Paint the border over the image to keep its full allocation. At 100% zoom
compare interior pixels before, during and after editing to detect resampling.
On edit, use the output-local image rectangle on GTK or the live native
window bounds relative to its display elsewhere. Use the expanded size
for a collapsed image. Omit only the edited row from painting and input.
Use one exclusive
overlay per board, a topmost Win32 popup on `rcMonitor`, or a clear
borderless AppKit window on `NSScreen.frame`. Closing the board or toggling
visibility releases the GTK editor before changing any owner.

`ScreenshotSession::pin_layer` projects the image onto transparent RGBA.
Place the toolbar against the image guide and allow gestures throughout
the display. The pin tool row includes apply and cancel. Escape discards
the draft. Enter commits to the original pixels at source resolution,
flattening any active color filters. The union of the original image and
mark bounds determines the new placement. Preserve offscreen pixels,
and extend only with transparent padding and ink. Never sample the desktop.
A preview or export exceeding 64 megapixels is rejected. On export failure
retain the draft so the user can undo or cancel.

Verify moving and shrinking a pin before drawing across the left edge at
1x and 2x. Check the exported alpha in the margin both on and off the
stroke. After cancellation compare both the owner and neighboring pins
pixel for pixel with their pre-edit state.

Transforms and committed edits refresh the existing history raster. A missing
entry stays deleted. A failed write is reported and leaves the live pin usable.

The shared shortcut map and floating menu dispatch the same commands.
R and Shift+R rotate in opposite directions, H and V flip, G and I toggle
effects, brackets change opacity by ten points, and the arrow keys move by
one logical pixel or ten with Shift. A or Space opens annotation mode.
On GTK, three logical points of movement claim the drag sequence and
suppress click actions even after returning to the press point. Verify
that dragging a collapsed thumbnail preserves its size, then click to
expand. Below the threshold, pointer jitter does not move the window.

While the board holds a pin press, its capture controller consumes motion
after updating the drag and the wheel anchor. Forwarding that motion to
NSH as well reduced steady dragging to one update every three refreshes
on a 100 Hz headless output. Press, release and idle hover still propagate.
Ignore synthetic layout replays when updating the anchor.

To check production dragging, use the private Sway setup in
`docs/headless-e2e.md` at 2560 × 1440, 100 Hz and scale 1.25.
Run `shotori pin` with a 400 × 250 PNG at `--at 120,160` and send
`drag 180 220 1420 220 700 3` through vptr at 2048 × 1152.
Use the P1 compositor probe below to compare changed bounds and buffers
with actual presentations from 150 to 1950 ms after starting the drag.
Expect one update per presentation. Check that the image ends at
(1360, 160) and a subsequent wheel step zooms around (1420, 220).

The wheel uses the configured step and the pointer as the zoom anchor.
Wayland axis events carry no position. GTK tracks the pointer in output
coordinates. The model projects both axes about that point from the
latest logical rectangle. The original raster and fullscreen allocation
stay fixed even for offscreen geometry. Clamp to 5% through 100× and
skip updates at the cap. Reset returns the image to its base size and
brings it back on screen.
Run `zoom_is_reversible_and_keeps_the_pointer_fixed_at_the_cap`.
For a compositor check, zoom twice near a corner, reverse both steps,
then drag and zoom again without moving after release.
In headless Sway a layout-induced pointer motion can arrive without a
frame before the next axis event. If GDK omits that detent, compare
the Wayland trace with a second run that sends a framed virtual move
at the same point. Do not synthesize a missing tick in the app.
A separate one-slot channel carries feedback without evicting a pending
frame. Repeated zoom updates reuse the mounted badge and extend its
deadline to 1.2 seconds after the latest update.
Ctrl+O and Ctrl+Q run recognition on worker threads. On macOS use ⌥O for
OCR, ⌥Q for QR codes and ⌥H for pin history. T shows a center-cropped
thumbnail while keeping the full raster and zoom. A quarter turn while
collapsed swaps the saved dimensions. Double-click uses the pin preference.

L leaves an 18-unit unlock button over the image. Only the button contributes to the GTK
input region for that pin. The board publishes each tile's command
sender to NSH. The Base button dispatches `UnlockOne` only on activation.
GTK skips the locked image and never toggles on the initial press.
Keep full-output tile wrappers transparent to pointer events outside
their children. A locked image must allow a lower chip to respond.
Hold the chip and release outside to verify cancellation. Then unlock
from another process during the next press and verify the release cannot
relock the image. The Windows message timer updates
the transparent layered-window style at the button boundary. AppKit
uses the same test for `ignoresMouseEvents`. Only Linux offers cross-process unlock,
hide and close-all commands. Other hosts omit the controls and return
an unsupported error for explicit CLI requests. Local history restore
remains available. A failed clipboard offer keeps even a copy-and-close
pin open for retry. Check `failed_copy_and_close_keeps_pin_retryable`.

The Linux board shares a stack across outputs for Ctrl+Shift+T. Evict the
oldest entries before cloning a crop to keep at most 24 snapshots and
128 MiB of RGBA in the stack. An oversized image skips the stack and
can still enter persistent history. After the stack empties, search disk
history for an entry that is not open.

On Linux, record the image origin and press position. Apply the total
logical pointer displacement to that origin, including on release.
Snap against this output and its sibling images on release unless Alt
is held. The gesture stays on the original output.

For a headless check, start at (185,203) and move the pointer by (45,20),
(90,40) and (135,60) relative to the press. The final origin should be
(320,263), even if the compositor merges the intermediate events.

Test transform reversibility, thumbnail geometry, shortcuts and apply/cancel
with `cargo test -p shotori-nsh pins::tests`.

Pinning preserves the [crop](export.md) and its logical bounds. An image
loaded from a file needs output geometry but does not need another screen
capture.

In `crates/shotori/src/commands.rs`, file, clipboard and history pins convert `OutputInfo`
to `DisplayGeometry`. A capture pin takes the same geometry from each
frozen frame after cropping. Only the pin pixels and layout survive.
The [display matcher](capture.md) needs just the output name from either
type. A 1920-pixel panel with a logical width of 1280 yields a display
scale of 1.5 even when the native integer hint is 2.

In `crates/shotori-nsh/src/pins.rs`, reject malformed buffers, pick the
display with the largest intersection, then clamp the initial rectangle
to its bounds. Use the native name to place the view on that monitor.

## Ownership and recovery

`crates/desktop/src/pin.rs` separates the initial pixels and placement from the
optional stream of scene requests in `crates/desktop/src/pin/scene.rs`.
Control commands use `connect` and never claim ownership. Adding a pin
uses `connect_or_bind`. A missing acknowledgement fails the request
because the owner may already have applied it. A forwarded pin opens no window. A
local scene can display its first pin without a transport.

Preparing a scene borrows the initial `PinSpec`. A forwarded pin keeps
its pixels until the peer acknowledges the request. For local setup,
`pins::present` keeps a shared reference to the first capture while
the native host opens the pin. Record history only once placement and
window setup succeed. The ready callback releases the reference.
On earlier failure, return the original pixel buffer to the caller so
a [scroll sheet](scroll.md#recovering-a-failed-copy) can be retried.
Errors after acceptance must never reopen the sending preview.
Check `pin_setup_returns_the_original_allocation_only_before_acceptance`.

The session contract in `crates/platform/src/ipc.rs` exposes streams.
`crates/wayland/src/ipc.rs` elects a listener with a lock per display and
channel and provides a private Unix socket. The desktop adapter retains
the SHTRPIN2 wire format and validates metadata, geometry and pixel counts.
The sender waits for the scene to apply a request. Acceptance
by the socket alone would let a sender close its editor before learning
that the receiving scene had failed.

`crates/model/src/pin_history.rs` uses the same
[history transaction](exits.md#history-transactions) as screenshot copies.
A raster edit publishes a new PNG and updates the metadata of the same
entry together. Geometry-only changes retain the latest raster. An update
after clear, deletion or eviction cannot create an entry. Check
`active_pin_changes_never_restore_cleared_or_evicted_rows`.

If the main index breaks, the recovery copy preserves the pin label,
position, size and opacity. Older stores without usable metadata can
reconstruct a pin at the origin at native size and 100% opacity without
a label. Restore the flattened pixels without replaying annotations.
Automatic restore skips unreadable images and can exclude active IDs.
An explicit ID must match that snapshot exactly. Check
`restore_skips_broken_pixels_but_explicit_ids_never_substitute_a_different_pin`.

## Model operations used by the native controls

`crates/model/src/pin.rs::snap_pin_origin` uses a 10-unit radius for output edges
and 8 for neighboring pins. The tighter sibling tolerance leaves more
room for manual nudges. A collapsed thumbnail has a 56-unit side. On
expansion preserve the position to which the thumbnail was moved.

`clamp_to_output` keeps up to 24 units visible on each axis. For a
100-wide pin on a display spanning [0,800), x may run from −76 to 776.
For a 10-wide pin the whole width must stay visible. `clamp_origin`
chooses the nearest valid placement across actual displays, because an
L-shaped desktop has holes inside its enclosing rectangle.

A clockwise turn maps (x,y) to (height−1−y,x) and swaps dimensions.
Four turns must return the original bytes. Flips are also reversible,
and grayscale and inversion preserve alpha. Run `cargo test -p model pin`
for these properties, snapping and history recovery.

## Where a file or clipboard image first appears

`crates/shotori/src/commands.rs::compute_image_pin_bounds` divides image dimensions by
the target's effective scale. Fit both axes into 85% of the logical output
using one factor capped at 1, then round each size and keep at least one
unit. On a 1280 by 800 output at 1.25×, a 2000 by 1000 image starts at
1600 by 800 logical units. The width limit of 1088 wins, giving a factor
of 0.68 and a final size of 1088 by 544. The centered offset is (96, 128).
Add the output origin once. An explicit `--at` supplies a global origin
instead. Run `cargo test --workspace image_pin_bounds_centers` and
`cargo test --workspace one_owner_receives` for placement and owner acceptance.

## Measuring the Linux surface trade-off

The historical baseline used independent windows. The Linux-only
`pin_p1` example mounts one fullscreen NSH tree on a private headless
output. It holds the original image sources, changes the foreground
rectangle through a one-slot channel and updates the input region to
the union of the image rectangles. The remaining images are stationary.
This fixture has no history, focus switching, editing or feedback panels.

Use `cargo xtask pin-run` from the source tree. It compares the example
with a supplied pre-migration `shotori pin` executable. Moving a layer by its margins can reuse
the same buffer. Count changed image bounds on presented compositor
frames and, for the fullscreen case, require a changed buffer too.
Check the drag endpoints against the source pixels and inspect GTK texture
construction separately. The method, dependencies and limits are recorded
in `docs/pin-performance.md`. P1 measurements describe the fixture, not the current board.
