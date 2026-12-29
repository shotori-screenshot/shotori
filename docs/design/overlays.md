# Live overlays, recognition and desktop feedback

[Capsule](capsule.md) · [Capture canvas](capture.md) · [Toolbar](toolbar.md) · [Collage](collage.md)

An overlay has two audiences. The operator needs reachable commands.
The person viewing the resulting image or video needs an unobstructed
sample. Specify both outcomes before choosing a surface.

The following measurements describe current implementations in logical
points unless marked otherwise. **Existing differences** identify local
treatments and gaps. New controls should share the [Capsule implementation](../../crates/shotori-nsh/src/capsule.rs)
and [toolbar feedback](toolbar.md) for the same role. Retain specialized
geometry where enlarging a control would obscure sampled pixels.

## Choose a surface and its input owner

| Job | Pointer and keyboard | Motion boundary |
| --- | --- | --- |
| Outline a region | Transparent outside the grip. In Wayland laser mode the recording interior receives the gesture. | Match the sample origin directly. Never ease a grip, a sample rectangle or a resize. |
| Run a recording | Only the bar and enabled recording controls take pointer input. The source application keeps keyboard focus. | Introduce the controls once. Update the clock and progress in place. |
| Follow a scrolling page | Wheel events inside the sample reach the page. Events on the preview inspect the sheet. Preserve keyboard finish and cancel even when no panel fits. | Keep the last good bitmap mounted. A camera update should move only the viewport indicator and rail. |
| Manipulate a pin | Hit the top visible pin, or only the unlock chip on a locked pin. Its menu takes keyboard input. Its badge never does. | Keep the image stable through focus, movement and zoom. Animate the menu or notice independently. |
| Request a decision | An OCR setup window or native picker owns the next decision. Release any exclusive capture input first. | A dismissed owner must release input immediately. Never wait for an exit effect before showing the next surface. |
| Report completion | Use the desktop's notification service or a local badge owned by the active pin. | The desktop owns native presentation. Updating one repeated value must not replay an entrance. |

Use the [placement model](../../crates/model/src/placement.rs) for live
frames. The sample must fit on one output. Draw four 2-point strokes
outside it with 2 points of clear space before the sample. Clip the
strokes to that output. A frame at the screen edge may lose a stroke.
Never shrink the sample or move a stroke inward to recover it.

## Controls beside a live sample

[Shared live controls](../../crates/shotori-nsh/src/canvas/live.rs) use
the toolbar material, rim, radius 14, shadow and 8-point command radius.
Keep the assigned native rectangle intact. A 4-point rise could crop the
lower edge. Instead the whole panel enters once at 97% scale and 35%
opacity, reaching 100% of both over 160 ms. Never reserve extra sampling
space for a shadow. GTK clears the embedded dark and light AppView fills
so the four corners show the desktop. AppKit keeps its glass treatment
and Win32 its configured backdrop.

Use the [shared press response](motion.md) for all commands. Swap the
glyph inside a toggle on acknowledgement with the 160 ms rise and fade.
The hit target stays mounted. Pair its selected semantics and solid
accent with contrasting ink even if the pointer rests on the control.
With either motion preference reduced, enter at rest, change ink and
icon immediately, and preserve pressed opacity and disabled state.

**Keep every hint inside the deck.** NSH can map a tooltip above the
trigger even when the trigger sits entirely outside the sample. A pause
tooltip below a crop was visible in the last rows of an encoded frame.
Provide an accessible action name everywhere. Use only inline hints
where space allows. Inspect the exported pixels while a pointer rests
on the first and last controls.

## Recording

See [controller](../../crates/shotori-nsh/src/record.rs),
[recording bar](../../crates/shotori-nsh/src/canvas/record.rs),
[GTK frame](../../crates/shotori-nsh/src/linux/record_frame.rs) and
[platform differences](../rfc/src/record.md).

### Fit and appearance

- Require both axes to meet the [16-point minimum](../../crates/platform/src/record.rs).
  Try a 305 × 38 bar on Linux and 270 × 38 on other hosts. Leave a
  10-point gap. Try below, above, right, then left. Prefer positions
  with 96 points clear for the menu before trying tighter fits. Center
  along the shared edge and clamp to the display. Next try another output
  with 10-point margins. The last choice is bottom center on the source
  display. Reject a launch if controls cannot fit or open.
- A movable region has a 54 × 18 grip, 6 away from the sample. Prefer
  above, below, then either side. Shift it clear of the bar. Hide it when
  movement is disabled, while finalizing or if no exterior location fits.
  The GTK dots use toolbar ink over the sheet material and rim.
- Keep the elapsed time on the left, minutes and seconds separated by a
  colon with at least two digits per field. Use an 8-point status dot,
  4 points to the 12-point clock, 5 horizontal padding inside the rim
  and a group of 32-square controls with 3-point gaps and 18-point
  glyphs. Reserve 61 points for the clock. At 38 high the row
  leaves 2 clear vertical points inside the rim. In order, show Pause
  or Resume, Laser where available, Format, Save, Copy, Cancel.
- Format is one 54 × 32 dropdown. Center the current 12-point semibold
  label and 14-point chevron with a 3-point gap. Restore the last choice
  on the first frame. Start with MP4 when there is no saved choice.
  Keep the accessible name, visible label and native checkmark in sync.
  The chevron rotates 180 degrees over 160 ms ease-out on open and
  reverses on dismissal. Under reduced motion it changes immediately.
  Native menu motion follows the host.
- On GTK align the menu with the trigger and open away from the crop.
  If only the bar fits, offer the other format in a single menu row
  over the finish controls. Dismissal restores those controls. Opening
  the menu never changes the choice or finishes capture.
- Recording uses red `#E5484D`, paused uses amber `#F5A623`. The dot is
  opaque and the frame uses 242/255 alpha. Pair this color change with
  the visible Pause or Play glyph and localized accessible action.
  Keep Cancel visually separate from finishing a recording.

### Live behavior

| Event | Required response |
| --- | --- |
| Start, pause, resume | Draw the outline promptly. A second pause toggle must wait for the worker to acknowledge the first. Change the phase color and icon together. Keep the clock stable during pause. Resume with the current pixels even on an idle desktop. Ordinary elapsed-time reports are throttled to at most one per 200 ms. |
| Move the frame | Begin when either axis reaches 2 points of motion. A grip click has no recording effect. Preserve the recording phase, output and track dimensions. Follow the latest pointer on the frame clock. On GTK hide a moving local bar and restore it after 65 ms of stillness. A bar on another display stays visible. |
| Expose overlapping controls | The [GTK host](../../crates/shotori-nsh/src/linux.rs) hides the fallback bar after 2 seconds away. Leave a centered 305 × 2 target along the bottom edge to reveal it. Hover, pause, an open menu or finalization keeps it visible. AppKit and Win32 use capture exclusion. |
| Point with the Wayland laser | Exchange grip input for input inside the crop. Press for a white-centered red glow of radius 22. Drag to leave a continuous trail. Clip both to the crop. Keep the dot bright while held and fade it over 850 ms on release. Switching off clears both immediately and restores pass-through. |
| Choose MP4 or GIF | Release over the trigger to open the menu, including while paused. A drag away cancels the press. Selecting a format changes only the label and preference. Keep the choice even if this recording is discarded. Dismissing the menu or choosing the current format leaves it unchanged. |
| Save or Copy | Freeze the chosen format at activation. Remove border, grip and laser. Replace commands with an action label and progress. Keep one finish in flight. Save directly or close the overlay before the picker. An explicit extension overrides only this save. Copy offers a file in the selected format without a picker. |
| GIF conversion | Keep the localized saving or copying label and pending segment through both passes. If FFmpeg is missing, explain the dependency and allow switching to MP4. |
| Cancel | Cancel before finalization or on the retry row discards the recording. Canceling the destination picker also discards it. |
| Fail to save or copy | Replace progress with a persistent error in the clock and capture-control space. Bring the action row back with the standard 160 ms entrance. Keep Format, Save, Copy and Cancel in place. Keep the frame, laser and pause hidden. After a failed automatic save let Save choose a new location. If a picker fails, restore the controls without restarting capture. |
| Stop early | Route any usable footage through Save, including an interruption while finishing Copy. Report the early stop and actual saved file only after delivery. Keep internal paths and technical errors in diagnostics. Show a failure without a playback action if the file cannot be verified. |

Finalization has no trustworthy percentage. The current 4-point progress
track is inset 11 on each side, radius 2. Its moving segment occupies
25% of the track with a 24-point minimum, bounded to the track. For a
known transfer show the actual rounded percentage. At zero the fill is
empty. A positive fill gets at least 6 points and never exceeds the track.
The Linux track is 304 points long. Other hosts use 269 points. At 50%
fill half the measured track.

Replace the row once when finalization starts. Show the action text,
then a [pending segment](motion.md) until the transfer size is known.
An unknown total under reduced motion uses a centered segment. A known
transfer updates the existing fill and percentage directly. A fast export
can finish before the next painted frame. Never prolong it for feedback.

On GTK, hide immediately on drag and when the fallback times out. On
return, fade the existing deck from 35% over 160 ms. An elapsed time
report cannot replay that fade. The laser is intentional recorded content
and its fade is independent of chrome preferences. On GTK the overlapping
fallback bar itself can appear in the recording while visible.

Draw the laser trail with round ends. From outside in, use red bands
14, 8 and 4 points wide at 10%, 32% and 95% opacity, then a 1.5-point
warm core at full opacity. Each segment fades linearly over 850 ms from
the moment the pointer crosses it. Scale its width from 100% to 35% in
that time. A stationary press retains only the dot once the trail expires.
Start a fresh path on each press, including during a fade. Stop repainting
after clearing the last segment or released dot.

[Watch pause, resume and laser feedback](record-motion.gif).
The example combines bursts from an isolated session with holds for
inspection. It shows the operator's view. [Watch two recorded laser
strokes](laser-trail.gif) in a direct GIF export at 1.25× with reduced
motion enabled.

## Scrolling capture

See [scroll controller](../../crates/shotori-nsh/src/scroll.rs),
[preview and rail](../../crates/shotori-nsh/src/canvas/scroll.rs),
[GTK input](../../crates/shotori-nsh/src/linux/scroll_frame.rs) and
[worker behavior](../rfc/src/scroll.md).

### Fit the preview without covering the source

1. Prefer a side with at least 276 free, then a compact side with at
   least 172. Break ties within a tier to the right. Resolve width with
   `scroll_panel_width` between 160 and 264, separated by 12. Align to
   the sample top within the output. The usual side height is the larger
   of 184 and the sample height, capped to the screen.
2. With no side available, try an aligned strip below or above, width
   176–460 capped to screen width, height 48–240. Reserve 26 points for
   grip clearance. Keep the panel entirely clear throughout a drag.
3. Next try another output of at least 284 × 204. Place the preview at
   (10, 10) there without changing the sampling output. For a full-screen
   sample with no room, retain keyboard controls. The Windows host must
   obtain focus before starting a session with no clickable controls.
4. Use a 46 × 18 vertical grip with a 4-point gap, centered above or below.
   Hide it when neither fits, while paused or after horizontal growth
   locks the axis. GTK shows two contrasting chevrons on an accent pill.

### Anatomy and live states

| Part | Current geometry | Behavior |
| --- | --- | --- |
| Shell and labels | Rim 1, padding 6. At height 96 add a 22-high dimensions line with a 6-point dot. At 142 reserve another 22 for status, or 36 for two lines if width is below 240. | Use 12-point dimensions, 11.5-point inline hints and status. Keep phase and correction text in toolbar ink. The growing dimension follows the active axis. Pause takes priority. Only a changed status enters. |
| Image well | Width minus 28. Height minus 48 and the reserved label rows. Below 18 available points of height, hide the well and rail. Otherwise use radius 8 with a recessed backing. | Fit from the top and clip both image slots to this same well. Keep a 1-point accent viewport outline only while it describes a smaller area. |
| Rail | Reserve 14 for pointer input. Draw an 8-wide accent thumb with radius 4. Keep at least 18 of thumb height within the available well. | Hide when all rows fit. Drag relative to the grab point. A track press outside the thumb centers it on the press. Map the full travel to the first through last available window. |
| Command row | Height 32. Leave 2 above. Center vertically in a command-only strip 48–65 high. Use seven fixed targets. | Pause or Resume, axis change, Follow, Pin, Save, Copy, Cancel. Disable axis after growth and Follow outside a manual peek. Preserve positions across both changes. |

For a 264 × 400 deck the preview is **236 × 308**, with a separate
14-point rail. Publish the well's dimensions and display scale together.
A status change must retain the current texture. On an image load
failure leave the last valid image visible.

- While waiting, show the current size and allow the axis to change.
  On the first accepted growth, lock the axis. During following, update
  the visible window and sheet size together. A wheel line over the preview
  moves 18 rows. Follow returns to the current capture position.
- A rejection leaves the sheet unchanged. Distinguish missing overlap,
  unstable pixels, stalled progress, layout shift and maximum length.
  If the rejected frame repeats, keep its warning visible. Identical
  polls must neither replay the entrance nor advance the stall counter.
  Guide the user back into overlap when recovery is possible. Resume
  still requires overlap. Do not simulate growth with eased scrolling.
- The grip requests a sampling hold. Keep the old frame until the worker
  acknowledges it. Move vertically and update a side panel with the frame.
  Releasing before growth replaces the seed. After vertical growth, match
  the new sample against the accepted viewport. A finish queued on release
  must use the new region.
- Space and the pause button request the same worker transition. Keep
  the current icon, status and grip until the worker acknowledges it.
  Ignore another toggle or grip press while waiting. A burst of preview
  movements must leave pause, axis changes and finish available.
- Fixed keys are Space for pause or resume, Enter or Ctrl+C for copy,
  Ctrl+S for save, Ctrl+P for pin and Escape for cancel. Format the
  primary modifier for the platform. Cancel publishes nothing. A failure
  with a usable partial sheet tries to copy it and reports the reason.
  Keep the preview mounted until copying succeeds. Save and Pin close
  the preview before opening a native window. If the picker fails or
  the pin is rejected, reopen the frozen preview with the same pixels.
  Show the failed action in the status row for all three exits. Use
  the short localized label if there is no status row. Replace the dimensions
  on short panels, or reuse the first three cells of a command-only
  strip. Keep Pin, Save, Copy and Cancel in their original positions.
  Disable capture changes, retain inspection of the frozen sheet and
  hide the grip. For a keyboard-only session show a centered preview
  once sampling stops. Without a sheet report failure.
  Active finish includes pending verified repaints.
  Paused finish uses the frozen sheet. Keep the selected destination if
  an optional final read fails.

Allow 14 total horizontal inset. Use 32-square cells and reduce the six
gaps from 3 to 1 before shrinking any target. When necessary, divide
the space left after the minimum gaps by seven and round down. Center
the row. At width 160 this leaves seven 20-point targets and six gaps
of 1. Each 18-point glyph can shrink to leave at least 3 on either
side. Expose action hints beside the dimensions without covering errors.

Fade in the rail over 95 ms only when the sheet becomes scrollable.
While pressed, the thumb, sheet and viewport outline move together
with zero easing, including with reduced motion. Retain the grab point
through reversals. Clip a partially visible outline at the well edge.
Keep the release position visible until its exact image loads. Never
animate the correction or replay the shell entrance on a new frame.
[Watch the live preview mount and pause](scroll-motion.gif).

## Floating pins

See [pin model](../../crates/model/src/pin.rs),
[commands](../../crates/shotori-nsh/src/pins.rs),
[Linux board](../../crates/shotori-nsh/src/canvas/pin_board.rs),
[menu and badge](../../crates/shotori-nsh/src/pins/popup.rs) and
[platform placement](../rfc/src/pins.md).

### Image, focus and movement

- Keep the image rectangular at its true aspect ratio. Overlay the optional
  1-point `pin_border` within its extent. At 2× a 1142 × 1099 pixel image
  needs 571 × 549.5 points. Preserve the half point. At native zoom with
  border disabled the interior should match the source exactly.
- On Linux, paint back to front and hit-test in reverse. Raise and target
  the chosen pin together. With shadow enabled, the focused unlocked pin
  gets a dark shadow and an accent glow. Ease only these shadows in or
  out over 95 ms. The glow accepts no input. A focus change, move or
  zoom must retain the loaded texture. Decode a
  replacement in the hidden slot before switching image and bounds.
- Move directly with the pointer. Keep a grabbable 24-point slice per
  axis on a real output where possible. The snap radii are 10 at screen
  edges and 8 at sibling pins. By default only sibling snapping is on.
  Arrows move by 1, Shift+arrows by 10.
- Wheel zoom anchors at the pointer. The default step is 1.12×, with a
  configurable 5–50% step. Ctrl+wheel adjusts opacity by default. Clamp
  opacity to 20–100%. Brackets adjust it by 10 percentage points.
  Reset zoom with 0. Double-click has no assigned action by default.
- T collapses to a 56-square thumbnail. Dragging and expanding restores
  the saved size at the new origin. L toggles click-through. Keep the
  18-square unlock target reachable. Its radius is 5, with a 13-point
  lock glyph on a sheet fill and a 1-point rim. Only this chip takes input
  on a locked pin. Hold and drag away to cancel. An unlock arriving from
  another source during the press must never lock the pin again.

### Menu, badge and editing

| Surface | Geometry and state | Dismissal and motion |
| --- | --- | --- |
| Context menu | 276 × 292, plus 28 for Unlock All when present. Radius 12, padding 8, 28-high rows and 16-point glyphs. Flip at the right and bottom edges, then clamp to the display. | Scale from 97% to 100% over 110 ms. Use the shared 95 ms hover response. Escape, outside press or loss of owner dismisses the menu. Suppress it in edit and click-through modes. |
| Opacity row | Show zoom relative to the expanded image and reserve 46 for the opacity value. Keep minus and plus on either side. Disable minus at 20% and plus at 100%. | Opacity steps keep the menu open. Release menu input before dispatching other commands. |
| Value badge | Height 32, radius 16, width 80 for percentages. Other labels use 14 per character plus 30, clamped to 96–360. Center 8 above, then below, then inside and clamp. | Scale from 97% to 100% over 85 ms. Reuse an equal-sized badge on wheel bursts and reset the 1200 ms lifetime. It takes no input and stays legible independently of image opacity. |

Keep [one feedback owner](../../crates/shotori-nsh/src/pins/manager.rs)
per output within the pin manager. A move or a new owner retires the old
badge. Use the sheet fill and rim for both transient surfaces, except
when the host owns the material. Keep the OS corner treatment intact.

Use the [shared button](controls.md#floating-command-anatomy) for the
strip, stepper, menu rows and unlock chip. Hover eases for 95 ms.
Press scales the symbol to 91% with the 120 ms response. For menu rows
keep both the label and the right-aligned shortcut still. Use 12-point
labels and 11.5-point shortcuts. Ellipsize a long label before its
shortcut can collide with Restore. Keep its full name in the hint and
accessible label. Show active grayscale, inversion and thumbnail states
with solid accent and selected semantics. With either reduced-motion
preference, settle immediately and keep pressed opacity, hover, focus,
disabled state and selection visible.

Use the top row for annotation, rotations, flips, grayscale, inversion,
collapse and click-through. Keep the percentage row separate. Below it
align labels and platform shortcuts for Copy, Save, OCR, QR, Paste and
History. Put Restore beside History and Close last. R and Shift+R rotate
in opposite directions, H and V flip, G and I toggle the two filters.
The pin keeps its unfiltered source while filters are active. Copy and
Save use the displayed image. Escape, Delete or Backspace closes the
focused pin only when an inner interaction does not own the key.

A or Space starts annotation. Keep the image fixed in a temporary
transparent editor and use the [shared toolbar](toolbar.md). Text input
and polyline completion take Enter first. Otherwise Enter applies the
edit. Escape dismisses an open control or cancels inline input first,
then can discard the edit session. Keep the previous pin intact on
cancel. If rasterization fails keep editing available. An edit can grow
into transparency around the original image. Never sample the desktop
through clear areas.

**Existing differences.** The compact menu and badge use their own
entrance scales and radii. Preserve them for these transient surfaces.
The [GTK outside-press layer](../../crates/shotori-nsh/src/linux/pin_popup.rs)
is deliberately transparent and interactive only for a menu. Using it
for a value badge would block work beneath the pin.

## OCR setup and recognition results

See [setup window](../../crates/shotori-nsh/src/panels.rs),
[desktop dispatch](../../crates/shotori/src/commands.rs),
[OCR delivery](../../crates/ocr_service/src/lib.rs) and
[QR reading order](../../crates/qr/src/lib.rs).

| Stage | Display and behavior |
| --- | --- |
| Ready | Read original capture pixels for desktop OCR and QR. Pin recognition operates on its own frame. QR needs no installation prompt. Keep the result a text operation. |
| Missing components | Open the 540 × 280 setup window only when needed. Use the panel header at 56 high with semibold title. Identify the missing engine, selected model or both. Keep privacy information visible before consent. |
| Decision | Right-align Cancel and Download in that order with equal padding and radius 8. Current NSH spacing uses `px_4`, `pb_4`, `gap_3` for the body and `gap_2` between actions. Never download on hover or initial display. |
| Running | Disable duplicate starts. Show a 5-point track, accent fill, file name, file index and count, and decimal MB to one place. Poll at 120 ms. For an unknown total use the shared pending segment. For known bytes pass 0–100 to NSH. Keep the status area scrollable and Cancel reachable. |
| Failure or cancellation | Show a download error in place and enable retry. Cancel requests a stop and closes the setup window. A requesting pin temporarily yields input and restores its presentation afterwards. Only successful setup resumes OCR. |
| Success | Normalize OCR lines according to the configured option. For QR, group by row, order left to right, deduplicate payloads and join with newlines. Copy once. Show success only after the clipboard accepts the text. |
| Empty or failed | Empty results must leave the clipboard untouched. Distinguish no content from recognition failure and clipboard failure. OCR uses the first line of the error, capped at 120 characters plus an ellipsis when truncated. |

The [setup and settings tracks](settings.md#ocr-setup-and-interrupted-work)
share pending motion and keep status text in both motion modes.
Some QR error paths, including the pin worker, log the failure. When
changing those paths add localized failure feedback. The desktop path
does not currently mount a separate OCR spinner or a results editor.

## Notifications, file pickers and tray

- Use [notifications](../../crates/notification/src/lib.rs) for results
  that outlive the initiating surface. Give the title an outcome and
  the body one useful detail. Keep each translation in
  [the locale table](../../locales/ui.yml). Successful copy, save, OCR
  and QR notices follow their individual switches and the master switch.
  The settings test action deliberately bypasses the saved master switch.
- The requested timeout defaults to 10 seconds, bounded to 2–30. The
  desktop controls actual visibility and animation. Image thumbnails
  have a maximum edge of 256 physical pixels. Target the full image or
  saved video on activation where supported. Text results preview up to
  60 characters on one line and may open cached text. Never auto-open a
  QR payload. A missing notification service must not invalidate delivery.
- Use the [native picker](../../crates/save_dialog/src/lib.rs) after
  releasing capture surfaces. Keep the suggested file name and format
  consistent. Cancel is a separate outcome from a failed write. Preserve
  any still-live draft and avoid a false success notice. On a successful
  save, a failed optional copy remains a separate delivery issue.
- For a failed image write, reuse the original pixels and reopen the
  picker with a localized request for a different destination. Remember
  only a successful choice. If the picker itself fails after a one-shot
  editor closes, report the temporary PNG path when recovery succeeds.
  Use the same fallback if a frozen scroll preview cannot reopen.
  Explicit cancellation never creates that file or reopens the picker.
- Automatic saves of images and recordings use the configured directory.
  The remembered directory affects only the next picker. For a sheet or
  collage too large for the preferred encoder, use PNG for the suggested
  name, preferred filter and direct save. Hide unsupported format choices.
  Honor an explicit extension or report a failure.
- The [tray](../../crates/tray/src/lib.rs) uses a localized tooltip and
  a native menu. Group Screenshot, Pin Clipboard, Restore Pin, screenshot
  and pin histories, and Unlock Pins. Separate Settings and Quit. Keep
  native menu accelerators separate from [global shortcuts](../../crates/tray/src/hotkeys.rs).
  On macOS either mouse button opens the menu. Other hosts also support
  primary-click capture. Leave native hover, opening and dismissal to
  the platform.
- Windows and macOS global tray shortcuts start unbound. A failed
  registration marks only the affected menu entry with the chord.
  Preserve unaffected shortcuts and all menu actions. On Wayland use
  compositor bindings. With configuration enabled the resident process
  checks for changes every 500 ms and refreshes language without restart.

## Acceptance scenes

Use [isolated Wayland validation](../headless-e2e.md) and synthetic content.
Repeat in both palettes, normal and reduced motion, at 1× and 1.25×. Add
2× for native pin alignment. Report untested hosts explicitly.

1. Record a region with a clear side. Pause, move, resume, save and inspect
   actual video frames for the outline and controls. Repeat with a full
   output, test the bottom edge and document any visible fallback bar.
2. On a long patterned page test a short deck, a side deck and no deck.
   Scroll outside the preview, scrub inside it, pause and jump too far.
   Return to overlap. Queue finish at grip release. Check that rejected
   samples add no rows and the last usable frame survives an error.
3. Overlap two pins and click through the glow. At 5% zoom and 20% opacity
   open the menu near an edge. Step opacity twice, dismiss outside, toggle
   click-through, unlock, annotate, cancel, then apply. Inspect a burst
   for a single badge, stable pixels and no rectangular flash at corners.
4. Cancel OCR midway, retry offline, then use a prepared local model.
   Test empty text, a clipboard failure and several QR codes with repeats.
   Check the clipboard and notification separately. Disable notifications
   and confirm successful copy and save still work.
5. Change language with the tray running. Trigger a shortcut conflict on
   a supported host. Confirm one affected label, working sibling commands,
   one invocation per activation and normal native dismissal.
