# Stitching a scrolling page

A 600-row viewport moves down by 120 rows. The new row 0 should match
old row 120, leaving 480 rows of overlap before trimming. If the document
ends in repeated stripes, several offsets may explain those same pixels.
Writing the lowest-cost guess could permanently duplicate a paragraph.

The independent scroll preview uses NSH glass with a blur fallback on
macOS and the Windows host backdrop on a transparent preview window.
Only this HUD requests desktop transparency on Windows. The capture
canvas retains its frozen pixels.

## Acquisition and the comparison base

`crates/scroll_capture/src/session.rs` consumes a shared sampler. The
Wayland source repeatedly captures one output-local rectangle. The
manual loop spends the remainder of a 28 ms budget sleeping after capture
and matching. A 40 ms iteration therefore adds no further scheduled wait.

`crates/stitch/src/lib.rs` compares against the last accepted position.
An unusable frame writes nothing and cannot become the next anchor.
If the user jumps a full page, scrolling back into overlap can recover.
Before the first motion, moving the frame can replace the seed. After
motion it ends the capture with a partial result. A size change also
invalidates the comparison geometry.

```d2
# A verified step may change the viewport. Rejected frames preserve all pixels.
pair: Anchor + incoming frame
estimate: Rank and verify offsets
write: Evaluate motion\nand limits
hold: No movement
pair -> estimate
estimate -> write: Match
estimate -> hold: Still or reject
```

A refusal preserves both the comparison anchor and the canvas.
A still viewport can receive a late sidebar repaint. When the sidebar is
incomplete and the backdrop is not fixed, `place_still` can update just
that column and report a zero-row shift. A verified subpixel match that
rounds to zero can also sharpen the existing viewport if it brings the
sampling phase closer to an integer. Neither case extends the sheet.

## From an output-local rectangle to a seed

`crates/wayland/src/scroll.rs` resolves the connector and
requires its logical size. A negative origin, nonpositive extent or edge
outside that output fails before sampling. Quarter turns, including
reflected quarter turns, swap the axes and are rejected here even though
[one-shot capture](capture.md) can normalize them.

The UI prepares channels before opening the controls. The host defers the worker
until the editor requests overlay teardown, so opening the controls cannot
consume the grace period and leave a selection border in the seed.
The effects guard spans the session, including early returns. Allow the
remaining portion of a 400 ms overlay teardown interval or the active
effects settling delay, whichever is longer. The per-frame deadline is
two seconds. The connection, queue, reusable mapping and guard stay
on the worker. A permission error before a usable seed ends the session
with a single failure and no partial image.

In `session.rs::run`, use the first actual buffer width to scale the logical
length limit, with the scale clamped to 1 through 4. For a 700-unit rectangle
returning 875 pixels, a 20,000-unit limit becomes 25,000 pixels before
memory constraints. A seed rejected for excessive size never emits a
successful start. On success publish physical dimensions and the
unlocked axis, then pass the sheet to `session.rs::run_session`.

The production engine observes manual scrolling. The development
injector in `crates/vptr` drives tests. A new backend needs repeated
region capture and input pass-through. Check
`cargo test --workspace moving_or_resizing_a_locked_region` and
`cargo test --workspace height_cap_delivers_partial` for partial results.

### How to supply a native region source

Implement `ScrollBackend::open_region`. The opener runs on the
new worker so even a thread-affine native source can live there. It must
resolve the target and validate the starting rectangle against that
output. The returned `FrameSource` performs one request per call.
The worker holds the effects guard and snapshots the current selection.
It releases the selection lock before calling `capture_region(rect)`.
Validate each rectangle, including later resizes.

```d2
# A native source supplies a coherent sample. Only the shared worker builds a sheet or publishes a partial canvas.
native: Native region source
sample: Logical request and physical RGBA8
seed: Scale and seed
loop: Fold or reseed
fail: Failure without an image
partial: Failure with the last canvas
native -> sample: capture_region
sample -> seed: First frame
seed -> fail: Rejected
seed -> loop: Started and Axis
sample -> loop: Later frames
loop -> partial: Capture lost
```

Snapshot the output-local rectangle before the native request and release
the UI lock before waiting. Return it with displayed physical dimensions
and tightly packed RGBA8 in `RegionFrame::new`. This constructor checks
nonnegative local origins, positive extents and checked byte counts.
A 160 by 120 frame and a 320 by 60 frame have the same byte count.
Comparing the full geometry prevents one from being interpreted with the
other's row stride. A position-only change can reseed an unlocked sheet.

Suppose a buffer is 160 pixels wide and its request was 128 units wide.
The current UI rectangle might already have changed. Use 160 / 128,
so a horizontal limit of 128 logical units accommodates the 160-pixel
seed. Release the temporary buffer once the sheet owns its copy. A
disconnect on the next request delivers the original 160 by 120 image
in display orientation, even though the internal sheet was transposed.
Run `cargo test --workspace native_source_scales`, `cargo test --workspace region_frame_rejects`
and `cargo test --workspace startup_failure_never_announces`.

## Estimating displacement

1. `profile.rs` retains grayscale rows in the interior [w/8,7w/8).
   Eight bands supply cheap row means. MotionMask learns fixed columns.
   Two terminal lines can have almost equal means and different glyphs,
   so retain full rows for verification.
2. `matcher.rs::candidate_offsets` bounds travel by the motion ratio and
   minimum overlap. Search within 128 rows of the prediction. Enumerate
   small ranges through 96 in each direction. For larger ranges add a
   sweep every three rows anchored at zero and include both endpoints.
   Anchoring at the search limit would make a 300-row jump disappear
   from the grid when that limit changed from 480 to 640.
3. Rank offsets with band costs. Verify promising offsets with mean
   absolute pixel differences on sampled rows. Compare current row j
   with previous row j+d after excluding fixed margins. The runner-up
   lies outside the best peak's ±2-row neighborhood. Check both absolute
   cost and separation from that runner-up. Periodic material can pass
   the first check while failing the second.
4. `matcher/subpixel.rs` compares vertically blended phases and compensates
   for the smoothing that would otherwise lower costs artificially.
   Accumulate fractional motion before rounding placement. For example,
   four successive 2.25-row shifts amount to nine rows. Rounding every
   step in isolation would produce eight.
5. `matcher/foreground.rs` handles scrolling foreground sharing columns
   with fixed texture. Consensus needs at least three active bands and
   at least half the active bands rounded up. A lone moving scrollbar
   cannot authorize a page shift. Full-row candidate checks are capped
   at twelve in this path.

### Work through one integer candidate

Take the smaller viewport height H and a signed step d. In
`matcher.rs::overlap_window`, t and b are the top and bottom trims.
The range of current rows is half-open. Advance the first row to the
next multiple of the profile's sampling step, keeping it if already aligned.

```math
j_{\min}=\max(-d,0,t)
```

```math
j_{\rm end}=\max(0,H-b-\max(d,0))
```

For H = 600, t = 20 and b = 10, a +120 step gives [20,470).
A −120 step gives [120,590). In both cases compare row j with anchor
row j+d. These intervals precede sampling and evidence filtering.

For a sampled row, let B contain the columns in active bands. If the
mask excludes every band, use the full interior row. C and P denote
current and previous grayscale samples. The row cost is the mean
absolute difference.

```math
e_j(d)=\frac{1}{|B|}\sum_{x\in B}|C_{j,x}-P_{j+d,x}|
```

Use the smaller of the two row evidence weights. Skip nonpositive
weights. Fewer than 16 usable rows leave too little evidence.
`trimmed_weighted_mean` removes the most expensive floor(n/7) rows
by cost. With 21 rows, keep the cheapest 18 in K. Normalize by their
remaining weight, so a weakly textured line gets less influence.

```math
E(d)=\frac{\sum_{j\in K}w_j e_j(d)}{\sum_{j\in K}w_j}
```

This is the integer verification path. Fractional refinement and the
foreground fallback can still change which candidate wins.

### Reversing direction

A 600-row seed followed by a +120 step covers document rows [0,720).
Returning by 80 puts the viewport at [40,640), entirely inside the
existing sheet. Retain all 720 rows. A further −100 reaches [−60,540),
so prepend 60 rows and shift the canvas origin. The sheet now holds 780
rows. This example assumes fully observed content without fixed bands.
The viewport moves in both directions while the sheet extent only grows.

## Which pixels can be written?

- `alignment.rs` bounds lateral correction to 16 pixels and requires
  coherent translation and observed empty margins. A reflow should not
  overwrite the canvas as if the entire page moved sideways.
- `sticky.rs` looks for persistent edge rows that stay still while
  disagreeing with document motion. A late sticky title should appear
  at its original document location only. A bottom band follows the end.
- `sidebar.rs` can carry a separated right column at a different scroll
  position. An observed gutter supplies padding. A later full-width
  section can terminate that column. A narrow column of digits may lack
  enough features for independent alignment. After rejection, try the body
  step only within the configured motion and overlap limits, without
  horizontal or subpixel drift. Require byte-identical overlap and a
  textured row unique in both views among the first eight textured overlap
  rows. Blank or repeated patterns cannot supply that evidence.
- `floating.rs` tracks stationary overlays. Replace occluded content
  only where another accepted view actually exposed it. Content hidden
  throughout the capture cannot be recovered.

## Window placement and keyboard ownership

The NSH host tries a side strip, then a strip above or below the
selection, with an eight logical pixel gap. The preview channel replaces
old slices. A full-screen sample has no preview. GTK needs a painted
transparent child to commit a buffer and obtain keyboard focus even here.
Only the invisible keyboard fallback has an empty input region. The visible preview accepts clicks outside the sampled rectangle. Windows uses a transparent
keyboard popup and a separate topmost NSH preview when space permits.

Scrolling over the image sends 18 rows per wheel line (40 points).
The preview slider sends normalized positions through `peek_ratio`.
Its range is the sheet length minus the displayed rows. A window showing
the entire sheet has no slider. Follow clears the manual position.

Space pauses or resumes. Enter and Ctrl+C copy, Ctrl+S saves, Ctrl+P pins,
and Escape cancels. On partial failure the host copies the partial image
and reports the reason. The preview carries the latest image, phase, pause state and axis lock
together. Its NSH toolbar uses the same pause, cancel and finish commands
as the keyboard. The axis can change until the first accepted frame.
The sample rectangle stays fixed. Test placement with `preview_never_overlaps_the_sample`.

## Limits and preview

Horizontal capture transposes the problem into row motion. Budget eight
bytes per sheet pixel for that sheet and its final transpose. Vertical
growth budgets four bytes per body pixel and nine per detected sidebar
pixel. The 512 MiB ceiling covers growing sheet buffers. Process memory
also includes viewports, temporary work and encoders.

`preview.rs` box-filters a slice for the deck. A 1270-unit page fitted
to 254 units moves through the strip at one fifth of document speed.
The preview geometry publishes sample width and visible row count
together. Backpressure can skip preview images while control and terminal
events still need delivery. Accepted folds and resume reset the ten-minute
idle clock. Resume still requires overlap.

Run `cargo test -p stitch` and `cargo test -p scroll_capture`.
The scene tests cover stationary panes, sticky edges and recovery. See
`docs/long-capture.md` for remaining trade-offs and measurement recipes.
