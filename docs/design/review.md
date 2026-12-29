# Delivering a Capsule component

[Product contract](../../DESIGN.md) · [Engineering checks](checks.md) · [PR template](../../.github/pull_request_template.md)

Do the design work while defining the behavior. A reviewer should be able
to predict the result of a gesture without running the build, then watch
the build and see that prediction come true. Keep the description close
to the component so a later fix can find it.

## Before drawing

1. Describe a concrete action and the first thing a person expects to see
   afterwards. Name what has to stay visible and which pixels must never
   enter a capture.
2. Pick the sibling with the same interaction. A strip that follows the
   desktop starts with [collage](collage.md). A row that modifies a selection
   starts with [toolbar](toolbar.md). A configuration surface starts with
   [settings](settings.md). An existing exception needs its own justification.
3. Identify who owns the command, focus, input mask, layout, cancellation
   and exported pixels. Decide whether this surface needs a native window.
   A different visible state rarely needs a new owner.
4. Map each change to a [motion role](motion.md) or a specific reason for
   immediate response. Include the reverse gesture and interruption.
5. Pick the verification route before implementation. A unit test can
   prove the right offset. Only the presented frames can show that the
   marker remained visible while moving.

## Component worksheet

For a new pattern add a page in this directory and link it from
[the index](../../DESIGN.md). For a variant update the nearest page.
A short existing-control change needs only the affected rows. Keep the
answers concrete enough to implement without guessing.

| Decision | Record | Reject a change when |
| --- | --- | --- |
| Job and hierarchy | User intent, primary action, secondary actions, path to dismiss | Two visually primary actions compete, or a transient panel hides the subject unnecessarily. |
| Anatomy | Named elements in reading order, dimensions, content insets, gap, alignment, rim, radius, elevation, clipping and z-order | Padding is counted twice or an absolute child has an unrelated hit box. |
| Material | Semantic roles, enabled and inactive inks, both palettes, native appearance and overrides | Readability depends on a particular desktop or a hardcoded foreground. |
| Input | Pointer, keyboard, focus, semantic role and name, cancellation owner, hidden input | A vanished layer intercepts a click, focus moves during hover or two paths dispatch the same action. |
| State | Empty, ready, hover, focus, pressed, selected, disabled, busy, failure, retry, discard | The page describes only the successful result. |
| Transition | Trigger, moving part, stationary anchor, start and end, timing role, interruption and motion-off cue | Rebuilding the component replays an entrance or a transition blocks a command. |
| Fit | Minimum supported bounds, longest locale, text scale, window edge, overflow, two displays | Text clips silently, a command becomes unreachable or a new monitor moves the crop. |
| Output | Pixel ownership, scale conversion, side effects, cancellation and recovery | Copy or save captures chrome, duplicates a history entry or loses a retryable draft. |
| Verification | Model tests, native gesture, observed frames, sample result, platform and omissions | The evidence cannot reveal the specific failure being addressed. |

### Worked example for a new secondary row

A tool gains three mutually exclusive presets. Keep the primary row
stationary and give the secondary row its own origin in the placement
model. Use three 32-point options separated by 3 points. Reserve at
least 102 for the command group. Add real labels, padding, separators
and any overflow button before deciding whether it fits. Check the
actual localized width. Anchor the new row 8 points from its sibling
where space allows.

| Input | State and effect | What should move |
| --- | --- | --- |
| Activate the tool | The current preset is marked. The next gesture uses it immediately. | Only the new row enters. |
| Hover another preset | The current option stays marked. | The other option's fill changes. |
| Hold, leave, release | The previous value remains. | Press feedback clears. |
| Commit by key or click | One value changes. One undo step if the command edits a mark. | A single indicator may move within one stable lane. |
| Narrow the view or change output | Keep the selected value, move unavailable controls to the established overflow. | Settle to valid positions directly. |
| Dismiss the branch | Clear its input immediately and return focus to its owner. | No delayed exit before copy or save. |
| Repeat with motion off | The same commands and marks remain legible. | Only state changes. |

For a new native boundary test failure to acquire it as well. A successful
first screenshot says little about an unavailable picker, lost output
or interrupted tool.

## Capture a transition

Use a dedicated test session with synthetic text or solid colors. Avoid
recording a live desktop. On Wayland, the [isolated desktop recipe](../headless-e2e.md)
starts a virtual seat before launching the app. State which host you tested.

1. Locate the actual bounds after the first frame. Confirm the requested
   control and the expected background are present. Include a stationary
   sibling and a little surrounding desktop in the sample.
2. Capture before input, then a burst through the trigger, reversal,
   settled state and an additional idle interval. A single late screenshot
   hides both missing motion and repeated entrance. Keep original samples
   when making a slower review clip.
3. Inspect the moving subregion and the stationary anchor separately.
   Example for the collage detail over a flat background: an interior
   point passes through intermediate colors. The center of the primary
   button must stay fixed. A thumbnail ring must move without moving
   either underlying bitmap.
4. Repeat the same input sequence twice, once with Shotori reduction
   enabled and once with the host setting enabled. Require the same final
   pixels in the stable area, no interpolated samples, no moving hit
   targets and the same export.
5. Use the actual direct output, clipboard PNG or pin raster. Compare
   against the independently cropped source at the correct physical
   resolution. For a recording, inspect the relevant video frames. Do
   not infer export behavior from the overlay. At 1.25× compare the
   physical size chip to the PNG for a selection at (202, 102) sized
   402 × 302. Its rounded edges give 502 × 377 pixels.
6. For a [save handoff](../headless-e2e.md#save-and-recovery), check that
   a late dialog cannot publish a file. Exercise recovery with notifications
   enabled and disabled. The native desktop owns any notification motion.
   Reject a clipboard offer twice, change the underlying desktop, then
   retry or save. Compare the output with the original. Verify that an
   interruption during recording Copy follows the ordinary Save flow.
   Check visibility after shrinking the display and with notifications off.
7. For a [scroll capture](../headless-e2e.md#scroll-frame-and-preview-regression),
   hold a rejected frame through the idle hint. The warning enters once
   and the bitmap stays mounted. Recover with an overlapping frame and
   compare the full export after finishing immediately. Drag the rail
   in both directions while paused. Check the grab offset during motion
   and the viewport outline just before and after release. Press Space
   while scrubbing. Check the status and grip together on pause and
   resume, then cancel and verify the previous clipboard is intact.
8. For [History](../headless-e2e.md#history-recovery), hold one store
   lock and switch tabs in both directions. Reverse the marker in flight.
   Verify a stationary loading segment with reduced motion, no stale
   counts on failure and a successful Retry without another page entrance.
   In the editor, select only the backdrop and copy. Check the previous
   clipboard, restore the image with Ctrl+A and compare the export.
   Mark the lower end of a tall image and inspect the same source rows
   in a full export and a smaller crop.
9. For a [collage](../headless-e2e.md#collecting-a-collage-on-wayland),
   compare the button with the desktop screenshot shortcut. Cancel one
   round, repeat the shortcut during another and check for one combined
   clipboard image and one matching history entry.
10. On the [recording deck](overlays.md#recording), press the format
    dropdown and drag away before release. It stays closed. Open it,
    dismiss it, then switch between MP4 and GIF. Inspect the chevron,
    checkmark and label. Copy a GIF and reopen the editor to verify the
    same choice on Save. Check the pending segment and decoded pixels.
    On Wayland, check the laser in MP4 and GIF. Hold still until the
    trail fades to a dot, draw two strokes in quick succession, then
    toggle off during a fade. Inspect the gap and the final clear frame.
    Pause after a static green frame. Turn the source red, then blue
    while still paused. Resume without another repaint. Decode every
    frame and verify the transition from green straight to blue.

In private Sway the 1× dark dropdown showed nine distinct press frames
and ten release frames. The 1.25× light deck with reduced motion showed
only endpoints. Verify the system motion preference separately. A
640 × 400 capture and an 800 × 500 capture retained the two source colors
in order after pause and resume. Inspect every frame while the menu
is open, including when the bar sits above a nearly full-height crop.

The [collage burst](collage-motion.gif) came from a local eleven-screen
page. At 1×, crops of 780 × 222 separated by eight white rows produced
780 × 452. The reference retained both paragraphs and excluded all
intermediate content. The footer stayed anchored while the disclosure
changed. See [the reproduction](../headless-e2e.md#collecting-a-collage-on-wayland).

## Review matrix

Apply the rows affected by the change. For a new shared control exercise
every applicable row on a reference host and identify any unverified
hosts. A punctuation fix needs a label and wrapping check. A new native
panel needs the full matrix.

| Axis | Minimum useful comparison | Watch for |
| --- | --- | --- |
| Appearance | Shotori dark and light, then a custom accent or system palette | Contrast, focus ring, double edges, incompatible native menus. |
| Content | Plain light and dark, dense text, high-frequency texture | Shadows that disappear, text bleeding through, altered exported pixels. |
| Size | 1×, 1.25×, 2×, constrained width and a display edge | Off-by-one lines, cut-off bottom strokes, shifted grip or hidden close. |
| Locale | English, Simplified Chinese, longest affected translation | Clipped labels, untranslated hints, missing units, inaccessible shortened commands. |
| Input | Pointer, key equivalent, double activation, release outside, Escape, interrupted drag | Stale pressure, duplicate commits, lost focus or an invalid command. |
| Time | Normal, rapid reversal, zero motion via app, zero motion via OS, idle | Missing midpoint, delayed action, re-entry, residual animation. |
| Data | Empty, one, many, long label, changed content, disabled, error and retry | Stale selection, jump to another page, loss of a draft, duplicate output. |
| Displays | First and last target, keyboard focus and pointer on different screens, mixed DPI, output change | Wrong screen on Ctrl+A, invalid local coordinates, stale native identity, old input masks. |

### Changing an existing rule

Give the failing use case, the scope of the new role and an example where
the old role still applies. List consumers and migrate them together when
they share the behavior. Update the runtime definition, machine-readable
summary, component page, relevant engineering chapter and tests. Put
platform-specific exceptions next to the owning code and name the condition
that permits retiring them. Avoid adding a new global role to justify a
single accidental value. A feature may introduce a genuinely new behavior
without waiting for a rewrite of every unrelated surface.

## Design system references

The values belong to Shotori. The following public references informed
how this guide is maintained.

- [Google Material's token layers](https://github.com/material-components/material-web/blob/main/docs/theming/README.md)
  separate concrete values, semantic decisions and component roles. Here
  a palette supplies background ink, Theme derives a material, and Capsule
  applies it to the control.
- [Google Labs' DESIGN.md format](https://github.com/google-labs-code/design.md/blob/main/docs/spec.md)
  and [Stitch's design-md skill](https://github.com/google-labs-code/stitch-skills/blob/main/plugins/stitch-utilities/skills/design-md/SKILL.md)
  demonstrate a structured handoff to agents. Shotori keeps its own
  native roles, an index and a small versioned repository skill.
- [Apple's motion guidance](https://developer.apple.com/design/human-interface-guidelines/motion)
  informs short, purposeful feedback and letting system components respond
  to user preferences.
- [Linear's redesign account](https://linear.app/now/how-we-redesigned-the-linear-ui)
  and [interface refresh](https://linear.app/changelog/2026-03-12-ui-refresh)
  show why repeated structure and testing real workflows matter. Compare
  related surfaces side by side before introducing another pattern.
- [Atlassian's AI workflow](https://atlassian.design/get-started/develop/with-ai)
  describes internally maintained design skills and repository guidance.
  Its [motion roles](https://atlassian.design/foundations/motion)
  and [lint rules](https://atlassian.design/components/eslint-plugin-design-system/no-deprecated-design-token-usage/usage)
  informed Shotori's division between shared code, automation and review.
  No private Atlassian tooling is required here.
- The W3C explanations of [text contrast](https://www.w3.org/WAI/WCAG22/Understanding/contrast-minimum.html)
  and [non-text contrast](https://www.w3.org/WAI/WCAG22/Understanding/non-text-contrast.html)
  inform the review targets. They do not certify a platform or a custom theme.
