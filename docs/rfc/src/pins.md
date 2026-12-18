# Keeping a pin on screen

Pinning preserves the [crop](export.md) and its logical bounds. An image
loaded from a file needs output geometry but does not need another screen
capture. One scene can span multiple output-pinned surfaces. A ghost pin
excludes its body from the input region so the application below can
receive the pointer.

## Ownership and recovery

`src/ui/pin/transport.rs` uses a lock to choose an owner per Wayland
session and a private Unix socket for bounded pixel payloads and control
requests. The sender waits for the scene to apply a request. Acceptance
by the socket alone would let a sender close its editor before learning
that the receiving scene had failed.

`model/pin_history.rs` keeps a bounded collection of PNGs and an
index.json manifest. Temporary siblings and rename protect each write.
Missing payloads are skipped. A corrupt manifest warns and yields an
empty history. The regular history window can restore a snapshot without
replaying the annotations that created it.

## Magnetism, visibility and transforms

`model/pin.rs::snap_pin_origin` uses a 10-unit radius for output edges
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
and grayscale and inversion preserve alpha. Run `cargo test model::pin`
for these properties, snapping and history recovery.

## Where a file or clipboard image first appears

`src/commands.rs::compute_image_pin_bounds` divides image dimensions by
the target's effective scale. Fit both axes into 85% of the logical output
using one factor capped at 1, then round each size and keep at least one
unit. On a 1280 by 800 output at 1.25×, a 2000 by 1000 image starts at
1600 by 800 logical units. The width limit of 1088 wins, giving a factor
of 0.68 and a final size of 1088 by 544. The centered offset is (96, 128).
Add the output origin once. An explicit `--at` supplies a global origin
instead. Run `cargo test image_pin_bounds_centers` and
`cargo test one_owner_receives` for placement and owner acceptance.
