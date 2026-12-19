# Keeping a pin on screen

The NSH host reads a prepared scene and records new pins in the shared
history. Drag to move, scroll to resize and hold Ctrl while scrolling to
change opacity. Ctrl+C copies, Ctrl+S saves and Escape closes the pin.
The Linux board polls for additions, restore, visibility and close requests.
Windows opens a topmost popup per process. History lists saved entries and
uses 272-point cards, with a sequential worker decoding previews at up to
320 pixels per side. Copy, save and restore read the original item. The
clear action requires confirmation through NSH. A history card's context
menu uses `reveal_path` on the original PNG. Failures go to the history
status field. AppKit uses a floating window.
The pin's `on_context_menu` handler calls NSH's `desktop::popup_menu`.
The platform presents the localized items in a GTK PopoverMenu, a Win32
popup menu or an AppKit NSMenu. The menu can extend beyond the pin.
Editing and click-through mode suppress the popup. While it is open the
host suspends pin shortcuts, dragging and zoom. Await the popup's close
notification even when no item was chosen so Escape and outside clicks
restore input. Verify by dismissing the menu, dragging the pin and
opening the menu again to start annotation.

Quarter turns
swap the window dimensions. Flips and rotations reuse the model's
pixel transforms. Grayscale and inversion keep the unfiltered pixels
until both effects are disabled. Copy and save use the displayed image.

Annotation mode mounts `ScreenshotSession::for_pin` on the same surface.
The capture session supplies pointer handling, text input, undo, the
annotation toolbar and the marked raster. The toolbar uses
`Settings::pin_tool_row` plus apply and cancel. The host suspends window
drag and zoom during an edit. Enter applies the rendered marks to the
current pin, flattening any color effects. Escape discards the edit.
Transforms and committed edits refresh the existing history raster. A missing
entry stays deleted. A failed write is reported and leaves the live pin usable.

The shared shortcut map and system context menu dispatch the same commands.
R and Shift+R rotate in opposite directions, H and V flip, G and I toggle
effects, brackets change opacity by ten points, and the arrow keys move by
one logical pixel or ten with Shift. A or Space opens annotation mode.
The wheel uses the configured step and the pointer as the zoom anchor.
Wayland axis events carry no position. GTK tracks the pointer in logical
output coordinates on entry, motion and drag release, ignoring synthetic
motion during layout. Without a known pointer it uses the pin center.
Successive ticks use the last requested size because allocation can lag.
Each axis projects the same image fraction onto the rounded new extent
until the pointer or geometry changes. The model test checks off-center
round trips, repositioning, fractional coordinates and degenerate sizes.
For a compositor check, zoom twice near a corner, reverse both steps,
then drag and zoom again without moving after release.
A separate one-slot channel carries feedback without evicting a pending
frame. A generation check prevents the 1.2 second timer for a previous
message from hiding a newer badge.
Ctrl+O and Ctrl+Q run recognition on worker threads. T shows a center-cropped
thumbnail while keeping the full raster and zoom. A quarter turn while
collapsed swaps the saved dimensions. Double-click uses the pin preference.

L leaves an 18-unit unlock button over the image. GTK installs a surface
input region limited to the button. The Windows message timer updates
the transparent layered-window style at the button boundary. AppKit
uses the same test for `ignoresMouseEvents`. Only the Linux board accepts
`pin --unlock` from a second process. It keeps up to 24 closed snapshots
for Ctrl+Shift+T, then searches disk history for an entry that is not open.
On Linux, record the layer surface's left and top margins when a drag
begins. GTK reports the total logical offset since that press. Add each
rounded offset to the recorded margins, including the final offset on
release. Adding it to the current margins makes the distance depend on
event frequency. The model then handles output and sibling snapping
unless Alt is held. No display scale conversion is needed.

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

The session contract in `crates/platform/src/ipc.rs` exposes streams.
`crates/wayland/src/ipc.rs` elects a listener with a lock per display and
channel and provides a private Unix socket. The desktop adapter retains
the SHTRPIN2 wire format and validates metadata, geometry and pixel counts.
The sender waits for the scene to apply a request. Acceptance
by the socket alone would let a sender close its editor before learning
that the receiving scene had failed.

`crates/model/src/pin_history.rs` keeps a bounded collection of PNGs and an
index.json manifest. Temporary siblings and rename protect each write.
Missing payloads are skipped. A corrupt manifest warns and yields an
empty history. The regular history window can restore a snapshot without
replaying the annotations that created it.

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
