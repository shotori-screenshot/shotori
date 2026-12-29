# Finding regions under the pointer

A compositor can tell Shotori about a window without knowing where its
buttons are. Conversely, a strong line in a screenshot could be a table
separator. Keep the provenance of each rectangle until the final choice.

## From pixels to rectangles

Consider a toolbar with two icon-and-label pairs. Hovering either the first
icon or its label selects that pair. Rolling down reaches the individual
part under the pointer. Rolling up reaches the enclosing toolbar. If the
same frame encloses just one group, hovering it selects the frame.

`crates/region_detect/src/lib.rs::detect_regions` runs once per frozen
output. Both detection paths use half-open physical pixel rectangles so
adjacent cells share a boundary without sharing a pixel.

### Native outlines and layout

1. `contours.rs` computes the largest RGB channel range over a 3 by 3
   neighborhood. A range of 10 exceeds the faint threshold of 4. A range
   of 30 also exceeds the strong threshold of 22. Separate masks preserve
   the outline of a button even when a faint shadow touches it. The screen
   perimeter closes panes flush with the output edge.
2. Walk each boundary with foreground on the right. A left turn at a
   diagonal keeps touching foreground pixels connected. The signed area
   distinguishes holes from outer outlines. Compare absolute area with
   the area between the extreme pixel centers. A rectangular outline
   fills at least 89% of that box, or 93% for sides under 20 pixels.
   Coalesce nearby borders using buckets of 16 by 16 pixels and refine
   wide shadows on the original capture. For sides under 36 pixels, verify
   continuity on all four sides to reject dense glyphs.
3. A third mask takes ranges above 38. Dilation by three pixels horizontally
   and one vertically joins nearby strokes into runs. Undo this padding
   on the resulting boxes. `layout.rs` uses icon size, separation, alignment
   and repeated columns to associate a neighboring label, a centered
   caption below an image, or the contents of a repeated row. A lone
   run supplies no group. Unframed paragraphs and tables can therefore
   resolve to the surrounding pane.
4. Keep up to 16,384 outlines and 4,096 foreground runs. After capping
   candidates at 512, find the smallest frame containing each group.
   A single group inside its own frame stays available to the wheel.
   Independent groups sharing a frame remain hover targets. The runs
   inside a group and their outlines stay available as smaller wheel
   steps. No image buffer or per-pointer image analysis is needed after
   publication.

### Bounded fallback

If the image exceeds 4,096 × 4,096 pixels in area or a contour pass
exhausts its budget of two steps per padded mask pixel, discard the partial
result. `directional_regions` uses the following resolution-limited path
without inferring foreground groups.

1. Limit the long edge to 1280 pixels. A 7680 by 4320 image begins at
   1280 by 720.
2. `edges.rs` measures directional color differences and
   suppresses non-maxima. Take the 35th percentile of the gradient histogram,
   divide by two with integer arithmetic and clamp to [5,18]. A value
   of 24 gives a threshold of 12. Promote long weak runs so a faint hairline can survive
   without promoting every short stroke in a paragraph.
3. `proposals.rs` supplies contours, components, bounded backgrounds,
   paired lines, orthogonal box completions and divider cells.
   `proposals/lines.rs` bridges short gaps. `proposals/panes.rs` keeps
   distinct rail rules for dividers. `proposals/support.rs` scores the
   borders, interior texture and inset to distinguish an enclosed control
   from an icon grid. `proposals/refine.rs` searches an inclusive range of
   side positions against a half-open span of evidence at full resolution.
4. Bound the work with limits of 4096 proposals, 512 refinements and 512
   final candidates. Refine sides against the original pixels so a
   one-pixel border need not land on the downscaled grid, while capping
   inward travel on compact boxes and re-checking their four-side perimeter
   and 5-pixel inset ring at native resolution so downscaled CJK phrases
   cannot collapse onto internal horizontal strokes.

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
edges: Native outlines and runs
groups: Group and resolve frames
fallback: Directional proposals
boxes: Pixel candidates
ipc: Compositor IPC
windows: Window rectangles
pick: Point containment\nand ranking
frame -> edges -> groups -> boxes
frame -> fallback: over budget
fallback -> boxes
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
missing, the remaining sources keep working. The discovery thread
drives the entire D-Bus traversal in one `zbus::block_on` call. The
session connection allows 250 ms per call, the accessibility connection
60 ms. The overall budget still applies between calls, including retries
by child index if the provider rejects a batch query. Discovery limits traversal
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

[Window discovery](windows.md) queries niri, Sway, Hyprland or Umbriel in global logical
coordinates. For example, niri tiles lacking workspace-view positions
cannot supply usable tile bounds. Clip visible geometry to the owning
output. `crates/model/src/session/smart.rs` bridges the desktop and each detector's
physical pixel grid. A late detector refreshes only the output under the
pointer. Results from another screen preserve the manual wheel level.
Hover and press share a target resolver. Press freezes the highlighted
bounds (or resolves once if there is no applicable highlight). Release
uses that snapshot, even when it was a miss. An ordinary drag still wins.

Shift-drag freezes the detector on the starting output along with the
highlight. A window or full-screen fallback leaves free dragging available.
For a row, `RegionDetector::range_peer` matches top and bottom edges within
two physical pixels and allows up to two pixels of shared border. A column
uses the same rule with axes exchanged. This accommodates unequal cell
widths in a row and unequal heights in a column. For a diagonal endpoint,
probe its column at the anchor's vertical center and its row at the anchor's
horizontal center. Either detected corner can connect the anchor to the
endpoint through two aligned steps. This also handles a fast drag that
skips the turn between pointer events. Visible candidates compete
by the existing region rank. A nested text label, an enclosing table or a
gap can otherwise change the selected level. With no aligned match, retain
the last preview. The [canvas](startup.md) eases between resolved ranges
without changing their model coordinates. Release resolves the final pointer sample against the
same detector. Run `cargo test -p model shift_range` for turns, skipped corners, reversal, gaps,
late detector replacement, shortcut confirmation, cancellation and fallback.

The session tests in `crates/model/src/session.rs` cover delivery before
and during press, a miss, and wheel selection across output updates.

`RegionDetector::region_at` and wheel traversal share the active hierarchy
covering the point. When a non-buried semantic candidate, a pixel candidate
with quality at least 0.72, or a topmost compositor window covers the point,
weak pixel hypotheses stay out of both default hover and wheel steps. Otherwise
weak pixel hypotheses form the fallback hierarchy before the full output.
Default hover skips visual parts unless merged with a semantic or window
candidate. It then drops any candidate enclosing a smaller non-twin hover
target at the point, so a high-quality outer container or background split
pane cannot shadow an inner control or foreground floating window. Among
remaining leaf candidates, non-window UI candidates precede the topmost window
and minimize this score. The first term adds 10,000 only when quality falls
below 0.72.

```math
S(A,q)=10\,000\,\mathbf{1}_{q<0.72}+
\frac{\sqrt[4]{A}}{\max(q,0.1)^2}
```

For a 100 by 100 panel at quality 1 the score is 10. A 16 by 16 control
at 0.8 scores 6.25. At 0.7 its tier penalty keeps it in the weak fallback tier.

For centered square icons up to 64 physical pixels, a tight wide button
can win while the wheel still reaches the icon. Pixels alone can suggest
such a button. When AT-SPI2 also describes the enclosing rectangle,
`add_a11y_candidates` records its semantic tier in the source flags before
merging. Only the control tier (quality at least 0.97) permits promotion.
For example, a 200 × 50 toolbar (0.95) can acquire a perfect contour
score of 1.0. Hover still selects its centered 36 × 36 button. Wheel up
selects the toolbar and wheel down returns to the button. See
`outlined_toolbar_preserves_button_hover_and_wheel_hierarchy`.

Wheel traversal skips near-identical border twins and stops at leaf
controls instead of stepping into inner duplicate borders.
`SelectionCursor::hover` descends immediately when entering a smaller non-twin
child, while retaining the current rectangle within 3 image pixels of its anchor
for lateral jitter, or 12 after manual wheel traversal. At 2×, that larger
allowance means six logical pixels of hand movement.

Run `cargo test -p region_detect`. The shared-frame test holds the outer
geometry fixed while varying the group count at 1×, 1.25× and 2×. Other
fixtures cover high-resolution buttons, equal-luma colors, wheel steps
into captions and repeated rows, and the contour budget. Isolated floating
dividers must not synthesize full-screen panels. The GTK and Firefox
replays check default hover against labeled bounds at IoU ≥ 0.9. Run
`cargo test -p wayland live_control_probe -- --ignored --nocapture` only
inside private Sway with the control fixture described in the agent guide.
