# Painting and editing marks

Draw a line across two screens, cover part of it with mosaic, then drag
the line. Moving a cached picture of the line on top of the mosaic would
expose pixels the user expected to stay covered. This example connects
the gesture state, layer order and preview cache.

## From a gesture to one history entry

The toolbar edits parameters. `src/annotation.rs` holds the ordered shapes
and active tool. `annotation/gesture.rs` tracks a draft or an edit against
its starting geometry. `geometry.rs` supplies handles and constraints and
`select.rs` resolves hit tests and group moves. The visible selection
frame belongs to editor chrome and must never appear in the PNG.

The [gesture walkthrough](gestures.md) follows a click through the
movement threshold to release or cancellation. A completed edit can
contribute a reversible entry to `history.rs`. Crop
geometry changes share this history. Undo restores removal indices in
reverse edit order. For example, an eraser flick can cross two thin lines
between pointer samples. `eraser.rs` interpolates the sweep, removes both
whole marks and records a single removal group. One undo restores both.
Sequence badges also need their numbering cursor restored.

## Resizing a rotated rectangle

In `geometry.rs::set_geometry_handle`, rotate the pointer by the negative
shape angle around its center. In this local frame the opposite handle
stays fixed. Compute the two extrema and, for an edge handle, keep the
orthogonal span unchanged. Rotate the new local center back into world
space using the old transform. Translate the resized bounds by the
difference between those centers. Skipping that last translation makes
the opposite corner drift when the user resizes a rotated shape.

For layer ordering, `arrange.rs` builds a permutation of indices.
Moving selected B and C forward one step in [A, B, C, D] visits C first,
then B, giving [A, D, B, C]. A forward scan would move only C. Remap
selection indices so the next command still targets B and C. Bringing a
group all the way to the front uses a stable partition by membership.

## How pencil motion becomes ink

`annotation/gesture.rs::drag_to_with` keeps a continuous ink position
separate from the last recorded point. Let p be the clamped pointer,
u the current ink position and d the distance between them in logical
pixels. With smoothing enabled, the radius R is two.

```math
\alpha=\frac{d}{d+R},\quad u'=u+\alpha(p-u)
```

The distance still to travel after one update is bounded by the radius.

```math
\lVert p-u'\rVert=\frac{dR}{d+R}<R
```

With a one-unit tremor the ink moves only one third of a unit. With a
20-unit flick it moves about 18.18 units. Always advance the continuous
position, but append a vertex only after it moves at least one unit
from the last stored point. This explains why the last **recorded**
point can lag farther than the continuous position. Disabling pencil
smoothing sets alpha to one while retaining the spacing check.

### Shift changes only the live segment

When Shift constrains the pencil, remember the last vertex as the anchor.
On subsequent movement truncate the temporary endpoint and replace it
with the latest constrained endpoint. Releasing Shift resumes freehand
motion there. The earlier curve remains intact.

For a positive angle step, `angle_endpoint` rounds the pointer direction
to the nearest multiple of that step. Limit the ray's length by the
distance to each forward crop edge divided by the corresponding absolute
unit direction component. Ignore components close to zero. Starting at
(90,50) inside a 100 by 100 crop, a long 45-degree down-right ray hits
(100,60). Clamping x alone could leave y at 90 and break the angle.
Line and arrow tools use their own eight-direction constraint in
`line_endpoint`.

### The eraser samples between events

A brush sweep must catch narrow strokes even if the pointer jumps over
them. Sample the press immediately. For each following clamped segment of
length D and brush radius r, take N evenly spaced samples including the
endpoint.

```math
N=\max\left(1,\left\lceil\frac{D}{\max(r,2)}\right\rceil\right)
```

A 25-unit move with radius four produces seven samples about 3.57 units
apart. Each sample can remove several marks. The [history entry](gestures.md)
groups the removals for the sweep.

Run `cargo test freehand_smoothing_damps_tremor_and_trails_fast_flicks`,
`cargo test shift_replaces_only_the_live_segment_and_releases_back_to_freehand`
and `cargo test all_angle_constraints_clip_length_without_changing_direction`.

## From geometry to coverage

- `line.rs` treats a rounded stroke as a union of capsules. One point
  becomes a disc. Reversals share coverage. `highlighter.rs` applies a
  translucent stroke once so a join does not get a second coat.
- `text.rs` shapes text with cosmic-text and caches font and glyph work
  per thread. `ui/text_input.rs` delegates wrapping, cursor hit tests and
  edits to the same family of layout primitives. GPUI supplies IME events.
  Finishing composition and committing a canvas mark are separate steps.
- `spotlight.rs` preserves the union of the cutouts. Two overlapping
  spotlights should leave the intersection undimmed. In `raster.rs`,
  a lens can sample the complete ordinary mark layer while excluding
  other lenses. This avoids a cycle when two lenses see each other.

## Filtering an existing image

`filter.rs` scales the tool strength to pixels, rounds and floors the
result at one. For a mosaic tile sum each channel times alpha, then
divide by the sum of alpha with integer rounding. Opaque red, opaque blue
and a transparent gap give RGB (128, 0, 128) on the two visible pixels.
Leave the gap transparent. Skip a tile whose total alpha is zero.

For one channel c and pixel alpha a, let T contain the pixels of one
tile. The integer implementation adds half the denominator before division.
Evaluate this only when the denominator is positive.

```math
c_T=\left\lfloor
\frac{\sum_{p\in T}a_p c_p}{\sum_{p\in T}a_p}+\frac12
\right\rfloor
```

Blur uses a box radius of at least one, normally half the integer strength.
A horizontal sliding sum feeds a vertical sliding sum. Retain at most
2r + 1 horizontal rows in a ring so writing the destination does not
destroy a future input. Work is linear in the filtered area. A brush or
ellipse restricts which pixels receive the result.

## What a drag can reuse

`model/session/export.rs` pads ink bounds for strokes and filter fringes.
A source-over group can be baked as a small straight-alpha sprite.
Overlapping marks above it must still appear above it. Operations that
read destination pixels require replay with the correct background.
Restoring the previous dirty area avoids leaving a trail.
[Follow the replay example](replay.md) to see why a label that never
touches the moving stroke can still need repainting.

Run `cargo test blur_matches_naive_alpha_weighted_reference`,
`cargo test move_drag_preview_matches_full_rasterization` and
`cargo test eraser_deletes_touched_marks_across_outputs_and_undo_restores`.
