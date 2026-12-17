# Stitching a scrolling page

A 600-row viewport moves down by 120 rows. The new row 0 should match
old row 120, leaving 480 rows of overlap before trimming. If the document
ends in repeated stripes, several offsets may explain those same pixels.
Writing the lowest-cost guess could permanently duplicate a paragraph.

## Acquisition and the comparison base

`src/platform/scroll_capture/session.rs` consumes a FrameSource. The
Wayland source repeatedly captures one output-local rectangle. The
manual loop spends the remainder of a 28 ms budget sleeping after capture
and matching. A 40 ms iteration therefore adds no further scheduled wait.

`src/model/scroll_sheet.rs` compares against the last accepted position.
An unusable frame writes nothing and cannot become the next anchor.
If the user jumps a full page, scrolling back into overlap can recover.
Before the first motion, moving the frame can replace the seed. After
motion it ends the capture with a partial result. A size change also
invalidates the comparison geometry.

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
  section can terminate that column.
- `floating.rs` tracks stationary overlays. Replace occluded content
  only where another accepted view actually exposed it. Content hidden
  throughout the capture cannot be recovered.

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

Run `cargo test model::scroll_sheet` and `cargo test platform::scroll_capture`.
The scene tests cover stationary panes, sticky edges and recovery. See
`docs/long-capture.md` for remaining trade-offs and measurement recipes.
