# Keeping a pin on screen

The NSH host reads a prepared scene and records new pins in the shared
history. Drag to move, scroll to resize and hold Ctrl while scrolling to
change opacity. Ctrl+C copies, Ctrl+S saves and Escape closes the pin.
The Linux board polls for additions, restore, visibility and close requests.
Windows opens a topmost popup per process. History lists saved entries and
supports restore and removal. The GPUI board below also implements transforms,
ghost mode and editing that the current NSH board lacks.

Pinning preserves the [crop](export.md) and its logical bounds. An image
loaded from a file needs output geometry but does not need another screen
capture. One scene can span multiple output-pinned surfaces. A ghost pin
excludes its body from the input region so the application below can
receive the pointer.

In `crates/shotori/src/commands.rs`, file, clipboard and history pins convert `OutputInfo`
to `DisplayGeometry`. A capture pin takes the same geometry from each
frozen frame after cropping. Only the pin pixels and layout survive.
The [display matcher](capture.md) needs just the output name from either
type. A 1920-pixel panel with a logical width of 1280 yields a display
scale of 1.5 even when the native integer hint is 2.

`open_board` in `crates/pin/src/lib.rs` requests the [Pin role](startup.md)
once per registered output. All windows share a single board. If a
window fails to open, close the ones already created for that board.
In `crates/pin/src/render.rs`, intersect each visible pin with the output and
subtract the output origin before publishing the local input region.
A ghost contributes its chip alone. The annotation bar contributes
its own clipped rectangle. Pass these rectangles to `surface::restrict_input` as pins move. An empty
list must make the entire surface transparent to pointer events.

On Windows a board is local to one process. A separate invocation
opens another board. Remote controls require a shared transport.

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

## Magnetism, visibility and transforms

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
