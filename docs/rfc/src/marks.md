# Painting and editing marks

Draw a line across two screens, cover part of it with mosaic, then drag
the line. Moving a cached picture of the line on top of the mosaic would
expose pixels the user expected to stay covered. This example connects
the gesture state, layer order and preview cache.

## Inline brush colors

In both editors, click an inactive swatch to select it. Click the active
one to open the palette on the same surface. The panel participates in
toolbar hit testing and retains its own keyboard input. Escape or an
outside press dismisses it before the editor handles that gesture.
One NSH `ColorPicker` holds the draft across `Tabs`. The tab list retains
native arrow navigation. Its Capsule marker uses one animated horizontal
position and retargets from the current frame. Reduced motion sets that
position directly. A preset commits on valid button release. The spectrum
uses `ColorArea` and a hue slider. HSL uses paired `ColorSlider`
and numeric `ColorField` controls.
Both pages share the hex editor and commit with Save. The system
eyedropper appears only where the host reports support. The toolbar
and preset grid use `capsule::pressable` with inert color samples to
keep the hit target stable during pressure. The 26-point draft preview
uses `ColorSwatch` to read the current picker value. Inspect the white
dot and active ring at 1× and 1.25×. The grid presets keep their rounded
square shape.
Commit opaque RGBA through the active palette and apply the slot to the
current tool or selected mark. A new pin editor reads the configured board.
Test `swatch_picker_opens_only_for_the_current_color_and_dismisses_first`.

## From a gesture to one history entry

The NSH cursor uses the same selection edges and annotation handles as
the press path. Motion across a cursor boundary refreshes the view even
when the pixels are unchanged. Wheel input uses the global pointer for
magnifiers. Spotlight wheel input changes opacity, Shift changes the region
and Ctrl changes the outline. A discrete GTK frame may contain multiple
wheel steps. The session retains fractional input, applies up to 32 whole
steps in order and publishes once if the model changed. The wheel tests
compare batched and individual steps, check size changes and verify
that fractional input alone queues no scene.

The toolbar edits parameters. `crates/annotation/src/lib.rs` holds the ordered shapes
and active tool. `crates/annotation/src/gesture.rs` tracks a draft or an edit against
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

`crates/annotation/src/gesture.rs::drag_to_with` keeps a continuous ink position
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

Run `cargo test --workspace freehand_smoothing_damps_tremor_and_trails_fast_flicks`,
`cargo test --workspace shift_replaces_only_the_live_segment_and_releases_back_to_freehand`
and `cargo test --workspace all_angle_constraints_clip_length_without_changing_direction`.

## From geometry to coverage

- `line.rs` treats a rounded stroke as a union of capsules. One point
  becomes a disc. Reversals share coverage. `highlighter.rs` applies a
  translucent stroke once so a join does not get a second coat.
- `text.rs` shapes text with cosmic-text and caches font and glyph work
  per thread. `text/editor.rs` uses the same font, insets and wrapping
  rules as preview and export. Its shaped lines determine the caret,
  selection, preedit underline and pointer hits. Keep the focused NSH
  view mounted across updates. On macOS and Windows, it receives commits
  through `on_text_input` and preedit through `on_composition_change`.
  On Linux, the GTK input context in `linux/ime.rs`
  reports the insertion column and full line height in window-local
  logical coordinates. Smithay ignores an empty cursor rectangle and
  can keep the candidate window at the previous application's cursor.
  Send the current geometry before the first key and on cursor moves.
  A click that cancels composition changes the edit ID and resets the
  native input context. Reject events with stale edit IDs and
  clipboard replies after the selection or text changes. The input method
  gets Enter and Escape first. Otherwise Enter commits the mark and
  Escape cancels it. Discard pending preedit when switching tools.
  Block canvas motion during both new and existing text edits. Otherwise
  hovering can resize the draft as a rectangle. A new label stores the
  desktop click in `InlineText`. Subtract the rounded decoration inset
  and half the first line height from the click's y coordinate, and only
  the inset from x. Recompute this origin when the metrics change.
  Near crop edges, leave room for a full-width glyph and the full
  first line height. Use the remaining crop for wrapping. Preserve the
  original bounds of a reopened mark until the text or its metrics
  change. Only the shaped box captures
  text selection. Clicking outside commits without opening a
  second field. The text tool can then drag existing labels even with
  auto-selection off. Double-click a text mark or number to edit.
  Check `text_hover_preserves_layout_and_click_away_allows_drag` for both
  directions of pointer travel and undo.
  Badges use a native input. Invalid or zero badge values restore the
  original on commit. A valid change records one undo operation.
  Verify IME behavior per native host.
- `spotlight.rs` preserves the union of the cutouts. Two overlapping
  spotlights should leave the intersection undimmed. In `raster.rs`,
  a lens can sample the complete ordinary mark layer while excluding
  other lenses. This avoids a cycle when two lenses see each other.

## Native preview layers

Capture and pin editing share `shotori-nsh/src/canvas/preview.rs`.
The session projects one global scene onto each output. Each NSH Canvas
covers the intersection of the mark's padded bounds, the output and the
selection. Its Painter translates global logical coordinates into that
rectangle. Solid pencil strokes use round caps and joins. Other paths use
rectangle strips, an even-odd ellipse ring or the export engine's polygons.
A canvas resize can cause GTK to repeat a motion event. During a drag,
`Session::input` suppresses consecutive identical positions with the same
Shift and Alt state so repeated events cannot advance pencil smoothing.
Native antialiasing may differ from the exported pixels. Text and badges
reuse the model's tightly bounded RGBA layers to preserve glyph shaping.
Moving or resizing the crop hides the toolbar but keeps these layers and
the vector paths clipped to the current crop. A fresh selection drag
still hides the old marks. Each pixel layer owns one NSH image source.
A pure translation at the same scale moves the text or badge bounds
without changing the image key. Otherwise rapid pointer updates can
replace the image before the native loader displays it.

A plain rectangular outline uses a native border with the same clamped
width as the four raster strips. Styled outlines keep their vector paths.
While drawing or moving a lone smooth rectangular lens on one capture, the
preview clips a scaled copy of the mounted image to the destination.
Its offset is the negative source origin times zoom. The model supplies
the connector endpoint and border geometry. No selection pixels need
to be copied for each motion. Pins, multi-output captures, existing
marks, shadows, ellipse masks, nearest sampling and specialized connectors
use the full compositor. Release always restores the sampled backdrop.
Check `reversed_drag_uses_texture_until_release_then_samples_committed_marks`
and run the ignored `benchmark_lens_scene` in release mode to isolate CPU
preparation from actual frame presentation.

The frozen frame stays mounted. A separate image composites the ordered
marks through the last filter, spotlight, multiply highlight or lens.
During rapid spotlight drags, replacing that image before each native
load finishes can expose the undimmed capture for the entire gesture.
`DoubleBuffer` keeps the visible image mounted while a second slot loads.
Further motion replaces only the queued request. A successful load swaps
the visible slot, and a failed load leaves the previous image visible.
Clearing the effect or changing the clip or output origin drops both
slots. A late callback must match the pending group before it can swap.
The [scroll preview](scroll.md#dragging-the-preview-rail) also reads
the pending slot to keep its drag image visible during the swap.
Check `spotlight_drag_keeps_loaded_frame_and_coalesces_motion` and
sample a point outside all cutouts throughout a second drag.

An editable text sprite has its own pair of image slots. Keep the
original stacking order when editing an existing label. A filter above
the label may already include its pixels in the sampled backdrop. In
that case the backdrop swap also presents the text decorations.
The IME and clipboard use the latest input immediately. The visible
caret, selection and underline follow the matching loaded image.
A cursor move that reuses the same image updates the decorations
without waiting for another load callback. Check
`text_and_caret_swap_together_even_when_inputs_outpace_image_loads`.

The toolbar can draw its inline SVG icons synchronously. Use the NSH
SVG element in `bar/render.rs` so changing tools never leaves a row of
empty buttons while images load.

### Incremental ink and sampled effects

A leading smooth rectangular sampling lens on one output can keep its
sampled backdrop while solid pencil strokes change. Draw those strokes
in creation order twice, first scaled into the rounded inner destination
and then at their normal positions above the lens. Pins, clipped sources
and mixed stacks use the general compositor. A single opaque solid path
shares the last point of each 96-segment chunk with the next. Reuse a chunk
only if its vertices, width and color still match. Keep translucent ink
on a single path so joins cannot accumulate opacity. Point comparisons and
projection still scale with stroke length. See
`long_strokes_reuse_only_unchanged_opaque_chunks` and
`lens_mirror_reuses_backdrop_and_exits_on_mixed_ink`.

Linux single-output editing uses a non-interactive GTK picture above NSH
for multiply highlights and rectangular mosaic or blur drafts without
sampling lenses. A single moving effect can use the same picture when
it is topmost. Exclude it from both NSH and the sampled input. Cache an
RGBA crop keyed by the marks underneath and the selection.
GSK blends the stroke, enlarges a CPU-averaged cell map with nearest sampling,
or blurs the source texture. Crop-aligned cells and blur edges can change
on commit. `mosaic_map_rounds_channels_and_retains_partial_cells` checks
the reduced texture. Backend choice still determines GPU execution.

On release the GTK host keeps the last draft mounted while a GIO worker
runs `crop_job` for the new or moved mark, including a first texture-backed lens.
`PreviewReady` wakes the session. A matching stack and crop with no draft
can seed the sampled image cache. An intervening publish consumes the
pending receiver, so late work cannot restore a deleted mark. Missing or
failed results use the synchronous path. Check immediate undo, a new
gesture before completion and both live and settled pixels.

In the general case a sampling lens needs the entire stack, including later
marks. Changing that sampled stack, the selection bounds or scale can
therefore still cost a synchronous full crop. Ordinary marks above it
and the active draft have independent NSH signals. Moving the draft
leaves the lower planes mounted. Removing the last mark clears all planes.

### Moving one committed mark

The model computes the movement limits once from the press snapshots to
avoid rebuilding freehand outlines for clamping. The first body motion
partitions ordinary ink into lower, moving and upper
groups. Consecutive samples offset the moving viewport in global coordinates.
This preserves the original path or sprite and the two static NSH subtrees.
Keys, release and new gestures recompute the scene. Preparing the split and
restoring the stack can still visit every mark. Group moves and handle edits
use the general path.

When moving ink below a local filter, collect one conservative bounding box
for all intervening marks through the final filter. While disjoint, rotate
only the preview references and call `preview_layers` without the moving ink.
Contact restores ordered sampling. Empty space between distant obstacles
can also trigger this fallback. Never cross a spotlight or lens this way.
The model order, export and undo remain unchanged.
`moving_middle_ink_translates_only_its_plane` checks group identity and undo.
`moving_under_mosaic_rejoins_sampled_stack_on_contact` checks contact pixels,
separation and cancellation.

Copy and save use the original model rasterizer and never read the canvas.
Run `cargo test -p shotori-nsh canvas::preview` for live crop clipping,
text drag image identity, cache reuse, undo and export checks at fractional scale.

## Filtering an existing image

`filter.rs` scales the tool strength to pixels, rounds and floors the
result at one. For a mosaic tile sum each channel times alpha, then
divide by the sum of alpha with integer rounding. Opaque red, opaque blue
and a transparent gap give RGB (128, 0, 128) on the two visible pixels.
Compute the rounded color once per tile. A fully opaque tile can fill
whole RGBA rows. Mixed tiles retain each alpha and the hidden RGB of gaps.
Skip a tile whose total alpha is zero. Check
`mosaic_preserves_partial_alpha_and_hidden_rgb` for the mixed case.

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
ellipse restricts which pixels receive the result. Both masks first copy
the clipped area, run the same rectangular filter in pixel coordinates
and blend RGB by coverage while preserving destination alpha. Keep
capsule coverage separate from the ellipse's eight vertical samples.
Check `masked_filters_preserve_clipped_transparency_at_fractional_scales`.

## What a drag can reuse

`crates/model/src/session/raster_preview/replay.rs` pads ink bounds for strokes and filter fringes.
A source-over group can be baked as a small straight-alpha sprite.
Overlapping marks above it must still appear above it. Operations that
read destination pixels require replay with the correct background.
Restoring the previous dirty area avoids leaving a trail.
[Follow the replay example](replay.md) to see why a label that never
touches the moving stroke can still need repainting.

Run `cargo test --workspace blur_matches_naive_alpha_weighted_reference`,
`cargo test --workspace move_drag_preview_matches_full_rasterization` and
`cargo test --workspace eraser_deletes_touched_marks_across_outputs_and_undo_restores`.

## How tool geometry survives export

The examples below use logical pixels before the [export transform](export.md).
Shape bounds describe the edit box. Ink can reach outside the centerline,
especially at arrowheads. Use the painted outline when constraining a drag.

### Rectangle corners, ellipse sectors and holes

In `crates/annotation/src/geometry.rs::polygons_with_mode`, limit the stroke to
the shorter side. For an outline, inset the centerline by half the stroke.
A 40 by 20 rectangle with stroke 4 leaves a 36 by 16 centerline box.
A requested radius of 15 becomes 13 after the inset, then clamps to 8
so adjacent arcs cannot cross. A collapsed box contributes no polygons.
Each corner has 16 angular intervals. The solid fill starts at the outer
contour. A translucent fill has a separate wash to avoid tinting the
border twice.

For an ellipse with inset dimensions w and h, sample the selected sweep
in this many intervals, including both endpoints.

```math
n=\min(512,\max(32,\lceil (w+h)\pi/2\rceil))
```

The 36 by 16 example uses 82 intervals. A partial sector closes through
the center. A ring instead traverses its inner contour backwards to
preserve the hole during tessellation. Check a pixel inside the hole and
one in the ring at fractional scale with
`cargo test --workspace filled_export_has_solid_interiors`.

### Lines, polylines and arrows

For a bent line or arrow, `line.rs::curve_points` stores endpoints A and B
and a point M on the curve. Solve for the quadratic Bézier control C.

```math
C=2M-\frac{A+B}{2},\qquad
B(t)=(1-t)^2 A+2t(1-t)C+t^2 B
```

For endpoints (0, 0) and (40, 0) and a bend at (20, 10), C is (20, 20).
Using M directly as C would draw the midpoint at y = 5. The sampler
estimates length along the control polygon, divides by four, rounds up,
clamps to 8 through 512 and rounds up to an even count. That guarantees
a sample at t = 0.5. A three-vertex polyline keeps its actual corner.

`patterned_stroke` measures distance over the entire path. At width 2 a
dash covers 8 units followed by a gap of 6. A corner at distance 5 leaves
3 units of ink on the next segment. Restarting at the vertex loses the
gap. For an open arrow, `arrow_geometry` trims the path backwards from
the tip by the smaller of 30% of path length and the larger of 10 or
four stroke widths. At length 20 and width 3 the head is 6 long and
its wings extend 2.7 on either side of the base. The separate triangle
style uses `styled_geometry`. See `cargo test --workspace free_bend_handle`,
`cargo test --workspace patterned_lines_keep_phase` and `cargo test --workspace arrow_tip_and_head`.

### Number pointers and text

`number.rs::number_arrow` starts a pointer on the badge circumference.
For a badge of diameter 32 centered at (40, 40), a tip at (80, 40)
starts the shaft at (56, 40) with width 2. A tip no farther than 18
from the center produces no arrow. When the full ink bounds cross the
crop, `drag_number_tip` bisects the center-to-pointer segment 24 times
to constrain the tip while leaving the badge at the press position.
During creation and tip edits in the ordinary ink stack, NSH keeps
`number_badge()` mounted above the vector pointer. Its sprite excludes the
tip so that moving the pointer cannot restart asynchronous image loading.
Adjacent tip motions reuse both surrounding groups and only update the
arrow. A different badge, scale or crop requires a fresh stack.
Crossing the minimum distance hides only the pointer. Preserve higher
marks above both layers. A badge in a sampled prefix stays in the ordered
composite. Release and cancellation return to the model stack.
Check `cargo test --workspace number_pointer`. Use live frames during the
drag to catch flicker that a settled screenshot misses.

Rotated text has distinct edit and
paint geometry. Verify the upright editor, rotated picking and restored
ink bounds with `cargo test --workspace rotated_text_updates`.

### Lens placement and spotlight overlap

`magnifier.rs::place_lens_beside_source` tries right, left, below and
above with a 16-unit gap. Clamp each candidate origin to the selection.
Rank by overlap area with the source, then by the sum of absolute x and
y corrections. Equal scores preserve trial order. In a 200 by 100 crop,
a 20 by 10 source at (170, 40) and 2× zoom needs a 40 by 20 destination.
The right candidate clamps to x = 160 and covers the source. The left
candidate at (114, 35) fits without overlap or correction and wins.
Store the center offset so moving the lens preserves the sampled region.
Rectangular lenses use a 6-unit corner radius on both regions, capped at
half the shorter side. The signed distance to the rounded edge controls
picking, border coverage and shadow falloff. A diagonal connector ends
on the arc. Check `rounded_lens_keeps_corners_clear_and_connectors_on_the_arc`.
Check `cargo test --workspace drawing_places_a_separate_image`.

`spotlight.rs::rasterize` takes the strongest opacity across all regions.
At 25% and 75%, an outside channel of 200 becomes 50. A pixel inside
either cutout keeps its original value even where the two overlap.
The mask preserves alpha. Hovering and selecting do not add a dashed
frame around a spotlight. The resize handles and optional exported
outline remain independent. Check
`spotlight_keeps_handles_without_selected_or_hover_dashes`.
Check `cargo test --workspace regions_share_one_mask`.
