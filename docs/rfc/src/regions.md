# Finding regions under the pointer

A compositor can tell Shotori about a window without knowing where its
buttons are. Conversely, a strong line in a screenshot could be a table
separator. Keep the provenance of each rectangle until the final choice.

## From pixels to rectangles

1. `src/model/regiondetect.rs::detect_regions` limits analysis to a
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

## From rectangles to a choice

`platform/windowsnap` queries niri, Sway or Hyprland in global logical
coordinates. For example, niri tiles lacking workspace-view positions
cannot supply usable tile bounds. Clip visible geometry to the owning
output. `model/session/smart.rs` bridges the desktop and each detector's
physical pixel grid. Late detector results arrive by output name.

`RegionDetector::region_at` considers rectangles containing the point.
Minimize this score separately for UI and window candidates:

```text
tier = 0 if quality >= 0.72 else 10000
score = tier + fourth_root(area) / max(quality, 0.1)^2
```

For a 100 by 100 panel at quality 1 the score is 10. A 16 by 16 control
at 0.8 scores 6.25. At 0.7 its tier penalty lets the panel win. A UI
candidate wins ahead of the best window, then the detector falls back to
its full bounds. Wheel traversal skips near-identical border twins.
`SelectionCursor::hover` retains a containing rectangle within 3 image
pixels of its anchor, or 12 after manual traversal. At 2×, that larger
allowance means six logical pixels of hand movement.

Run `cargo test model::regiondetect`. In particular, isolated floating
dividers must not synthesize full-screen panels.
