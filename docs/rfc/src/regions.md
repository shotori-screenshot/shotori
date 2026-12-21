# Finding regions under the pointer

A compositor can tell Shotori about a window without knowing where its
buttons are. Conversely, a strong line in a screenshot could be a table
separator. Keep the provenance of each rectangle until the final choice.

## From pixels to rectangles

1. `crates/region_detect/src/lib.rs::detect_regions` limits analysis to a
   1280-pixel long edge. A 2560 by 1440 image therefore begins at 1280
   by 720. Rectangles use half-open edges so adjacent cells share a
   boundary without sharing a pixel.
2. `regiondetect/edges.rs` measures directional color differences and
   suppresses non-maxima. Take the 35th percentile of the gradient histogram,
   divide by two with integer arithmetic and clamp to [5,18]. A value
   of 24 gives a threshold of 12. Promote long weak runs so a faint hairline can survive
   without promoting every short stroke in a paragraph.
3. `proposals.rs` supplies contours, components, bounded backgrounds,
   paired lines, orthogonal box completions and divider cells. Evidence
   near all four borders helps distinguish an enclosed control from an
   icon grid. Texture penalties suppress unbordered content.
4. Bound the work with limits of 4096 proposals, 512 refinements and 512
   final candidates. Refine sides against the original pixels so a
   one-pixel border need not land on the downscaled grid.

### How connected components become boxes

Scan the mask left to right and top to bottom. Each foreground pixel
can reuse the label on its left or above. In eight-connected mode also
consider the two diagonals on the previous row. If these neighbors carry
different labels, union them. If none has a label, allocate one. A
second pass resolves equivalent labels and grows each bounding box from
its first actual pixel. Starting the minima at zero would stretch every
component back to the top left. Two diagonally touching pixels form one
component with eight neighbors and two with four.

```d2
# Each output contributes pixel candidates. Window IPC contributes a separate fallback at pointer lookup.
frame: Frozen output
edges: Directional edges
boxes: Propose and refine
ipc: Compositor IPC
windows: Window rectangles
pick: Point containment\nand ranking
frame -> edges -> boxes
ipc -> windows
access: AT-SPI2 controls
anchor: Match and clip
access -> anchor
windows -> anchor: geometry
anchor -> pick: visible controls
boxes -> pick: UI
windows -> pick: fallback
```

## Semantic controls on Linux

The Capture page exposes three independent sources. The top-level
`smart_region` switch controls pixel analysis. Under `[capture]`,
`a11y_region` enables semantic controls and `window_snap` makes windows
selectable. All three default to true. The settings window reads the bus
status asynchronously and never changes the desktop accessibility setting.

The native host starts pixel analysis and AT-SPI2 discovery concurrently.
The worker publishes pixel results first and merges semantic candidates
off the UI thread. If the bus, window anchors or application tree are
missing, the remaining sources keep working. Discovery limits traversal
to 800 nodes, 128 children per node and 250 ms between the start and the
last new request. An outstanding request can finish later. A direct hit
query and a priority queue favor the first pointer position. Providers
without point queries still support ordinary tree traversal.

`crates/wayland/src/a11y.rs` matches frames by process, app identity,
title and geometry. Calibrate with the original window size and position
before clipping to the visible tile. When a zero-origin window frame is
equally oversized on both axes at 1:1, subtract half the excess (up to
32 logical pixels per edge) to account for invisible client shadows. Reject controls overlapping a higher
window even when window snapping is off. This conservatively skips partly
visible controls. The host rounds each edge independently in the output's
physical grid. The session preserves a wheel choice across either delivery.

## From rectangles to a choice

[Window discovery](windows.md) queries niri, Sway or Hyprland in global logical
coordinates. For example, niri tiles lacking workspace-view positions
cannot supply usable tile bounds. Clip visible geometry to the owning
output. `crates/model/src/session/smart.rs` bridges the desktop and each detector's
physical pixel grid. A late detector refreshes only the output under the
pointer. Results from another screen preserve the manual wheel level.
Hover and press share a target resolver. Press freezes the highlighted
bounds (or resolves once if there is no applicable highlight). Release
uses that snapshot, even when it was a miss. A real drag still wins.

The session tests in `crates/model/src/session.rs` cover delivery before
and during press, a miss, and wheel selection across output updates.

`RegionDetector::region_at` considers rectangles containing the point.
Let A be a candidate's area in image pixels and q its dimensionless
quality. Minimize this score within each UI tier.
The first term adds 10,000 only when quality falls below 0.72.

```math
S(A,q)=10\,000\,\mathbf{1}_{q<0.72}+
\frac{\sqrt[4]{A}}{\max(q,0.1)^2}
```

For a 100 by 100 panel at quality 1 the score is 10. A 16 by 16 control
at 0.8 scores 6.25. At 0.7 its tier penalty lets the panel win. A semantic or high-confidence pixel
candidate wins first. The top window by focus and recency comes next,
with smaller area breaking ties. Weak pixel candidates precede the final
full-output fallback. For centered square icons up to 64 physical pixels,
a tight wide button can win while the wheel still reaches the icon. Wheel traversal skips near-identical border twins.
`SelectionCursor::hover` retains a containing rectangle within 3 image
pixels of its anchor, or 12 after manual traversal. At 2×, that larger
allowance means six logical pixels of hand movement.

Run `cargo test -p region_detect`. In particular, isolated floating
dividers must not synthesize full-screen panels. The GTK and Firefox
replays check default hover against labeled bounds at IoU ≥ 0.9. Run
`cargo test -p wayland live_control_probe -- --ignored --nocapture` only
inside private Sway with the control fixture described in the agent guide.
