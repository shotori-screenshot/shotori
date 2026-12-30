# From command to window

A clipboard offer has to survive the process that took the screenshot.
That constraint explains why `crates/shotori/src/main.rs` examines private child-process
arguments before clap parses the public commands in `crates/cli/src/lib.rs`.
Re-execution gives clipboard and notification work their own lifetimes.
The tray can launch short-lived captures without taking over their editor state.
On Linux and Windows, existing shortcuts that invoke `shotori` still open
interactive capture. On macOS, Finder and login items launch `shotori`
without arguments to start the menu bar app. Reopening the running app
from Finder or the Dock keeps the tray’s empty host window hidden.
Use `shotori capture` to take a screenshot on any platform.
The older `shotori gui` spelling accepts the same flags.
`--print-theme` still exits without starting a tray.
See `bare_invocation_preserves_platform_defaults` and `capture_and_legacy_gui_accept_the_same_options` in the CLI tests.

```text
main
├─ private helper invocation → clipboard or notification worker
├─ tray (default on macOS) → resident launcher
├─ command runner → outputs, file processing, full capture, pin, settings …
└─ capture (alias gui, default on Linux and Windows) → interactive capture
   ├─ Wayland shortcut → existing collage, if present → return
   ├─ start compositor query ──────────────────┐
   └─ freeze outputs                           │
                     → warm cached OCR        │
                     → collect window snapshot┘
                     → check explicit target → NSH → one overlay per output
```

On Wayland, check for the [active collage](collage.md) before querying
windows. A normal shortcut can start the next round without capturing
the strip. The noninteractive `full --path DIR` command always uses the
[directory export policy](export.md#publishing-a-complete-image), including
suffixes for collisions. An explicit file path keeps its requested name.

`ocr` and `qr` flatten the same `ScanCapture` arguments. An image or
stdin conflicts with every capture flag, including delay. Screen inputs
share `capture_original` with `full`. The default is all screens for
these three commands. Bare interactive capture stays idle and recording
keeps its focused-screen default. Only `full` requests a capture failure
notification. See `recognition_commands_share_targets_conflicts_and_keep_operation_specific_help`.

When the pin owner cannot supply a closed pin, `pin --restore` selects
the newest decodable snapshot. `pin --restore-id` looks up only the
requested ID. Both routes use the [history store](exits.md#history-transactions)
before placing the pin on a display.

## Native Shell capture

Run `cargo run --locked -p shotori -- capture`. The CLI calls the `shotori-nsh` library
for editing, pin windows, history and preferences. The tray runs its own
background NSH application. The editor embeds NSH views in native windows.
The dependency-free `geometry` crate supplies points, sizes and bounds.
The model shares RGBA buffers with the view and never receives a window handle.

```text
desktop capture → validate names and pixels → one shared ScreenshotSession
                 ├─ GTK layer surface per connector → NSH AppView
                 ├─ Win32 popup per device name     → NSH AppView
                 └─ AppKit window per display UUID  → NSH AppView
native press → drag → output-local mask updates → release → toolbar → edit or export
```

Each NSH engine receives the frozen RGBA buffer by shared ownership. A
single-slot channel per view replaces stale drag positions. Four dimming
rectangles surround the intersection of the selection and that screen.
The hover outline uses the same square corners as the dim strips and crop.
Consecutive hover targets or consecutive Shift range targets on one
output interpolate all four edges together
over 110 ms with cubic ease-out. A new target cancels the old frame task
and starts at the displayed edges. During a range drag the crop outline
and dim strips read the same animated rectangle. The size label reports
the exact target. Changing snap mode cancels motion even if the target
edges stay unchanged, so release immediately places the handles on the
committed crop. First appearance, disappearance, presses
and manual drags update immediately. Either the system or Shotori's reduced
motion setting skips the transition. Hit testing and export use the session
bounds throughout. An empty intersection dims the whole screen. Motion outside the press
window stays valid until release. A click can snap to a window or a detected
region. With a hover outline and no selection, the copy (including Enter),
save, pin, OCR, QR, scroll and record shortcuts accept that same target before
dispatch. If the editor stays open after copy or save, it shows the
confirmed selection. Annotation shortcuts leave the hover preview alone.
On Linux [Add to collage](collage.md) also accepts the hovered target.
Its controller can open another editor after a fresh desktop snapshot.

While drawing, moving or resizing a crop, those capture shortcuts, custom
actions and annotation tool keys confirm the current crop immediately.
The session clears the press so a later release cannot alter the crop or
draw with the newly activated tool. Session tests cover pinning during a
drag, reverse drags, late release and undo after resize.

The background detector signals the host action queue per output.
GTK wakes its receiver, AppKit drains on its bounded event loop, and Win32
posts a wake message to the capture thread. A changed stationary hover
publishes a new scene without waiting for input or rebuilding the toolbar.
GTK queues a draw immediately when the press window accepts a new drag
sample. This lets the frame clock schedule paint while NSH receives the
latest scene. Repeated coordinates with unchanged modifiers leave the
clock idle. The optional Linux `SHOTORI_DEBUG_FPS=1` overlay reads completed
GDK presentation timestamps after paint. It groups intervals by active
toolbar tool, resets after gaps over 500 ms and shows the most recent
half-second sample with nearest-rank P95 and P99 intervals. Missing
presentation feedback leaves it blank. The label ignores pointer input
and never enters the export buffer.

On Wayland the first pointer enter can seed hover before any motion.
Until the compositor supplies a position, the overlay has no hover target.
See [candidate selection](regions.md) for the press and wheel rules. Failed copies keep the selection available for retry.
The Wayland clipboard helper runs before capture to avoid recursive startup.

On Linux, NSH 0.11.1 measures text without hinting but normally draws with
slight hinting. On GTK 4.24.2 the GPU renderers dropped the bottom row of
some 14 px CJK glyphs. With GTK 4.16 or newer, Shotori uses unhinted
drawing and fractional advances in automatic mode. This affects only
the current process. Explicit manual settings and GTK 4.14 stay unchanged.
Embedded views configure text after GTK initialization. Standalone panels
let NSH initialize GTK and use a one-shot application activation hook
before the first engine reads its font options.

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

For [recording](record.md), parse seconds into a nonzero `Duration`
before contacting an owner. Reject overflow and values that round to
zero nanoseconds. Add logical region edges in double precision and check
both the rounded coordinates and extents. Use 64-bit integers for output
bounds and offsets until the region fits one output. This also preserves
a small width next to a large negative origin. Check
`record_rejects_unrepresentable_duration_or_region_before_opening_a_session`
and `record_region_checks_wide_edges_before_output_local_conversion`.

Interactive capture starts discovery alongside the screen freeze, before
any overlay can take focus. Collect the result within the existing deadline
for multiple displays, window snapping, semantic regions or an explicit
target that uses IPC. Otherwise skip the wait. Pass the snapshot to NSH
for [screen selection](selection.md#choosing-a-screen-from-the-keyboard)
even when snapping is disabled. Only enabled snap targets enter the
editor's candidate list. Missing discovery still allows manual selection.

## Which window gets the keyboard?

Wayland wheel events may omit their position. The GTK capture and pin
hosts track the pointer in output coordinates, subtract current layer
margins for canvas hit testing, and leave unlocated wheel events to GTK.
This fallback only applies to scrolling. Press, drag and release keep
their event coordinates, including positions outside the surface.
Pin editing forwards the same modifiers as screenshot editing.

The GTK host requests exclusive keyboard input per output. Each controller
routes to the same session. Win32 pumps all NSH views on one thread and
captures the pointer on press. The native adapter owns the grab and
`Session::input` checks which output began the drag. There is no separate
static preview during startup. AppKit routes events by the originating window slot and converts local y from bottom to top.

`Session::paint` publishes the selection chrome, tool row and contextual
options on the active output. `canvas/hud.rs` clips the global edges.
`bar/row.rs` budgets the inline and overflow tools at the output scale.
`bar.rs` shares one grid between hit testing and `bar/render.rs`.
A press inside an NSH control stays with that control through release.
The native host retains cross-output canvas and toolbar grip drags.
During a grip drag the GTK capture controller consumes motion after
updating the session. It records real coordinates for the next wheel
event because stopping propagation bypasses the usual pointer tracker.
Idle hover, menus and sliders keep their normal routes. Replaying the
same clamped position skips scene publication. Release still publishes
the final cursor and toolbar. Run
`cargo test -p shotori-nsh toolbar_drag_skips_replayed_motion`.

GTK's Vulkan renderer can compile new shaders for the first partial
redraw even after painting the full overlay. With an empty NVIDIA cache
at 125% scale this took 81 ms during the first drag. After the toolbar
appears, each Vulkan window prepares small offscreen samples of the
clipped background, rounded fills, separator and icon. The idle callback
renders one sample per dispatch and stops if the window closes, a drag
begins or the toolbar disappears. This gives pending input priority
between samples. A single driver compilation can still occupy GTK
until it returns. Other renderers skip preparation.

For a cold check use a fresh private Sway session at 2560 × 1440,
100 Hz and scale 1.25 with the default toolbar. Set
`SHOTORI_DEBUG_SELECTION=250,150,1100,500` and use vptr at 2048 × 1152.
Send `drag 392 682 1022 682 700 3` after the toolbar appears. Compare
successive presented overlay buffers with the compositor's refreshes.
Include the first updates to catch shader stalls, then repeat in reverse
and verify the grip returns to its original position.

Each panel has its own origin because rows clamp independently at screen
edges. Cells use panel-local coordinates for both layout and hit testing.
For capture and pin editing, `bar::render::Mounted` binds origins to
`left` and `top` separately from the dynamic controls. Rebuilding image
nodes on every move can outrun GTK's deferred SVG loads, leaving only
the background and grips visible. The test
`moving_rows_preserves_content_and_moves_hit_targets` checks both rows
at fractional scale. Inspect frames during motion to catch blank icons.

The shared capture and pin toolbar compares its last rendered layout with
the incoming one. Only newly visible rows and the color picker enter.
A non-interactive accent behind the primary tool slides between visible
tools on a stable row. A hidden tool, an overflow command or a changed
row width breaks that transition.
A separate pointer-transparent ring follows the active swatch for 150 ms
on the same palette line. A tool change, overflow wrap or panel resize
skips ring travel. The button retains the full hit area and the picker
opens on a second press. Before comparing row content, `Mounted` splits
off the final picker panel. An independent signal owns its entrance and
draft. Opening and dismissing leave the underlying rows mounted, so an
in-flight marker can settle without replacing the trigger. The session
still holds the complete panel list for input routing.
Hover changes only the fill or swatch outline. Press compresses the
glyph or color sample inside a fixed cell. Release or cancellation restores
the content. System or capture reduced motion shows the final state directly.
The Capsule values and shared surface, button and hint builders live in
`capsule.rs`. The toolbar and collage use the same Base button. Its inert
child compresses on press and recovers on release or cancellation. The
parent retains the hit area and provides immediate opacity feedback even
with motion off. Preferences supply the draft value to the shared policy.
The Capsule tests compare runtime values to the design index and advance
the NSH animation graph through normal and reduced samples.
Tests in `bar/motion.rs` cover
row replacement, first appearance and fractional tool offsets.

NSH Base buttons and sliders send commands back to the session.
Commands and discrete choices use `desktop::popup_menu`. Font entries
are built when the menu opens. Menu checks and actions participate in
toolbar equality so changing the edited mark refreshes the next popup.
On Linux, capture and pin editing set the GTK host appearance for
native checkmarks and arrows. Both use the same menu tokens as the
[settings window](settings.md). The host forwards pointer events, Enter and Escape while the menu is
open. Selection and cancellation both release that guard. Overflow with
continuous controls or swatches stays in a panel with the same hit grid.
On macOS the capture and pin annotation bars request NSH glass with a
blur fallback. [the System palette](settings.md#system-palette) lets AppKit draw
the rim and elevation with a light tint over the material. Named palettes
retain denser fills and shadows. This affects window chrome only.
Dragging a slider updates the mark without remounting the thumb.
The end event completes the size edit. Narrow and fractional layout
cases are tested in `bar/row.rs`.
The size label uses the global bounds and the highest participating scale.
The loupe (`canvas/loupe.rs`) samples the local frozen frame on the CPU
into a 1:1 device-pixel nearest-neighbor RGBA8 patch and draws it at exact
output pixel dimensions, avoiding GTK4's `ScaledTextureNode` resampling
when `scale > 1` (which blurred both integer HiDPI and fractional outputs)
and avoiding oversized GPU textures at high zoom. Two double-buffered
image slots keep the visible patch mounted while a single coalesced
background load completes (keyed by shifted offset and zoom), preventing
rapid drags from canceling image loads until motion stops. The patch
leaves out-of-bounds pixels transparent. The mounted background paints
them once, even across a theme change with a stationary pointer. See
`sample_patch_keeps_exact_blocks_and_transparent_edges_across_palettes`.
Magnification
spans `2..=16` (`LOUPE_ZOOM_MIN..=LOUPE_ZOOM_MAX`); `Ctrl + wheel` while
the loupe is visible steps the live session zoom without canceling the
gesture, updating the crosshair arms and the bottom-right `N×` readout
pill in place. Its 8-unit corner radius clips
the magnified patch, crosshair, readout pill and overlay border together
at all three sizes without changing the sampled point. Four translucent
crosshair arms match one magnified physical capture pixel (`zoom / scale`),
aligned to the device pixel grid and stopping at the target pixel cell so
it stays unobstructed without double blending; the 1-unit accent border
renders as the top overlay so no border inset shifts child snapping on
fractional scales. A visibility signal mounts the loupe once per gesture
and a position signal moves its frame. The crop border and its handles
have their own signal so editing a mark does not rebuild them.
[NSH preview layers](marks.md#native-preview-layers) share the frozen frame
and clip drawing to each output. Export rasterizes the model independently. Press Enter to copy or
Escape to unwind the current tool or selection. The editor returns a
deferred action after GTK destroys and synchronizes the windows or Win32
destroys its popups. NSH calls `PostQuitMessage` on the last Win32 window.
Windows can defer `WM_QUIT` behind posted work, so a filtered peek can
leave it for the next pin or scroll loop. `finish_message_loop` pumps
pending messages without blocking until quit or an empty queue. The
empty case also covers startup failure before the first window.
`follow_up_loop_does_not_inherit_quit_behind_posted_work` exercises
both cases on a private thread without creating windows.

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
   and native output matching.
3. The editor opens one bare overlay per captured output. Use the
   matched connector or monitor device name and actual logical size. On two 1280-wide logical
   displays the second surface starts at local x = 0 even if its desktop
   origin is 1280. A pointer at local x = 20 there selects global x = 1300.
   A compositor grab may also deliver that same position as x = 1300
   to the first window. Use the event's receiving window exactly once.

### Which owner must stay alive?

| Exit | Handoff and failure behavior |
| --- | --- |
| Copy | The [clipboard helper](exits.md) owns the Wayland offer. A failed copy leaves the editor open. |
| Save | Direct saves honor the keep-open setting. The [picker](exits.md#file-and-notification-lifetimes) holds the same pixels across write failures after native teardown. Cancellation writes nothing. |
| OCR and QR | Both consume the original pixels. A missing OCR model opens a separate download confirmation. |
| Pin | The [pin transport](pins.md) forwards the crop or creates a native host. |
| Custom action | The [action worker](export.md) uses the selected source. A returned pin opens after native teardown. |
| Scroll | After teardown the [scroll worker](scroll.md) samples a single output. The native frame and NSH preview use separate input regions. A cross-output selection stays in the editor. |
| Record | After teardown the [recording worker](record.md) captures one output with Vulkan Video on Linux, VideoToolbox on macOS or Media Foundation on Windows. All hosts use the same NSH controls and a click-through border. |

### Reproducing the native checks

In a private Sway session, select across the seam, draw a rectangle with R,
undo and redo it, then press Enter. Inspect the clipboard image after exit.
Use Ctrl+P and `shotori pin --close-all` to verify the IPC handoff. Use
Ctrl+L on a single display and check Escape both with space for a preview
and with a full-screen selection. Verify the picker separately with a portal.
