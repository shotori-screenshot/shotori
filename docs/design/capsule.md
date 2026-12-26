# Capsule

Shotori puts temporary controls over someone else's work. Keep the image
legible, put controls close to the action, and show exactly what a click
will do. A user should be able to select, annotate and copy before an
entrance animation finishes.

The capture toolbar is the reference component. The pin annotation editor
shares its renderer. Use these foundations when touching recording, pin
controls, settings or history. Those surfaces still have their own layouts.
Each page distinguishes the current implementation from the review criteria.

Start with [DESIGN.md](../../DESIGN.md) and the
[repository skill](../../.agents/skills/shotori-capsule/SKILL.md).
Use the same guide for a new feature, regression fix or outside contribution.

| Decision | Reference |
| --- | --- |
| Palette, units, layout, icons, typography and elevation | [Foundations](foundations.md) |
| State, semantics, accessibility and recovery | [Controls](controls.md) |
| Event, moving part, duration, curve, final state and interruptions | [Motion](motion.md) |
| Canvas, selection, HUD, marks and export | [Capture](capture.md) |
| Command and option rows, swatches and menus | [Toolbar](toolbar.md) |
| Independent captures and a reversible preview | [Collage](collage.md) |
| Recording, scroll, pin, recognition and native handoffs | [Overlays](overlays.md) |
| Settings, History and OCR setup | [Windows](settings.md) |
| New component or change to an existing role | [Review](review.md) · [Checks](checks.md) |

The toolbar is the reference for a new floating command. Older HUDs
still have local differences, listed under the owning surface. Match the
shared role unless the host or the interaction calls for a documented
exception. Avoid copying a legacy value just because it is nearby.

## Foundations

| Decision | Source of truth | Rule |
| --- | --- | --- |
| Theme and contrast | [Theme](../../crates/theme/src/lib.rs) | Resolve a semantic role from the active palette. Support explicit overrides and system appearance. |
| Layout and hit geometry | [Placement](../../crates/model/src/placement.rs), [row layout](../../crates/shotori-nsh/src/bar/row.rs) | Measure in logical points. Snap at the output scale. Derive drawing, hover, pointer and cursor regions from the same cells. |
| Radius, icon size, elevation and timing | [Capsule](../../crates/shotori-nsh/src/capsule.rs) | Reuse the named value for the same job. Introduce a new role only when the old one fails a concrete use case. |
| Icon, label and shortcut | [Button metadata](../../crates/ui/src/toolbar.rs), [locales](../../locales/ui.yml) | Give one command the same name and glyph everywhere. Show the configured shortcut. |
| Interaction | [Toolbar specification](toolbar.md) | Describe rest, hover, press, cancellation, selection, focus, overflow and reduced motion together. |

### Hierarchy and material

1. **Content** owns the viewport. Alter the screenshot only through an
   explicit edit. Keep hover, selection chrome, shadow and tooltips out of
   the exported pixels.
2. **Controls** use `capsule_surface()`, a one-point `capsule_border()` and
   `floating_shadow()`. Its small contact shadow separates the edge from
   texture. Its wider shadow separates the control from the image. Keep
   enough room outside the panel for both. Native macOS glass owns its rim
   and elevation when selected.
3. **Temporary detail** uses `capsule_sheet_surface()` for tooltips. Anchor
   choices near their trigger, clamp to the display, and keep only the
   current branch open. Use platform menus for discrete choices. Keep
   continuous editing controls on the same input surface. GTK menus use
   opaque `toolbar_bg` over underlying labels, with `toolbar_text`,
   `capsule_border()` and `capsule_hover()`. The NSH menu token named
   `accent` means hover here. Keep the checkmark for the current value.

### Color and meaning

| Role | Use | Guardrail |
| --- | --- | --- |
| `toolbar_text` | Glyphs and labels | Check against the composed surface over light, dark and textured captures. |
| `capsule_hover()` | Temporary pointer location without movement or scaling | Leave the current selection visible when another control is hovered. |
| `accent` | Current tool, value or primary action | Pair color with a mark, shape or text. Use `capsule_on_accent()` on solid accent fills. |
| `swatch_border` | Edge of a color sample | Keep sample colors faithful even when the toolbar palette changes. |
| Native focus indication | Keyboard destination | Keep focus distinct from the current tool. Preserve keyboard access when motion is disabled. |

Use the platform UI font. Reserve the compact 12-point label and 11.5-point
hint for the floating toolbar. Allow longer translations to change layout.
Use a short verb for an action and a noun for a tool. Supply localized
accessible names even when the visible control is an icon.

### Motion

Specify the trigger, moving element, duration, easing, final state,
interruption and reduced-motion equivalent before implementing a new
control. Use [the timing table](motion.md) and the shared Capsule button.
Keep command geometry fixed throughout press. Inspect a frame sequence
during the first visual review.

Use one cue per change. Position describes continuity, scale describes
pressure, and opacity introduces a new layer. Keep the final state legible
in a still frame. Position follows the pointer directly during crop, grip,
slider and drawing gestures. Start no idle animation loop. Respect both OS
reduced motion and `capture.reduce_motion`. Preserve hover, selection,
focus and command feedback with motion off.

### Maintaining this language

- For a new component, document purpose, anatomy, values, state transitions,
  cancellation, keyboard behavior, platform differences and a test recipe.
  Link the implementation and include a safe reference capture.
- For a shared value change, list affected consumers, compare both palettes,
  and update the implementation, specification and examples together.
  Keep examples free of private content. Document exceptions beside their
  owning code and explain the interaction or platform constraint.
- Keep the design decisions here and implementation details in the
  [technical manual](../rfc/src/startup.md). The repository instructions
  route contributors here without requiring an installed agent skill.

The organization draws on [Material design tokens](https://m3.material.io/foundations/design-tokens/overview),
[Fluent design tokens](https://fluent2.microsoft.design/design-tokens)
and [Apple's motion guidance](https://developer.apple.com/design/human-interface-guidelines/motion).
The values and interaction rules above are specific to Shotori.
