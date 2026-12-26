# Testing, Verification & Debug Backdoors

Run `cargo test -p shotori-nsh` for native session behavior. Use a private
Sway session for actual GTK surfaces and the Windows desktop for taskbar
coverage. Scripted
selection and editing scenes live in `ui::e2e`. Native timed actions cover
quit, save, copy, pin, OCR, QR, clear and scroll. Multi-step
gesture scripts require manual input or vptr on NSH.

Compilation alone never proves correctness in a Wayland/GPU application.
Match the verification tier to what your change touches.

For visible changes run `cargo xtask check-design` and use the
[Capsule review matrix](../design/review.md). In addition to final
screenshots, observe the transition, reverse it, then repeat separately
with reduced motion requested by the host and by Shotori. The
[collage smoke test](../design/checks.md#native-motion-check) exercises
the real NSH and GTK surfaces on a private seat.

## 1. The Four Verification Tiers

| Tier | Command / Tool | Compositor Needed? | What It Proves |
| --- | --- | --- | --- |
| **1. Pure Unit Tests** | `cargo test --workspace` (`mod tests` in `stitch`, `platform`, `pixels`, `model`, `annotation`, `cli`, `i18n`, `ocr`) | No | State machines, placement sweep, smart-region detection, `scroll_sheet` pixel-prefix invariants, rasterizer math, config round-trips, CLI parsing |
| **2. Native session** | `cargo test -p shotori-nsh` | No | Shared gestures, history, settings and crop behavior |
| **3. Private Headless Wayland E2E** | Headless `sway` (`WLR_RENDERER=vulkan`) + `grim` + `vptr keep` or `SHOTORI_DEBUG_*` ([`docs/headless-e2e.md`](../headless-e2e.md)) | Private in-memory `sway` (`WLR_BACKENDS=headless`) | NSH rendering, RGBA order, `wlr-layer-shell` geometry, `wlr-screencopy`, real pointer drag/click/wheel & keyboard focus, fractional HiDPI (`1.25×`) |
| **4. Perf & Live Protocol Probes** | `--bench`, `--perf` (`--features perf`), `SHOTORI_BOOT=1`, `crates/scrollprobe`, `crates/vptr` | `--bench`: No · `--perf` / `scrollprobe` / `vptr`: Yes | Pixel/PNG throughput, long-capture matching and preview (`--bench stitch`), cold-start phase latency & RSS, screencopy/pointer protocol diagnostics |

> **Important notes on `cargo test`:**
> - `Cargo.toml` scopes `[profile.test] opt-level = 2` to the workspace and
>   pixel/font leaf crates (`[profile.test.package."*"] opt-level = 0`), keeping
>   `scroll_sheet` and rasterizer tests fast (~5 s) while sharing cached `dev`
>   dependency artifacts with `cargo build`.
## 2. Headless Input (`vptr keep`) & `SHOTORI_DEBUG_*` Reference

Headless Wayland sessions (`WLR_LIBINPUT_NO_DEVICES=1`) start `seat0` with
`capabilities: 0`. You have two ways to drive them:
- **Interactive pointer & keyboard (`crates/vptr`)**: start
  `vptr keep <width> <height> < input.fifo &` **before** launching `shotori` so
  `seat0` acquires `capabilities: 3` (`keyboard | pointer`), then stream
  `move`, `click`/`dclick`/`rclick`, `drag`, `scroll`/`hscroll`, `mods`, and
  `key` commands over the FIFO ([`docs/headless-e2e.md`](../headless-e2e.md)).
- **Deterministic scene/action seeds (`SHOTORI_DEBUG_*`)**: fast one-shot
  state injection in `crates/ui/src/e2e.rs` when pointer choreography is unnecessary.

### Overlay & Capture Backdoors

| Variable | Accepted Values | Behavior |
| --- | --- | --- |
| `SHOTORI_DEBUG_TARGET` | `<output_name>` (e.g. `HEADLESS-1`) | Scopes debug selection/scenes/actions to a single output so multi-monitor overlays do not fight each other |
| `SHOTORI_DEBUG_SELECTION` | `x,y,w,h` (logical px) | Seeds `Selection::Selected` at startup on the targeted output |
| `SHOTORI_DEBUG_EDITING_SCENE` | `hover` \| `selected` \| `reselect` \| `cancel` \| `rectangle` \| `ellipse` \| `numbers` \| `lens` \| `multiselect` \| `spotlight` \| `textstyles` | Seeds deterministic annotation marks, selection states, or crop-reselection states inside `SHOTORI_DEBUG_SELECTION` |
| `SHOTORI_DEBUG_ACTION` | copy, save, pin, ocr, qr, scroll, clear, quit | Timed action after startup |
| `SHOTORI_DEBUG_SAVE_PATH` | `/abs/path/out.png` | Bypasses the `xdg-desktop-portal` file dialog in overlay and scroll-capture save flows, writing directly to the path |

### Diagnostics, Long-Capture & Perf Knobs

| Variable | Accepted Values | Behavior |
| --- | --- | --- |
| `NSH_FPS` | `1` | NSH's built-in monitor for drawn FPS, frame cost, CPU and memory. See [Choosing a frame monitor](#choosing-a-frame-monitor). |
| `SHOTORI_DEBUG_FPS` | `1` | Linux capture HUD with tool, presented FPS and P95/P99 intervals. Requires GDK presentation feedback. |
| `SHOTORI_PERF_WARM` | `1` | Perf child only. Reopens an overlay in the same process to measure warm startup |
| `SHOTORI_TEST_PIN_SOCKET` | socket path | Test child only. Connects to the isolated pin forwarding socket |
| `SHOTORI_TEST_PALETTE_CHILD` | `1` | Internal marker for the palette test subprocess with an isolated config directory |
| `SHOTORI_TEST_COLLAGE_CHILD` | `1` | Test-only child marker for Linux collage shortcuts and double-click with isolated settings |
| `SHOTORI_TEST_HISTORY_CHILD` | worker number | Model test child writing both histories in a shared temporary working directory |
| `SHOTORI_TEST_SAVE_CHILD` | temporary root path | Linux test child with isolated settings, export directory, fixed path and picker history |
| `SHOTORI_BOOT` | `1` | Prints cumulative millisecond startup phase traces (`[boot] ... ms`) to stderr |
| `SHOTORI_DEBUG_SHEET_LOG` | `/abs/path/sheet.log` | Installs an append-only decision log sink for `model::scroll_sheet` |
| `SHOTORI_SCROLL_TEST_ARTIFACTS` | `/abs/path/dir` | Writes diagnostic PNGs from `crates/stitch/src/scene_tests.rs` |
| `SHOTORI_NOTIFY_TIMEOUT_SECS` | `<seconds>` | Overrides notification child auto-exit timeout (`crates/notification/src/lib.rs`) |
| `SHOTORI_SCREENSHOT_HISTORY_DIR` | `/abs/path/dir` | Isolated opt-in screenshot history directory, separate from pins |
| `SHOTORI_PIN_HISTORY_DIR` | `/abs/path/dir` | Overrides the persistent pin history store directory (`$XDG_DATA_HOME/shotori/pin-history`) for isolated E2E runs |

### Choosing a frame monitor

Start with the built-in NSH panel for rendering cost. Use Shotori's Linux
overlay to check how regularly frames reach the compositor's presentation
stage. Both work with the release binary without the Cargo `perf` feature.
Run each command separately inside the [private Sway session](../headless-e2e.md#high-refresh-drags).

```sh
NSH_FPS=1 shotori capture
SHOTORI_DEBUG_FPS=1 shotori capture
```

- **NSH** shows GTK's drawn FPS, a frame-cost graph, mean and P95 frame
  work in milliseconds, CPU and memory. NSH 0.11.0 reads the variable in
  `nsh-platform-linux/src/app.rs` when creating the embedded `AppView`.
- **Shotori** shows the active tool, presented FPS and P95/P99 gaps between
  completed GDK presentation timestamps. It retains the last sample at
  idle. Missing presentation feedback can leave the overlay blank.

At 120 Hz the frame budget is 8.33 ms. A 2 ms draw can still be followed
by a 16 ms presentation gap. Check the output mode with `swaymsg -t get_outputs`
inside the isolated session. In one 120 Hz run the NSH panel reported
60 Hz alongside 116 drawn FPS. Use Wayland presentation feedback to
verify delivery when the readings disagree.

## 3. Mandatory Verification Gates by Change Type

- **Lazy loading / external I/O (OCR models, config files, themes, IPC)**:
  - Test missing files, corrupt/truncated files, invalid TOML types,
    unknown future keys, and retry after failure (`OnceLock` must stay
    unset on `Err`).
- **Locale / `locales/ui.yml` edits**:
  - Run `cargo test -p shotori --lib key_audit` to verify all locale
    columns and matching placeholders. Run `cargo test -p i18n` for
    system locale resolution, translated actions and settings search.
  - Serialize any test calling `rust_i18n::set_locale` behind a process
    mutex (`LOCALE_LOCK` in `crates/i18n/src/lib.rs`), because cargo runs unit tests
    on parallel threads.
- **Annotation / pixel / chrome geometry edits**:
  - Cover fractional scale (`1.25`), `0×0` / `1×1` degenerate bounds,
    inverted drag directions (bottom-right → top-left), transparent source
    pixels, and undo/redo symmetry.
  - Never hardcode fragile absolute pixel coordinates in headless `grim`
    assertions: prove the surface rendered first (against sway's `#ff00ff`
    sentinel background), then assert relative geometry.
  - Capture animations or async raster handoffs with a frame burst, never
    a single screenshot.
- **Safety rules during headless runs**:
  - Always write artifacts inside the repo (`target/headless/`); sandbox
    `/tmp` is isolated per command and unreadable across shells.
  - Never run `pkill -f <pattern>` when `<pattern>` appears in your own
    shell command — kill exact PIDs (`kill $AP $SW`).

### Comparing Wayland pin surfaces

Use the private [pin performance harness](../pin-performance.md) for the
Linux `pin_p1` example. The archived independent windows move by layer margins,
so counting only client redraws understates their movement. The harness
samples a private Sway output and keeps both probes out of the installed app.

### Smart region replay

Run `cargo test -p region_detect replay_headless_controls` offline. For a
live check use private 1600×1000 Sway at scale 1, a private session bus
and a running AT-SPI registry. Open `crates/wayland/tests/fixtures/controls.html`
in a single tiled Firefox, Chromium or Electron window at 100% zoom. Enable
accessibility in the isolated test profile. Chromium and Electron can use
`--force-renderer-accessibility`. Run
`cargo test -p wayland live_control_probe -- --ignored --nocapture` inside
that session. The probe checks the primary 180×60 control among 250 cards.
A reachable bus alone does not guarantee a running registry or an exposed tree.
