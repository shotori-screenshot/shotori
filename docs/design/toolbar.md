# Annotation toolbar

[Capsule foundations](capsule.md) · [Renderer](../../crates/shotori-nsh/src/bar/render.rs) · [Transition rules](../../crates/shotori-nsh/src/bar/motion.rs)

The primary row answers “What will the next gesture do?” The second row
answers “How will the mark look?” Keep export actions reachable while
adjusting a tool. Preserve the user's configured primary order.

## Reference

GTK, 1280 × 800 logical points, 1×, default layout, ellipse selected.
These captures show the same selection with motion enabled and disabled.

![Dark toolbar with ellipse selected, stroke controls and color swatches](toolbar-dark.png)
![Light toolbar with the same selected tool and motion disabled](toolbar-light.png)

## Anatomy

| Part | Logical points | Behavior |
| --- | --- | --- |
| Row | 44 high, radius 14, horizontal padding 8 plus rim | Center on the selection and clamp each row independently. |
| Grips | 12 wide at either end | Only grips move the toolbar. Keep the grab cursor inside their hit regions. |
| Command | 32 square, radius 8, gap 3, glyph 18 | Center the glyph. Keep the full target during press and hover. |
| Tool marker | Cell size, radius 8, underline 12 × 2 inset 2 from bottom | Tint with accent at 61/255 alpha in dark themes and 41/255 in light. Use the normal glyph ink. |
| Options | 8 below the first row | Group related values. Use a separator between groups. Keep live previews visible. |
| Swatch | 18 disc in a 28 control | Show a ring for the chosen sample. Slide the accent ring between samples on the same line over 150 ms. A second activation opens the picker. |
| Size | 108 track, 14 thumb | Update the value during drag and commit at release. |
| Hint | 9 horizontal and 4 vertical padding, radius 7 | Include the translated label and configured key when available. |

Use the snapped values from the row model at fractional scales. The
specification lists nominal dimensions. The renderer subtracts the panel
rim once when painting a cell. Draw inline SVG icons in the first frame
of a tool change. The primary row must keep its icons visible while the
options row changes, including when motion is reduced.

## Interaction contract

| Trigger | Visual response | Invariant |
| --- | --- | --- |
| First display, new row or picker | Rise 4 points and fade from 35% over 160 ms | Existing rows stay still. A picker replacing a popup counts as new. |
| Pointer enters | Hover fill over 95 ms | Keep the glyph centered at its native size throughout hover. The active marker remains visible. |
| Press | Compress the centered glyph to 91% | The press target stays fixed. Release or cancellation restores the glyph. |
| Release over command | Invoke once. For a tool change, move the marker for 150 ms. | Apply the tool immediately. Keep passing glyphs readable. |
| Keyboard tool change | Use the same marker transition | Skip travel when either endpoint is hidden or the row width changes. |
| Adjust a value or drag a grip | Follow input directly | Never replay row entrance or remount icons just to move the row. |
| Reduced motion | Show settled colors and underline immediately | Omit scale, slide and fade. Maintain the same commands and target sizes. |

Glyph transforms use a 120 ms cubic Bézier (0.2, 0.8, 0.3, 1.35) for a
small rebound. Keep this curve away from continuous values and geometry.
A short stroke under the primary tool distinguishes it from a hovered
command. A checked option or a pin confirmation keeps its solid fill.

## Color picker

The capture and pin editors share a picker up to 268 × 280 points.
Center it on the active swatch with an 8-point gap below the row or
above the stack. Clamp to a 4-point screen inset. Use the toolbar rim,
radius and two shadows with an opaque sheet fill so the underlying image
cannot change perceived colors. A clamped sheet owns input over any
covered grip. Keep the original row mounted during open and dismissal.

| Part | Interaction and feedback |
| --- | --- |
| Toolbar swatch | The 28-point target owns hover and pressure. Compress only the 18-point sample. The selected ring remains independent and stays fixed during press. |
| Grid | Eleven cells across, up to 22 points per target, with the color inset 2 points. Use an accent outline on the chosen value and toolbar ink on hover. Release on a preset to commit. Drag outside before release to cancel. |
| Mode tabs | Divide the inside width equally across three 32-point high tabs with 3-point gaps. Use the tool backing and underline. Retarget its 150 ms slide on click or arrow navigation. Repeating the active mode leaves the draft and indicator still. |
| Spectrum and HSL | Track area and channel changes directly. Place the 26-point draft preview beside the hex field. Put an optional system eyedropper on the next line. Use 12-point text and 8-point corners for fields. |
| Save | Use the solid primary action with contrast ink. Apply the color once on release. Escape drops the draft and closes the sheet immediately. |

Opening the picker starts its own entrance. A mode change affects only
the indicator and the editing area. The tab labels, samples, eyedropper
and Save share press feedback. With either reduced-motion setting,
apply the marker and hover state immediately, keep the pressure opacity
and omit all transforms.

## Overflow and verification

Use the system menu for discrete choices. For overflow with continuous
controls use a panel in the editor. Return focus on selection and Escape.
Keep native menus under platform animation settings.

Run `cargo test -p shotori-nsh bar::` and follow the
[private compositor guide](../headless-e2e.md) for visual review.

1. On a blank 1280 × 800 display drag from (120, 80) to (1160, 575).
   Press R, then A. Capture a burst through each change. Verify a single
   moving marker, legible icons and a stable primary row.
2. Hover the ellipse, hold, release, then move away. Repeat with a cancelled
   press. Confirm the tool changes only after a valid activation.
3. Drag the stroke slider, switch between the outermost swatches and
   check that one ring moves while the discs stay fixed. Open the active
   swatch, dismiss the picker,
   and drag the grip. Watch for repeated entrances, stale hover and clipping.
4. Press a preset and drag away. Switch to Spectrum, then alternate HSL
   and Spectrum rapidly. Inspect a frame with the marker between two
   labels and verify the settled draft. Try Escape, reopen and commit.
5. Repeat at 125% output scale, at a width that forces overflow, and with
   a reordered toolbar. Check the first and last targets and menu focus.
6. Repeat in both palettes and with reduced motion. Inspect busy content
   behind the panel. Copy a crop and verify that only the marks appear.
