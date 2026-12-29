# What happens when a preview finishes late?

This chapter describes the model's optional worker API. The NSH host
uses [native preview layers](marks.md#native-preview-layers) and computes
its sampled background synchronously.

Start a 560 by 560 blur on a 1× display. While the first preview renders,
move the pointer eight times, release at 540 by 540 and immediately copy.
Three images may matter at that instant. The screen may still show an
earlier acceptable preview. A worker owns a snapshot of the larger blur.
The copy must represent the final 540 by 540 blur inside the selection.

The worker, display and export decisions are separate. Follow
`ScreenshotSession::request_filtered_preview` in
`crates/model/src/session/raster_preview.rs` and `crop_job` in
`crates/model/src/session/export.rs`. The dimensions above come from
`background_preview_coalesces_updates_and_rejects_cancelled_geometry`
in `crates/model/src/session.rs`.

## Deciding where to render

The [drag layers](replay.md) get the first opportunity during a body move.
For the filtered path, turning off raster preview clears the filtered
cache and temporary display. Active text editing or selected text or
magnifiers use the synchronous path even if a worker already exists.

When the worker is idle, check for a current cache first. Otherwise use
the following estimates to decide whether a worker is worthwhile.

| Evidence of expensive work | Test |
| --- | --- |
| Visible spotlight | Any size |
| Committed path | More than 1,024 points |
| Committed or raster-draft blur, mosaic or magnifier | Estimated ink area of at least 262,144 physical pixels |

Estimate area from logical ink width and height times the square of the
largest screen ratio, with a minimum ratio of one. This is a scheduling
estimate. The [export grid](export.md) uses participating displays only.
At 1× a 512 by 512 filter meets the cutoff exactly.

A cheap update stays synchronous. A live freehand stroke over a matching
committed base, a promotable appended stroke, or active shape editing
can also stay synchronous even if the scene is expensive. Editing here
includes body movement, a handle and a keyboard nudge of marks.

## One worker, many pointer samples

```d2
# A worker renders a snapshot. New samples update the model. Completion checks freshness and requests the latest state if needed.
model: Current session
job: Render snapshot
samples: Later pointer samples
check: Compare with live state
done: Current image
retry: Request latest state
model -> job
model -> samples
job -> check
samples -> check
check -> done: Current
check -> retry: Behind
```

1. Move the filtered cache out of the session. Keep a lightweight
   `DisplayPreview` with the image, selection and enough history to
   check whether that image is still safe to show. A matching selection
   lets the worker reuse the old cache. Otherwise it crops frozen frames.
2. Snapshot the annotations, selection and geometry revision. Set
   `preview_busy` before spawning. New ordinary requests while busy
   do not enqueue a job per pointer sample. The model continues to change.
3. On completion clear the busy flag. Check the live cache first. A
   synchronous edit may already have produced a current image. Preserve
   that result.
4. If still behind, accept the worker cache as a possible starting point
   only when the geometry revision and selection still match. If the
   worker returned no cache in this branch, clear the temporary display
   and return. Otherwise recheck freshness after installation.
5. A current result retires the temporary image. If the result is still
   behind, request a preview of the latest state. Notify the views so
   each display can project the shared result to local coordinates.

A late result can therefore supply reusable work even when its annotations
are out of date. The freshness comparison checks the actual committed
shapes, raster draft, draft generation and selection. Comparing shape
counts alone would miss a resized blur with the same number of marks.

## Three different reuse decisions

| Consumer | What can be reused? |
| --- | --- |
| Temporary display | An image with the same selection and a compatible edit or release |
| Current filtered preview | A cache matching selection, committed shapes, raster draft and generation |
| Marked export | Matching committed pixels with a selected crop, matching generation and no draft in either cache or model |

For a temporary display, unchanged history is safe with a compatible
draft. The model also permits changes confined to selected indices when
shape kinds and list length agree. A displayed draft needs the same
generation and kind. A just-finished gesture can bridge release if one
matching shape extends the previous history. A magnifier can finish
without having had a raster draft in that display.

A new gesture of the same kind can look deceptively similar. Generation
distinguishes it from the previous draft. A display resize is a different
problem. `ScreenshotSession::set_size` increments the geometry revision
when a known output actually changes to a valid size and clears the
filtered, display and drag caches. Even the same logical crop may now refer to
different physical pixels. In `changing_output_scale_rebuilds_active_drag_planes`
a 400-unit selection changes from 800 to 400 physical pixels mid-drag. Both the
base image and sprite must be rebuilt. A worker for the old revision may
finish but its result cannot populate the new cache.

## Copy during a drag or immediately after release

`crop_job` captures the selection or fallback screen bounds at request
time. For marked output, `cached_crop` can share the validated RGBA pixels
and take ownership if the Arc is unique. Otherwise the job takes an
annotation snapshot and rasterizes it over a fresh crop. An unmarked
request skips both the marked cache and annotation rasterization.

Return to the initial example. The 560-wide draft cannot satisfy the
committed 540-wide export. Even if an older image remains on screen,
the copy job uses the model as it stood when requested. The test runs
both marked and unmarked crop jobs while the worker is busy. The two
buffers must differ, but the last 20 columns and bottom 20 rows must
remain untouched. After draining the worker, the test compares the
immediate export with the final crop and the BGRA display image after
channel conversion. It then exercises cancellation and a display-size
change.

- `cargo test --workspace background_preview_coalesces_updates_and_rejects_cancelled_geometry`
- `cargo test --workspace background_preview_preserves_release_and_never_reuses_a_cancelled_gesture`
- `cargo test --workspace background_crop_keeps_the_requested_geometry_across_later_edits`
- `cargo test --workspace multi_selection_edit_keeps_display_preview_while_worker_drains`
