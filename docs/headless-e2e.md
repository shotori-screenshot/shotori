# Headless screenshots (development aid)

This example uses a private Sway session to test rendering, layer-shell
surfaces and screen capture without exposing a live desktop or stealing
focus. Use `vptr keep` to simulate pointer and keyboard input.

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

Run from the repository root with render node access. Set `APP` and `VPTR`
to absolute paths after `cargo build --release -p shotori -p vptr`.

```sh
sh -c '
APP=/abs/path/to/target/release/shotori
VPTR=/abs/path/to/target/release/vptr
OUT=/abs/path/to/target/headless/interactive.png
mkdir -p "$(dirname "$OUT")" || exit 1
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

Inspect the PNG at `$OUT`. The example uses `target/headless/` because
it is ignored by version control. Choose a location accessible to both
the capture process and your image viewer.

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

For [#149](https://github.com/shotori-screenshot/shotori/issues/149),
start with `SHOTORI_DEBUG_SELECTION=150,110,700,430` and no editing scene.
Use different fonts for GTK and the annotation, such as Adwaita Sans and
Noto Sans. Send `key t` and `click 200 210` through `vptr keep`. With
reduced motion on, check that the empty caret starts at x = 200 and
its midpoint is at y = 210, within one physical pixel. Toggle outline
and background, type two lines with Shift+Enter and check that the
first line stays in place. Repeat near the bottom right of the crop.
The first line must fit inside the crop and stay put when reopened.

In a fresh capture at size 24, click the same point, type `sdfsd` one
key at a time, then send `key f` 42 times. Check that
the caret follows the last letter. Type `x` and verify it appears at that
insertion point. Repeat at 1× and 1.25× with the same logical dimensions.

To catch single-frame flicker, capture the text area continuously during
the run. In the isolated session, use `wtype -d 70` with 42 letters and
sample `grim -t ppm -g "168,184 700x86" -` between keystrokes. The
`sdfsd` prefix must remain visible throughout. Check that the caret is
one physical pixel wide at 1× and 1.25× and two at 1.5× and 2×.
Repeat with reduced motion and on a reopened label. Then alternate
between tools using shortcuts and clicks. Sample an untouched command
at the end of the primary row to catch missing icons during transitions.

Use a private D-Bus session and a separate Fcitx5 profile with Pinyin
for the IME check. Start the capture with `GTK_IM_MODULE=fcitx` in the
isolated desktop. Type `abc` in English, switch to Pinyin, and type
`nihao`. Check the underline and candidate window. Space should produce
`abc你好`. Type `zhong`, then Escape. The editor should still show `abc你好`.
Start composing again, click between two letters and press Space. Check
that no candidate from the previous insertion point appears there.

Repeat with `GTK_IM_MODULE=wayland` and a compositor supporting
`text-input-v3` and `input-method-v2`. On an isolated niri desktop, first
focus a different text field near the lower left. Start Shotori and
type `ni` immediately in a new label near the center. The candidate
window should open below the preedit and follow it after Shift+Enter.
In the synthetic run, `WAYLAND_DEBUG=client` should show a nonempty
`set_cursor_rectangle` at the label before the first preedit. At 125%
scale, a logical x of 655 corresponds to a screen x near 819. Also try
typing `ab`, Left, `x` in rapid succession and check for `axb`.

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

## Render node access

Set `WLR_RENDER_DRM_DEVICE` to an accessible Vulkan render node on your
machine. The example uses `/dev/dri/renderD128`.
A magenta screenshot alone does not prove the client started. Check the
client log for Vulkan initialization errors before inspecting pixels.

## Interactive input in headless sway: `vptr keep` vs `SHOTORI_DEBUG_*`

`WLR_LIBINPUT_NO_DEVICES=1` keeps the host keyboard and mouse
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

### Keyboard focus across displays

Use two headless outputs with different solid colors, one at 1× and one
at 1.25×. Set `mouse_warping none` and `focus_follows_mouse no`. Save a
reference with `grim -o` for each output. Park the virtual pointer on one,
then use `swaymsg focus output HEADLESS-2` to focus the other. Confirm
the focused name with `shotori outputs --json`.

1. Start capture with `SHOTORI_DEBUG_SAVE_PATH` set to a fresh PNG. Without
   moving the pointer, send `key ctrl-a` and `key ctrl-s`. Compare dimensions
   and every pixel with the focused output. Swap the displays and repeat.
2. Repeat with two and three presses before saving. Check the desktop
   union, then the original display. The toolbar stays on the same screen.
3. In a new session move once to the other display before selecting.
   Verify that display wins even on a single jump. Repeat with window
   snapping and accessibility regions off and with no application windows.

## Gotchas

- Stop test processes by their saved PIDs. A broad `pkill -f` pattern can also
  match the calling shell or an unrelated session.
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
- If a session looks stuck, use `pgrep -a sway` and match the private config path.

## Related

- `crates/vptr` — persistent (`vptr keep [W H]`) and one-shot virtual pointer +
  keyboard injector (`zwlr_virtual_pointer_v1` + `zwp_virtual_keyboard_v1`) for
  private headless Sway sessions.
- `crates/scrollprobe` — screencopy and pointer diagnostic probe. Run `scrollprobe full HEADLESS-1` to inspect buffer negotiation.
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

## Recording deck and live pixel regression

On a host with a working Vulkan H.264 encoder, use the private compositor
above with a solid `#d6dce1` output at **1280 × 800 logical**. Use the
same logical size for `vptr keep`. In its isolated settings disable cursor
capture and notifications, set a short maximum duration, and point direct
auto-save at a fresh directory under the isolated home. Keep the laser
off the document for the flat-color comparison.

1. Launch `capture`, send `drag 200 100 910 500 15`, wait for the selection
   and send `key ctrl-r`. Record a burst around (390, 495), 330 × 160,
   starting before the command. The deck should enter once at (402, 510).
   A new second on the clock must leave button positions and opacity alone.
2. Press Pause at (488, 529), drag out to (340, 570), and release. Expect
   continued recording. Click Pause and Resume and hold the pointer on
   the button long enough to trigger any delayed native tooltip. Toggle
   the laser twice at (523, 529) without pressing inside the crop. Save
   at (615, 529). Check the real MP4 dimensions with `ffprobe`.
3. Inspect every encoded frame, especially the bottom edge above the bar.
   For a flat desktop, use FFmpeg's `signalstats,metadata=print` filter
   to flag frames whose luma range exceeds compression noise. A tooltip
   can appear in just a few frames. Inspect flagged frames visually.
   Repeat at 1.25× with a 1600 × 1000 physical output.
4. In separate sessions drag the external grip and test a nearly full-screen
   crop. The local deck unmaps during motion. In the overlapping fallback,
   leave the bar for two seconds, then move to (636, 799) to reveal it.
   With either reduced-motion setting the fade should disappear. A visible
   overlapping fallback on Wayland can itself enter the recording.
5. Press the format control at (569, 529), drag away and release.
   The menu stays closed. Open, dismiss, then reopen and choose GIF.
   Pause, change the solid background, resume and click Copy at (650, 529).
   Resolve the file from both `text/uri-list` and
   `x-special/gnome-copied-files` after exit. Check the GIF loop flag,
   dimensions and both colors in order. Reuse the private state directory
   and save without changing format. Verify GIF again, including the URI
   with `copy_on_save`. Switch back to MP4 and repeat. A manually typed
   extension overrides a single save. Inspect streams with `ffprobe`.
   Check that opening the menu adds no pixels to clips with the bar on
   each edge. Include (260, 12) sized 760 × 732 and (260, 56) sized
   760 × 738 where only the compact menu fits.
6. Remove FFmpeg from the private app's PATH for one run. For another,
   substitute a process that writes a truncated stream and exits zero.
   Require a failed export, an intact previous GIF and an unchanged
   clipboard. From the returned controls choose MP4, save and decode it.
   Cancel the picker separately and require no output or leftover source.
   For CLI GIF export, expect a nonzero status and a playable MP4 beside
   the requested file. Pre-create that name too and verify it survives.
7. Check the last repaint without the HUD. Run `shotori record --fps 2
   --duration 2.2 --no-cursor clip.mp4` in the private session. After one
   second change the background twice 120 ms apart and leave it still.
   Compare the last decoded frame with the final solid color. Repeat with
   `clip.gif` and a 1.3-second stop before the next pacing interval.
   A previously dropped repaint left the final second on an intermediate
   background, sometimes the black frame between two Sway backgrounds.
8. Check the [Wayland laser](design/overlays.md#recording) separately on
   a solid `#15233b` desktop. Select `drag 320 152 960 552 16`, start
   recording and enable the laser at (608, 581). Send
   `drag 409 305 839 305 68 6`, `sleep 65` and `drag 409 457 839 457 68 6`.
   Wait one second and save at (700, 581). Decode both MP4 at 1× and
   GIF at 1.25× with reduced motion. Look for two continuous red strokes
   with a clean gap, decreasing brightness 60 logical pixels behind the
   endpoint and a final frame matching the background. Repeat with a
   one-second hold before release. Only the dot should remain. Turn off
   the laser mid-fade and re-enable it. No ink should return.

## Save and recovery

Use the private compositor above with a fresh configuration and a synthetic
desktop. Set `[export]` to `auto_save = true`, `remember_last_dir = true`
and `copy_on_save = false`. Choose two existing, distinct directories inside
the test root. Set `save_dir` to the first and write the second path into
`$XDG_STATE_HOME/shotori/last-save-dir`. Leave `SHOTORI_DEBUG_SAVE_PATH`
unset. Seed the private clipboard with a sentinel before each run.

1. Save a recording and a scroll sheet. The first directory should contain
   the MP4 and image. Check the decoded files, unchanged clipboard, empty
   second directory and absence of a dialog. Repeat with the debug path
   set to a different file of the correct type. Only that file should appear.
2. Disable automatic saving. A picker should start in the second directory.
   Cancel it and verify the disposable recording is gone. Choose an
   extensionless video destination in another round and check for one MP4.
3. To exercise the fallback without a portal, point the private session bus
   at an unused socket under the test root. Put a test `zenity` executable
   first on the private child's PATH. Test a startup failure (exit 1),
   cancellation (exit with `$ZENITY_CANCEL`), an absolute path under a
   nonexistent parent and a reply delayed past 120 seconds.
   On error expect the recording controls to return without resuming
   capture. Check that the late destination stays absent and the clipboard
   still holds the sentinel. Make the next save succeed and decode the
   recording with the source time base. A fixed-rate output can round two
   distinct ticks to the same timestamp. Only explicit cancellation
   should discard the recording. Keep the private session off the live bus.
4. Set `[export].filename_template` to `"Shotori_%Y-%m-%d"`. Run
   `shotori full --path DIR` twice against the same test directory with
   different backgrounds. The second file should have a `_1` suffix.
   Compare both decoded files with the respective sources.
5. With automatic saving off, have the private picker return an image
   path under a missing parent, then a valid path. Repeat with a name
   without an extension whose completed PNG already exists. Check the
   original bytes, the final pixels and the remembered directory. Cancel
   on the second prompt in a separate run. The sentinel and remembered
   directory must survive. No recovery PNG should appear.
6. Make the picker itself fail after one-shot capture teardown. Require
   failure status and a readable `recovery-*.png` path on stderr. Check
   mode 0600, exact pixels and unchanged history and clipboard. Repeat
   with notifications disabled. For automatic saving to an invalid
   directory, retry a live selection and choose another destination
   for a scroll sheet after teardown.
7. Copy a known scroll sheet as the reference. Run the same scroll again
   with Shotori alone using a disposable symlink to the private Wayland
   socket as its `WAYLAND_DISPLAY`. Once the preview has settled, unlink
   only the alias. Existing clients stay connected but a new clipboard
   helper cannot connect. Press Ctrl+C. Repeat with an output resize that
   invalidates the capture instead of pressing Ctrl+C. Require visible
   controls even for a full-screen selection or a smaller output. Keep
   notifications disabled. Change the background, drag the preview rail
   and retry while the alias is missing. Expect the frozen sheet, the
   sentinel, no history or `save_on_copy` entry and no recovery PNG.
   Restore the alias and copy again. Compare the clipboard, one history
   entry and one automatic copy save with the reference. In separate runs
   leave the alias missing and use Save, Pin or Escape. Pin should fail
   the fresh output probe and reopen the frozen preview. Restore the
   alias and retry. Check the saved pixels or pinned image and unchanged
   clipboard. After a failed picker try Save again. Escape should leave
   no output.
8. Launch only the test recorder with SIGXFSZ ignored so a file-size
   limit returns a write error. Change the background until a complete
   fragment has flushed. Note the sibling MP4 size and use
   `prlimit --pid "$child" --fsize="$limit:$limit"` with 128 bytes of
   headroom. Exercise both continued recording and immediate Copy. Expect
   the normal save flow for the selected format and an unchanged clipboard.
   Decode the saved MP4 below and compare its size with the checkpoint.
   Check that an existing CLI MP4 or GIF stays intact. For CLI clipboard-only
   failure expect nonzero status and a unique recording in the private
   working directory.
9. Without the file-size limit, reject MP4 and GIF clipboard offers as
   in step 7. Require one unchanged source across failures, no orphan
   offers and controls for Format, Save, Copy and Cancel. Restore the
   alias and copy again. In separate runs save, change format before
   saving, fail a save then retry, or cancel. Decode the delivered files
   and verify that cancellation leaves the clipboard and destination alone.
10. In a fresh private session, block pin ownership by creating a regular
    file at `$XDG_RUNTIME_DIR/shotori-pins` before Ctrl+P. Check the
    error at normal, command-only and keyboard-only sizes. Expect no
    new history entry. Change the background, remove the blocker and
    retry Pin. Repeat with Copy, Save and Escape. Compare the delivered
    pixels with the reference from step 7. In a separate run disconnect
    the original output before the retry window opens. If it cannot
    reopen, check the private recovery PNG against the same reference.
11. Run `shotori record` with a duration and a directory. After the
    sibling `.NAME.mp4.shotori-part-*.mp4` appears, put an old clip at
    `NAME.mp4` and a directory at `NAME_1.mp4`. Verify that both survive
    and that `NAME_2.mp4` decodes completely. With `--clipboard`, check
    the URI against the reported path. Repeat with no path or clipboard
    option. Occupy every suffix through 100 and check that the diagnostic
    identifies a playable private file and the command fails.

```sh
ffmpeg -nostdin -v error -xerror -i "$file" -fps_mode passthrough -enc_time_base demux -f null -
```

## History recovery

Use a fresh private compositor and temporary data directory. Enable
`[history].enabled` and set both history limits to eight. Copy a known
region. Save its ID and compare the PNG with the source. Truncate only
the temporary screenshot `index.json`, then copy a different region.
Expect two entries, two matching PNGs and identical primary and backup
indexes. Run `shotori history --pin <first-id>` and rotate with R.
The pin ID must stay fixed while the file changes. Compare with the
original rotated 90 degrees. Close all pins, truncate the temporary pin
index and run `shotori pin --restore`. Decrease opacity with the left
bracket key. Both indexes must now agree on the edited pin and opacity.
Check the two tabs in `shotori history` and `shotori history pins`.

Hold an exclusive `flock` on the temporary store's `.history.lock`.
Refresh its tab and switch to the other tab while loading. Verify that
the second grid remains usable. Switch back, release the lock and check
the count and thumbnails. Repeat in reverse. With a non-root test user,
make the temporary `index.json` unreadable. Expect folder guidance, Retry,
no count and disabled Clear. Restore its permissions and retry. Copy a
known card, compare every pixel, then remove it and inspect both indexes.
Repeat with each reduced-motion setting. Sample the marker and loading
track during the transition as well as after it settles.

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

For drag latency, select a 710 × 400 region at (200, 100) on a 1280 × 800
output at scale 1. Grow the sheet to 1408 rows as described below.
The right panel should have a 236 × 308 image well. Use the persistent
pointer to send `drag 1172 357 1172 252 110 5` and the reverse. Sample
`grim -c -g '922,151 264x308'` throughout. Measure the distance from the
cursor to the top of the accent thumb against its value at rest. Check
that the document moves with the thumb, including the first reversal.
Stop midway with part of the viewport outline visible. After release
the text can sharpen but the location must hold. Repeat while paused,
at fractional scale with adjusted coordinates and with reduced motion.
Check the first and last rows with Follow, then compare the export.

Also start a fresh process with a 400 × 710 region at (200, 40).
Switch to horizontal growth before the first displacement. With 1408
columns captured, drag from (862, 621) to (862, 180) over 64 steps at
4 ms intervals. Check the first movement separately. The first partial
viewport outline should appear as the thumb starts moving. A warm
second drag alone can hide a first-draw stall. Reverse and release
at (862, 555). The outline must stay clipped to the same columns.

For the last-step regression, use a 710 × 400 physical crop of a static
page with 194-pixel cards, small changing labels and repeated text.
Advance by 112 physical pixels per wheel event. Finish on the third,
fifth and ninth steps in separate sessions. Compare every pixel with
the corresponding source prefix at heights 736, 960 and 1408. Check the
actual final viewport separately so a dropped wheel event cannot pass
as a matcher result. Repeat with the page delaying its wheel handler by
150 ms and send Ctrl+S immediately after the last wheel event. The
virtual keyboard holds modifiers for 120 ms before the key press, so
this can place the final repaint just after the finish command.

Replace the page briefly with solid white. Hold it past the waiting
hint and inspect the warning. Return to the page one step farther
down. Expect a single status change, the old preview retained until
the next image loads and no white rows in the exported PNG.

See [measured canvas scenarios](canvas-performance.md) for a repeatable drag sequence and the Wayland trace parser.

For the compact cases use a 1280 × 800 logical output. A crop from
(90, 100) to (1108, 500) leaves exactly a 160-point side panel. A crop
from (40, 48) to (1240, 726) leaves the minimum 48-point bottom strip.
Check that all seven targets fit, the latter has no hairline preview,
and Pause and Escape work. A crop from (2, 2) to (1278, 798) on a single
output leaves no panel. Repeat the keyboard test and confirm Escape
leaves the original clipboard contents unchanged.

### Collecting a collage on Wayland

Use the private seat above with a 1280 × 800 logical output. Set
`SHOTORI_DEBUG_SAVE_PATH` inside the private directory and enable
screenshot history in its settings. Set a text sentinel with `wl-copy`.

1. Put distinct solid colors in two full-screen windows on separate Sway
   workspaces. Drag from (320, 570) to (960, 760) on the first and send
   `key ctrl-j`. Check the thumbnail and count, then change workspaces.
   The floating strip must remain accessible. Check `wl-paste` and the
   history directory before finishing.
2. Choose Capture next and cancel with Escape. Repeat and capture the
   same coordinates in reverse. The crop includes the previous location
   of the strip. Add again, expand the preview and drag the second item
   before the first. Undo, recapture and cancel. Verify the first two
   images remain in order.
3. Save the result. At 1× expect 640 × 388 with exactly 121,600 pixels
   of each color and 5,120 white pixels. At 1.25× compare each crop with
   its independently rounded source edges. The gap stays eight physical
   pixels. Repeat with Enter in the second editor and decode the
   clipboard PNG. Expect one history entry. Compare the pin history
   raster with the same reference after a separate Ctrl+P run.
4. On a local page eleven screens tall, capture the first paragraph.
   With the strip visible, send End and capture the last paragraph.
   Compare the two exported sections with the corresponding source
   pixels. A contrasting intervening section must leave no trace.
5. Use a directory as the fixed save path to force a write failure.
   Remove that empty test directory and retry from the strip. Check
   that the final crop appears once. Also disable the strip's original
   output after connecting a second private output. Finish on the new
   screen and check that the first crop retained its resolution.
6. Repeat step 2 with a bare `shotori` launcher, then `shotori capture`
   or `shotori gui` in place of the button. Repeat the launcher while
   the editor is already active. A single Escape returns to the same
   strip. Finish with Enter or Add followed by Copy. Check the 640 × 388
   reference from step 3, a single history entry and no leftover editor.
   A new launcher after finishing should start an ordinary capture.

### Capsule motion and reduced motion

The [native motion check](design/checks.md#native-motion-check) automates
the disclosure on a fresh private seat. For additional surfaces follow
[the frame procedure](design/review.md#capture-a-transition). In a private
session set `[capture]` *reduce_motion* to true for one launch. Reset it
to false and set `gtk-enable-animations=false` under `[Settings]` in
the private `$XDG_CONFIG_HOME/gtk-4.0/settings.ini` for a second launch.
Compare with both flags permitting motion. Include a reversal while the
transition is still running and an idle sample after it settles.
