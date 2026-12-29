# Composing the final pixels

Custom actions select raw or annotated pixels before leaving the editor.
When the action keeps the overlay open, the worker returns a pin result
through the editor channel. Only a pin result dismisses the overlay.
Other actions run after native capture surfaces close. The original logical
bounds carry through to pin placement.

On Linux, [Add to collage](collage.md) materializes the marked pixels
before the editor releases the frozen desktop. The final arrangement
has its own physical extent and uses a fresh placement for pinning.

`crates/model/src/session/export.rs` owns the native layer and export entry
points. Neither starts the optional [software worker](preview.md).
`moving_under_mosaic_rejoins_sampled_stack_on_contact` compares native
backdrop pixels to the marked crop during successive drag samples, then
runs the frozen copy job after cancelling the drag.

The [example drag](selection.md) covers 20 logical units on each side.
Let the left display be 1× and the right 2×. The output should preserve
the right-hand detail whichever overlay receives the copy action.

```d2
# Two equal logical halves arrive on different pixel grids. Only the lower-density half needs resizing.
rhs: Right · 2×\n40 × 40 px
lhs: Left · 1×\n20 × 20 px
b: Direct copy\n40 × 40 px
a: Triangle resize\n40 × 40 px
image: Composite · 80 × 40 px
rhs -> b
lhs -> a
b -> image: x = 40
a -> image: x = 0
```

| Stage | Left | Right |
| --- | --- | --- |
| Local logical crop | (80,20), 20 × 20 | (0,40), 20 × 20 |
| Native pixels | 20 × 20 | 40 × 40 |
| Destination columns | [0,40) | [40,80) |
| Sampling | triangle resize | direct placement |

`crates/model/src/session/crop.rs` intersects the selection with the screens.
Round each intersection's edges in that output's pixel grid. At 1× the
first 0.35 logical pixels of a second screen contain no native column.
Exclude this empty tile before choosing the union and highest pixel ratio.
A single remaining tile can crop directly. A malformed RGBA buffer for
a participating tile still fails the export.

The ratio comes from captured width divided by actual logical width.
For the example above, allocate an 80 by 40 zero-filled RGBA image with
checked byte counts. Anchor the grid at the highest-density participating
output, breaking ties by desktop position. Round both canvas and tile
edges on this grid before subtracting offsets. For adjacent 1× screens
at x = 0 and x = 100, [82.49, 100.51) covers 18 columns on the first
and one on the second. Check
`both_fractional_edges_keep_the_last_column_across_a_seam`.
Gaps remain transparent. The dimension chip measures the same grid without
copying pixels. Check `subpixel_seam_keeps_real_pixels_and_skips_empty_tiles`,
`vertical_seam_ignores_a_subpixel_strip_above_the_crop` and
`malformed_participating_capture_is_not_an_empty_seam`.

For pin edits, clear pixels are drawable. The regular compositor still
protects gaps in desktop captures. The pin compositor recovers source-over
ink on empty pixels using black and white mattes in horizontal bands.
Effects that sample a backdrop use only image pixels, never the desktop.
Check `pin_ink_can_cross_transparent_pixels_while_desktop_gaps_stay_empty`
against both paths.

The [history store](exits.md#history-transactions) shares the decoder's
512 MiB pixel budget and 80,000-pixel side limit. For an already encoded
clipboard PNG, `image_codec::check_history_png` checks the dimensions and
reads chunks through IEND with checksums enabled. This avoids allocating
a second full raster on the copy path. Check
`invalid_input_and_unknown_formats_cannot_evict_valid_entries`.

## Choosing an image format

Nine 320 × 1920 crops stacked with eight 8-pixel gaps give 320 × 17,344.
The collection fits, but lossless WebP cannot represent that height.
`ExportFormat::for_dimensions` checks both physical axes. WebP allows
16,384 and JPEG allows 65,535 pixels per side, inclusive. Above either
format's limit use PNG for generated filenames, automatic output and the
preferred picker filter. Omit incompatible formats from the filter list.
Preserve the full image and the saved preference.
When a caller names a WebP or JPEG explicitly, reject an unsupported size
before opening the destination. Never write PNG bytes under that extension.

Check `export_format_keeps_inclusive_encoder_limits_on_both_axes`,
`long_sheet_filters_only_offer_encodable_formats`,
`oversized_exports_preserve_pixels_and_avoid_png_collisions` and
`oversized_explicit_exports_leave_existing_files_untouched`.

## Publishing a complete image

Encode before touching the destination. The shared writer in
`crates/fs/src/lib.rs` writes a temporary sibling and syncs it before
publication. A short write, failed sync or failed rename drops the
temporary file and leaves the old image intact. A directory that cannot
create siblings or publish them atomically returns a save error.

An explicit file path accepts a writable regular file or a new name.
Reject symbolic links, read-only files and special files. Verify write
access without truncating the target. On Unix preserve ownership, group
and ordinary permission bits or fail the save. New files use the process
umask. If a new destination appears during staging, refuse the collision.
An explicit overwrite replaces the selected directory entry only.
Other hard links still reference the old file. Images and [recording
exports](record.md) share the destination check in
`platform::system::replacement_metadata`.

When the picker returns a name without an extension, the completed path
has no overwrite confirmation. Publish that exact path with
`save_new_image`. If occupied, report a collision to the caller so the
user can choose a different name or explicitly confirm an overwrite.

Automatic saves and `shotori full --path DIR` share the filename template
and encoder selection. Publish without replacing existing names. Reuse
the same staged bytes when trying suffixes `_1` through `_9999`. Report
the path actually published to [notifications](exits.md#file-and-notification-lifetimes).

Check `interrupted_image_write_keeps_the_previous_image_and_leaves_no_partial_file`,
`explicit_save_preserves_a_file_created_during_staging`,
`appended_image_extension_never_overwrites_or_renames`,
`image_replacement_preserves_modes_and_rejects_links_and_special_files`
and `concurrent_directory_exports_keep_every_image`.

## Why a one-pixel seam appears

`PixelCrop` in `crates/model/src/export.rs` clamps each rounded edge.
Live capture and the history editor use the same pixel bounds for copying.
At scale 1.25, logical x=2 with width 2 maps to [3,5).
Rounding the scaled width separately would give 3 pixels and end at 6.
For the composite, round both edges relative to the shared extent so
neighboring tiles use the same seam. Skip destination spans that round to
zero and avoid a resize copy when the grids agree.

Let x be a desktop edge, L the left edge of the participating extent,
and s the largest participating ratio. Project the left and right edges
through the same function. Width is their difference.

```math
X(x)=\operatorname{round}\bigl((x-L)s\bigr)
```

```math
w_i=X(r_i)-X(l_i)
```

For adjacent panels the right edge of one is the left edge of the next.
Both round to the same column even at fractional scale. This also explains
why cropping each display at its own ratio and simply concatenating the
results would give 60 columns in the example instead of 80.

## Which image goes out?

[Preview and export](preview.md) use different cache checks. A crop job snapshots the requested geometry before background work. A
later pointer movement must not change an earlier request. Rasterize
[marks](marks.md) in the output grid using its logical origin. Keep the
original crop available to recognition. A pin also needs its global bounds.
A scroll region must fit entirely on one output because the sampler needs
a single output-local logical rectangle.

Run `cargo test --workspace rectangle_crosses_mixed_dpi_outputs_and_is_encoded_but_not_used_for_ocr`.
The test decodes the PNG and checks both the marked seam and untouched
source. This catches a correct preview paired with a broken export.
