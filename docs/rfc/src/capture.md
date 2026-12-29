# Freezing the desktop

A display name connects three views of an output. The capture connection
owns pixels, the session owns desktop coordinates, and the native host owns a window
destination. Two displays can both report an origin of (0, 0) through
legacy geometry. Matching by that origin can put both overlays on one panel.

```d2
# Capture and the native host discover the same output independently. Connector identity pairs the frame with its window.
lhs: Capture connection
rhs: the native host connection
frame: Frozen RGBA frame
display: the native host display
pair: Match by connector name
overlay: Output-pinned overlay
lhs -> frame
rhs -> display
frame -> pair: name
display -> pair: name
pair -> overlay: monitor
```

The two connections can enumerate displays in opposite orders. Suppose
the frame list starts with DP-1 while the native host lists HDMI-A-1 first. Pairing
the first entries would swap the desktop images. The identity join above
works even when the panels have the same resolution and scale.

## What a backend supplies

`crates/desktop/src/lib.rs` selects the native driver at compile time. The
two operations on `DesktopBackend` have independent callers.

| Operation | Result | Consumer |
| --- | --- | --- |
| `outputs` | Metadata in displayed orientation | CLI listing and [pin layout](pins.md) |
| `freeze` | Owned frames with their own layout | [Selection](selection.md) and [export](export.md) |


`capture_with` calls only `freeze`. Each frame carries a unique nonempty
name, a signed global logical origin and a positive logical extent.
When the extent is missing, divide physical dimensions by the finite
positive scale. Validate tightly packed top-down RGBA8 by multiplying
displayed width, height and four with checked arithmetic. An empty batch,
invalid frame or duplicate key fails before the preview starts. No pixel
scan or second buffer is needed.

Return `BackendError::PermissionDenied` only for an explicit refusal.
A missing protocol or unavailable operation yields `BackendError::Unsupported`.
Both survive as typed causes in `anyhow::Error`. Preserve transport errors
and report individual frame failures at the driver. A screencopy failure
alone cannot tell us whether the user refused permission.

## Windows discovery and acquisition

The Win32 driver requests per-monitor DPI awareness before starting any
workers. Each operation enumerates monitors independently. Match the device name in the capture against the current monitor list. Monitor
handles are only valid for the current layout.

The primary monitor anchors the logical desktop. Walk shared edges from
there, placing each neighbor once. Disconnected displays retain their
DPI-scaled origins. Popup placement uses the physical monitor directly.
A 1920-pixel primary at 100% and a 1920-pixel right neighbor at 150%
meet at logical x = 1920. The neighbor spans 1280 logical units.

GDI copies the displayed orientation with `BitBlt`. Deselect the bitmap
before reading a top-down 32-bit DIB, convert BGRX to opaque RGBA and
release both device contexts and the bitmap on every path. An incomplete
read fails the freeze. Scroll samples convert each edge separately and
stop if the monitor disappears, moves or changes scale or dimensions.
Run `cargo test -p desktop windows_geometry` for identity, negative origins,
mixed DPI and fractional edges.

## Wayland discovery and acquisition

In `crates/desktop/src/capture.rs`, `probe_outputs` asks for metadata only.
The CLI can list outputs or place a file pin even if the compositor lacks
screencopy. Ordinary captures call `capture_all_outputs` directly, preserving
the displayed transparency and blur. They skip compositor changes, repaint
delays and custom scroll commands. The retired `capture.disable_transparency`
key is ignored on load and removed on the next settings save. A settings
regression test verifies that custom scroll commands survive this migration.
Capturing does its own discovery, so a previous
list cannot silently decide which frames belong to this session.

1. `capture_frames` calls `discover` to open a private connection. One round trip discovers
   globals. The second collects names, modes and, when available, xdg
   logical origins and sizes. Without logical size, divide displayed pixel
   dimensions by the integer scale. A 1920-pixel frame at 1.5× is 1280
   logical pixels wide. An integer hint of 2 predicts only 960, so prefer
   the actual logical geometry and refine it from the window.
2. Queue every output before waiting. In `crates/wayland/src/capture/wayland.rs`, v3 can
   advertise multiple buffers. Wait for `buffer_done`, then copy once.
   Full, regional and probe captures use `ShmLayout`. Skip unsupported
   formats, short rows and pools exceeding the signed protocol size. A later
   offer can still succeed. A failed allocation ends that frame. With v1
   and v2, issue the copy as soon as the only buffer is announced. The shared
   `PreparedBuffer` retains the mapping with its layout and proxy. Regional
   captures reuse it only for an identical format, width, height and stride.
   Dispatch must flush again because a received event can enqueue the
   request that completes the frame. The ten-second deadline expires
   unfinished frames individually. The shared capture, scrolling and
   clipboard wait loop can wake on a partial Wayland message. If the read
   returns `WouldBlock`, poll again with the time left on the original
   deadline. Disconnects and protocol errors still fail immediately.
   `fragmented_sync_reply_survives_a_dispatch_deadline` withholds the
   callback serial until the first wait expires, then completes the reply
   on the same connection.
3. Drop the connection before conversion. Consume the mappings one at a
   time. A failed conversion skips that display. No usable frame fails the
   operation. Keep a diagnostic for partial failure.

### Restoring temporary effects during long screenshots

Only `scroll_capture::prepare_for` enters the guard in `crates/desktop/src/effects.rs`.
It passes the output and selection to native operations in
`crates/wayland/src/effects.rs` or to custom hooks in `crates/system/src/effects.rs`.
The worker waits for overlay dismissal and, when effects change, repaint.
The guard restores effects when sampling ends, including cancellation and failure.
Tests cover scroll hook coordinates and exactly-once restoration.

Umbriel replaces the full [window rule](https://docs.noctalia.dev/umbriel/window-rules/)
array on `config-set`. The worker appends a final rule matching the exact
output name, forcing full opacity and disabling blur, client blur requests,
popup blur and backdrop effects. This leaves global blur and the config
file alone. Applications that draw their own alpha still need custom hooks.
A per-display lock prevents overlapping Shotori captures from undoing
each other's changes.

On exit the worker reads the override again, even if the write reply was
lost. If it still matches, restore the previous runtime array or use
`config-unset` to pick up the current file rules. An unrelated replacement
takes precedence. Tests cover both layers, missing rules and IPC failures.
A forced process exit or lost connection can prevent restoration.

KWin uses the same zbus runtime as the portal and notification clients.
The worker drives each asynchronous D-Bus operation to completion with
`zbus::block_on`. The outer timeout bounds the capture thread's wait
without cancelling an unload that KWin might already have processed.

KWin blur changes use a synchronous handoff. If capture times out before
the worker reports a successful unload, the worker requests restoration
itself. Only the receiver of an acknowledged unload owns the normal
restore action. The timeout test releases a delayed worker after the
caller has stopped waiting. Restoration is best effort if the process
exits or the compositor disconnects.

## From native words to rows

`crates/wayland/src/capture/shm.rs` checks format and stride. The shared orientation functions
in `crates/pixels/src/lib.rs` consume packed RGBA. Take a little-endian XRGB8888
word 0x00112233. Its bytes are 33 22 11 00 in hex. The normalized RGBA
pixel is 11 22 33 FF. Respect row padding and inversion before correcting
orientation. A 3 by 2 image becomes 2 by 3 on a quarter turn. Pure rotations
use the inverse transform and each reflection is its own inverse. Applying
the transform again at export would rotate an already upright image.

The returned `Capture` holds displayed dimensions and RGBA8. The annotation cache holds this same channel order in `RasterImage`.
Run `cargo test -p pixels` and `cargo test -p wayland capture` for asymmetric rotation and format cases.

## Matching and startup

Resolve the native name from each frame at window creation. GTK matches
the GDK connector, Win32 checks the physical client rectangle after DPI
changes and AppKit joins the NSScreen number to a CoreGraphics UUID.
A missing native output must never redirect its image to a neighbor.
Test invalid identities with `refuse_ambiguous_targets_and_truncated_frames`.

## macOS 14 and later

Build the experimental driver with Xcode command line tools and
`MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --locked -p shotori`.
The build script compiles `crates/macos/src/native.m` and the
[recording bridge](record.md) with ARC. Both use `screen.h` for display
identity and geometry.
The C ABI uses `ShotoriRect` (four floats) to avoid the legacy SDK
`Rect` type. Its layout matches the Rust rectangle on both sides of the bridge.
CoreGraphics supplies signed logical bounds and the UUID used by AppKit.
The UUID string is also the CLI output name. Enumeration needs no
recording permission. A freeze requests Screen Recording access and
propagates refusal as a permission error. Before an interactive capture
starts on macOS, `shotori::commands::ensure_screen_recording` opens a
native permission guide when `CGPreflightScreenCaptureAccess` is false.
The guide opens the Screen & System Audio Recording pane and docks a
borderless, non-activating card beside the Settings window, so clicking
or dragging from the card never deactivates Settings (its list rejects
drops while its window is inactive). Before macOS 27.3 the card's app
row is an `NSDraggingSource` whose `NSURL` writer carries the bundle's
file URL into the list. macOS 27.3 removed drag-to-add and refuses
dropped bundles, so there the guide asks TCC to register the bundle in
the list and instructs the user to flip the switch or use the list's
"+" button when the app is missing. Polling preflight closes the guide
as soon as the grant appears. Other backends report access as granted
and skip the guide.

Each display gets a ScreenCaptureKit request. Check the ID, UUID and
logical extent again before capturing. Skip disconnected outputs and
report the failure when none remain. The callback retains the image
independently of the caller. Only a successful wait within five seconds
allows the caller to draw into the Rust buffer, using opaque sRGB RGBA.
The [scroll worker](scroll.md) requests display-local regions, rounds
the two pixel edges independently and excludes this process's windows.

Window discovery uses `CGWindowListCopyWindowInfo`, which exposes bounds,
layer, alpha and owner PID without extra permissions. Layer-0 windows keep
their CoreGraphics global logical points, the frontmost normal window
stands in for the focused one, and the display with the largest overlap
becomes `focused_output`. Own overlays, menu-bar/Dock layers and fully
transparent windows are excluded, feeding the same hover snapping and
`--window` / `--screen` targets as the other backends.

Run `cargo test -p macos` for Retina identity and rounding. On a
dedicated Mac, check `shotori outputs` before granting access, refuse
capture, then enable Screen Recording and relaunch. Check a numbered
color grid across 1× and 2× screens, negative origins, rotation, unplug,
scroll controls, paste after exit and cancellation of a save dialog.
