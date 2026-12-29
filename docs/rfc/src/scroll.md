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
The `scroll: frame #` log reports elapsed time through the fold for changed
frames. It excludes subsequent preview work and sleep. Measure the interval
between polls separately when diagnosing a missed overlap.

`crates/stitch/src/lib.rs` compares against the last accepted position.
`composition.rs` applies a verified placement. The viewport transition
carries the new position, the growth direction and the row count together
through the height check and the canvas update.
An unusable frame writes nothing and cannot become the next anchor.
If the user jumps a full page, scrolling back into overlap can recover.
Before the first motion, moving the frame can replace the seed. After
vertical growth the grip can still expose rows on release. An unexpected
move outside that gesture or a size change ends normal sampling with a
partial result.

```d2
# A verified step may change the viewport. Rejected frames preserve all pixels.
pair: Anchor + incoming frame
estimate: Rank and verify offsets
exact: Verify entire overlap\nand rule out other shifts
write: Evaluate motion\nand limits
hold: No movement
pair -> estimate
estimate -> write: Match
estimate -> exact: Exact integer with weak margin
exact -> write: Unique
exact -> hold: Ambiguous
estimate -> hold: Still or reject
```

A refusal preserves both the comparison anchor and the canvas.
A still viewport can receive a late sidebar repaint. When the sidebar is
incomplete and the backdrop is not fixed, `place_still` can update just
that column and report a zero-row shift. A verified subpixel match that
rounds to zero can also sharpen the existing viewport if it brings the
sampling phase closer to an integer. Neither case extends the sheet.

An identical poll after a refusal confirms the page settled on the
unplaced frame. Show the existing warning until alignment returns.
Further copies keep that warning without counting toward a stall.
See `a_frozen_rejection_keeps_its_warning_until_overlap_returns`.

## From an output-local rectangle to a seed

`crates/wayland/src/scroll.rs` resolves the connector and
requires its logical size. A negative origin, nonpositive extent or edge
outside that output fails before sampling. Quarter turns, including
reflected quarter turns, swap the axes and are rejected here even though
[one-shot capture](capture.md) can normalize them.

The editor checks the original [selection](selection.md) for single-output
containment before rounding its four logical edges. Measuring an intersection
and comparing its width to the original can spuriously reject a zoomed crop.
Both live exits require at least 16 logical pixels on each axis.

The UI prepares channels before opening the controls. The host defers the worker
until the editor requests overlay teardown, so opening the controls cannot
consume the grace period and leave a selection border in the seed.
The sampler owns the effects guard. Drop it before sending a finished,
cancelled or failed event because the UI can exit the process immediately.
A one-frame test checks that ordering for all three outcomes. Allow the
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
seed -> loop: Started with size and axis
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
   the first check while failing the second. A zero-cost integer with
   a small positive margin has one additional check below.
4. `matcher/subpixel.rs` compares vertically blended phases and compensates
   for the smoothing that would otherwise lower costs artificially.
   Both scorers share the phase grid, normalization and tie-breaking
   (prefer smaller absolute motion, then the first equal candidate).
   The foreground scorer also excludes zero offsets and candidates that
   round to zero so stationary backdrop pixels cannot win the search.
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

### Resolving a weak margin on repeated cards

In a 400-row view, +112 can match all 288 overlapping rows while −276
aligns the same template two cards away. The latter matched closely
enough to score 1.06 against the usual 1.5 margin. The next poll can be
identical to the rejected frame, leaving no further motion to resolve it.

`unique_exact_step` requires an integer winner with zero cost, a positive
runner-up cost and no fractional carry. It checks every overlapping RGBA
byte against the accepted viewport, including the margins. Fixed backdrops,
foreground matches, split views, lateral probes and synchronized column
hints keep their own rules. For every other integer in the search window,
including zero and both directions, check up to 64 rows of the untrimmed
overlap. Require at least eight rows with four or more interior pixels
differing by more than three luma levels. If any alternative lacks that
evidence, keep the refusal. No prediction or scroll direction breaks a tie.

Check `repeated_cards_keep_the_last_step_in_both_directions`,
`repeated_cards_require_exact_edges_and_recover_from_the_accepted_view`
and `blinking_label_cannot_break_a_periodic_tie`.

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
  overwrite the canvas as if the entire page moved sideways. A cheap
  row check can skip recovery altogether, leaving the original refusal.
  Once recovery starts, compare all viable offsets, up to 32 alternatives.
  Dropping one plausible runner-up could make an ambiguous shift look safe.
- `sticky.rs` looks for persistent edge rows that stay still while
  disagreeing with document motion. A late sticky title should appear
  at its original document location only. A bottom band follows the end.
  A collapsing toolbar keeps its tallest extent, so the sheet can omit
  rows exposed only after the toolbar shrinks.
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

The host places a click-through frame on the sampled output. Each
stroke sits outside the sample and stops at the monitor edge. Only the
grip accepts input. GTK uses a transparent layer with an input region,
Win32 uses separate layered strips and AppKit uses a transparent drawing
window plus a grip window. The NSH preview accepts clicks and wheel
events independently. GTK and Win32 retain a transparent keyboard target
when there is no room for controls. If Windows denies foreground activation,
the preview still provides clickable finish and cancel controls. Without a
preview, the host requires foreground focus before starting the worker so
the user always has a way to exit.

The model tries a full side panel (right then left), then a compact
one down to 160 logical pixels, with a 12-pixel gap. Side panels follow
the top of the sample within the output. Wide selections use a centered
strip below or above with space for the grip. If neither fits, use
another output when available. A full single-output sample leaves no
external pixels for strokes or a panel. Keyboard actions still work.

The grip requests a sampling hold. The worker rejects requests while
paused or after horizontal growth. Once acknowledged, vertical movement
updates the frame and side panel together. A horizontal strip constrains
travel to avoid overlap. Release publishes the new region and drops the
hold. Allow 100 ms for the compositor to retire the old frame before
sampling, including when a save is queued. Before growth, replace the
seed. After vertical growth, keep the axis locked and match the released
viewport as a normal scroll step. Only a held drag can authorize this
change in vertical origin. A failed match leaves the canvas intact so
the user can drag back into range. Unexpected geometry changes still
deliver the last valid canvas. Escape releases any hold.
Test both ends with `vertical_drag_after_growth_keeps_old_rows_and_adds_only_new_rows`.

The preview uses the available image area after reserving the action
row, headers and rail. The image starts at the top. Bitmap and viewport
events both carry camera changes, so even a replaced intermediate event
leaves the rail and highlighted viewport aligned with the latest image.
A status-only change reuses the same pixel buffer. NSH clears an image
when its source changes, before the replacement finishes loading. Keep
the visible image mounted while a second slot loads the next frame.
Coalesce pending frames and swap only on success. Both slots use the
same well clip even when the fitted bitmap grows. See
`growing_scroll_image_keeps_the_visible_frame_until_loaded`.

The shell in `canvas/live.rs` enters in place. The header, image and
toolbar have independent lifetimes. `canvas/scroll.rs` measures the
header before publishing the well. At 264 × 400 the camera gets 236 × 308
plus a separate 14-point rail. A narrow panel reserves two status lines
when it has a header and room for status. Both the worker and renderer
call `preview_size`. When the strip leaves less than 18 points of
height for the well, publish a zero box to suppress resampling and
center the commands. The seven command positions stay fixed through axis
lock and manual inspection. Disable unavailable actions in place. Inline
hints never open a native window over a region being captured. Show the
rail only while scrolling is possible and keep dragging synchronous.

Check the layout with
`controls_fit_the_same_well_on_both_sides_of_each_breakpoint` and the
image lifetime with
`camera_updates_do_not_replace_the_image_or_repeat_identical_positions`.
Compare the stitched rows with the source while hovering, pausing,
scrubbing and returning to follow mode in a private compositor.

Scrolling over the image sends 18 logical preview points per wheel
line (40 points). Map them to sheet rows using the logical cross-axis
size, or the along-axis fit if the whole live viewport requires more
rows. Texture resolution is independent of both. The thumb spans the
sheet length minus the displayed rows. A window showing the entire
sheet has no slider. Follow clears the manual position.

Space requests pause or resume. The worker sends `ScrollEvent::Paused`
between samples. Keep the old badge and grip until this acknowledgement
and ignore duplicate toggles and grip presses in the meantime. On a closed
command channel, drain the terminal event without showing a fictitious pause.
Check `scroll_pause_waits_for_worker_before_changing_status_and_grip` and
`disconnected_scroll_worker_cannot_change_the_pause_badge_or_axis`.
Seed the preview with the configured direction. `Started` carries that
direction with the seed dimensions. A switch queued during startup stays
pending until `Axis` reports the outcome or locks the sheet. Check
`initial_scroll_axis_does_not_acknowledge_an_early_switch`.

Enter and Ctrl+C copy, Ctrl+S saves, Ctrl+P pins and Escape cancels.
On macOS the corresponding chords are ⌘C, ⌘S and ⌥P. Preview buttons
send action names directly so they require no keyboard modifiers.
On partial failure the host tries to copy the partial image
and reports the reason. The preview carries the latest image, phase, pause state and axis lock
together. Its NSH toolbar uses the same pause, cancel and finish commands
as the keyboard. The axis can change until the first accepted frame.
Test placement with `scroll_deck_tracks_edges_and_stays_clear_during_drag`,
release ordering with `save_queued_during_frame_drag_uses_the_released_region`
and column recovery with `document_step_requires_exact_and_distinctive_column_overlap`.

### Recovering a failed copy

The controller in `crates/shotori-nsh/src/scroll.rs` owns the full image
after the sampler exits. Hold the first requested action through the final
repaint. On Copy, a separate worker encodes the immutable pixels and waits
for the clipboard. The host continues to pump input but ignores repeated
finish requests until the reply. Only acceptance authorizes screenshot
history, `save_on_copy` and closing the panel.

```d2
# The camera can keep moving after the sampler has ended.
live: Live sampling
image: Final or partial sheet
copy: Clipboard offer
retry: Frozen preview
saved: Save or pin
end: Close
live -> image: Finish or interruption
image -> copy: Copy
image -> saved: Save or pin
copy -> end: Accepted
copy -> retry: Rejected or worker lost
retry -> copy: Retry
retry -> saved: Original pixels
saved -> retry: Picker or pin setup failed
saved -> end: Saved, canceled or pin accepted
retry -> end: Discard
```

A successful clipboard offer can exceed the [history limits](exits.md#copy-and-paste).
For example, a 200 by 90,000 pixel strip fits the byte budget but exceeds
the 80,000 pixel edge limit. Report the skipped history entry with
the copy confirmation. A cache failure never triggers copy recovery.

A failed copy with a working preview writes no recovery image. The same panel offers Copy,
Save, Pin and Cancel even with notifications disabled. If no panel
could fit beside the sample, open a centered panel after sampling ends.
The worker in `crates/scroll_capture/src/session/frozen.rs` shares the
output buffer and reuses the live camera, wheel, Follow and seek protocol.
It never reopens a native source. A last accepted repaint updates the
viewport before delivery. For horizontal output, sample a range of columns
using the original stride. Transposing the entire finished document again
would double peak memory. Closing the camera wakes both queues and joins
the worker before Pin can take sole ownership.

Save and Pin close the native preview first. For Pin, `pin_sheet` uses
the final sampling rectangle to place the sheet and probes the outputs
again. It releases the controller borrow before entering the
[pin host](pins.md#ownership-and-recovery). If setup fails before
acceptance, put the same allocation and interruption reason back into
the controller. Reopen the frozen preview with a localized error, just
as for a failed picker. A user can retry, change the destination or
discard the image. Never initiate another pin automatically.

If the monitor disappears and even the retry window cannot open,
`preview_error` tries to keep the full sheet in the same
[private PNG cache](exits.md#file-and-notification-lifetimes) as a
stranded one-shot save. Report its path or both errors. This last
resort applies only while a sheet awaits retry, never on cancellation.

Check `rejected_sheet_copy_keeps_the_same_pixels_for_save_pin_or_cancel`,
`compact_copy_failure_uses_the_short_label_and_keeps_save_enabled`,
`sheet_copy_requires_positive_acknowledgement_even_after_the_sampler_exits`,
`keyboard_only_copy_failure_requests_a_visible_preview`,
`rejected_pin_restores_the_frozen_sheet_for_retry_save_or_discard`,
`keyboard_only_pin_failure_requests_a_visible_preview`,
`lost_retry_display_preserves_the_sheet_unless_discarded`,
`frozen_navigation_matches_live_slices_and_follows_the_last_viewport`,
`closing_a_backlogged_preview_releases_the_only_full_image` and
`final_repaint_updates_the_follow_target_without_resampling_a_bitmap`.

### Finishing during a repaint

Copy, Save and Pin can reach the worker before the compositor presents
the final scroll. On an active, uncapped sheet, `settle_before_finish`
samples at the regular cadence until three consecutive duplicates or
six attempts. A 168 ms budget limits new attempts. A native call already
in flight retains its own deadline. Only the same geometry can contribute,
using the same matcher and sheet limits as ordinary polls. A failed read,
changed region or cap ends this check with the last accepted sheet and
the requested exit intact. Pause, cancel and command-channel teardown
skip the extra reads.

Check `finish_folds_late_repaints_once_and_stops_when_settled`,
`finish_limits_continuous_motion_and_ignores_rejected_pixels`,
`finish_preserves_the_sheet_on_a_lost_or_moved_source` and
`paused_finish_and_cancel_never_sample`.

For Save, release the native overlays and call `save_sheet` with the
original physical dimensions. Keep the controller alive until the save
returns. A broken picker returns to the frozen preview. Cancellation
ends the attempt. Automatic saving uses the configured directory.
A fixed test destination takes precedence. Otherwise open the picker.
Check `automatic_saves_ignore_picker_history_and_honor_fixed_paths` and
[encoder limits](export.md#choosing-an-image-format).

## Limits and preview

Horizontal capture transposes each viewport in 32 × 32 tiles to reuse the
row matcher. It skips right-column detection and lateral correction, which
assume a vertical page. Budget eight bytes per sheet pixel for the canvas
and its final transpose back to display orientation. Vertical
growth budgets four bytes per body pixel and nine per detected sidebar
pixel. The 512 MiB ceiling covers growing sheet buffers. Process memory
also includes viewports, temporary work and encoders.

At the length cap the panel shows `Phase::MaxLength`. Without a panel,
the worker delivers a partial result with a notice.

`preview.rs` box-filters the visible slice. A 1180-point page fitted
to 236 points moves through the strip at one fifth of document speed.
The panel publishes logical well dimensions and physical sample width
together. Preview bitmaps throttle themselves by queue depth so phase
changes and terminal events can use the same unbounded event channel.
`Preview::report` records a phase only after delivery succeeds. Accepted
folds and resume reset the ten-minute idle clock. Resume still requires
overlap.

`crates/shotori-nsh/src/canvas/scroll.rs` mounts the image, camera, drag
and release signals once per progress window. The dimension row, status
line, sampled image, rail and command row read those signals. Changing
the system palette updates the activity indicator without dropping the
current texture or a pending release.

### Dragging the preview rail

After 84 ms without an accepted movement, or while paused, the worker
can prepare one full-length overview for a scrollable sheet. An accepted
movement invalidates it even when the sheet length stays constant.
Recheck the content revision for in-place repairs. Skip work when the
event queue is busy. Budget 4 MiB of RGBA per overview and at most 4096
pixels along the growth axis. Small inputs use the regular area filter.
Large inputs sample four points per output pixel to bound the work.
Transpose horizontal previews back to display orientation. This temporary
image never enters the stitcher or export.

The NSH responder preserves the grab offset and moves the thumb and
clipped overview from a single ratio. No worker round trip is needed
for motion once the overview is ready. If it is missing or fails to
load, keep the visible slice and request interim positions at most every
50 ms. Release always requests an exact slice and assigns a serial.
Keep the local position until the returning slice acknowledges at least
that serial and the mounted texture has finished loading. A new press
takes ownership immediately. Clip the viewport to the intersection with
the window so a partial outline stays at the edge on release.

`PreviewRequest` retains the last absolute target and subsequent wheel
motion while a command awaits processing. The UI queues a new preview
only when the command queue is empty. Follow supersedes an earlier
position while preserving its acknowledgement. Pause, resume, axis, frame
hold and terminal commands use the same FIFO without evicting earlier
commands. Check `scrub_burst_cannot_displace_pause_axis_or_finish`,
`scrub_preserves_the_grab_point_and_reverses_without_easing`,
`scrub_waits_for_the_latest_release_and_its_texture`,
`overview_is_lazy_and_reused_until_the_live_sheet_moves`,
`scrub_overview_keeps_small_sheets_sharp_and_bounds_long_textures_on_both_axes`,
`scrub_clips_a_full_window_viewport_on_either_axis`,
`viewport_outline_remains_clipped_when_a_drag_settles` and
`preview_release_preserves_later_input_even_if_the_queue_was_full`.

## Checking stitching changes

Run `cargo test -p stitch` for placement and pixel comparisons and
`cargo test -p scroll_capture` for the sampling loop, pause and delivery.
In `crates/stitch/src/tests.rs`, `scroll_and_check_prefix` compares the
result of a downward walk byte for byte with the corresponding prefix
of the source page. A refused step leaves the sheet unchanged. The next
accepted step must still align with the last accepted viewport.

| Scenario | Regression test |
| --- | --- |
| Every step of a smooth flick fits | `a_smooth_flick_of_a_real_page_folds_every_frame` |
| Blank bands leave little evidence | `a_sparse_page_stays_exact_whatever_the_matcher_refuses` |
| A 640-row step exceeds the overlap budget of a 700-row viewport | `a_fast_flick_beyond_the_window_refuses_instead_of_shifting` |
| Scrolling back into range recovers the skipped rows | `a_stalled_session_resumes_exactly_after_one_nudge_back` |

Earlier failures explain the strict comparison. Re-anchoring on a refused
frame corrupted 475 of 1,864 rows in one probe. A fast flick corrupted
41% of a canvas. On sparse text a 272-row scroll once matched at −474.

### Measuring matcher cost

Run `cargo run --release -- --bench stitch` without a compositor.
`crates/shotori/src/bench/stitch.rs` prepares 1200 × 700 noise frames
outside the timed loop. The 198-row step falls on the three-row search
grid because adjacent noise rows have no useful correlation. Compare
short and tall sheet revisits, horizontal matching, preview sampling
and rejection with and without blank side margins. These walks revisit
known positions. Growing at the top also shifts the existing canvas.

An earlier 1200 × 700 run measured 2.8 ms per frame before evidence
weighting and 4.4 ms after it in release mode, versus 94–124 ms in debug.
Use those numbers as historical context. Measure the current build on
the same inputs before drawing performance conclusions.

On a private desktop, measure the costs the benchmark omits, including
capture latency and preview uploads under load. Compare horizontal and
vertical sessions to investigate the extra transpose work. Try pages
with lazy-loaded images, animation and video alongside the static fixtures.
For the rail and grip checks in `docs/headless-e2e.md`, compare the full
export against a known page with a sparse numeric column, including the
rows exposed after moving the frame.
