# From command to window

A clipboard offer has to survive the process that took the screenshot.
That constraint explains why `crates/shotori/src/main.rs` examines private child-process
arguments before clap parses the public commands in `crates/cli/src/lib.rs`.
Re-execution gives clipboard and notification work their own lifetimes.
The tray can launch short-lived captures without taking over their editor state.

```text
main
├─ private helper invocation → clipboard or notification worker
├─ command runner → outputs, file processing, full capture, pin, settings …
└─ interactive capture
   ├─ start compositor query ──────────────────┐
   └─ freeze outputs → optional static preview │
                     → warm cached OCR        │
                     → collect window snapshot┘
                     → check explicit target → GPUI → one overlay per output
```

## Native Shell capture

`cargo run --locked -p shotori-nsh` launches a separate capture-only binary.
Drag to copy on release or press Escape to cancel. The default `shotori`
executable still owns the full editor and CLI. The two binaries share
`desktop`, `ScreenshotSession`, image encoding and clipboard ownership.
The model still uses GPUI geometry. Only NSH creates views in this binary.

```text
desktop capture → validate names and pixels → one shared ScreenshotSession
                 ├─ GTK layer surface per connector → NSH AppView
                 └─ Win32 popup per device name     → NSH AppView
native press → drag → output-local mask updates → release → crop → clipboard
```

Each NSH engine receives the frozen RGBA buffer by shared ownership. A
single-slot channel per view replaces stale drag positions. Four dimming
rectangles surround the intersection of the selection and that screen.
An empty intersection dims the whole screen. Motion outside the press
window stays valid until release. A click below the selection threshold
keeps the session open. Failed copies return an error to the caller.
The Wayland clipboard helper runs before capture to avoid recursive startup.

On Linux the host matches GDK connectors before presenting any window.
GTK 4.14+ and gtk4-layer-shell 1.x supply the four-edge overlay with
exclusive keyboard input and an exclusive zone of −1. A missing connector
or unavailable protocol fails startup. On Windows the host resolves the
captured device name to a fresh physical monitor rectangle, creates a
borderless topmost window and checks the client corners in screen space.
A DPI transition can move the window during placement, so the host retries
once before failing. During pointer capture it converts each physical
position using the monitor under the pointer and the shared logical layout.
Client geometry alone cannot verify taskbar stacking.

Run `cargo test -p shotori-nsh` for negative origins, fractional edges,
invalid frames and release routing. For a private two-output Sway check,
use distinct solid backgrounds, drag across the seam and compare the
clipboard PNG with a crop of the pre-launch desktop. Repeat with Escape
during the drag. On Windows check all four edges and the taskbar on a
physical desktop with mixed DPI.

## Choosing a target

`crates/shotori/src/commands.rs::apply_target` lets the GUI check explicit targets before
creating windows. The temporary session clones the existing `Arc<Capture>` handles,
so validation uses the same layout without copying pixels. An unknown output or entirely off-screen region fails early.
A missing focused window warns and falls back to interactive selection.
Noninteractive callers cannot rely on a later drag to repair a target.

A capture with window snapping disabled may still need IPC to satisfy an
explicit window target. The pending query therefore depends on both settings
and command arguments. A missing snapshot should leave manual selection usable.

## Who owns an early drag?

The optional worker in `crates/wayland/src/preview.rs` paints a static
frame while GPUI starts. The UI supplies the dim color. The worker keeps
XKB and the native connection local and forwards logical pointer events
and decoded shortcuts to `crates/editor/src/fast_select.rs` through a bounded channel. If the user presses
before the editor appears, Wayland keeps the grab on that surface. Keep
the connection alive until release or the editor could receive a press
without its matching release. The preview draws no selection. The editor replays right-click,
Escape and wheel input through its usual handlers. This keeps settings
such as right-click cancellation consistent across the handoff.

On Wayland the real overlay uses bare layer-shell windows pinned by display ID.
A normal decorated root would paint over the frozen image and change
the surface inset. Route actions along the focused window's path.
`crates/actions/src/lib.rs` defines the vocabulary, while the view handling the action
already owns the mutable window. Trying to look up that same window during
dispatch can lose the update.

## Which window gets the keyboard?

After [display matching](capture.md), each GPUI desktop view chooses a
`SurfaceRole` in `crates/desktop/src/surface.rs`. Plan all required targets
before opening a multi-display board. The plan keeps the transparent GPUI
options and display geometry together with the `SurfaceSpec` defined in
`crates/platform/src/surface.rs`. The optional early producer gets the same spec.

The Wayland driver translates placement, level and keyboard mode in
`crates/wayland/src/surface.rs`. It never switches on the name.
`SurfacePlan::open` calls the native setup hook and installs pass-through for
pins, scroll frames and progress chips before the first draw. Doing it after
the draw would erase the first set of control rectangles. Setup failure
closes the new window without invoking the application view builder.
Settings and pin history still use regular decorated windows.

| Role | Layer | Keyboard | Placement |
| --- | --- | --- | --- |
| Overlay | Overlay | Exclusive | Entire output |
| [Pin](pins.md) | Top | On demand | Entire output |
| [Scroll frame](scroll.md) | Overlay | Exclusive only without a preview, otherwise disabled | Entire output |
| Scroll preview | Overlay | Exclusive | Top left with a local offset |
| [Progress](recognition.md) | Overlay | Disabled | Top center below reserved panels |

Only exclusive roles request initial focus. Keep compositor namespaces
stable because users can target them in window rules. A global desktop
origin of (−1280, 20) still gives a full-output surface a local origin of
(0, 0). Supply the actual logical size even with four anchored edges.
Hyprland honors client sizes and a zero-sized request can prevent the
first configure. The static preview above uses a separate Wayland
connection and retains its own input grab.

Run `cargo test --workspace surface` to check the role mapping without
opening a compositor window.

Trace startup with `SHOTORI_BOOT=1` inside the private compositor described
in [verification](engineering.md). Compare capture, preview commit, first
overlay render and preview retirement separately.

## Windows popups

Windows starts the editor directly. A matched GPUI display ID supplies
the monitor handle for a topmost, immovable popup. Full surfaces use the
monitor rectangle including the taskbar. Progress uses the work area.
The capture roles request focus while keyboard-disabled roles set
`WS_EX_NOACTIVATE`. Scroll frames request capture exclusion.

Clipping the native window would hide ghost pins. Instead, a window
subclass tracks the cursor every 16 ms when controls exist. Outside
the logical hit rectangles it enables layered mouse pass-through.
An active grab retains input. An empty region needs no timer. Destruction
removes the timer and stored rectangles. Fast clicks at a boundary can
race the next sample. Validate these transitions on a Windows desktop.

## Native handoffs from capture to exit

Use this trace to locate the last owner of a frame, a pointer grab or
a clipboard offer. For the
compositor-free parts see [selection](selection.md) and [export](export.md).

### Acquiring a usable desktop

1. `main.rs` can start [window discovery](windows.md) while
   `crates/platform/src/capture.rs` freezes the outputs. An empty window list still
   permits a manual crop. A failed batch with no usable pixels does not.
   For example, if the left frame is ready when the right times out,
   retain the left mapping. Never assign its pixels to the right output.
   Check `cargo test --workspace timeout_preserves_completed_outputs_only`.
2. `crates/wayland/src/wayland_wait.rs` limits a synchronization round trip to
   three seconds. This is separate from the frame deadline. Dispatch
   pending events and flush outgoing requests before waiting again.
   Otherwise an announcement can enqueue a copy that never reaches the
   compositor. The [capture chapter](capture.md) follows buffer conversion
   and the UUID join between independent connections.
3. The editor opens one bare overlay per captured output. Use the
   matched display ID and actual logical size. On two 1280-wide logical
   displays the second surface starts at local x = 0 even if its desktop
   origin is 1280. A pointer at local x = 20 there selects global x = 1300.
   A compositor grab may also deliver that same position as x = 1300
   to the first window. Use the event's receiving window exactly once.

### Retiring the static preview

`crates/editor/src/fast_select.rs::start` calls `crates/desktop/src/preview.rs`, which creates a bounded 256-event channel for the
single-output fast path. Debug scenes that require the editor skip it.
A missing logical size or unexpected configure prevents the preview from
committing. The full editor can still open. The Wayland worker precomputes
three 256-entry tint tables for the frozen frame. Each lookup reproduces
the rounded byte blend before packing the opaque XRGB pixel. Check
`cargo test --workspace tint_matches_rounded_byte_blend`.

`Preview::handoff` drains the queued prefix before layout. A press and
release already in that prefix can make the toolbar visible on frame one.
The first frame callback can precede buffer attachment, so a second
callback marks the editor ready. The worker checks for retirement at
five-millisecond intervals on a quiet seat. It waits out a held press and
performs another round trip before retiring to catch a queued press.
Test both event orders with `cargo test --workspace early_reverse_drag` and
`cargo test --workspace escape_during_preview_grab`.

### Which owner must stay alive?

| Exit | Handoff and failure behavior |
| --- | --- |
| Copy | `crates/wayland/src/clipboard.rs` pipes PNG or UTF-8 to a re-executed owner. Wait for its one-byte acknowledgement after selection registration. EOF before that byte is a failed copy. A new selection ends the old owner. See [clipboard transfers](exits.md). |
| Save | `crates/editor/src/overlay/exits.rs::save_crop` can keep the editor open during automatic saving. For a picker it stashes the crop and calls `desktop::lifecycle::quit_after_close`. Remove surfaces and allow 150 ms for pending teardown before quitting. `complete_pending` uses a fixed path when supplied or asks for a destination. Cancelling writes nothing. |
| OCR and QR | Both take the original crop. OCR setup can keep the overlay for confirmation. Background work can show a progress chip without taking keyboard focus. QR tries several passes on the same crop. See [recognition](recognition.md). |
| Pin | `crates/desktop/src/pin.rs` forwards to an existing owner or opens a scene on registered outputs. The owning scene acknowledges acceptance. A ghost exposes its chip while the rest of its body passes clicks through. See [pin ownership](pins.md). |
| Scroll | Open the frame before closing overlays so the application keeps a window. User wheel input passes through the capture area to the underlying application. The preview takes the keyboard if present, otherwise the frame does. See [live acquisition](scroll.md). |

### Reproducing the native checks

Use the private Sway environment in `docs/headless-e2e.md`. Keep its
socket, runtime directory and clipboard isolated from the live desktop.

- At 1× and 1.25×, compare `shotori outputs --json` with the configured
  modes, then draw across the seam. A 1600-pixel-wide secondary at 1.25×
  has logical width 1280. Compare settled pixels after both overlays map.
- Place a focused floating client at (200, 100) with a 500 by 320 logical
  rectangle. Compare `shotori full --window --stdout --no-notify` with
  `shotori full --region 200,100,500,320 --stdout --no-notify` on static
  content. Without window IPC the first command must fail without a PNG.
- After `shotori full --region 50,60,240,170 --clipboard --no-notify`
  exits, read `wl-paste -n -t image/png`. Compare with the same region
  written to stdout. Replace the offer and check that the old owner exits.
  Exercise `shotori pin --clipboard` before replacing the image.
- Try scroll capture with side space, only another output available, and
  no room for a preview. Escape should cancel in all three cases. Check
  the frame and panel after the engine starts. Do not compare startup
  frames with a settled panel.

These checks exercise Sway. Portal behavior, compositor-specific effects
and recognition accuracy need their own environments. A source review
or a passing Sway test cannot certify them.

## AppKit surfaces

GPUI selects the NSScreen by display ID. The macOS driver removes window
chrome and shadows and translates the top-left placement into AppKit's
bottom-left coordinates. Full-display surfaces use the entire screen,
while progress uses the visible area. AppKit switches mouse input for a
whole window. A 60 Hz main-loop timer checks the pointer against the
published rectangles even while clicks pass through. It holds the current
decision during a drag. Empty regions immediately disable input and stop
the timer. Check rapid pointer entry and release over a different monitor
on hardware. Pins are process-local. Window snapping and early preview
are unavailable on this driver.
