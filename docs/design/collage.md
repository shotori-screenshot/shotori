# Collage strip

[Capsule foundations](capsule.md) · [NSH controls](../../crates/shotori-nsh/src/collage/view.rs) · [Collection lifecycle](../rfc/src/collage.md)

The strip lets someone keep working between screenshots. Capture next
has the accent fill because the desktop is available for switching apps,
scrolling and navigating to the next region.

![Two paragraphs collected ten screens apart in a private Wayland session](collage.png)

[Watch the disclosure on a private Sway output](collage-motion.gif) · [Light palette reference](collage-light.png)

## Geometry

| Element | Logical points at reference size |
| --- | --- |
| Host child | Up to 432 × 428. Initially centered horizontally with 40 below. The 8 outer margin is transparent. |
| Footer | 416 × 52. One-point rim, 8 padding and 34 high content. The grip reserves 18. |
| Command | 32 square, 18 glyph, 8 radius. The primary command takes available width. |
| Disclosure | Active thumbnail fits 32 × 24. Count and chevron share the button with 6 spacing. Reserve the thumbnail when open. |
| Detail | 416 × 352 above the footer with an 8 gap. Refit the bottom only if the detail would cross the top. |
| Preview well | Radius 8, padding 8. Fit the raster within the remaining space. Keep the image aspect ratio. |
| Filmstrip | Row 52 high. Five 56 × 40 tiles per page, separated by 4. Frame 2, radius 6, number 10. |
| Narrow layout | Below 396 child width use 36-wide thumbnails. Hide secondary gap and capture labels. Retain localized accessible names. |

The bottom reference is the child bottom, including the outer margin.
The GTK host limits input to the visible panel rectangles. The shadow,
gap and folded preview let the desktop receive input. A compact strip can
reach the top of the screen. Reopening it there moves the minimum distance
needed to fit the detail.

## Compact and expanded

The 34-point bottom row keeps the grip, thumbnail and count, Capture next,
Copy, Save, Pin and Close in that order. On narrow displays the plus
glyph carries the capture action. Select the count to expand the preview
above the controls. Keep the bottom edge fixed when there is room.

- The header reports final pixel dimensions. Undo and redo follow the
  collection, including its previous order and spacing.
- The well fits the combined image. An error can temporarily replace
  the preview while keeping the editing controls available.
- The strip shows five numbered items per page. An accent outline follows
  the active crop. Drag four points to start reordering. The insertion
  line marks the destination. Release outside the row to cancel.
  The arrows beside the thumbnails change selection. The arrows below
  move the active image, including across a page boundary.
- Recapture replaces one item after a successful selection. Remove can
  leave the strip empty. Keep Undo and Capture next available.
- Stacked and side-by-side rectangles choose direction. The next three
  controls set alignment. Minus and plus change the gap by one output pixel.
- Hover highlights an available control. Active values have a solid fill.
  Reduced motion skips interpolation while preserving active values and press feedback. The close target becomes Cancel
  during confirmation so a double click cannot discard the collection.

## State changes

| Trigger | Result |
| --- | --- |
| Return from capture | The new strip enters once. A monitor change preserves the draft and remaps in place. |
| Open or fold | Use [the reversible disclosure](motion.md#drive-a-reversible-disclosure). The footer keeps its position. The chevron turns 90° with the panel. A second press reverses immediately. |
| Select a tile | Within an unchanged page move the outline in 150 ms. A page, width or item count change settles in place. A same-page selection retains all preview and thumbnail texture keys. |
| Reorder | The insertion line tracks input directly. On release commit one move. A canceled drag clears the line. |
| Change gap, alignment, direction or undo | Recompute the preview and dimensions. Never restart the panel entrance. |
| Remove the final item | Show an empty state. Keep capture and undo available. Disable the three output commands. |
| Fail to export | Keep committed crops. Show the failure in the well. Retry once without repeating the last addition. |
| Discard | Require confirmation when the draft or undo history has content. The previous close position cancels. |
| Desktop screenshot shortcut | Invoke Capture next in the visible strip. Leave keyboard focus in the underlying app. Respect discard confirmation and the 32-image limit. Repeated presses during a round queue no further captures. |
| Capture next, finish or dismiss | Release the layer synchronously. Never retain a fading surface during screencopy. |

## Native checks

Select the previous thumbnail by pointer and then by the adjacent arrow.
On a static pair of solid crops, sample both tile interiors and the
preview throughout the transition. Require stable pixels in all three
regions, including the first frame after selection. A moving outline
alone may cross a tile edge. Repeat with motion disabled. Reallocating
textures for the same images previously exposed one blank frame on GTK.

On Linux the strip takes pointer input only within its panels. The grip
moves the panel without moving the surface that owns the drag. Scroll and
type outside it, move it on both axes and repeat with reduced motion.
In a fresh editor Escape can cancel just that round. After a workspace
switch or display change, capture the old footprint of the panel and
inspect the actual export. See the [isolated test recipe](../headless-e2e.md#collecting-a-collage-on-wayland).
