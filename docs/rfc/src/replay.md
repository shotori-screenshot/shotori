# Moving ink without leaving trails

Imagine a pencil stroke under a mosaic. Move the stroke to the right.
The mosaic must sample the stroke at its new position. A screenshot
of the old mosaic would preserve the wrong colors even if the stroke
itself moved perfectly.

The NSH canvas separates retained [native layers](marks.md#native-preview-layers)
from the sampled backdrop. Hosts that need a software preview can instead use
`crates/model/src/session/raster_preview.rs`. Its `replay.rs` module computes
the affected pixels for both synchronous edits and heavy worker requests. Poll completion with `poll_preview` and discard stale
revisions. A cache hit reuses the same shared RGBA allocation.

## When three images suffice

`uses_raster_preview` activates at 64 committed shapes or for visible
translucent geometry, pencil, highlighter, polyline, spotlight, magnifier,
mosaic, blur or text. A small set of ordinary outlines can stay on the
vector path. Even with a raster preview, splitting a moving group into
layers only works under additional constraints.

```d2
# The frozen crop and lower marks form a base. The translated group is drawn above it and below any upper marks.
base: Frozen pixels\n+ lower marks
moving: Moving group
upper: Upper marks
first: Draw moved group
result: Draw upper marks
base -> first
moving -> first: offset
first -> result
upper -> result
```

`request_drag_preview_planes` requires one participating display, no
active text edit, no draft and no handle drag. The moving indices must
form a contiguous run. If A and C move but B stays between them, one
sprite cannot represent the stack [A,B,C]. A spotlight or magnifier
anywhere also rules out this path.

Every moving and higher mark must support source-over compositing.
In `crates/annotation/src/raster.rs::is_source_over_layerable`, blur, mosaic and
multiply highlighter all need destination information. A mosaic below
the moving group can be part of the stable base. Move the same mosaic
above the group and the optimization no longer applies.

The estimated selection area must reach 65,536 physical pixels unless
a moving shape has at least 32 points or is text or a number. A 128 by
128 logical crop reaches the threshold at 2×. This avoids paying for
layer construction on small, simple moves.

The cache tracks the selection, moving indices and indexed static shapes.
Translate the moving image using its anchor relative to the original
baked position. With scale s, snap each displacement to a device pixel
before subtracting the output origin for local display.

```math
\Delta_{\rm shown}=\frac{\operatorname{round}(s\Delta)}{s}
```

At 1.25× a displacement of 2 logical units becomes 3 physical pixels,
or 2.4 logical units for drawing. The model keeps the actual edit
geometry. Export does not read back the translated screen image.

## When a move needs replay

`FilterPreview::update_moved_replay` scans committed marks in paint
order. Include edited indices, magnifiers, and any later mark whose
padded bounds touch a mark already scheduled for replay. A spotlight
includes the entire stack. A single edited lens uses its dedicated
path. If a lens needs the original background and a partial replay
would hide that source, abandon partial replay.

Consider these horizontal spans after padding, with vertical overlap.

| Paint order | Span | Decision |
| --- | --- | --- |
| A · moving stroke | [10,40] | Replay because it moves |
| B · mosaic | [35,60] | Replay because it overlaps A |
| C · upper label | [58,80] | Replay because it overlaps B |
| D · isolated badge | [100,120] | Bake into the base |

Comparing C only with A would miss the dependency through B. Build the
base from original pixels and the marks outside the replay list, then
draw A, B and C in their original order. The overlap scan can perform
quadratically many comparisons when the replay list grows. The gain
comes from avoiding unnecessary pixel work.

## Erase the previous position before repainting

Pad the ink bounds by the larger of tool size and four, plus four
logical units. `replay_dirty_rect` unions the replay bounds, rounds
outward on the physical grid, adds a two-pixel margin and clips to the
image. The dirty rectangle names pixels that may need restoration on
the next sample.

| Condition | Restore before replay |
| --- | --- |
| Same reusable base | Previous dirty rectangle |
| Replay membership changed, static content still valid | Union of previous and current dirty rectangles |
| Static content changed, dimensions disagree, no prior rectangle, spotlight or lens in replay | Full base |

For example, moving away from B can move B and C back into the base.
Restoring both affected regions handles that change in layer membership.
The renderer uses copy-on-write for shared buffers and still produces a
display image after replay. Saving CPU raster work does not imply a
partial GPU upload.

## Appending a stroke

For ordinary committed history, an unchanged prefix lets the renderer
paint just the appended suffix. An edited prefix invalidates that shortcut.
Spotlights need their union evaluated together to avoid repeated dimming.
A live freehand draft that can paint separately advances an incremental
stroke cache while the committed image stays visible. On release an
eligible single appended stroke can reuse that work. A new draft
generation invalidates stroke state from the previous gesture.

Continue with [background work and export](preview.md). Compare the
optimized frame against a fresh rasterization with these tests.

- `cargo test --workspace drag_under_higher_z_ink_and_filters_preserves_z_order_and_export_parity`
- `cargo test --workspace dirty_rect_multi_step_drag_reuses_buffer_and_leaves_no_ghost_pixels`
- `cargo test --workspace arrow_key_nudge_uses_split_plane_dirty_rect_and_dynamic_replay_without_ghosts`
