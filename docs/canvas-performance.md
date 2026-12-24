# Canvas performance measurements

Linux release builds, 2026-12-20. These are individual controlled runs on
private headless Sway with Vulkan, a 3072×1920 output at scale 2 and a
requested 120 Hz mode. Wayland presentation feedback measures delivered
frames. It cannot establish physical display latency, GPU time or a worst
case guarantee. Small differences near 120 include scheduling variation.

## Results

| Build | Select | Pencil | Multiply | Mosaic | Draw lens | Pencil after lens |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Starting tree | 119.7 | 119.3 | 49.7 | 50.0 | 119.0 | 6.3 |
| 1. Separate sampled and ordinary ink | 119.3 | 119.3 | 49.0 | 50.7 | 119.0 | 74.7 |
| 2. Reuse 96-segment chunks | 119.0 | 119.7 | 52.7 | 48.3 | 119.7 | 120.7 |
| 3. GTK texture and blend paths | 119.7 | 119.0 | 118.3 | 120.3 | 119.0 | 119.7 |
| 4. Eraser changes | 118.7 | 119.3 | 118.0 | 120.3 | 119.3 | 119.7 |
| 5. Background refinement | 119.7 | 120.0 | 118.7 | 120.0 | 119.0 | 119.7 |

| Drag | Initial P95 gap (ms) | Final P95 (ms) | Final maximum (ms) |
| --- | ---: | ---: | ---: |
| Multiply | 41.421 | 8.273 | 28.004 |
| Mosaic | 41.218 | 8.330 | 27.029 |
| Pencil after lens | 240.533 | 8.343 | 26.600 |

A second sequence leaves the pencil in place for multiply and both marks
in place for mosaic. The starting rates were 57.3 and 34.7 FPS. Stage 3
reached 118.0 and 119.0. Stage 5 reached 119.0 and 120.0.

For the eraser, a separate miss-only sweep below
48 horizontal strokes measured 118.7 and 120.7 FPS before the change,
103.7 and 117.3 afterwards. Builds were running during some sweeps.
These samples do not demonstrate a frame-rate gain for erasure. Partial
cut semantics and grouped history have unit coverage. Cutting still clones
the stack on hits. The bounds list still scans all objects.

The separate crop-move run selected (40,50) through (1240,750), then
dragged its center from (640,400) to (860,550) at 1000 steps × 3 ms and
back at 500 steps × 3 ms. It reached 74.0 and 115.8 FPS respectively.
Integer pointer rounding repeats coordinates in the slower run. Duplicate
samples do not request redraws. These results include event delivery and
coalescing and cannot isolate rendering speed. An immediate Ctrl+Z after
creating a large lens restored the byte-identical pre-drag screenshot,
and Ctrl+Y brought the lens back.

## Moving committed marks

The same output and selection were used for a three-second translation
of the bottom rectangle from (201,250) to (751,415) with 1000 steps at
3 ms. The stationary grid starts at y=545. Counts include the moving
rectangle. These are individual release runs of 0.21.2 and the first
retained-plane implementation, before caching press-time movement bounds.

| Rectangles | Previous FPS | Retained FPS | Previous P95 gap (ms) | Retained P95 gap (ms) |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 101.3 | 115.0 | 17.17 | 9.00 |
| 10 | 116.7 | 115.7 | 8.78 | 9.12 |
| 50 | 110.7 | 117.0 | 9.48 | 8.66 |
| 100 | 88.7 | 113.3 | 16.87 | 9.27 |

Replacing the grid with a single mosaic at (130,560) to (1260,720)
isolates the effect of ordering. Moving the rectangle underneath delivered
114.7 and 116.7 FPS, compared with 118.0 and 115.0 above. All four settled
screenshots matched. The earlier instrumented build rebuilt a full crop
256 and 257 times underneath and zero times above. Its corresponding
rates were 80.3, 79.0 underneath and 112.3, 117.7 above. Logging adds cost.

In separate runs, draw from (200,150) to (700,400), switch to Select,
then drag from (450,275) to (1000,555). Multiply moved from 45.7 to 114.3
FPS and mosaic from 59.3 to 115.0. A smaller lens drawn from (180,200)
to (380,320) and dragged from (280,260) to (780,495) went from 39.0 to
114.7 FPS. The large lens reaches the crop edge partway and stops moving,
so its presentation count is unsuitable for measuring continuous movement.
These results do not cover overlapping filters or multi-selection.

## Number pointer input cadence

For a dark solid background, create a number with N from (250,230)
to (1080,610), press V, click the badge and wait 650 ms before dragging
its tip to (800,320). For a body move, drag from (250,230) to (650,530).
Keep the precision loupe enabled. Use 1000 steps at 3 ms. Compare like
gestures on the same path. Capture live pixels separately from timing.

With `vptr keep 1536 960`, rounding each coordinate to a whole logical
pixel leaves 890, 490 and 500 pointer motions respectively. In the
original 86.3 FPS tip run, 145 consecutive input gaps exceeded 8.33 ms
in the first three seconds. For a separate subpixel control, use
`vptr keep 24576 15360` and multiply **all** click and drag coordinates
by 16, including the initial selection. Leave step count and interval
unchanged. The route stays the same, but 1000 distinct positions reach
Wayland. Do not attribute differences between the two workloads to
renderer changes. Check the number stays visible and the precision
loupe tracks the tip during motion, then compare settled screenshots.

With the same badge selected, repeat the tip adjustment three times,
returning the tip between runs. Medians from the original badge fix
and the retained loupe, crop and pointer update are below. The input
count covers each full gesture. Timing uses the first three seconds.
All twelve settled screenshots matched byte for byte.

| Pointer coordinates | Motions | Previous FPS | Retained FPS | Previous P95 gap (ms) | Retained P95 gap (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Whole logical pixels | 490 | 89.7 | 97.3 | 25.18 | 24.80 |
| 1/16 logical pixel | 1000 | 113.3 | 118.3 | 16.53 | 8.53 |

## Where the work went

Separate instrumented builds timed GTK session input including scene
preparation. Median motion time fell from 4.582 to 0.054 ms for multiply,
4.537 to 0.047 ms for mosaic and 100.896 to 0.029 ms for pencil after
the lens. The baseline probe included extra logging. These ratios describe
host work only. A full 2600×1420 RGBA selection costs 14,768,000 bytes.
Cache hits during these drags request no new selection-sized RGBA images.
The initial effect press still costs time (4.471 ms for multiply and
9.524 ms for mosaic in the probe). Release after drawing the lens returned
in 0.029 ms versus 100.583 ms before. The exact image still needs to be
computed and loaded after the handler returns.

Pencil chunks reduce replay area but still compare vertices. The simple
lens mirror uses vector strokes, so antialiasing can differ from sampled
export pixels. On Linux, GSK receives multiply strokes, nearest-scaled
mosaic cells or a blur node. A CPU pass averages mosaic cells once per
cached base and strength. Cell alignment and blur boundaries can change
on release. Only single-output, non-pin overlays without sampling lenses
use these GTK effects. Non-rectangular filters use the general compositor.
See [the rendering chapter](rfc/src/marks.md) for invalidation and fallback.

## Reproduce

Follow [isolated input setup](headless-e2e.md). Use the project image
`assets/screenshots/shotori-en.png` as a stretched background. Build the
release app and vptr, start the persistent device at 1536×960, then launch
the app with `WAYLAND_DEBUG=client` and save stderr. Keep both FPS HUDs
off. Use the following sequence with the keeper pipe on fd 3.

```sh
printf 'drag 90 70 1390 780 1000 3\n' >&3
sleep 4.3
for key in b h m g b; do
    printf 'key %s\nsleep 350\ndrag 200 150 1200 660 1000 3\n' "$key" >&3
    sleep 2
    grim -o HEADLESS-1 -s 0.5 "live$key.png"
    sleep 2.8
    grim -o HEADLESS-1 -s 0.25 "$key.png"
    [ "$key" = g ] || printf 'key ctrl-z\nsleep 400\n' >&3
    sleep .7
done
```

Run `cargo xtask canvas-fps /path/to/app.log`. It rejects traces
with multiple presentation surfaces or incomplete gestures. For each drag
it counts the first three seconds after press, or the whole drag if shorter.
It estimates the clock offset from the shortest feedback delay. Gaps use
presentation timestamps directly. The mid-drag screenshot can add jitter.
Verify both live and settled images. Inspect exported RGBA separately.

For the automated ten-drag workload, run `cargo xtask canvas-run --repeat 3`.
It starts private headless Sway directly and saves screenshots, traces and
`report.json` in the printed directory. Use `--baseline FILE` to check a
new capture or `cargo xtask canvas-compare BASELINE CANDIDATE` for two saved
reports. A changed environment or motion count drift above 5% invalidates
the comparison. A median FPS drop above 10% or a P95 gap increase exceeding
both 2 ms and 25% fails the run.
