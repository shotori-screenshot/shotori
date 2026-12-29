# Architecture, Process Model & Extension Playbooks

Read alongside the crate header in [`crates/shotori/src/lib.rs`](../../crates/shotori/src/lib.rs).

## 1. Dependency DAG

The virtual workspace defaults to `shotori`. All members live under
`crates/`, inherit `publish = false` and share one lockfile. The root
manifest registers path dependencies and common external versions.
Select a single package with `cargo test -p annotation` or run the full
suite with `cargo test --workspace`.

| Packages | Responsibilities |
| --- | --- |
| `xtask` | Repository-only RFC validation, icon rendering, DMG layout and Linux performance fixtures |
| `shotori-nsh` | Native Shell editor, pins, history, preferences, scroll preview and recording HUD |
| `shotori`, `cli` | Process dispatch, command execution, benchmarks and argument vocabulary |
| `platform`, `desktop`, `wayland`, `macos` | Portable contracts, desktop recording source selection, Win32, Wayland and macOS drivers |
| `system`, `unix_system`, `fs` | OS selection, Windows and shared Unix services, bounded file I/O and private storage |
| `pixels`, `image_codec`, `region_detect`, `stitch`, `qr`, `ocr` | Independently testable image and recognition engines |
| `actions`, `annotation`, `settings`, `i18n`, `theme` | Shortcuts, canvas tools and rasterization, settings codec, translated labels and palettes |
| `model` | Session, placement, export, collage layout and shared screenshot and pin history storage |
| `clipboard`, `notification`, `launcher` | Clipboard policy, notification delivery and detached child launches |
| `save_dialog`, `ocr_service`, `custom_action` | Save handoff, configured OCR and command execution |
| `ui` | HUD formatting, test scenes, translated labels and toolbar assets |
| `scroll_capture`, `record`, `tray` | Shared sampling worker, H.264 recording session/fMP4 muxer and resident NSH menu |
| `geometry` | Dependency-free logical units, points, sizes and rectangles |
| `vptr`, `scrollprobe` | Developer-only input and capture probes |

Keep native window ownership in `shotori-nsh`. The model, annotation
rasterizer, geometry and configuration code can all run without a toolkit.
Check `cargo tree -p geometry` for a single node.

### Adding a desktop backend

Start with the [desktop contracts](platform-and-exits.md#desktop-backend-contract).
There are two integration points because configuration and file access
must also work in CLI processes with no display connection.

- Implement `platform::driver::Platform` on a native driver. Select it in
  `desktop::backend()`. The opaque return type exposes only the contracts
  used by capture and services. Keep the target dependency in
  `crates/desktop/Cargo.toml`.
- Implement `DirectoryBackend`, `ProcessBackend` and `DialogBackend` for
  a native type in an OS module or sibling OS crate. Re-export it as `System` in
  `crates/system/src/lib.rs`. Linux and macOS share `unix_system`, including the recording IPC transport. Keep platform-specific
  dependencies and conditional compilation out of feature crates.

- Implement display matching, overlays, pins and scroll input in
  `crates/shotori-nsh/src/`. Translate native events into session methods.
  The frontend hands deferred actions to `shotori::commands::deliver`
  after its windows close. See [startup](../rfc/src/startup.md).

## 2. Multi-Process Execution Model

Shotori intentionally uses short-lived processes plus detached child
entry points rather than one monolithic background daemon:

| Entry Point | Dispatch Path | Lifecycle & Why |
| --- | --- | --- |
| `shotori capture` / `shotori gui` / bare `shotori` on Linux and Windows | `clap` → `main.rs` | **Run-and-exit capture session.** Loads `settings.toml`, `theme.toml`, and locale once at startup (`init`), freezes screens and opens one native overlay per output, runs one exit, and terminates. No live config reload is needed or wanted. |
| `shotori full \| ocr \| qr \| record \| outputs` | `clap` → `commands.rs` | CLI pipelines that exit on completion. `commands/recording.rs` handles recording targets, signals, stop requests and delivery, including interrupted recordings. Linux `record --portal` delegates source selection to ScreenCast and encoding to `desktop::record::portal`. GIF destinations share `save_dialog::gif` with the recording HUD after capture stops. |
| `shotori pin` (or Pin exit) | `clap` / in-process transition | Uses `shotori-nsh/src/pins.rs` and the platform window host. |
| `shotori settings` | CLI or detached launch | The preferences window commits switches, choices and completed swatch edits immediately. Video numbers, filename templates and custom actions keep local drafts until Save. `shotori-nsh/src/panels/document.rs` validates against the real settings root and stages joint settings and theme writes. |
| `shotori tray` / bare `shotori` on macOS | `clap` → `tray/src/lib.rs` | Resident NSH tray application. Spawns fresh `shotori capture` child sessions via `launch_detached` and reaps them on a helper thread to prevent zombies. |
| `shotori --notify ...` | `argv[1]` pre-`clap` in `main.rs` | Re-exec'd child owning D-Bus notification lifetime + action callbacks ("View image", "Open text") after the parent overlay exits. Calls `i18n::set(settings::load_language(false))`. |
| `shotori --file-dialog ...` | `argv[1]` pre-`clap` in `main.rs` | Path-only picker with the parent locale and a two-minute deadline. Only the parent writes user files. |
| `shotori --clipboard-daemon ...` | `argv[1]` pre-`clap` in `main.rs` (Linux) | Re-exec'd Wayland clipboard seat owner (`wlr-data-control`) that serves paste requests until another client replaces the selection. |
| `shotori --bench` / `--perf` | `argv[1]` pre-`clap` in `main.rs` | Release-build microbenchmarks (`bench.rs`) and feature-gated E2E latency/RSS suites (`perf.rs`). Matched before `clap` because trailing arguments are suite-specific. |

## 3. Coordinate Spaces & Scaling Contracts

Confusing coordinate spaces is the #1 source of multi-monitor bugs. Every
function boundary must know which of the three spaces its numbers inhabit:

1. **Desktop-global logical `Pixels`** (`Point<Pixels>`, `Bounds<Pixels>`):
   - Used by `ScreenshotSession`, `Selection`, `Shape` (`annotation.rs`),
     `DisplayGeometry`, and cross-monitor window snap rects.
   - Pointer state (`session.pointer_global`) lives here.
   - Convert output-local coordinates via `session.to_global(output, p)`
     and back by subtracting the output's global origin.
2. **Output-local logical `Pixels`**:
   - Used inside a single `Overlay` window's NSH view, window
     pointer events, and `crates/model/src/placement.rs` (`ws: Size<Pixels>`).
   - Note: during an implicit pointer grab, cross-monitor drags produce
     negative or `> ws` output-local coordinates on the press window —
     never clamp before handing to `session`.
3. **Physical capture pixels (`u32`, RGBA8 row-major)**:
   - Used by `Capture` (`crates/platform/src/capture.rs`), `crates/model/src/export.rs`,
     `crates/annotation/src/raster.rs`, `crates/region_detect/src/`, and `crates/stitch/src`.
   - **Scale rule**: always compute physical-per-logical scale for an
     output as `capture.width as f32 / f32::from(window_logical_width)`.
     Never call `window.scale_factor()` for cropping or rasterization (it
     can report a sibling monitor's scale).
   - **Edge rounding rule**: convert logical edges (`left`, `top`,
     `right`, `bottom`) to physical integers independently with
     `round_px`; derive pixel width/height as `right - left` and
     `bottom - top`, never `round(left) + round(width)`.

## 4. Extension Playbooks

### Adding a New Configurable Overlay Action / Shortcut

The Linux [collage controller](../rfc/src/collage.md) in
`shotori/src/commands/collage.rs` outlives each editor. Keep any new
single-image exits out of `ToolbarButton::allowed_in_collage`. Both the
visible row and `Session::command_allowed` must enforce the same rule.
Route ordinary launcher requests through `collage::forward_capture`
before acquiring any screens. Explicit capture targets, tools and delays
retain their CLI behavior.

1. Register defaults in `crates/actions/src/lib.rs` and document the key.
2. Handle the ID in `shotori_nsh::Session::act`. Test keyboard dispatch
   with text input active, then verify normal canvas behavior.
3. Add any toolbar entry to `bar.rs` and its icon to `ui/src/toolbar.rs`.
   Keep translations in `locales/ui.yml`.

### Adding a Persistent Setting (`settings.toml`)

1. Pick the domain child under `crates/settings/src/` (`capture.rs`,
   `annotation.rs`, `export.rs`, `ocr.rs`, `toolbar.rs`) — colors of UI
   chrome belong in `crates/theme/src/`, not `settings.toml`.
2. **Forward/backward tolerance is mandatory**:
   - Missing keys default cleanly (`Default`).
   - Out-of-range or unknown enum strings degrade to defaults with a
     load warning — never fail `Settings::load`.
   - `Settings::save` must preserve unknown TOML keys/sections written by
     newer binaries (round-trip test in `crates/settings/src/lib.rs`).
3. Verify the settings round trip and add control metadata in `panels/schema.rs`
   with localized strings in `locales/ui.yml`.
4. Document the key and valid values in
   [`docs/settings.example.toml`](../settings.example.toml).
5. Add unit tests for default, valid parse, invalid fallback, and
   unknown-key round-trip.

### Adding a CLI Flag or Subcommand

1. Define clap structs/enums in `crates/cli/src/lib.rs` (respect existing
   `ArgGroup` mutual-exclusion groups such as `"target"`).
2. Implement non-GUI execution in `crates/shotori/src/commands.rs` (or pre-selection
   plumbing in `main.rs` + `crates/model/src/session/preset.rs` for `capture`).
3. Add argument-parsing unit tests in `crates/cli/src/lib.rs` covering defaults,
   aliases, and conflicting-flag rejections.

### Splitting a Growing File ("No God Files")

When non-test code in a file approaches ~1000 lines or mixes distinct
responsibilities (e.g. a container shell + multiple pages/tools):

1. Keep `foo.rs` (or `foo/mod.rs` following neighboring convention; modern
   splits in this repo use `foo.rs` + `foo/child.rs`) as the thin root
   holding the core type and shared helpers.
2. Move each concern into `foo/<concern>.rs` along with the unit tests
   that cover it.
3. Keep external caller paths unchanged via `pub use` / `pub(crate) use`
   re-exports at `foo.rs`.
