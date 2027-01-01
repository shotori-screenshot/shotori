# Platform Capture, Window Snapping & Desktop Exits

Read before modifying `crates/platform/`, `crates/wayland/`, `crates/desktop/src/`, `crates/clipboard/src/lib.rs`,
`crates/save_dialog/src/lib.rs`, `crates/ocr/src/lib.rs`, `crates/qr/src/lib.rs`, `crates/notification/src/lib.rs`, or
`crates/tray/src/lib.rs`.

## Windows

Follow the [Windows packaging guide](../windows-build.md) for the MSVC
toolchain and SDK. Use `cargo build --locked -p shotori` to omit Wayland
development tools. The pinned ONNX Runtime download targets MSVC.
Check runtime behavior on Windows after cross-compilation. Keep the ZIP
payload and WiX file list in sync, including app-local runtime DLLs.

When changing [process startup](../../crates/system/src/win32.rs), check
both [thread handle paths](../rfc/src/exits.md#windows-services).
Windows CI tests the fallback with `cargo +1.97.0 test --locked -p system win32`.

Keep GDI capture and DWM discovery on the same logical layout. Match the captured device name directly. Native popup placement uses the
monitor handle, while the editor uses the logical coordinates in the
frame. Pins are process-local. The clipboard transfers PNG/DIB, text or
CF_HDROP file lists to Windows and needs no resident child. Native
notification actions are unavailable.

For [recording](../rfc/src/record.md), match WGC, D3D11 processing and the
Media Foundation hardware transform to one adapter. Keep the worker MTA
alive through drain. Exclude every HUD and border HWND before capture.
Only the recording stop channel uses a session-local named event.

## macOS

See [capture on macOS](../rfc/src/capture.md#macos-14-and-later).
Keep AppKit window operations on the main thread and keep borrowed
Rust buffers out of asynchronous ScreenCaptureKit callbacks.
For [recording](../rfc/src/record.md), route sources through
`desktop::record::open`. The macOS CLI and editor pull hardware-encoded H.264 from
`macos/src/record.m` through `macos::record`. Keep raw frames in native
storage and release callbacks before process exit. File copy offers an
NSPasteboard file URL. Share `unix_system::ipc` with Wayland for recording
only. Keep pins local to each Mac process.

## 1. Screen Capture & Pixel Normalization (`crates/wayland/src/capture/`)

### Desktop backend contract

The driver implements `Platform` from `crates/platform/src/driver.rs`.
The reference binding is `crates/wayland/src/driver.rs`. Native paths
below are relative to `crates/wayland/src/` unless qualified.

- Window roles and pointer events belong to the NSH host.
- `Platform::connect` only probes an owner. Only `connect_or_bind` may elect
  one. Both default to local-only operation. A transport provides
  private streams and listener ownership. The shared pin adapter owns framing,
  validation and the acknowledgement after scene acceptance.
- `Platform::snapshot` defaults to
  unsupported discovery.
- `platform::mock::MockPlatform` is available with `test-support`. The
  mock source disconnects after the first sample. The real scroll worker
  must preserve the partial image when this happens.

- `capture::DesktopBackend::outputs` reports lightweight `OutputInfo`.
  `freeze` returns its own layout and pixels in one operation. Never
  require a preliminary probe or join snapshots by list index. The
  Wayland implementation in `capture/driver.rs` preserves the dedicated
  connection and concurrent frame requests.
- A frame name is a unique, nonempty key within a freeze. Use the same
  name for discovery and capture of a connected display. Fallback names
  for unnamed outputs carry `OutputIdentity::SessionOnly`. They can label
  a one-shot frame but cannot match an independent display connection.
  Never place an interactive surface without a matched display. Verify
  the ID again before opening a pin board or scroll frame.
- Use signed global logical origins, positive logical sizes in displayed
  orientation, and physical dimensions after applying rotation/reflection.
  Supply tightly packed top-down RGBA8, with no native stride or pending
  transform. `transform` records the orientation already applied. Supply
  the true logical size for fractional DPI. `scale` is a positive finite
  fallback. Crop ratios come from physical and logical dimensions.
- Call `capture_with` to validate the batch before constructing a session.
  A backend may omit failed outputs. An empty batch, ambiguous identity,
  malformed geometry or invalid byte count fails the call. Use
  `DisplayGeometry` for pin placement without full-screen buffers.
- Return `BackendError::PermissionDenied` for an explicit denial and
  `BackendError::Unsupported` for an unavailable operation. Callers can
  use `anyhow::Error::downcast_ref` or print the error chain. Preserve
  other native errors. A failed screencopy event alone cannot establish
  denial. Discovery can work without the screencopy protocol.

### Wayland implementation

- A Wayland recording source may go idle after an early repaint. Keep
  the latest matched buffer and crop until replacement, idle or final drain.
  Resume invalidates old requests. Renew the ext session or ask wlr
  for one immediate copy so a paused repaint cannot exhaust all damage.

- **Wayland protocol state machine (`capture/wayland.rs`)**:
  - Uses `zwlr_screencopy_manager_v1` + `wl_shm` + `zxdg_output_v1`.
  - **`v3+` `buffer_done` gate**: `zwlr_screencopy_frame_v1` v3 sends
    multiple buffer announcements (shm + dmabuf) terminated by
    `buffer_done`. Never issue `copy` before `buffer_done` on v3+, and
    guard with `copied: bool` so duplicate buffer batches never copy
    twice.
  - Dedicated capture and clipboard queues share `crates/wayland/src/wayland_wait.rs`.
    Each setup sync has a 3 s deadline. Flush requests again after
    dispatch because a buffer event can enqueue the copy that unblocks
    the compositor. A 10 s one-shot deadline drops unfinished frames
    individually. Long capture has a 2 s per-frame deadline and destroys
    the frame proxy on both success and failure.
  - **One-shot buffer lifetime**: request all outputs together. Close the
    dedicated connection after the frames finish. Consume each mapping in
    `FrameState::into_rgba` before rotating, so a quarter-turn does not
    retain a third full frame (~32 MiB at 4K). Failed frames release their
    mappings immediately.
  - **Logical vs physical output geometry**: `zxdg_output_v1` provides
    true logical position and logical size (with fractional scale and
    transform applied); `wl_output` only reports integer `ceil` scale and
    unrotated mode size.
- **Format swizzling & rotation (`capture/shm.rs` and `crates/pixels/src/lib.rs`)**:
  - Shotori targets little-endian Linux. The crate rejects other targets
    explicitly because of Wayland dependencies and native pixel swizzles.
  - Asymmetric matrix tests cover all eight output orientations. A headless
    Sway run with a four-color background verified all four reflections
    against their unreflected counterparts. The pure quarter turns use
    inverse rotations. Each reflected transform is its own inverse.
  - **`wl_shm::Format` byte-order trap**: format names describe pixel
    MSB→LSB words, so on little-endian hosts `Xrgb8888`/`Argb8888` sit in
    memory as `B, G, R, X/A`, `Bgr888` as `R, G, B` (3 bpp, announced by
    wlroots GLES2 when `GL_IMPLEMENTATION_COLOR_READ_FORMAT == GL_RGB`),
    and `Rgb888` as `B, G, R` (and `wl_shm::Format` uses ordinals `0`/`1`
    for `Argb8888`/`Xrgb8888` and DRM fourccs for everything else).
  - **Fail soft on unsupported formats / bad strides**: `shm_bytes_per_pixel`
    is the single allow-list shared by `capture/shm.rs`,
    `capture/wayland.rs`, and `crates/wayland/src/scroll.rs` — supporting
    32-bit (`Xrgb8888`, `Argb8888`, `Xbgr8888`, `Abgr8888`) and 24-bit
    (`Bgr888`, `Rgb888`). Unsupported 10-bit/HDR shm formats (e.g. KWin
    HDR) or malformed compositor strides are skipped during v3 buffer
    negotiation (or return `Vec::new()` in `convert_to_rgba`) so callers
    skip the frame/output cleanly instead of scrambling channels or
    panicking inside the Wayland event loop.

## 2. Display Matching

Use the GDK connector, Win32 device name or CoreGraphics UUID in
`crates/shotori-nsh/src/{linux,windows,macos}.rs`. Legacy Wayland output
geometry may report (0, 0) on every screen. Never infer identity from
origins, monitor order or shared dimensions.

## 3. Compositor Window Snapping (`crates/wayland/src/windowsnap/`)

Wayland exposes no cross-client window tree protocol, so Shotori queries
per-compositor IPC sockets. `windowsnap/linux.rs` tries advertised providers
in order until the first successful reply, including an empty desktop.
Use `SnapshotQuery::start_with` for a new worker-safe provider. Preserve
typed failures in `finish_result` and manual selection fallback in `finish`.

| Compositor | Env Trigger | Mechanism & Schema Rules |
| --- | --- | --- |
| **niri** | `NIRI_SOCKET` | `niri-ipc` crate. Filters `Workspace::is_active`, requires `tile_pos_in_workspace_view: Some(...)` (floating windows on all versions; tiled scrolling columns since upstream `niri#4711`), and clips rects to `output.logical` bounds — never guess tiled rects from pixel edges. |
| **sway** | `SWAYSOCK` | i3 IPC `GET_TREE` over Unix socket, parsed tolerantly with `serde_json::Value`. |
| **Hyprland** | `HYPRLAND_INSTANCE_SIGNATURE` | `j/clients` over Unix socket, parsed tolerantly with `serde_json::Value` (schemas drift across releases; rigid `#[derive(Deserialize)]` structs break). |
| **Umbriel** | `UMBRIEL_SOCKET` or `$XDG_RUNTIME_DIR/umbriel-$WAYLAND_DISPLAY.sock` | Use `outputs` for focus and clipping, `windows` for visible global logical rectangles and `focused-window` for the seat ID. Each request needs a fresh connection. Workspace-local focus cannot select the CLI target. Ignore inherited host sockets on Umbriel. |
| **Other compositors** | — | Returns `None` silently; hover/click degrades cleanly to smart-region / manual drag. |

All backends return `SnapRect` in **desktop-global logical coordinates**.
The overlay starts `SnapshotQuery` alongside screencopy. Its one-second
startup budget starts at dispatch, including time spent freezing outputs.

### AT-SPI2 controls

Keep the full compositor snapshot for semantic anchoring and occlusion
even with `capture.window_snap = false`. Only selectable windows belong in
the editor snapshot. `capture.a11y_region` controls Linux semantic queries,
and `smart_region` independently controls pixel analysis. Never enable the
desktop accessibility bus on behalf of a settings viewer.

### Repeated region sampling

- Implement `ScrollBackend::open_region`. Open and
  release the source on the scroll worker. The shared worker holds the
  effects guard and samples the selection before each copy.
- Validate each `FrameSource::capture_region(rect)` request against the output. Return its exact geometry
  and displayed RGBA bytes together via `platform::scroll::RegionFrame::new`.
  Never query the UI's current rectangle to interpret a completed copy.
- `session::run` owns the initial scale and sheet limits. Keep manual
  input pass-through in the window integration. See the
  [worked example](../rfc/src/scroll.md).

### Compositor Transparency & Blur Guard

`crates/system/src/effects.rs` owns custom hooks, mode dispatch and restoration.
Only automatic compositor changes belong to `crates/wayland/src/effects.rs`.

- Ordinary screenshots freeze the desktop as displayed. They never enter the guard, run scroll hooks or wait for effects to settle.
- Only long screenshots use `[scroll] transparency_mode` (`auto` | `custom` | `off`, default `auto`). `scroll_capture::prepare_for` passes the selected output and rectangle to `desktop::effects::enter` and keeps the guard alive until sampling ends, including cancellation and failure.
- Built-in `auto` mode only touches compositors whose prior state can be restored cleanly: **Hyprland** (`j/getoption` + `keyword` over the shared `windowsnap::hyprland::ipc_request` socket), **niri** (`ToggleWindowRuleOpacity` on visible active-workspace windows — intersecting the scroll selection — toggled back symmetrically), **Umbriel** (a temporary output-specific `window_rule` via IPC, restored before posting the terminal event if the override still matches), and **KDE KWin** (session D-Bus `org.kde.KWin /Effects` `isEffectLoaded`/`unloadEffect`/`loadEffect("blur")`).
- `custom` mode runs user hooks via `/bin/sh -c` with a 3 s timeout; scroll-capture hooks also receive `SHOTORI_SCROLL_OUTPUT` / `SHOTORI_SCROLL_{X,Y,W,H}` env vars.

## 4. Selection Exits & Resident Helpers

### Clipboard (`crates/clipboard/src/lib.rs`)

- Select a `ClipboardBackend` independently from screenshot capture.
  Implement only supported operations. Never retain borrowed image data
  beyond the call. Dispatch optional child entry points via `clipboard::run_helper`. Keep Linux child and protocol code in `crates/wayland/src/clipboard.rs`.
- Wayland requires a live `zwlr_data_control_source_v1` owner to serve
  paste requests. `copy_image` (`image/png`) and `copy_text`
  (`text/plain;charset=utf-8`) spawn `shotori --clipboard-daemon <mime> [--file-uri]`
  via `Command::new(current_exe())` (never `fork()` inside a
  multithreaded GTK process) and pipe bytes over `stdin`.
  The daemon writes status 1 to stdout after the selection roundtrip.
  Status 2 reports unavailable data control. EOF and unknown bytes fail.
  Clipboard and notification children use `crate::reap_child` so resident
  pin windows can collect them without blocking the UI.
- When `[export] clipboard_file_uri = true` (opt-in, default `false`),
  `system::clipboard_files` manages unique paths and retention.
  `copy_image` passes `--file-uri` so the daemon also writes the PNG to
  a private `0600` file under `$XDG_RUNTIME_DIR/shotori/clipboard/`
  (`0700`) and offers `text/uri-list`, allowing X11/Xwayland clients
  that lack `INCR` support to paste large screenshots without polluting
  `text/*` clipboard managers for everyone else.
- `Event::Send` streams payloads on a dedicated worker thread using a
  `poll(POLLOUT)` loop (`write_all_nonblock`), never synchronous
  `File::write_all`: wlroots' Xwayland bridge passes an `O_NONBLOCK`
  pipe fd, so bare `write_all` fails with `EAGAIN` after the first
  64 KiB pipe buffer and truncates large PNG pastes.
- `clipboard` specifies the ordered format preferences.
  `read_clipboard` reads `image/*` or UTF-8 `text/plain*` offers via
  `zwlr_data_control_device_v1` + `std::io::pipe` (capped at `128 MiB` and 10 s) to
  power `shotori pin --clipboard` and `Ctrl+V` paste-as-pin. Compare
  media types case-insensitively but echo the exact advertised string to
  `receive`.
- Error reporting distinguishes missing `WAYLAND_DISPLAY` from a
  compositor lacking `zwlr_data_control_manager_v1`.

### Save Flow (`crates/save_dialog/src/lib.rs` & `crates/model/src/export.rs`)

- **Portal dialog path** (`auto_save = false`):
  1. Return the selected crop from `shotori_nsh::edit` after closing all native windows.
  2. On Unix the command runner starts a `--file-dialog` child
     after the loop returns. Linux saves use the portal through ashpd
     with a Zenity fallback. A successful selection returns only a path.
     The parent encodes PNG/JPEG/WebP, notifies
     and optionally copies the result.
- Screenshots, pins, history and settings share `crates/save_dialog/src/picker.rs`.
  On macOS `shotori_close` flushes the CoreAnimation transaction after
  `[w close]`; window ordering only commits when the run loop spins, and
  the parent blocks waiting for the picker child, so an unflushed
  full-screen overlay would stay above the dialog until the 120 s timeout.
  The parent stops the picker process group after 120 s and discards
  any late reply. Pin boards restore visibility on every completion,
  including cancellation and worker startup failure. Path bytes travel
  through an anonymous file so neither UTF-8 nor pipe capacity is assumed.
  The UI supplies a localized `DialogRequest` with the preferred filter first.
  Keep Unix native picker code and child transport in `crates/unix_system/src/dialog.rs`.
  Preserve the distinction between `Ok(None)` and a picker error all the
  way through delivery. Only cancellation permits discarding a recording.
  Use `save_dialog::video` for editor recording destinations. Check the
  final extension before the MP4 fast move. Check explicit destinations
  with `platform::system::replacement_metadata` before replacing an entry,
  including after a cross-device copy. Both the HUD and CLI use
  `save_dialog::gif` to convert the temporary MP4 after capture stops.
  For both MP4 and GIF, wait for the file offer to succeed before deleting
  the source or pruning older clipboard recordings. Both formats share
  one ten-file retention limit. Use only a sealed recording prefix for
  partial delivery. An unverified file stays in place for manual recovery.
  Use `RecordOutput::Generated` for timestamped CLI files. Leave the
  synced MP4 staged until the CLI can claim a unique final name and
  report the same path to the user and the clipboard.
- `crates/unix_system/src/process.rs` also owns process-group cleanup for custom actions
  and compositor hooks. Desktop openers may exec a user's viewer directly.
  Wait up to 5 s for launch errors and hand longer lifetimes to a reaper.
- **Direct save** (`[export] auto_save = true`) or
  `SHOTORI_DEBUG_SAVE_PATH`: writes directly without opening the portal
  and supports `keep_open_after_save`.
  A remembered picker directory must never redirect an automatic save.
  After teardown use `complete_pending` for one-shot screenshots. Scroll
  and recording controllers survive a failed offer. Keep the finished
  image or MP4 until the user retries, saves or discards it. A scroll
  sheet can still be pinned. Stop sampling before these actions. Keep
  the sheet until the pin host signals acceptance. A failed picker or
  pin setup returns to the frozen controls without restarting capture.
  If reopening those controls also fails, use `notification::recover_image`
  and report the private PNG path with the original error.
  Use `save_interactive` for collages so the strip retains its own draft.
  A failed write allows another picker choice. Explicit cancellation ends
  the attempt. Remember a picker directory only after publication.
  Stage image bytes beside the destination. Use no-clobber publication for
  generated names and implicit extensions. Replace only explicitly named
  writable regular files.
  Resolve the preferred image encoder with `ExportFormat::for_dimensions`
  before generating a name, filter or implicit extension.

### External input limits (`fs` and `image_codec`)

- CLI image paths must resolve to regular files. Use `-` for stdin.
- CLI images, clipboard images and custom action results share a 128 MiB
  encoded ceiling and a 256 MiB decoded pixel budget. The decoder checks
  both native bytes and RGBA expansion before allocating the output.
  These limits apply per image and do not bound total process memory.
- Both history stores allow 520 MiB encoded PNGs for the 512 MiB
  long-capture budget. Each dimension is capped at 80,000 pixels.
- Settings, action manifests, custom OCR configs and history indexes have
  a 2 MiB read limit. A failed read must not trigger a rewrite or orphan sweep.
- Keep all screenshot and pin mutations in the shared
  [history transaction](../rfc/src/exits.md#history-transactions). Lock the
  permanent file through publication and targeted cleanup. Keep pin IDs
  stable when the backing PNG changes. Never unlink the lock on Clear.
- Custom commands are trusted local scripts. JSON image fields accept
  regular files, including symlink targets. See `docs/settings.example.toml`.

### On-Device OCR (`crates/ocr/src/lib.rs` & `crates/shotori-nsh/src/panels.rs`)

- Runs `rapidocr-core` (`PP-OCRv5` / `PP-OCRv6` presets or user
  `[ocr] custom_config`, documented in
  [`docs/ocr-custom-model.md`](../ocr-custom-model.md)).
- On Linux keep the thread-local C numeric locale around both lazy engine
  creation and inference. GTK adopts the desktop locale and ONNX Runtime
  parses decimal constants using `strtof`. A decimal comma can silently
  turn a valid detection into an empty result.
- The Wayland recognition indicator lives in `shotori-nsh/src/linux/ocr_osd.rs`.
  Windows and macOS share the NSH panel in `pins/popup.rs`. Capture releases
  the overlay before starting the worker. Pin hosts display a separate
  indicator until the last OCR job finishes. Keep both indicators click-through
  and dismiss them on success, empty text and errors.
- Load ONNX Runtime only on OCR requests. Use an explicit absolute
  `ORT_DYLIB_PATH`, a distro installation (`system-onnxruntime`), or a
  verified versioned library under `$XDG_DATA_HOME/shotori/ocr-models`.
  Setup or CLI `--download` is required before fetching missing components.
  Custom model users need only the runtime. Never pass an unchecked cached
  path to the loader. For a version bump verify all official release
  archives with `SHOTORI_ORT_FIXTURES=/absolute/archive/dir cargo test -p ocr verify_published_archives -- --ignored`.
- **Download & init invariants**:
  - Downloads run on a dedicated OS thread (`reqwest::blocking` panics
    inside an async executor), hold a cross-process lock, verify
    SHA-256 digests, and install atomically via temp files. Built-in model
    downloads require HTTPS including redirects. Recheck the active
    pipeline's hashes under the same lock before initializing the engine.
  - Engine `OnceLock` caches **only** `Ok` instances — initialization
    errors surface to the user and leave `OnceLock` unset so retries
    succeed after fixing files or finishing downloads.

### QR Code Scanner (`crates/qr/src/lib.rs`)

- Uses `rqrr` on cropped RGBA8 buffers:
  1. Alpha-composites transparent pixels over white before luma
     conversion.
  2. Pads a `16px` white border (`QUIET_ZONE_PX`) so tight crops touching
     finder patterns still decode.
  3. Retries on **inverted luma** (`255 - y`) when the normal pass finds
     nothing, because `rqrr` only binarizes dark-on-light modules.

### Desktop Notifications (`crates/notification/src/lib.rs`)

The service selects localized labels and opens the target on activation.
`crates/wayland/src/notification.rs` implements `NotificationBackend`
and owns the D-Bus request, escaping, action wait and watchdog.

- Spawns detached `shotori --notify <summary> <body> [image] [open_path]`
  (`org.freedesktop.Notifications` over D-Bus) so `cx.quit()` never
  cuts off delivery or action clicks ("View image", "Open text").
- Parent translates `summary`/`body` up front and writes raw PNG bytes
  (zero parent downscale work); the child decodes/downscales thumbnails
  (`256px` max) and sweeps cached previews older than 24 hours.
  Keep the notification directory private (0700). Stats, manual clearing
  and expiry share `is_transient_cache_entry`, including action text.
  Notification summaries are plain text. Escape markup in the body.
- Missing/failing notification daemons log/ignore silently — notifications
  must never fail a capture exit.
- On macOS, the [Rust backend](../../crates/macos/src/lib.rs) calls
  [`shotori_notify`](../../crates/macos/src/native.m) to post through
  `UNUserNotificationCenter` under Shotori's bundle ID (`top.mengh04.shotori`).
  The disposable `--notify` helper waits on semaphores for the authorization
  and delivery callbacks because it has no running NSApplication; the
  system daemon retains the request after the helper exits. First use
  prompts for notification permission. Binaries without a bundle identity
  (development `cargo run`) report an error in the notification helper.
  Run Shotori.app to test banners.

### System Tray (`crates/tray/src/lib.rs`)

- `shotori tray` acquires an OS single-instance lock, runs under
  `QuitMode::Explicit` (zero windows), and installs its native menu via
  NSH `desktop::set_tray`. The quit item calls `desktop::quit`. On macOS a
  bundled launch without a subcommand selects this mode so Finder and
  login-item starts stay in the menu bar. macOS omits `on_click` so AppKit
  opens the tray menu on either mouse button; other desktops keep the
  primary click launching `capture`.
- `desktop::login` owns per-user tray registration. Linux XDG and Windows
  HKCU Run need an explicit `tray` argument. macOS registers the main app
  through SMAppService. Keep pending approval distinct from disabled.
  Read registration on focus, apply changes only on explicit toggle,
  and restore the previous registration if saving fails.
- The tray polls `settings.toml` metadata (parsing only after a change) and
  rebuilds its menu and tooltip when the language setting changes in the
  separate settings window, so the resident process picks up the new locale
  without a restart. The tray skips the watcher under `--no-config`.
- Menu actions launch isolated `shotori capture` or `shotori settings`
  processes via `crate::launch_detached`, which spawns a lightweight
  `child.wait()` reaper thread so long-lived tray sessions never leak
  zombie processes. Settings and Quit carry NSH `MenuItem::shortcut`
  accelerators (`mod+,`, `mod+q`): macOS maps them to NSMenuItem key
  equivalents and AppKit aligns them on the trailing edge, GTK does the
  same for Linux menus.
- On Windows and macOS, `tray/src/hotkeys.rs` registers `[tray_keys]` on
  the native event-loop thread via NSH. Dispatch on the engine thread
  through the same `invoke` as the menu. Keep overlay `[keys]` separate.
  On Wayland, configure command bindings in the compositor.

## Recording control

Use `desktop::record::stop::StopChannel` for recording stop requests in
the HUD, CLI and portal. Poll with nonblocking streams and keep partial
requests across ticks. Hold accepted peers through automatic delivery
and release them before any interactive picker or retry. Other protocols
can still use blocking accepted streams with inactivity timeouts.

## Optional Linux recording pipeline

Keep portal selection ahead of the Wayland output probe. The CLI owns
stop IPC, signals and file delivery. `desktop::record::portal` owns the
restricted PipeWire remote, cached restore token and GStreamer VA session.
See [recording](../rfc/src/record.md) for runtime plugins and acceptance.
