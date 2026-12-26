# Composing the final pixels

Custom actions select raw or annotated pixels before leaving the editor.
When the action keeps the overlay open, the worker returns a pin result
through the editor channel. Only a pin result dismisses the overlay.
Other actions run after native capture surfaces close. The original logical
bounds carry through to pin placement.

On Linux, [Add to collage](collage.md) materializes the marked pixels
before the editor releases the frozen desktop. The final arrangement
has its own physical extent and uses a fresh placement for pinning.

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

`crates/model/src/session/export.rs` intersects the selection with the screens.
Take the union of participating intersections and the maximum participating
pixel ratio. The ratio comes from captured width divided by actual logical
width. A higher density screen outside the crop has no vote. Allocate an
80 by 40 zero-filled RGBA image with checked byte counts. Gaps remain
transparent. The single-screen path can crop directly.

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

## Why a one-pixel seam appears

`crates/model/src/export.rs::crop` checks the buffer length and clamps independently
rounded edges. At scale 1.25, logical x=2 with width 2 maps to [3,5).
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
