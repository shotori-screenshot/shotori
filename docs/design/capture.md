# Capture and annotation canvas

[Capsule](capsule.md) · [Toolbar](toolbar.md) · [Collage](collage.md) · [Live overlays](overlays.md)

A person should be able to aim at a pixel, change their mind about the
crop, add a mark and copy it without waiting for an animation. The image
is the workspace. Controls describe the next action. The exported image
contains the user's edits and excludes every aiming aid.

The following rules apply to new work. Measurements describe the current
NSH desktop editor in logical points unless marked as physical pixels.
Use the linked owners for implementation. **Existing differences** call
out values that a new component should avoid copying.

## Build the scene in reading order

| From the image toward the pointer | What to draw | What to preserve |
| --- | --- | --- |
| Frozen output | One immutable upright RGBA image per display, edge to edge, including desktop panels. | A stationary pointer should see the same content before and after capture. An unavailable output must never inherit a neighbor's pixels. |
| User edits | Committed marks, the live draft and effects in their compositing order. | Keep the previous valid preview until its replacement is ready. Rebuild the final raster from the model. |
| Selection | Four outside strips in the theme's dim color, then the current candidate or crop. | Keep the interior clear after selection. Use the local intersection for shade and the real global edges for the crop outline. |
| Geometry feedback | Mark frames, marquee and mark handles, crop outline and crop handles. | Make a selected mark the stronger target. Keep its own outline distinct from the crop and from exported ink. |
| Aiming and editing | Optional crosshair, eraser diameter, dimensions, loupe, inline field, then tools. | Draw only on the output that owns each aid. Keep controls above the image. Return to the appropriate editor after a menu closes. |

See [Canvas](../../crates/shotori-nsh/src/canvas.rs),
[HUD](../../crates/shotori-nsh/src/canvas/hud.rs) and
[scene publication](../../crates/shotori-nsh/src/lib.rs).
The [pin editor](overlays.md) reuses mark feedback on a fixed image.
An image opened for editing uses its own image extent for Select All.
Keep commands that require a live desktop out of image-only modes.

### Aiming, snapping and editing the crop

| State or input | Visible and model response | Motion and interruption |
| --- | --- | --- |
| Idle, no candidate | Dim the desktop, show a crosshair cursor. Show guides only when enabled. | The first pointer entry or a completed detector pass can resolve a candidate even without a subsequent move. |
| Candidate | A 2-point accent frame with accent fill at 26/255 alpha. Wheel up steps out toward parent, window and screen when available. Wheel down steps back in. | Place the first candidate immediately. Between visible candidates ease all four edges together for 110 ms using cubic ease-out. Shade follows the same edges. Restart from the painted edges on reversal. |
| Shift + primary drag on a detected region before selection | Start with the highlighted region. Drag along a row, down a column or around a corner. A1 to C1 to C3 selects all nine cells in A1:C3. Reverse to shrink. Keep the last valid range over gaps. | Place the first cell immediately. Ease the border and shade together using the 110 ms candidate snap, restarting from painted edges on reversal. Reduced motion skips easing. Release commits the target immediately, Escape cancels. Window-only hits and misses keep free drag. |
| Press and drag | Freeze the snap target under the press. Clear the hover frame. Track the normalized rectangle in either drag direction. Keep the toolbar out of a live canvas drag. | Stop the hover animation at once. Follow the pointer directly. Late region analysis cannot retarget the press. |
| Release a fresh selection | Both sides must be at least 2. A smaller gesture can accept the frozen candidate. Otherwise return to idle. A valid manual rectangle wins. | Reveal the toolbar on the active output. A capture shortcut during a valid drag can commit the displayed bounds. A sliver stays draggable on that shortcut. |
| Selected | Solid 1-point accent outline, then a 1-point black outline at 64/255 alpha just outside. Draw the four corners and four edge midpoints. | No repeated entrance on pointer movement. No twinkle, pulsing edge or trailing shadow. |
| Move or resize | Grab inside the crop, show grabbing while moving. Edge cursors indicate the moving axes. Clamp to the desktop and keep the opposite edge fixed on resize. | Apply each displacement to the press snapshot. Escape restores the original geometry. Release commits one edit. |
| Press outside an existing crop | Keep the crop and marks until displacement exceeds 4. On a real drag, start the replacement at the original press. | An outside click, invalid replacement or cancellation restores the old selection and its toolbar placement. |

Respect the independent smart region, window snap and Linux accessibility
settings. A missing detector still permits free selection. When accessibility
identifies a button inside a toolbar, aim at the button even if the toolbar
has a strong outline. Wheel up selects the toolbar and wheel down returns
to the button. Motion reduction places the candidate at its final rectangle
in the first frame. A click or shortcut always uses the resolved target,
including during interpolation.
See [smart candidates](../../crates/model/src/session/smart.rs),
[selection](../../crates/model/src/selection.rs) and
[session transactions](../../crates/model/src/session.rs).

### Editing a history image

Fit the [image](../../crates/model/src/session/image_layer.rs) uniformly
on its neutral backdrop. A very long image may be narrower than 16 points.
Keep the selection movable on the backdrop. Hide the toolbar whenever
the selection covers zero source pixels. Delivery shortcuts leave the
editor and clipboard intact. Ctrl+A restores the whole image.

### Geometry on more than one display

Keep one desktop-global pointer and selection. Translate by the receiving
window's signed origin even when a captured drag leaves it. Deliver release
to the owner of the press. Draw each display's portion independently.
Never draw an internal handle or border just because the crop crosses a
display seam.

The [raster path](../../crates/model/src/session/export.rs) uses the
highest participating captured-width to logical-width ratio. Round the
two edges independently on the target grid. Leave holes in the desktop
transparent. For example, a crop extending 20 points into each of two
displays at 1× and 2×, 20 points high, exports **80 × 40 physical pixels**.
The seam is column 40. Reversing the drag or using the keyboard from the
other output must produce the same composition.

## Coordinate aids

| Aid | Geometry and material | Interaction |
| --- | --- | --- |
| Crop dots | White outer disc radius 4.5, accent center radius 2.25, dark shadow radius 5.5 offset down 0.75. With selected ink, soften to 3.25, 1.5 and 4 respectively and reduce alpha. | Use the model's 8-point tolerance on either side of an edge. Limit edge grabs to the edge span. On tiny crops use the nearest edge, preferring the minimum on a tie. |
| Size chip | Height 24, radius 12, horizontal padding 10, 11.5 medium text in `toolbar_text`, Capsule surface and rim. Shadow offset down 2, blur 8. | Use one chip for the whole crop on the active output. Center over its visible portion, 6 above the top. If the top is less than 34 from the screen edge, move it 8 inside. Never animate its numbers. |
| Alignment guides | Two full-output accent rules, each 1 thick, through the pointer. Off by default. | Show only on the pointer's output while eligible. Hide for blocked input and a finalized selection. |
| Precision loupe | Square side 120, 160 or 220. Radius 8, `chip_bg`, 1-point accent rim. Place 16 away from the focus along each outward axis. Flip each axis independently, then clamp. | Enabled by default for crop corner and shape handle drags. Edge-only crop resizes and body moves have no loupe. Aiming and fresh drags require `loupe_on_select`. |
| Loupe readout | Four accent arms at 128/255 alpha stop at the center pixel cell. The zoom badge uses 11.5-point hint text on the denser Capsule sheet, 5 from right and bottom, radius 4, padding 5 × 1. | Start at 3× by default. Ctrl+wheel over the active loupe's output changes session zoom from 2× to 16× in unit steps. |

Use [HUD formatting and placement](../../crates/ui/src/hud.rs),
[the chip anchor](../../crates/model/src/placement.rs),
[capture settings](../../crates/settings/src/capture.rs) and
[the loupe sampler](../../crates/shotori-nsh/src/canvas/loupe.rs).
The chip can show logical dimensions, physical dimensions with a px suffix,
global origin plus logical dimensions, or nothing. Its horizontal wrapper
is capped at 240 with 6-point screen insets. Align to the nearer end when
the center lies within 84 points of a side. Keep the loupe patch on its
physical grid. At 1.25× a 160-point box needs a 200 × 200 pixel sample
buffer. At 3× zoom the focus pixel covers 3 × 3 buffer pixels. Draw the
rim over the patch. Keep the front buffer on a failed back-buffer load.

**Existing differences.** The model's legacy `HANDLE_VIS` of 7 is not the
NSH disc diameter. Use the HUD renderer for paint and `press_target` for
input. The chip uses the vertical result of `label_anchor` and its own
horizontal wrapper. The logical and bounds modes use the selection's
rounded edges. Physical mode shares the crop grid with export. For
example, x = 2 with width 2 at 1.25× produces columns [3, 5), so the
chip shows a width of 2 px. Hide the physical chip when the selection
has no source pixels. Compare it with the decoded image after a zoom.

## Editing marks

Use [annotation geometry](../../crates/annotation/src/chrome.rs),
[gesture routing](../../crates/model/src/session/annotations.rs) and
[history](../../crates/annotation/src/history.rs). A press first belongs
to an active control or inline field. On the canvas give the selected
mark's handles priority, then a pickable mark, the drawing tool, a
marquee, and finally the crop. Suppress unrelated hover frames during
drawing. Keep the cursor and click target on the same geometry.

| Element | How to distinguish it | Hit and visibility rules |
| --- | --- | --- |
| Selected or hovered ink | Dashed 3-point dark underlay at 128/255 alpha and 1-point accent line, following the rotation. The padded frame uses 3 points of clearance. | One frame per selected mark. No individual handles in a group. A spotlight's own cutout describes its edge, so omit its dashed polygon. |
| Primary handle | Diameter 8, accent rim 1.5, white center. | Expose geometry anchors such as corners, endpoints, vertices and a badge's leader tip. Ordinary handle hit radius is 10. |
| Edge handle | Diameter 5.5, accent rim 1.25, white center. | Use for one-axis stretch. Hide crowded midpoints on applicable regions when the corresponding span is under 48. |
| Modifier handle | Diameter 6, white rim 1.5, accent center. | For a rectangle at least 36 on both axes reveal only the nearest radius handle within 36 of a corner or its inset anchor. Retain it through the drag. Radius grab is 7.5, corner priority is 8. |
| Marquee | Dashed 1-point accent line and fill at 30/255 alpha. | Drag empty crop space with Select, or with Shift while drawing is off. A span must exceed 4 on at least one axis. Shift retains the prior set. |

A mark move starts when distance from the press exceeds 4. A displacement
of (3, 3) starts a move but cannot finish a marquee. Shift-click toggles
membership before a handle can steal the press. Alt-drag without Shift
can duplicate the selection. Keep a group inside its crop and preserve
spacing and layer order. Cancel discards provisional copies. Switching
tools, clearing or deleting must end an outstanding gesture before its
release can target another mark. One edit or eraser sweep takes one undo.

### What each tool changes

[`size_spec`](../../crates/annotation/src/lib.rs) defines the slider and
wheel ranges. Use the [annotation checks](../agents/annotations.md#regression-checks)
to compare live feedback, undo and export.

| Family | Primary range | Live feedback and release |
| --- | --- | --- |
| Rectangle, ellipse, line, arrow, polyline | Stroke 1–20 | Keep anchors and stroke aligned under rotation and constraints. Changing a corner radius preserves stroke width. Keep the opposite handle fixed. Complete a polyline before switching to another operation. |
| Pencil and highlighter | Pencil 1–20, highlighter 8–60 | Advance once per real pointer sample. Stroke smoothing belongs to the ink algorithm. A stationary pointer must leave a still image. Preserve overlap and blending on release. |
| Mosaic and blur | Effect 4–48 | Keep brush diameter separate from intensity. Preserve occlusion as earlier marks move underneath. Compare settled pixels after any platform preview refinement. |
| Eraser | Diameter 8–96 | Show the actual brush footprint. Ordinary sweeps remove whole objects. Alt at press enables cuts on solid pencil strokes. Undo restores the entire sweep. |
| Spotlight | Opacity 0–100 | Share the dim mask across cutouts. Plain wheel adjusts opacity, Shift adjusts region, Ctrl adjusts outline. Keep optional exported outlines independent of editing handles. |
| Magnifier mark | Zoom 1–8 | Keep its source and enlarged destination distinct. Only a wheel over either adjusts zoom. Sample the completed ordinary marks when enabled, otherwise the raw image. Never sample another lens. This mark is exported. |
| Number | Badge diameter 16–64 | Keep the badge visible while pulling its leader out and back. Double-click to edit. Positive integers preview immediately. Invalid input retains the last valid preview and restores the original on commit. |
| Text | Font size 12–72 | Use the annotation's shaped lines for the caret, selection and click targets. Preserve wrap, padding, background and outline. Leave the unused wrapping width available for canvas clicks. |

### Focus, keys and exits

- For a new label, put the left edge and vertical midpoint of the
  first caret at the click. Grow the background and outline outward.
  Keep the first line in place as new lines extend downward. Near a
  crop edge, move the box inward just enough to fit the first line.
  Double-clicking a label places the caret in its existing layout.
- Keep the [input method anchor](../../crates/shotori-nsh/src/editing/field.rs)
  at the insertion point. During composition, underline the preedit
  and anchor the candidate window below the start of its current line.
  Let the input method handle Enter and Escape first. Clicking to move
  the caret or switching tools discards unconfirmed text.
  Use a 1.35 line-height multiplier, an accent caret
  and selection fill at 80/255 alpha. Round the one-point stroke width
  once per output scale. Round its position independently so consecutive
  letters cannot change the stroke width. Keep the last rendered text
  and its caret visible until the next frame is ready.
  Shift+Enter inserts a line break.
  Clicking away from text commits once and consumes that press.
- Native number fields select on focus, use at least 68 points of width
  and display text at 55% of badge width. A number field uses an 8-point
  corner, sheet fill and 1-point accent outline outside the layout. Show
  focus immediately and keep the insertion point stationary through
  composition.
- Escape dismisses an open control, cancels inline input, cancels the
  current canvas gesture, leaves a tool or mark selection, then exits the
  capture, one applicable step at a time. Restore focus after either
  dismissal or acceptance of a menu. Right-click normally finishes or
  leaves annotation. The optional cancellation setting routes it to Escape.
- Enter accepts inline input or finishes a live polyline first. Otherwise
  it requests Copy. Optional double-click copy applies to unmarked space
  inside a selected crop with no tool or Select active. Text, badge and
  curve edits take priority. The editor pairs presses less than 400 ms
  apart within 4 points.
- Use the [configured bindings](../settings.example.toml). By default,
  Ctrl+A selects the display that held focus when capture began. A parked
  pointer on another display leaves that choice intact. Moving the pointer
  while aiming changes the target. With a crop, use its toolbar display.
  Repeat to select the whole desktop and again to return to that display.
  Arrows nudge the selected marks or crop by 1, Shift by 10.
  Ctrl+arrow expands the named edge by
  1 and Ctrl+Shift+arrow shrinks it. Ctrl+Z and Ctrl+Y travel through
  shared edit history. Use the platform primary modifier on macOS.
- Wheel priority is visible precision loupe with Ctrl, editable tool or
  mark, selected crop, then the candidate hierarchy. Crop zoom scales
  around its center by 1.1 per notch. Accumulate fractional steps.
- [Copy, Save and Pin](../../crates/shotori-nsh/src/lib.rs) carry marked
  pixels. OCR and QR read the original. Keep the overlay usable after a
  failed clipboard write or direct save. Close native overlays before
  presenting a file picker. Do not hold a keyboard grab through a fade.

## Review this change on a real rendering path

Use the [private compositor procedure](../headless-e2e.md). Repeat in
both palettes, with normal and reduced motion, and at 1×, 1.25× and 2×.

1. Hover nested candidates, reverse the wheel in flight and press before
   settling. Record a frame burst. Check one continuous shade and frame,
   an immediate press target and no motion during a held manual drag.
2. Reverse the mixed-density example, cancel an outside reselection and
   resize a tiny crop from both sides. Check the pointer, active toolbar,
   chip, loupe center pixel and exported seam independently.
3. Draw a rotating shape, a translucent stroke, a filter and a lens.
   Move the earlier ink behind the filter, cancel, redo the move and
   undo it. Compare settled export with the [preview rules](../rfc/src/preview.md).
4. Type with an IME, open a control, dismiss it, continue typing and
   cancel. Try an invalid badge value. Verify caret continuity, one edit
   per commit, zero controls in the PNG and raw pixels for recognition.
