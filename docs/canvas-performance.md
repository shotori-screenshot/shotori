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

Run `python3 scripts/canvas-fps.py /path/to/app.log`. It rejects traces
with multiple presentation surfaces or incomplete gestures. For each drag
it counts the first three seconds after press, or the whole drag if shorter.
It estimates the clock offset from the shortest feedback delay. Gaps use
presentation timestamps directly. The mid-drag screenshot can add jitter.
Verify both live and settled images. Inspect exported RGBA separately.
