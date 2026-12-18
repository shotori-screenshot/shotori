# RFC 0001 · Desktop backends

The [NSH migration](startup.md#native-shell-capture) now uses connector
names and Win32 device names directly. The GPUI role contract below remains
available to the workspace editor and its tests.

**Implemented on Linux for capture, display identity, GPUI desktop roles, clipboard, window discovery and repeated region capture.** Tracked in [#95](https://github.com/shotori-screenshot/shotori/issues/95).
The [capture chapter](capture.md) describes the current implementation.

## Decision

Can a contributor supply a frozen desktop without reproducing the editor?
Start with one small desktop interface with three operations. Discover
metadata independently, freeze a batch with its own geometry, and resolve an
output identity into GPUI's UUID space. Select the native implementation at
build time. Inject a synthetic implementation in tests.

A frame needs a nonempty unique session key, signed logical origin, logical
size or a positive finite fallback scale, displayed physical dimensions,
orientation metadata and tightly packed upright RGBA8. Validate byte counts
with checked multiplication. Keep geometry-only pin records outside that
validation. Distinguish explicit denial from an unsupported operation and
preserve other native errors. A failed frame alone cannot prove denial.

## Ownership

```d2
# Each backend supplies identity and normalized frames. The editor and exporters share one implementation.
wayland: Wayland driver
mac: ScreenCaptureKit and AppKit
test: Synthetic driver
api: Desktop interface
layout: Display matching
editor: Shared session
png: Markup and export
wayland -> api
mac -> api
test -> api
api -> layout: identity
api -> editor: frames
editor -> png
```

The driver owns native buffer lifetimes, format conversion and
orientation. The shared boundary checks dimensions and storage
before a session can use the bytes. The GUI owns the wait for
display IDs because it knows when the event loop is running.

| Scenario | Expected behavior | Regression check |
| --- | --- | --- |
| Metadata available, capture unsupported | List outputs without attempting to freeze | `metadata_only_backend_can_place_a_pin_without_screen_capture` |
| Recording permission denied | Preserve the denial through the caller | `backend_preserves_denial_and_independent_capability_errors` |
| Monitor disconnected during startup | No substitute identity based on geometry | `backend_identity_matches_only_the_remaining_display` |
| One native frame fails | Retain other valid frames with diagnostics | `timeout_preserves_completed_outputs_only` |
| Empty batch or duplicate keys | Reject before constructing a session | `backend_checks_layout_and_frame_storage_before_editing` |
| Two monitors at 1× and 2× | Preserve one global logical selection | Decode the [80 by 40 PNG](export.md) |

An interactive surface requires a unique display ID. Revalidate the
startup layout before opening pins or scroll controls. A session-only
label cannot address a native output on another connection. Only the
non-interactive progress indicator permits automatic placement.

Run `cargo test -p scroll_capture unresolved_scroll_output` to check
that a missing target stops startup before any control window opens.

## Trade-offs and migration

A mandatory enumeration before capture adds a round trip and creates a
hotplug race. A single trait covering every desktop service would require
stubs for unrelated capabilities. Keep the first boundary small. Revisit
separate identity and discovery traits if a native permission model requires
different lifetimes. Preserve the existing CLI and single-display preview.

The first migration moved acquisition and connector hashing into the
[Wayland driver](capture.md), exercised the shared editor with synthetic
frames and compared native startup and pixels against the previous path.
The second migration moved GPUI layer-shell options for overlays, pins,
scroll controls and progress indicators into [desktop roles](startup.md).
The UI owns scene construction, hit geometry and teardown.
Keep that lifecycle independent from one-shot capture. A metadata-only
backend can place a file pin without acquiring a frame.

The third migration separated [clipboard ownership](exits.md) from
[window discovery](windows.md). Clipboard ownership must survive the
caller. Window discovery is one bounded query that the editor can abandon.
Both share the typed failures in `crates/platform/src/lib.rs`. The original
`capture::BackendError` path remains available.

The fourth migration gives [manual scrolling](scroll.md) a separate
`FrameSource`. The opener owns display and protocol setup. Each sample
pairs an output-local request with physical pixels. A shared coordinator
seeds the sheet and handles partial delivery. A desktop that supports
one-shot capture need not implement repeated acquisition.

The fifth migration isolates startup input, pointer pass-through, scene
ownership, effects and desktop diagnostics. Keep raw handles on the
owning side. A port can omit the startup producer and use local-only
pins. For repeated capture, test that scrolling reaches the underlying
application while the grip and preview still receive their own events.

The workspace enforces the dependency direction. The desktop adapter selects
the native driver. The editor coordinates the session. The driver depends on
`platform`, `system` and `pixels`. It cannot import the application. The independent
`stitch` crate takes pixels and limits without a desktop connection.
Build the backend alone with `cargo check -p wayland --no-default-features`
to check the acquisition path without GPUI.

Run `cargo test --workspace preview` for the optional producer and its
retirement signal, `cargo test --workspace surface` for role mapping and
`cargo test -p scroll_capture` for injected region sources.
Run `cargo test -p platform capture` for capability and storage errors,
`cargo test -p desktop display` for a disconnected display, and
`cargo test --workspace rectangle_crosses_mixed_dpi_outputs` for the synthetic desktop.
That last test injects frames through `capture_with`, selects across the
seam, adds a mark, decodes the exported PNG and checks the clean OCR crop.

For native regression checks, compare the same build profile on isolated
Sway. Check output JSON and an annotated secondary display at 1.25×.
Measure the untargeted single-display path separately with `SHOTORI_BOOT=1`.
Debug scenes bypass the preview. Alternate baseline and candidate runs,
discard a warm-up for each, and compare elapsed medians at capture, preview
commit, first overlay render and preview retirement.

## Next native integration

Implement `platform::driver::Platform` in a sibling driver crate.
Use `crates/wayland/src/driver.rs` as the reference binding and
`crates/wayland/src/capture/driver.rs` for display acquisition. Select
the implementation in `desktop::backend()` and scope its dependency to
the target in `crates/desktop/Cargo.toml`. The Linux driver owns the
little-endian SHM restriction. The desktop adapter rejects targets
without a registered driver.

File access, process management and picker transport are also needed
before a display is available. For a new OS, implement the three traits
in `crates/platform/src/system.rs` and select the implementation as
`System` in `crates/system/src/lib.rs`. Linux and macOS share `crates/unix_system/src/`.

| Area | Porting checklist |
| --- | --- |
| CLI and startup | Keep the legacy `wl_output_scale` JSON key for scripts. Enable the optional preview producer only after input handoff works. |
| Windows | Translate `SurfaceSpec` in `SurfaceBackend`. Verify display placement, keyboard ownership and drag release across outputs. An empty input region passes all pointer events through. |
| Pins | The defaults for `Platform::connect` and `connect_or_bind` keep scenes local. Supply a private session stream for forwarding. Acknowledge cross-process requests only after the scene applies them. Check whether pins must hide during file picking. |
| Exits | Supply a `ClipboardBackend` and a notification handler. Verify paste after exit, replacement, notification activation and cancellation of a late dialog. |
| Snapping and effects | Return session metadata and optional window snapshots within the deadline. Supply reversible native operations to the shared effects guard. |
| Scrolling | Implement `ScrollBackend::open_region` on the sampling worker. Pass wheel input through to the underlying application and keep the controls outside the sampled image. |

CI cross-checks `platform`, `pixels`, `image_codec`, `stitch`, `region_detect`,
`qr`, `cli` and `i18n` for macOS and Windows without a native driver. File
access stays in `fs` so a codec check needs no OS selection.

Run `cargo test -p platform mock_desktop` to exercise capability defaults.
Run `cargo test -p scroll_capture mock_driver` for the real coordinator
with a finite source and no display connection.

Before a native port, verify on hardware how display identity survives
reconfiguration, when permission prompts may run, and whether captured
content is already oriented. The [macOS driver](capture.md#macos-14-and-later) remains experimental.
