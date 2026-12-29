# Choosing a visible window

Two windows overlap under the pointer. One is a large dialog on top of
a tiny utility panel. Selecting the smallest containing rectangle would
capture a window the user cannot see. Shotori asks the compositor for
visibility, focus and stacking information before applying a size tie-break.

## One deadline for discovery

`crates/wayland/src/diagnostics.rs` reports the first advertised provider from the
same ordered list that drives discovery. Reading settings never initiates
an IPC request. The actual query can fall through to another provider.

`crates/desktop/src/windowsnap.rs::SnapshotQuery::start` sets a deadline
one second ahead through `SnapshotQuery::start_with`. Its worker takes
a single function from deadline to `Result<CompositorSnapshot>`. Return
visible `SnapRect` values in signed global logical coordinates. Use the
same output keys as [capture](capture.md) for the optional focus hint.
The query runs independently of the capture backend.

On Linux, `crates/wayland/src/windowsnap/linux.rs` tries the advertised
niri, Sway, Hyprland and Umbriel providers in that order. A
successful snapshot ends the search. The deadline is checked before
starting each backend. Individual socket timeouts bound the helper's
own waits.

```d2
# The snapshot query and screen freeze overlap. The session can still select manually if IPC times out.
begin: Start query
worker: Read compositor IPC
capture: Freeze outputs
join: Collect within deadline
available: Snapshot available
manual: No snapshot
begin -> worker
begin -> capture
worker -> join
capture -> join
join -> available: reply
join -> manual: timeout or error
```

If freezing and other startup work consume 650 ms, `finish` has about
350 ms left to wait. When the whole second has elapsed, it can still
collect a queued reply without waiting. A machine with no supported IPC
can still use [pixel candidates](regions.md) and manual dragging.

### Empty desktop or failed query?

`finish_result` preserves errors. No advertised Linux provider yields
`BackendError::Unsupported`. If providers exist but none responds
successfully, discovery fails. A deadline can expire before another
provider starts. A native port may also report an explicit permission
denial. An empty successful list stops probing and can
still carry the name of the focused output.

The existing `finish` call collapses failures to `None` for optional
snapping. An explicit noninteractive `full --window` still requires a
focused rectangle. A failed query cannot silently widen it to the desktop.
Run `cargo test --workspace windowsnap` to exercise the shared deadline,
fallback order, negative origins and focus selection.

### Umbriel output and window focus

On an empty workspace, `shotori gui --screen` still needs the active
monitor. [Umbriel IPC](https://docs.noctalia.dev/umbriel/ipc/) exposes
this through `outputs`. Use `UMBRIEL_SOCKET` when set. Otherwise check
for a Unix socket at `$XDG_RUNTIME_DIR/umbriel-$WAYLAND_DISPLAY.sock`.
When `XDG_CURRENT_DESKTOP` identifies Umbriel, ignore any IPC variables
inherited from the host compositor of a nested session.
Window discovery and [scroll effects](capture.md) share the transport in
`crates/wayland/src/umbriel.rs`. It opens a new connection because Umbriel 1.1
closes it after one reply. Read one JSON line up to 1 MiB. All three
queries share an 800 ms I/O budget within the discovery deadline.

Pass the unique enabled, focused connector name to the capture session.
Disabled outputs can appear in the list. A valid reply with no focus
leaves the hint empty. A truncated reply or multiple focused outputs
fail discovery. Never substitute the first captured frame. The GUI can
still start a manual selection, while `full --screen` fails without
writing a different display.

Both monitors can report a window with `focused: true` at the same time.
Each workspace remembers its own last focus. Match the ID returned by
`focused-window` against the visible `windows` list for `--window`. A
missing or stale ID leaves the window target unavailable. Pointer
selection still works. A failed window list leaves output focus intact.

Run `cargo test -p wayland windowsnap::umbriel` for the socket and reply
cases. With two displays, switch focus and compare each `--screen`
capture with `--output` for the corresponding connector. Compare
`full --window` with the focused window's visible logical region.

## Windows discovery

Win32 enumerates top-level windows in stacking order within the same
deadline. Skip hidden, minimized, cloaked, shell and tool windows.
DWM extended bounds exclude invisible resize margins. Fall back to
`GetWindowRect` if the frame query fails. Convert each rectangle using
its dominant monitor and mark the foreground window and output.
A window spanning different DPIs therefore has approximate geometry.

## Recovering visibility on Wayland

### niri · Clip a partially visible tile

`crates/wayland/src/niri.rs` shares the snapshot query with temporary
opacity changes. Keep one buffered socket for the three ordered requests
with 800 ms read and write timeouts. A complete error reply keeps framing.
A timeout, malformed JSON or missing newline retires the stream so a late
reply cannot acknowledge another toggle. Only restore acknowledged
windows. Test with socket pairs including a silent and a disconnected peer.

`windowsnap/niri.rs::assemble` maps active workspace IDs to outputs. Discard windows
without a usable tile position or positive dimensions. Add output origin,
tile position in the workspace view and window offset within the tile.
Intersect the result with the logical output. Use the focus timestamp in
milliseconds as recency.

For an output beginning at 1280, a tile at −100 and a window inset of 8
give x = 1188. A 400-unit window ends at 1588. Clipping its left side to
1280 leaves 308 units. Without clipping, the window would claim 92 units
of the neighboring monitor. The active-workspace check matters even for
floating windows that still report positions when hidden.

### Sway · Compare nested focus lists

`sway.rs` requests the i3 IPC tree and walks both ordinary and floating
children. Keep visible window leaves. `child_focus_range` subdivides the
parent's rank interval into one bucket per listed child plus a bottom
bucket for unlisted children. The most recently focused child gets the
highest bucket. Each descent narrows the interval, preserving precedence
from outer containers. The floating flag occupies bit 32 above the
within-layer rank.

### Hyprland · Join clients to monitors

`hyprland.rs::collect` reads clients and monitors from separate requests.
Resolve a monitor by numeric ID or name. Skip hidden tabs, use the visible
flag with mapped as a fallback, and require membership in the active or
open special workspace. Recency places special windows above floating or
pinned windows, then tiled ones. A lower nonnegative focusHistoryID ranks
higher within a layer. Zero marks focus.

### Umbriel · Clip the scrolling strip

Use `visible` and the enabled output identity. Exclude hidden tabs,
minimized windows and inactive workspaces. Pinned windows and visible
scratchpads can survive workspace switches. The global logical rectangle
already includes the output origin. Clip to that output's logical size
and keep the raw bounds for AT-SPI. A tile at −364 with width 430 on a
display starting at zero contributes only its rightmost 66 points.

On Umbriel, a floating window can cover a focused tile.
`SnapRect::z_rank` lets the pointer, smart candidates and accessibility
occlusion use the same stacking estimate independently of keyboard
focus. Rank scratchpads, fullscreen windows, pinned windows, floats
and tiles in descending order. Use list order within each layer.

## Which rectangle wins?

`ScreenshotSession::hover_at` and the click path consult smart selection
first. For the direct window fallback, `windowsnap::hit_test` keeps
rectangles containing the desktop point, including points on the edges.
Maximize the following tuple in order. F is the focus flag when focus
raises a window and zero for independent stacking. R is the backend's
stacking rank and A the logical area.

```math
\operatorname{key}(W) = (F_W, R_W, -A_W)
```

If both overlapping windows are unfocused and the dialog ranks higher,
its area never enters the decision. Only equal focus and recency let the
smaller panel win. The focused-window CLI target uses a different query.
It considers only focused rectangles, without a pointer containment test.

Run `cargo test --workspace windowsnap` for clipping, inactive workspaces,
floating focus order and hidden tabs. Fixtures exercise the conversion
rules. They cannot verify the geometry reported by every compositor build.
