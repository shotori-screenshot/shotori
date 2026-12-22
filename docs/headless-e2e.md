# Headless screenshots (development aid)

How an agent — or a maintainer — can **see** a real shotori window without
putting anything on the live desktop. Written after a session that spawned
windows onto the maintainer's niri session and stole focus: never do that.

What this buys you: real GPU rendering, real layer-shell surfaces, real
screencopy, and — when paired with `vptr keep` — real pointer clicks, drags,
wheel scrolling, and keyboard shortcuts in a compositor that exists only in
memory.

Set `SHOTORI_DEBUG_*` before launching each process. `crates/ui/src/e2e.rs` caches
scene inputs on first use. It installs the fixed save path
and optional sheet logger at startup. A fixed path overrides automatic
saving. These hooks also support release-mode reviews and the perf harness.

## High-refresh drags

Set a matching Sway mode (for example `mode --custom 3072x1920@120Hz scale 2`)
and use logical dimensions for vptr. In keep mode `drag X1 Y1 X2 Y2 STEPS INTERVAL_MS`
allows 1–4096 steps and 1–12 ms between moves. Omitting the interval retains
the 256-step cap and 12 ms delay. Use `1000 3` for roughly three seconds of
input at a requested rate above 240 Hz. Count actual pointer motions.
Slow drags can repeat integer coordinates that the compositor coalesces.
Measure initial selection and moving a finished selection separately.
For wheel playback use `scroll LINES STEPS INTERVAL_MS` or `hscroll`.
The last argument requests 1–40 ms between steps, including the delay
after the final event. Without it, steps remain 40 ms apart with a 15 ms tail.

In the private session below, prefix the `"$APP"` launch with `NSH_FPS=1`
for NSH's frame-cost graph or `SHOTORI_DEBUG_FPS=1` for per-tool presentation
intervals. See [Choosing a frame monitor](agents/testing-and-verification.md#choosing-a-frame-monitor).
For an independent check, repeat the gesture with both panels off and
`WAYLAND_DEBUG=client` enabled. Compare consecutive
`wp_presentation_feedback.presented` timestamps for the same overlay surface.

## The whole thing

Run it from the compositor's session (see "Why the `niri msg action spawn`
wrapper"), with `$APP` pointing at `target/release/shotori` (and `$VPTR` at
`target/release/vptr` after `cargo build --release -p vptr`):

```sh
niri msg action spawn -- sh -c '
APP=/abs/path/to/target/release/shotori
VPTR=/abs/path/to/target/release/vptr
OUT=/abs/path/to/target/headless/interactive.png
RT=$(mktemp -d "$(dirname "$OUT")/shotori-headless.XXXXXX") || exit 1
unset DISPLAY WAYLAND_DISPLAY SWAYSOCK NIRI_SOCKET DBUS_SESSION_BUS_ADDRESS
export HOME="$RT" XDG_CONFIG_HOME="$RT/config" XDG_CACHE_HOME="$RT/cache" XDG_DATA_HOME="$RT/data" XDG_STATE_HOME="$RT/state"
printf "output HEADLESS-1 resolution 1600x1000\noutput HEADLESS-1 bg #ff00ff solid_color\ndefault_border none\n" > $RT/sway.conf
export XDG_RUNTIME_DIR=$RT
export WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_LIBINPUT_NO_DEVICES=1
export WLR_RENDERER=vulkan WLR_RENDER_DRM_DEVICE=/dev/dri/renderD128
sway -c $RT/sway.conf > $RT/sway.log 2>&1 &
SW=$!
sleep 2
export WAYLAND_DISPLAY=wayland-1
test -S "$RT/$WAYLAND_DISPLAY" || exit 1

# Start persistent virtual devices BEFORE shotori so seat0 gets capabilities=3:
mkfifo $RT/input.fifo
"$VPTR" keep 1600 1000 < $RT/input.fifo > $RT/vptr.log 2>&1 &
KP=$!
exec 3>"$RT/input.fifo"
sleep 0.3

"$APP" capture > $RT/app.log 2>&1 &
AP=$!
sleep 3.5
printf "drag 180 120 1060 660 20\nsleep 150\nkey r\nsleep 120\ndrag 240 190 520 390 16\nmove 380 190\nscroll 1 8\n" >&3
sleep 1.5
grim -o HEADLESS-1 "$OUT"

exec 3>&-
kill $AP $KP $SW 2>/dev/null
rm -rf $RT
'
```

Then read the PNG. `target/headless/` is under the gitignored `/target`, and
everything the agent needs to read must live inside the repository: the
sandbox gives the shell its own private `/tmp`.

Swap the last part for other runs:

```sh
"$APP" settings                                  # the settings window
SHOTORI_DEBUG_SELECTION=200,150,700,500 "$APP" capture  # the selection overlay
"$APP" full -p /abs/path/out.png -d 0.5           # the non-interactive capture path
```

`default_border none` is not cosmetic: with sway's default `border normal`,
sway draws its **own 28px title bar** into the window rect (the wayland tree
reports the toplevel at `y=28`), and every capture shows a phantom title strip
above the app's real one. Constrain `resolution` to the window's own size
(1120x780) when reviewing layout at its default size.

### Reviewing crop editing

With `SHOTORI_DEBUG_TARGET=HEADLESS-1` and
`SHOTORI_DEBUG_SELECTION=150,110,700,430`, set
`SHOTORI_DEBUG_EDITING_SCENE=hover|selected|reselect|cancel|rectangle|ellipse|numbers|lens|multiselect|spotlight|textstyles`
to inspect annotation hover outlines, handles, multi-selection, sequence
badges, magnifiers, spotlights, text styles, crop reselection, and
cancellation. Use `vptr keep` for real drags, text entry and keyboard resizing.
With the default shortcuts, Ctrl+Right three times, Ctrl+Down twice,
and Ctrl+Shift+Up twice should change the initial selection to
`150,112,703,430`. Check that the copied PNG uses the correct scale.

### Reviewing the settings window

Launch `"$APP" settings capture` in the isolated environment above.
Toggle a switch and check the immediate write under `$XDG_CONFIG_HOME/shotori`.
Check theme cards, sidebar collapse and shortcut recording. On a capture,
drag a size slider, change a swatch and verify the exported mark. Type
into a text annotation and compare the copied pixels after Enter.
For a pin, right-click, rotate and check that the copied dimensions swap.
Reopen the panel and confirm that the saved value persists. To test
conflict handling, edit the temporary file while the panel is open.
Verify that saving refuses to overwrite the concurrent change.

For a scroll regression check, open `settings pin` in a 1600 × 1000
isolated output at scale 1. Scroll to the bottom and capture the frame
before and after toggling snap to screen edges. The switch track and
thumb should change in place. Compare the row label positions, excluding
the fading scrollbar. Change the zoom step and double-click action, then
collapse the sidebar. The same rows should stay visible. Switch to
Appearance, scroll down and select another visible palette. Verify the
colors change without jumping to the page title.

## Why the `niri msg action spawn` wrapper

The agent's sandbox masks `/dev/dri`, so a Vulkan client started from inside it
dies in `vkCreateInstance` (`Found no drivers!`) — blade has no software
fallback, and no lavapipe is installed. `niri msg action spawn` hands the command
to the compositor's own session, which sees the render node. It maps nothing:
it is a process launcher, not a window request.

- `systemd-run --user` would be the portable equivalent, but the sandbox has no
  session bus (`Failed to connect to user scope bus`).
- On a non-niri session, run the same block from a terminal inside the session.
- If you forget the wrapper, the app's log says `vkCreateInstance: Found no
  drivers!` and grim still writes a PNG — all magenta.

## Interactive input in headless sway: `vptr keep` vs `SHOTORI_DEBUG_*`

`WLR_LIBINPUT_NO_DEVICES=1` keeps the maintainer's physical keyboard and mouse
out of the headless session, starting `seat0` with `capabilities: 0`. Two
measured traps broke naive virtual-input attempts before `vptr keep` solved
both:

1. **The seat-capability timeline**: if `shotori` maps its `wlr-layer-shell`
   surface while `seat0` still has `capabilities: 0`, sway never grants focus.
   Starting `vptr keep W H < input.fifo &` **before** launching `shotori`
   attaches a persistent `zwlr_virtual_pointer_v1` and `zwp_virtual_keyboard_v1`,
   raising `seat0` to `capabilities: 3` (`keyboard | pointer`).
2. **Ephemeral pointer disconnect on drag / `axis_discrete` on wheel**:
   short-lived `vptr down` CLI calls destroy their virtual pointer on process
   exit, causing wlroots to auto-release held buttons before `vptr move` runs;
   and wlroots drops `AxisSource::Wheel` frames that lack `axis_discrete`.
   `vptr keep [W H]` executes the entire gesture stream on one persistent
   connection:
   - `move X Y [W H]`
   - `click | dclick | rclick X Y [W H]`
   - `drag X1 Y1 X2 Y2 [STEPS]` (and `down [left|right]` / `up [left|right]`)
   - `scroll | hscroll LINES [STEPS]` (positive = scroll/step up, negative = down)
   - `mods shift|ctrl|alt|super|shift+alt|none`
   - `key CHORD` (or bare `CHORD`), `extent W H`, `sleep MS`

When you only need a fast deterministic snapshot of a pre-built scene (without
scripting pointer coordinates), use the `SHOTORI_DEBUG_*` backdoors in
`crates/ui/src/e2e.rs` directly; when testing end-to-end pointer drags, handle bends,
sidebar clicks, or wheel scrolling, drive `vptr keep`.

## Session tests

Run `cargo test -p shotori-nsh` for event routing and crop assertions.
Use private Sway for window stacking, grabs, pixel output and keyboard focus.

## Gotchas

- **Never `pkill -f <pattern>` when the pattern appears in your own command
  line.** The sandboxed shell and the spawned process share a PID namespace, so
  `pkill -f 'shotori settings'` kills the shell that issued it. Kill by exact
  PID captured in the block (`$AP`, `$SW`).
- App boot plus font cache needs ~4–6 s. Capture earlier and the frame is pure
  magenta.
- **Use `WLR_RENDERER=vulkan`, not `pixman` or `gles2`.** `pixman` cannot import
  the client's GPU buffers, and wlroots's `gles2` headless readback announces
  24-bit `BGR888` (`stride = w * 3`) instead of 32-bit `XRGB8888` (`stride = w * 4`).
  `WLR_RENDERER=vulkan` announces 32-bit `XRGB8888` cleanly.
- The session contains no other toplevels: omit `SHOTORI_DEBUG_TARGET` (it
  restricts overlays to a named output) and expect
  `window snap: no visible windows` in the app log.
- Sway names its socket `wayland-1` inside a fresh `XDG_RUNTIME_DIR`. If a
  future sway changes that, `$(ls $RT | grep wayland)` is the robust lookup.
- If a session ever looks stuck, list processes from the compositor session:
  `niri msg action spawn -- sh -c 'pgrep -a sway > /abs/path/in/repo/procs.txt'`.

## Related

- `crates/vptr` — persistent (`vptr keep [W H]`) and one-shot virtual pointer +
  keyboard injector (`zwlr_virtual_pointer_v1` + `zwp_virtual_keyboard_v1`) for
  headless sway e2e and live sessions.
- `crates/scrollprobe` — frame-sequence driver for the long-capture matcher.
- `crates/ui/src/e2e.rs` — deterministic `SHOTORI_DEBUG_*` scene/action backdoors for
  fast single-shot headless snapshots.

## NSH drawing and export comparison

Use two release builds in separate runs of the private compositor above.
Set one 1440×900 output to a solid background. With `vptr keep 1440 900`,
drag from (60,70) to (1370,807), press R and let the toolbar settle.
Press at (220,193). For i from 1 through 220 move to (220+5i,193+2i)
and send a 6 ms sleep after each move. Release, wait 200 ms and press
Enter. Compare the PNG from `wl-paste -t image/png` across builds.

Measure process CPU time by subtracting fields 14 and 15 of
`/proc/$pid/stat` at drag start from their last observed values before
exit, then dividing the sum by `getconf CLK_TCK`. Report the median of
three runs. This includes copy and excludes compositor CPU time. Fixed
input delays make wall time unsuitable for inferring frame rate.

For pencil parity use individual moves spaced by 180 ms. Compare the
exported PNG separately from a compositor screenshot. Resizing a canvas
under a stationary cursor can otherwise feed duplicate samples to the
smoothing filter even with identical Wayland motion events.

## Scroll frame and preview regression

In the isolated compositor above, use a 1600 × 1000 test document with
distinct numbered rows. Start `gui -r 180,120,880,540`, send `key ctrl-l`,
then `drag 620 107 640 207 15`. Save with Ctrl+S. Compare the entire
880 × 540 result with the original at (180, 220). Old frame strokes
must be absent. At scale 1.25 use a 720 × 480 region at (160, 120),
drag down 80 logical pixels and compare 900 × 600 at (200, 250).

Repeat with a scrollable surface. Wheel over the region to grow the
sheet, then over the preview to look back. Drag the rail and click Follow.
The document must only move during the first step. Compare all exported
rows against the source. Also test a wide selection, a full output with
and without a secondary display, and switching axis before the first fold.

See [measured canvas scenarios](canvas-performance.md) for a repeatable drag sequence and the Wayland trace parser.
