# Capsule foundations

[Design index](../../DESIGN.md) · [Controls](controls.md) · [Motion](motion.md) · [Original palette definitions](../../crates/theme/src/lib.rs)

A screenshot tool borrows a small part of the desktop for a short time.
A control may sit over a sentence, a face, a terminal, a full-screen
presentation or a second app. A design that works only over a plain
background fails the job. Keep the image readable, reduce the area that
steals input, and make changing modes unambiguous.

## Which source to read

| Question | Authority | Example |
| --- | --- | --- |
| What physical value is in use? | Named constants, palette definitions and the host's actual font metrics | `PANEL_RADIUS` is 14, the active theme supplies panel ink. |
| What does that value mean? | The semantic method or [Capsule helper](../../crates/shotori-nsh/src/capsule.rs) | A checked option calls `capsule_on_accent()`, a hover calls `capsule_hover()`. |
| Where should it appear? | Owning component and its state contract | A swatch ring stays in its lane. A recording progress update preserves the bar. |
| Can this host implement it? | Native adapter and an observed example | AppKit may draw the material edge. GTK positions and limits the input region. |
| What if the old page disagrees? | Verify actual behavior. Document a scoped exception or bring the touched component up to the shared standard. | An older 12-point HUD radius does not become the next toolbar radius. |

A role can have multiple consumers. The same number can belong to several
roles. For example, a 12-point label, 12-point grip and 12-point selection
inset answer different questions. Do not tie them together by coincidence.
Keep common visual choices in Capsule, output geometry in the model,
dynamic material in Theme and native exceptions in the host.

## Units and coordinates

Use logical points for layout, signed desktop coordinates for cross-screen
input, and unsigned physical pixels after intersecting and validating a
raster. Durations use milliseconds. Rotation uses degrees. Colors in the
Rust palette use `0xRRGGBBAA`. Keep alpha in 0 through 255 at the color
boundary and normalized opacity in 0 through 1 on a view. Multiplying the
opacity of a parent also fades all of its children.

| Logical length | 1× | 1.25× | 1.5× | 2× |
| --- | ---: | ---: | ---: | ---: |
| Rim 1 | 1 | 1.25 | 1.5 | 2 |
| Gap 3 | 3 | 3.75 | 4.5 | 6 |
| Spacing 8 | 8 | 10 | 12 | 16 |
| Glyph 18 | 18 | 22.5 | 27 | 36 |
| Command 32 | 32 | 40 | 48 | 64 |
| Toolbar 44 | 44 | 55 | 66 | 88 |

These are **ideal extents** before rasterization. Compute scale from
captured physical width divided by logical window width on each output.
Transform and round each edge using the owning coordinate helper. At
1.25×, a rectangle from x = 2 to x = 5 has edges round(2.5) = 3 and
round(6.25) = 6. The physical width is 3. Adding round(3 × 1.25) to
the left would reach 7 and eat a column belonging to the next cell.
Scale the local origin once. A point on a monitor to the left of the
primary may have a negative desktop x. Convert it to that output's local
space before indexing pixels.

Use the same logical boxes for layout, hover, cursor, press and release.
Check centers, both sides of shared boundaries and corners. A shadow,
focus glow, travelling mark or tooltip adds no target area. Keep the
point of attachment stable as direction, locale or surface height changes.
A target made invisible by a collapse stops taking input immediately.

## Spatial rhythm

Choose the role that explains a distance. The examples below are defaults
for new components, followed by measured uses. Avoid nearest-number
substitution in the placement model.

| Points | Role | Typical use |
| ---: | --- | --- |
| 1 | Rim or divider | Single outside edge. Subtract it once when positioning absolute content. |
| 2 | Marker or protection | Selection underline, inset from button bottom, active thumbnail outline. |
| 3 | Dense horizontal rhythm | Adjacent toolbar cells. Press transforms never change the pitch. |
| 4 | Local separation | Vertical hint padding, thumbnail gaps, grouped navigation rows. |
| 6 | Optical inset | 32 command centered in 44 row. Also a compact icon-to-count gap. |
| 8 | Group inset | Toolbar side padding, panel inset and gap between related floating rows. |
| 10 | Content clearance | Nominal distance from selection to toolbar before clamping. |
| 12 | Independent region | Selection interior inset, grip width, island inset in a window. |
| 16 | Reading rhythm | Compact body line box, grouped card corner, reduced-density icon. |
| 18 | Floating glyph | Vector viewport on a command. Also the inset used by grouped settings rows. |
| 20 | Section rhythm | Separation between settings groups and line height for 14-point labels. |
| 24 | Compact readout | Selection label height. Use the live geometry for its width. |
| 32 | Command or window margin | Toolbar cell and standalone page horizontal inset. |
| 40 | Thumbnail or breathing room | Thumbnail height and initial bottom clearance for collage. |
| 44 | Primary floating row | Reference row with one vertically centered line of commands. |

For n contiguous commands, budget `32n + 3(n − 1)` before padding,
separators and grips. Four command cells need 137 points. A row with
two grips of 12, horizontal padding of 8 on both sides and two one-point
rims needs at least 179 points before any further spaces, overflow
affordance or separators. Use [row layout](../../crates/shotori-nsh/src/bar/row.rs)
for actual measurements, including user-defined order and visibility.
Never use this estimate for hit testing.

### Shape, depth and clipping

| Element | Radius | Edge and depth |
| --- | ---: | --- |
| Floating surface | 14 | One point, shared double shadow. Position away from essential pixels. |
| Command or preview well | 8 | Hover fill or recessed well. One visible parent edge is sufficient. |
| Tool marker | 8 | Matches its cell. Underline radius 1. |
| Hint | 7 | One point, denser material and compact shadow. |
| Thumbnail | 6 | Two-point frame. Current item takes the accent ring. |
| Palette sample | 9 on an 18 disc | Circular. Keep border separate from sample color. |
| Standalone group | 16 | Group related rows behind a single border. See [native differences](settings.md). |

For concentric elements subtract the actual inset from the outer radius.
The standard toolbar gives 14 − 6 = 8. The compact hint and thumbnail
are different objects. Do not reuse a parent corner on every descendant.

The floating shadows have x = 0. Contact uses y = 1, blur = 3, spread = 0,
black at 38/255. Lift uses y = 6, blur = 14, spread = −3, black at 51/255.
The hint uses y = 3, blur = 10, spread = 0, black at 56/255. Use
`capsule::surface` and `capsule::hint`. Clip the bitmap in a preview
well, keep the shadow outside the clipped child and exclude the shadow
from the input mask. Inspect clipping at screen edges and in compact hosts.
A native material may own its own edge and shadow. Avoid painting duplicate
borders or simulating an unsupported blur with a second screenshot.

## Palette and contrast

The table lists base values with RGBA byte order. Resolve them at draw
time from [Theme](../../crates/theme/src/lib.rs). A named Capsule Light or
Capsule Dark **palette** is one optional skin of the Capsule design
language. Orange is the Shotori default. A blue, system or custom accent
must preserve the same hierarchy.

| Source role | Shotori Dark | Shotori Light | Use |
| --- | --- | --- | --- |
| `accent` | `#FF6A00FF` | `#FF6A00FF` | Current tool, primary action, explicit active mark. |
| `toolbar_bg` | `#202028FF` | `#FAFAFCFF` | Opaque menu surface and source for derived material. |
| `toolbar_text` | `#E8E8EEFF` | `#30343BFF` | Normal floating text and icons. |
| `toolbar_border` | `#3E3E4CFF` | `#C3C7CEFF` | Source for a derived edge. |
| `toolbar_hover` | `#2C2C3AFF` | `#EAEDF2FF` | Source for hover and preview well. |
| `toolbar_selected` | `#3A2823FF` | `#FAE8DDFF` | Existing selected surfaces that use a tinted fill. |
| `swatch_border` | `#FFFFFF38` | `#00000026` | Preserve a sample boundary on either palette. |
| `chip_bg` | `#16161DE6` | `#FAFAFCE6` | Compact size and status readouts. |
| `hint_text` | `#AAAAAAFF` | `#30343BFF` | Secondary detail and grip ink. Keep essential instructions at full contrast. |
| `btn_text` | `#EEEEEEFF` | `#30343BFF` | Legacy button text on chips. |
| `btn_hover_bg` | `#FFFFFF26` | `#00000014` | Legacy button hover on chips. |
| `pin_border` | `#FF6A0099` | `#30343B99` | Pinned image edge when enabled. |
| `dim_color`, `dim_opacity` | Black, 0.55 | Black, 0.55 | Unselected desktop. Keep the exported pixels unchanged. |

| Semantic role | Dark alpha byte | Light alpha byte | Derivation |
| --- | ---: | ---: | --- |
| `capsule_surface()` | 230 | 235 | Set the alpha of toolbar background. |
| `capsule_sheet_surface()` | 242 | 245 | Denser fill for detail over controls. |
| `capsule_border()` | 140 | 168 | Set the alpha of the border color. |
| `capsule_hover()` | 216 | 216 | Set the alpha of toolbar hover. |
| Primary tool marker | 61 | 41 | Tint from the current accent. Keep the ordinary icon and a solid underline. |

1. Resolve explicit overrides, selected palette and system appearance via
   the [theme loader](../../crates/theme/src/load.rs). Do not cache colors
   across an appearance switch. On macOS test automatic and fixed palettes.
2. Select ink after choosing the fill. On solid accent,
   `capsule_on_accent()` tries white, then charcoal `#1D1D1F` at a 4.5:1
   text contrast target, falling back to black. Never assume white over orange.
3. For review, sample the final composite over a near-white document, black
   terminal, saturated image and dense text. Compare relative luminances
   after alpha compositing. Use [4.5:1 for ordinary reading text](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)
   and [3:1 for essential controls](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html)
   or visible focus against their surroundings as minimum targets.
   These are review targets. Overrides can produce failures. Restore a
   readable surface or add a distinct glyph or outline in the component.
4. Selection and focus are different facts. Preserve focus when the current
   selection is hovered. Show success with a completed state, failure with
   an actionable message and destructive intent with an explicit verb.
   A color change cannot carry an error or warning by itself.
5. Annotation, sample and pin image colors belong to the user's content.
   Never recolor a captured pixel, an export or a swatch to improve chrome
   contrast. Change the border or backing instead.

## Typography and icons

| Use | Nominal size / line | Weight and fit |
| --- | --- | --- |
| Floating command | 12 / native metrics | Regular, single line. Align with the icon's optical center. |
| Hint | 11.5 / native metrics | Short localized label and the configured shortcut when applicable. |
| Thumbnail number | 10 / native metrics | Compact badge with an opaque backing and a meaningful accessible name. |
| Form metadata | 12 / 16 | Secondary, multiline when the message explains a failure. |
| Row and menu label | 14 / 20 | Regular. Allow a flexible column for longer names. |
| Standalone page title | 20 / 28 | Semibold, leading alignment with the main content. |
| Numeric or technical text | Inherit role | Use stable columns for timers. Preserve exact case in paths, bindings and codes. |

Use the host's UI font, fallback shaping and text scale. Use normal
tracking and the platform's default rendering. Do not force Latin line
metrics on CJK. Measure after localization. Inspect the first and last
baseline, accented letters, descenders, CJK bottom strokes and strings
containing mixed digits, units and punctuation. Verify the actual NSH
preset before relying on a default. Keep editable annotation text on
its own export path.

Source command icons from [toolbar metadata](../../crates/ui/src/toolbar.rs)
and [the icon library](../../assets/icons). For new line artwork, use
a 24 × 24 viewBox, a 2-unit round stroke with round joins and a
transparent fill unless a solid interior conveys the state. Keep artwork
inside that viewBox. Render at 18 points in floating commands and 16 in
settings navigation. Change the viewport size with the host's density,
preserve the aspect ratio and align by the visible mass. Check at 1×
and 1.25×. Give icon-only actions a localized name and a hint. Reuse the
same command glyph, verb and current binding in every presentation.

## Stress cases and precedence

- Long label, narrow host. Reserve close and completion first. Shorten
  secondary labels to their existing named icons, then use the component's
  overflow route. Preserve accessible names and menu checks.
- Pending command, held press and close. Dismissal takes priority. Release
  retained input and stop presentation updates. A stale completion cannot
  bring a closed panel back.
- Output disconnect. Use native output identity and recompute available
  bounds. Refit controls and retain committed pixels at their own scale.
- Motion reduced and status changing. Keep text, focus, selected marks,
  progress values and input live. Skip decorative interpolation.
- Custom palette with a textured capture. Test at both extremes of the
  palette and with an explicit accent override. Check transparency,
  overlap and the actual result of copying, saving and pinning.
