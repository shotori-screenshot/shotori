# Wayland pin surfaces, P1

## Decision

Wayland now uses a fullscreen board per populated output for shared
stacking, pointer coordinates and stable buffer sizes during zoom.
This accepts a higher fixed memory cost for a single small pin.
The numbers below compare the historical independent executable with
the P1 fixture. They do not measure the complete production board.

## Measurements on 2026-12-20

Arch Linux, Ryzen 7 H 260 with Radeon 780M, Sway 1.12, wlroots 0.20.2,
GTK 4.24.2. The output requested 120 Hz. Each cell below is the median
of three runs, with the order of the two clients reversed in the middle
run. Each row uses a fresh client. The three-run matrix covers 24 cases.

| Output | Pins | Host | Drag updates/s | P95 gap (ms) | App CPU during drag | Sway CPU during drag | Idle VRAM (MiB) |
| --- | ---: | --- | ---: | ---: | ---: | ---: | ---: |
| 1080p 1× | 1 | Independent | 60.0 | 17.88 | 3.4% | 6.4% | 2.6 |
| 1080p 1× | 1 | Fullscreen | 118.9 | 8.78 | 8.3% | 6.4% | 35.0 |
| 1080p 1× | 10 | Independent | 60.0 | 18.09 | 4.3% | 7.6% | 16.3 |
| 1080p 1× | 10 | Fullscreen | 119.4 | 8.87 | 10.3% | 6.9% | 35.0 |
| 4K 2× | 1 | Independent | 60.0 | 17.22 | 2.0% | 4.9% | 7.1 |
| 4K 2× | 1 | Fullscreen | 119.4 | 8.70 | 8.3% | 5.9% | 129.3 |
| 4K 2× | 10 | Independent | 60.0 | 17.42 | 4.3% | 8.1% | 61.6 |
| 4K 2× | 10 | Fullscreen | 119.4 | 8.71 | 9.3% | 6.4% | 129.8 |

The fullscreen client pays for the output-sized buffers even with one
small pin. At 4K its reported GTT also grew from 6.0 to 22.9 MiB between
one and ten pins. During steady dragging the median damage bounds were
384 × 246 at 1× and 768 × 492 at 2×, about 4.6% of the output. Both
clients had zero target presentations during the idle sampling window.
The independent host reused the same buffer during steady movement. The
fullscreen host created zero additional GDK memory textures during the
measured interactions, including ten-pin drag and 100× zoom.

| Output | Pins | Independent zoom updates/s | Fullscreen zoom updates/s | Fullscreen buffer changes/s |
| --- | ---: | ---: | ---: | ---: |
| 1080p 1× | 1 | 59.4 | 55.8 | 61.8 |
| 1080p 1× | 10 | 57.6 | 55.2 | 61.2 |
| 4K 2× | 1 | 58.8 | 58.2 | 60.6 |
| 4K 2× | 10 | 58.2 | 56.4 | 60.6 |

For the 15 ms reversing stream, the extra fullscreen buffer changes
without matching geometry changes make a stable 60 effective updates/s
unproven. The prototype updates native input on the pointer callback,
while NSH consumes geometry asynchronously. Inspect that ordering before
relying on precise hit tests while zooming. On the slower 14-detent
stream the independent and fullscreen cases produced 13 and 14 measured
changes respectively in every trial. This alone cannot distinguish
coalescing from lost input.

A separate one-run-per-case pass added a 6 ms wheel stream after the
15 ms burst. At 1080p the fullscreen fixture reached 103.0 updates/s
with one pin and 109.1 with ten. At 4K it reached 93.3 and 110.9.
Independent windows reached 99.4 and 100.0 at 1080p, 97.6 and 96.4
at 4K. Both paths can exceed 60 updates/s under load. The extra pass
also showed a 15 ms burst as low as 46.1 updates/s in the fullscreen
one-pin case, despite 63.6 buffer changes/s. Treat the results as
sensitive to input cadence. This is a single follow-up sample per case.

At the 100× cap the requested image was 32,000 × 20,000 logical points.
The single-pin fullscreen client stayed at 35.0 MiB and 129.3 MiB sampled
peak VRAM on the two outputs during the stress phase. Both runs returned
to a 307.05-point width after 41 reverse steps. The screenshots retained
the same anchor pixel and showed the image extending across the output at
the cap. The independent host keeps its production zoom limit and was
excluded from this stress phase.

All 24 cases preserved interior source pixels at native size before and
after the drag. The fullscreen fixture excluded the outside click in each
trial. These tests do not establish behavior on niri or other GPU drivers.

## Scope

The baseline is the release `shotori pin` command with one GTK layer surface
per pin. The candidate is the `pin_p1` example with one transparent surface
anchored to all four edges of a single monitor. Both use NSH 0.10.1,
RGBA images, a one-point border and a focused two-shadow glow. A single
foreground pin moves over the desktop. Nine additional images stay still
in the ten-pin workload.

The prototype holds each image source in its mounted view. The foreground
rectangle changes through four reactive layout properties. A bounded
channel replaces stale geometry. The native input region follows the
image rectangles and excludes the glow. Fractional scaling, cross-display
gestures, z-order changes, editing, history, popup placement and the
feedback badge are outside this prototype. The baseline still runs its
normal services, including the zoom badge. Compare whole workloads with
that difference in mind, especially when interpreting CPU and RSS.

## Reproduce

Use Sway linked against wlroots 0.20, its development
headers, GTK 4, a C compiler, pkg-config, grim and a
Vulkan renderer at `/dev/dri/renderD128`. The DRM counters below are for
amdgpu. A missing driver field gives zero in the CSV. Treat that as
unavailable on other drivers.

```sh
cargo build --release --locked -p vptr
cargo build --release --locked -p shotori-nsh --example pin_p1
cargo xtask pin-run /path/to/independent/shotori 3
```

The command prints the run directory under `target/headless/`, waits for
the private sessions and writes `measurements.csv`. Use
`cargo xtask pin-report RUN_DIRECTORY` to repeat the analysis.
Both screens have the same logical dimensions. Each private Sway process
gets one headless output, an isolated home, runtime directory and pin
socket. The keeper starts before the test clients. The harness uses an
unprivileged copy of Sway and loads a small observation library in that
process only. Never preload the probe into a live compositor. A second
probe counts GDK memory texture construction in the measured client.

## Measurement

- Each image is 320 × 200 logical points. At scale 2 the raster is
  640 × 400. The same tagged RGBA fixtures are saved as PNG for the CLI.
  A click five points outside the image tests the glow margin. The prototype
  must receive only the subsequent image click and drag press. This checks
  input exclusion, without asserting that a particular underlying app
  handled the click.
- The drag moves 1,240 points horizontally at 700 requested steps, 3 ms
  apart. Compare the interior of every image against its source before
  the drag and after release, skipping two logical points at each edge.
  After the measured interval the runner waits up to five seconds for a
  presented frame at the drag endpoint before capturing the settled image.
- `output.c` records each target surface's first input rectangle in output
  coordinates when Sway builds a frame. The fixture keeps the moving pin
  above the other rows. Join the output commit sequence with successful
  presentation events. Count changed bounds in the interval from 150 to
  1,950 ms after dispatch. Require a new client buffer for
  fullscreen drag and for zoom in both modes to exclude input-only changes.
  Columns ending in `_buffer_hz` count buffer changes independently of
  input geometry. It is possible for one update to span two presentations.
  These are presentation-based estimates of geometry changes. They cannot measure physical display
  latency or prove the contents of every intermediate frame. Damage is
  the bounding box reported to the compositor in buffer pixels.
- The first 14 wheel steps arrive about 40 ms apart. A separate burst
  uses 120 single-step commands at nominal 15 ms intervals, alternating
  six down and six up. Measure changes between 100 and 1,750 ms. This
  rate depends on input delivery. A separate high-rate pass uses 312
  detents at nominal 6 ms intervals with the same direction changes.
  The same analysis interval applies. The controller round trip adds to
  each requested delay.
- The first fullscreen run at each scale continues zooming to 100×,
  captures the display, then reverses 41 steps. Check for a return near
  native width. Fixed detents after a cap need not land exactly at 100%.
- Sample process counters about every 95 ms. CPU is a percentage of one
  core. VRAM and GTT are separate sums across distinct DRM clients in
  the application process. Values are sampled maxima per phase. Shared
  allocations and process RSS can overlap. The texture probe counts calls
  to `gdk_memory_texture_new`, which cannot establish GPU upload counts.
  Idle lasts just over a second and does not measure battery life.
