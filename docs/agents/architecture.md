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
| `shotori-nsh` | Native Shell capture-only executable, sharing the session and clipboard with the editor |
| `shotori`, `cli` | Process dispatch, command execution, benchmarks and argument vocabulary |
| `platform`, `desktop`, `wayland`, `macos` | Portable contracts, selected GPUI adapters, Win32, Wayland and macOS drivers |
| `system`, `unix_system`, `fs` | OS selection, Windows and shared Unix services, bounded file I/O and private storage |
| `pixels`, `image_codec`, `region_detect`, `stitch`, `qr`, `ocr` | Independently testable image and recognition engines without GPUI |
| `actions`, `annotation`, `settings`, `i18n`, `theme` | Shortcuts, canvas tools and rasterization, settings codec, translated labels and palettes |
| `model` | Session, placement, export and pin history |
| `clipboard`, `notification`, `launcher` | Clipboard policy, notification delivery, child launches and external links |
| `save_dialog`, `ocr_service`, `custom_action` | Save handoff, configured OCR and command execution |
| `ui` | Shared widgets, HUD, text editing, toolbar assets and component palette |
| `editor`, `pin`, `scroll_capture`, `settings_ui`, `tray` | Overlay and specialized windows, each owning its lifecycle |
| `gpui_tray_compat` (package `gpui-pre`) | Temporary re-export of upstream GPUI for gpui-tray 0.3 |
| `vptr`, `scrollprobe` | Developer-only input and capture probes |

GPUI Kit 1.0 uses upstream `gpui` 0.3 via its historically named
`gpui-pre` feature. Keep `gpui-tray` on the same engine. Until its
manifest accepts upstream GPUI 0.3, the workspace patches its old
package name to a local re-export. Remove the patch and compatibility
crate together when updating the tray dependency. Check with
`cargo tree -i gpui` and `cargo tree -i gpui-pre`.

Selected dependency paths follow. Arrows point to imported packages.

```text
shotori → editor → scroll_capture → pin → ui → model → platform → pixels
                 → custom_action → ocr_service → ocr → fs
                 → save_dialog → clipboard → desktop → {wayland, macos} → platform
                               → notification → desktop
shotori → settings_ui → ui → theme → settings → actions, annotation, i18n
settings → fs → system → unix_system → platform
shotori → tray → launcher → notification
model → region_detect, stitch, image_codec
scrollprobe → wayland, platform
```

`desktop` selects the native backend and enables its optional GPUI integration.
On Windows, `desktop::win32` and `system::win32` implement the two
contracts directly. Call `desktop::initialize()` before spawning workers
so GDI, DWM and GPUI share the same DPI awareness.
The model takes normalized frames and snap rectangles from `platform`.
`scroll_capture` prepares its UI channels before opening controls, defers
the worker until overlay teardown and feeds the sampled regions to `stitch`.
The worker snapshots the selection before each native copy. Keep locks out
of the driver. `desktop::effects` scopes restoration to a freeze or scroll
session. The driver supplies native changes and timing capabilities.
The shared UI never imports the editor or the settings window.
Import each exit directly. Keep window registration and deferred quit in
`desktop::lifecycle`, shared by the tray, scroll controls and editor.
`save_dialog` owns pending pixels and picker policy. `ocr_service`
combines settings and delivery with the standalone `ocr` engine.
Keep clap types in `cli` and `shotori`. Translate tool and settings page
arguments to `ShapeKind` and `Section` at startup. Only the executable
handles theme printing and process exit.

`settings::current()` returns an owned `Arc<Settings>` snapshot. Keep it
alive while borrowing fields. The settings editor uses its own working copy.
`ui::labels` supplies the `Label` and `OcrLabels` presentation traits.

### Adding a desktop backend

Start with the [desktop contracts](platform-and-exits.md#desktop-backend-contract).
There are two integration points because configuration and file access
must also work in CLI processes with no display connection.

- Implement `platform::driver::Platform` on a native driver. Select it in
  `desktop::backend()`. The opaque return type exposes only the contracts
  and binds the frontend types to GPUI. Keep the target dependency in
  `crates/desktop/Cargo.toml`.
- Implement `DirectoryBackend`, `ProcessBackend` and `DialogBackend` for
  a native type in an OS module or sibling OS crate. Re-export it as `System` in
  `crates/system/src/lib.rs`. Linux and macOS share `unix_system`. Keep platform-specific
  dependencies and conditional compilation out of feature crates.

Explicit CLI exports with `--screen` or `--window` require a resolved
target. Propagate discovery errors instead of substituting the first
display. Interactive startup can still leave selection to the user.

The editor follows this sequence.

1. `main.rs` starts the window snapshot query before capture. The GUI and
   `commands.rs` use `capture_all_outputs_with_effects`. The `outputs`
   command and file pin placement can call `probe_outputs` independently.
2. A single untargeted capture can start `crates/desktop/src/preview.rs` via `crates/editor/src/fast_select.rs`
   while GPUI initializes. Both share an `Arc<Capture>`. After the first
   event-loop pass, `crates/desktop/src/display.rs` pairs frames with GPUI displays.
   Install the matched layout once per GPUI app. Pins consume its geometry.
   Scroll controls look up the capture output by name even on mirrored displays.
3. `ScreenshotSession` owns global logical selection and annotations.
   `crates/model/src/session/export.rs` crops and composites the frozen frames.
   `crates/model/src/export.rs` encodes the result for the chosen exit.

Keep role policy and the open sequence in `desktop::surface`. The native
driver maps a `SurfaceSpec` to window primitives in `crates/wayland/src/surface.rs`
or `crates/desktop/src/win32/surface.rs`.
The views own hit geometry and apply incoming requests. Keep the pin protocol
in `desktop::pin`, session transport in `crates/wayland/src/ipc.rs` and
session metadata in `crates/wayland/src/diagnostics.rs`.

Follow [RFC 0001](../rfc/src/0001-desktop.md) for target selection,
the remaining native integrations and regression tests. Use the
[headless guide](../headless-e2e.md) for Wayland verification.

### Boundary rules

- Keep actions independent of their consumers. Declare actions in
  `crates/actions/src/lib.rs` and handle them on the focused window.
- Share BGRA conversion through `annotation::render_image`. The model
  and annotation caches must not depend on widget assembly.
- Keep native discovery in the driver. A session can be tested with
  `platform` test fixtures without selecting a desktop backend.
- The OCR engine takes a model id, orientation policy and optional
  config path. Settings lookup and result delivery belong in `ocr_service`.

## 2. Multi-Process Execution Model

Shotori intentionally uses short-lived processes plus detached child
entry points rather than one monolithic background daemon:

| Entry Point | Dispatch Path | Lifecycle & Why |
| --- | --- | --- |
| `shotori` / `shotori gui` | `clap` → `main.rs` | **Run-and-exit capture session.** Loads `settings.toml`, `theme.toml`, and locale once at startup (`init`), freezes screens via `wlr-screencopy`, opens one layer-shell `Overlay` per output, runs one exit, and terminates. No live config reload is needed or wanted. |
| `shotori full \| ocr \| qr \| outputs` | `clap` → `commands.rs` | Non-interactive CLI pipelines (capture/decode/stdout/file/clipboard) that exit on completion. |
| `shotori pin` (or Pin exit) | `clap` / in-process transition | Keeps layer-shell pin surfaces alive across outputs (`crates/pin/src/`) until the last pin closes; also dispatches `--clipboard`, `--restore`, `--unlock`, `--toggle-hide`, `--close-all`, and the regular-toplevel `shotori pin --history` manager (`crates/pin/src/pin_history.rs`). |
| `shotori settings` | `clap` or `launch_detached("settings")` | **Regular Wayland toplevel** (`crates/settings_ui/src/`). Writes every toggle/edit straight through to `settings.toml` / `theme.toml`; the next capture session picks changes up. |
| `shotori tray` | `clap` → `tray.rs` | Resident `StatusNotifierItem` process (`gpui-tray`). Spawns fresh `shotori` child sessions via `launch_detached` and reaps them on a helper thread to prevent zombies. |
| `shotori --notify ...` | `argv[1]` pre-`clap` in `main.rs` | Re-exec'd child owning D-Bus notification lifetime + action callbacks ("View image", "Open text") after the parent overlay exits. Calls `i18n::set(settings::load_language(false))`. |
| `shotori --file-dialog ...` | `argv[1]` pre-`clap` in `main.rs` | Path-only picker with the parent locale and a two-minute deadline. Only the parent writes user files. |
| `shotori --clipboard-daemon ...` | `argv[1]` pre-`clap` in `main.rs` (Linux) | Re-exec'd Wayland clipboard seat owner (`wlr-data-control`) that serves paste requests until another client replaces the selection. |
| `shotori --bench` / `--perf` | `argv[1]` pre-`clap` in `main.rs` | Release-build microbenchmarks (`bench.rs`) and feature-gated E2E latency/RSS suites (`perf.rs`). Matched before `clap` because trailing arguments are suite-specific. |

## 3. Coordinate Spaces & Scaling Contracts

Confusing coordinate spaces is the #1 source of multi-monitor bugs. Every
function boundary must know which of the three spaces its numbers inhabit:

1. **Desktop-global logical `Pixels`** (`Point<Pixels>`, `Bounds<Pixels>`):
   - Used by `ScreenshotSession`, `Selection`, `Shape` (`annotation.rs`),
     `desktop::display::Output`, and cross-monitor window snap rects.
   - Pointer state (`session.pointer_global`) lives here.
   - Convert output-local coordinates via `session.to_global(output, p)`
     and back by subtracting the output's global origin.
2. **Output-local logical `Pixels`**:
   - Used inside a single `Overlay` window's GPUI element tree, window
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

1. Declare the GPUI action in `crates/actions/src/lib.rs` (`gpui_kit::actions!`).
2. If user-rebindable, add `("<id>", "<default_chord>")` to the
   matching table in `crates/actions/src/lib.rs` (`CAPTURE_KEYS`, `SELECTION_KEYS`,
   or `ANNOTATION_KEYS`) AND to `CONFIGURABLE_KEYS`, and give
   `overlay_action` an arm building it. `tests::registry_ids_have_bindings`
   checks the registry. Keep `escape` and `enter` in `RESERVED_KEYS`.
   Register fixed canvas operations in `canvas_keys!` so both editors
   and TOML validation warn on overrides. Keep replaceable aliases in
   `bind_fixed_annotation_keys`.
2b. Add a `key_label` arm in `crates/settings_ui/src/keys.rs` (and include any new
   group table in `KEY_GROUPS`) plus the `settings.keys_page.<id>` entry
   in `locales/ui.yml` (`en` + `zh-CN`); `every_configurable_key_has_a_localized_label`
   and `key_groups_cover_every_configurable_key` fail without them.
3. Bind the keystroke in `main.rs` (via `actions::KeyBinding` /
   `parse_keystroke` path) and wire the handler on `Overlay`
   (`crates/editor/src/overlay.rs` / `exits.rs`), **not** on `App::on_action`.
4. If exposed on the toolbar, add the variant to `ToolbarButton` in
   `crates/settings/src/toolbar.rs`, wire its icon/dispatch in
   `crates/ui/src/toolbar/buttons.rs`, and add UI labels/tooltips in `locales/ui.yml`.
5. Mirror the key in [`docs/settings.example.toml`](../settings.example.toml)
   under `[keys]` (and `[toolbar] items` comment if applicable).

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
3. Wire the control into the matching `crates/settings_ui/src/*_page.rs` module
   using `persist` (write-through, no Apply/OK button) and localized
   strings in `locales/ui.yml`.
4. Document the key and valid values in
   [`docs/settings.example.toml`](../settings.example.toml).
5. Add unit tests for default, valid parse, invalid fallback, and
   unknown-key round-trip.

### Adding a CLI Flag or Subcommand

1. Define clap structs/enums in `crates/cli/src/lib.rs` (respect existing
   `ArgGroup` mutual-exclusion groups such as `"target"`).
2. Implement non-GUI execution in `crates/shotori/src/commands.rs` (or pre-selection
   plumbing in `main.rs` + `crates/model/src/session/preset.rs` for `gui`).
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
