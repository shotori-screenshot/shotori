# Buttons, fields and feedback

[Capsule](capsule.md) · [Foundations](foundations.md) · [Motion](motion.md) · [Standalone windows](settings.md)

Use this page when deciding what a control does on the first frame, while
someone uses it and after the operation succeeds or fails. The rules apply
to new work and to controls being changed. **Current** describes a concrete
implementation. **Review** specifies the behavior to demonstrate. A legacy
exception stays local to the named surface.

## Choose the control before drawing it

| Intent | Use | What remains visible after activation |
| --- | --- | --- |
| Do something once | Button with a verb or a familiar command glyph | The outcome, progress or failure. A completed command has no selected state. |
| Choose one drawing tool | Toolbar command with a shared marker | The active tool stays marked while the pointer visits other tools. |
| Choose one of a few adjacent modes | Mutually exclusive buttons or tabs | One persistent selection and an accessible selected state. Keep all options visible if they fit. |
| Choose one named setting from a list | NSH Base `menu_button` | The current label on the trigger and a check in the menu. |
| Turn one independent setting on or off | NSH Base `switch` | Thumb position, track and checked state agree. |
| Change an approximate bounded amount | Slider with a readable value | Thumb, filled range and value agree during drag. |
| Enter an exact number, path template or text | Labeled input with a commit action | Draft until commit, then the accepted value or a correction. |
| Reorder items | A defined drag region and a visible destination | Order follows the committed drop. Provide a non-drag route where needed. |
| Open or close additional detail | Disclosure button | The trigger stays identifiable and reports expanded or collapsed. |
| Explain a command | Short hint for optional detail, inline text for required information | The user can still complete the task without hovering. |

Use the same outcome and name for the pointer action, keyboard action and
accessible action. Give each one a single owner. For instance, the capture
editor resolves a shortcut and a toolbar press through the same session
command. A menu trigger opens its menu. It must never also execute the first
item.

## Floating command anatomy

Use [Capsule's shared helpers](../../crates/shotori-nsh/src/capsule.rs)
and the [toolbar renderer](../../crates/shotori-nsh/src/bar/render.rs).
Pass a localized label, `capsule::ButtonStyle` and the content to
`capsule::button`. The returned NSH Base button keeps the action and
disabled condition at the call site. Keep geometry in the owning row or
host. Extend a shared helper for a repeated behavior before adding
another copy to a feature.

```rust
capsule::button(label.clone(), style, content)
    .disabled(!enabled)
    .tooltip(capsule::hint(label))
    .on_press(activate)
```

The caller supplies the current action, label, style and enabled state.
Skip the tooltip for an empty hint or an already self-explanatory label.

| Part | Reference geometry in logical points | Responsibility |
| --- | --- | --- |
| Panel | Radius 14, rim 1 | Use `capsule_surface()`, `capsule_border()` and `floating_shadow()`. Allow shadow space outside the input region. Let native material own its edge when applicable. |
| Toolbar cell | 32 square, radius 8, 3 between cells | The cell owns the target, hover, accessible name, disabled state and action. See [toolbar geometry](toolbar.md) for rim and scale adjustments. |
| Glyph | 18 square, centered | Tint the existing vector with `toolbar_text` or `capsule_on_accent()` on a solid accent. The child ignores pointer events. Only its presentation changes under pressure. |
| Tool marker | Cell-sized tint, 12 × 2 underline inset 2 from the bottom | Keep it behind the glyph and outside input. A checked option can use solid accent instead. |
| Label | Compact 12-point toolbar type | Keep text and glyph on the same target. Reserve room for the longer of the two labels on a changing command. |
| Hint | Horizontal padding 9, vertical 4, radius 7, rim 1, type 11.5 | Use `capsule_sheet_surface()` and normal toolbar ink. Keep the hint above neighboring controls without taking their input. |

**Density.** Respect each host's existing dimensions. A [collage strip](collage.md) and an annotation tool share the same
32-point button inside different row heights. The [live decks](overlays.md#controls-beside-a-live-sample)
use the same press and hover behavior. In compact scrolling previews,
reduce gaps before reducing the target. Never let a native tooltip
extend into the live sample. A new floating row starts with the toolbar
reference, with a measured reason for changing its density. Never shrink
just the painted target while keeping an unrelated old hit rectangle.

## Interaction contract

Read the table from the user's perspective. A focused, selected button can
also be hovered. Model these as independent facts. Apply the disabled or
busy guard before dispatch on every path.

| Event | Visible response with motion enabled | Required invariant |
| --- | --- | --- |
| New floating row appears | Use the shared 160 ms entrance once, from 35% opacity and 4 points below. | Accept input at once. A timer, value edit or grip move cannot replay it. |
| Pointer enters or leaves | Ease the hover color in or out over 95 ms. | No shift or enlargement. The current selection and focus stay readable. |
| Press starts | Compress the centered glyph to 91% using the shared 120 ms response. | Hit bounds and adjacent labels stay fixed. Do not dispatch yet. |
| Release over an enabled target | Restore the glyph and dispatch once. | Update real state immediately. A second input may redirect feedback mid-flight. |
| Pointer leaves during press, gesture is claimed elsewhere, capture is lost or press is canceled | Clear stale pressure when the press ends or is canceled. | An outside release or cancellation dispatches nothing. A drag cannot also click. |
| Tool changes by keyboard or pointer | Move the shared marker over 150 ms between visible cells in the same stable row. | Jump directly when a row wraps, disappears or changes width. No marker crosses unrelated controls. |
| Focus enters or leaves | Show or clear the host's visible focus indication. | Focus, hover and persistent selection remain distinguishable. Focus alone never commits a value. |
| Disabled | Use the host's subdued treatment, keep shape and label legible. | No activation, press transform or invitation to hover. State the missing prerequisite if the cause is unclear. |
| Operation pending | Reserve the command's space. Show a status or progress cue and keep cancellation reachable when supported. | Suppress duplicate starts. Only the current operation may settle the result. |
| Reduced motion | Render the final state immediately with color, marker, check, text and focus intact. | Same target, command, keyboard route and outcome. No press scaling, fades, travel or delayed commit. |

Use [the toolbar's layout comparison](../../crates/shotori-nsh/src/bar/motion.rs)
to decide whether a layer is new. Physical remount, relayout, monitor
replacement and new image bytes are insufficient reasons to introduce the
whole panel again. For a preview, move or reveal only the changing part.
Keep the real crop, brush, dragged tile, grip and slider thumb under the
pointer at every sample. Never animate source pixels into the export.

## Names, copy and accessibility

- Resolve shared commands through [button metadata](../../crates/ui/src/toolbar.rs).
  Reuse the same glyph and localized label in the editor, settings and
  overflow menus. Resolve the effective chord with `shortcut_for` or
  `tooltip_for` in the active context. Omit an unbound or unavailable
  shortcut. Advertising an editor chord on a non-keyboard strip misleads.
- For a new action, use a short verb and an object where scope is ambiguous.
  Use a noun for a tool, a stable label for a switch and the next action
  for a changing command. The pause command becomes resume once paused.
  A status describes the outcome. A failure names what failed and what
  the person can try next. Avoid unexplained internal identifiers.
- Put all visible strings, hints, accessible labels, placeholders and
  recovery actions in [the locale table](../../locales/ui.yml). Use
  `i18n::t!` and cover every explicit language. Keep counts, units,
  filenames and shortcut placeholders in the complete translated message.
  Preserve user-supplied names and filenames as data.
- Prefer NSH Base semantic controls. For a custom responder expose the
  corresponding role, localized name, value and applicable checked,
  selected, expanded or disabled state. An icon alone needs a name.
  Give repeated controls enough context to identify their target, such as
  a thumbnail number and dimensions. Decorative marks stay out of focus.
- In a focusable window, follow reading order with Tab and reverse it with
  Shift+Tab. Test keyboard activation of buttons and switches, arrow keys
  on sliders and menus, Escape on the innermost transient and focus return
  to the trigger or a valid neighbor. Remove hidden descendants from
  navigation. Preserve text editing and IME composition before interpreting
  canvas shortcuts. Keep passive HUDs free of keyboard grabs.
- Use a hint for discovery. Reserve persistent inline space for constraints,
  unsaved edits and errors. A tooltip must never be the only way to learn
  the effect of a destructive action. Keep hover hints out of drags.
  Test labels in English, Simplified Chinese and a long translation.
  Wrap or reflow before clipping a verb, unit, checkmark or focus outline.

## Fields and choices

The dimensions here describe the [settings renderer](../../crates/shotori-nsh/src/panels/preferences.rs).
Use [settings surfaces](../../crates/shotori-nsh/src/panels/palette.rs)
inside standalone pages. The floating editor uses its own compact metrics.

### Switch

- Current track is 36 × 20 with radius 10 and 2 points of padding. A 16-point
  circular thumb travels 16 points. Track color takes 95 ms and thumb
  translation takes 120 ms. The motion preference itself settles immediately.
- Bind the track, thumb and semantic checked state to the same accepted
  value. Use the selected palette's foreground and track treatment. Test
  native appearance separately. Keep the label stable in both states.
- On write failure leave the last accepted state visible and show a
  persistent explanation. If the OS owns the result, read it back on
  return to the window. A request for approval needs its own action.

### Menu, tabs and disclosure

- The settings selector is 224 × 32 with radius 8, a flexible `text_sm`
  label and a 14-point chevron. Store stable IDs and translate display
  labels. Mark the committed choice. Accept only a listed, enabled ID and
  change the label after success. Cancellation leaves the value unchanged.
- Use the [desktop menu rules](../agents/ui-and-wayland.md#desktop-controls)
  for discrete capture and pin options. Forward keys while a menu owns
  them. Keep continuous editing, including sliders and color wells, on the
  editor surface so a pointer grab can finish. Close siblings when opening
  a branch. Clamp near the trigger and keep the selected item reachable.
- Leave native menu animation to its host. GTK menus use opaque
  `toolbar_bg`, `toolbar_text`, `capsule_border()` and `capsule_hover()`.
  The menu token named `accent` represents hover. Test checkmarks against
  both the app palette and the opposite system appearance.
- In a disclosure, pair chevron direction with visible content. Return
  focus before removing a focused subtree. Avoid replaying a parent
  entrance. Keep related actions reachable while collapsed.

### Slider, stepper and exact input

- Current settings slider occupies a 156 × 24 track area. The line is 4
  high with radius 2. The thumb is 14 in diameter. A 44-point column holds
  the numeric value. The toolbar has a shorter 108-point track.
- Display the draft during movement. Commit once on change end. Use the
  model's minimum, maximum and step, including unusual units. Dim opacity
  steps by five percentage points and saves a fraction. Keep an endpoint
  legible at maximum precision. On failure restore the accepted value or
  explicitly identify the draft as unsaved.
- For a stepper, keep minus and plus in fixed positions, disable each at
  its own bound, and name the quantity being changed. Reserve the widest
  value so repeated clicks continue to hit the same button.
- Use exact input when the difference between adjacent values matters.
  Video uses a 90-point field for frame rate or duration. Generic text
  fields currently start at 230 points. Both use radius 8 and a separate
  Save action. Validate with the same parser as persistence. Preserve
  invalid text for correction. Explain units, allowed range and any
  special meaning of zero. Provide a visible label in addition to a
  placeholder and a programmatic name.

### Color and shortcuts

- A settings swatch is a 26-point disc. A chosen slot uses a 16-point
  check in readable ink. Keep duplicate colors independently selectable.
  The editing popup uses radius 12, a 220 × 130 area and a 220 × 26 hue
  control. Show the eyedropper only when the host can pick a screen color.
  Commit picker changes on change end. Preserve both six-digit RGB and
  opaque eight-digit RGBA. Keep annotation swatches separate from themes.
- A [shortcut recorder](../../crates/shotori-nsh/src/panels/preferences/controls.rs)
  explicitly takes focus and displays a listening prompt. Ignore repeats
  and modifier-only presses. Escape abandons recording. Reject reserved
  or conflicting bindings with a reason. A canvas override requires a
  deliberate repeat. Use [the actions parser](../../crates/actions/src/lib.rs)
  for canonicalization and display. Release capture on completion or
  dismissal. Preserve the distinction between resetting a local shortcut
  and removing an optional global binding.

## Feedback and recovery

| Situation | Response | Review |
| --- | --- | --- |
| Small successful action | Brief nonblocking confirmation where useful. The settings toast sits over content. | Repeat it before expiry. The old timer must not erase the newer message. |
| Invalid input | Keep the draft, name the constraint near the field and leave a route to correct it. | Try blank, minimum, maximum, just outside the range and pasted text. |
| External failure | Retain work and show a persistent error with a specific recovery action. | Try a missing file, a stale document, cancellation and retry. Count side effects. |
| Destructive bulk action | Explain the scope in an alert with a named affirmative action and Cancel. | Escape, dismissal and failure leave data intact. Confirm once using an isolated profile. |
| Long operation | Report actual progress where known. Otherwise describe the current step. Keep essential status visible with motion disabled. | Test unknown total, interruption, completion and retry. Avoid decorative loops. |
| Empty or unavailable content | Explain why the area is empty and how to populate or enable it. | Distinguish an empty store from a disabled feature or unreadable item. |

### Worked review · add a toolbar action

1. Pick a stable command ID, existing vector and locale key. Wire the same
   ID into the row, overflow and shortcut dispatch. Decide where the action
   is unavailable and guard those routes as well.
2. Place the cell in [the shared layout](../../crates/shotori-nsh/src/bar/row.rs).
   Hover beside an active tool, press and hold, move out and release.
   The neighboring tool remains marked and the command count stays zero.
3. Activate once by mouse and again by a remapped shortcut. Each path
   performs the same operation once. Narrow the row until the command
   moves to overflow. Confirm its current name, chord and enabled state.
4. In a [private compositor](../headless-e2e.md), compare rest, intermediate
   and settled frames in both palettes. Repeat with app and OS motion
   preferences disabled independently. Verify focus, cancellation, the
   first and last hit pixels at 125% and a clean exported crop. Report
   the observed frames and any untested platform alongside the change.
