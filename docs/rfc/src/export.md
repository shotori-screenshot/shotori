# Composing the final pixels

The [example drag](selection.md) covers 20 logical units on each side.
Let the left display be 1× and the right 2×. The output should preserve
the right-hand detail whichever overlay receives the copy action.

| Stage | Left | Right |
| --- | --- | --- |
| Local logical crop | (80,20), 20 × 20 | (0,40), 20 × 20 |
| Native pixels | 20 × 20 | 40 × 40 |
| Destination columns | [0,40) | [40,80) |
| Sampling | triangle resize | direct placement |

`src/model/session/export.rs` intersects the selection with the screens.
Take the union of participating intersections and the maximum participating
pixel ratio. The ratio comes from captured width divided by actual logical
width. A higher density screen outside the crop has no vote. Allocate an
80 by 40 zero-filled RGBA image with checked byte counts. Gaps remain
transparent. The single-screen path can crop directly.

## Why a one-pixel seam appears

`model/export.rs::crop` checks the buffer length and clamps independently
rounded edges. At scale 1.25, logical x=2 with width 2 maps to [3,5).
Rounding the scaled width separately would give 3 pixels and end at 6.
For the composite, round both edges relative to the shared extent so
neighboring tiles use the same seam. Skip destination spans that round to
zero and avoid a resize copy when the grids agree.

## Which image goes out?

A crop job snapshots the requested geometry before background work. A
later pointer movement must not change an earlier request. Rasterize
[marks](marks.md) in the output grid using its logical origin. Keep the
original crop available to recognition. A pin also needs its global bounds.
A scroll region must fit entirely on one output because the sampler needs
a single output-local logical rectangle.

Run `cargo test rectangle_crosses_mixed_dpi_outputs_and_is_encoded_but_not_used_for_ocr`.
The test decodes the PNG and checks both the marked seam and untouched
source. This catches a correct preview paired with a broken export.
