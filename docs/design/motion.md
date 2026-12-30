# Motion

[Capsule](capsule.md) · [Shared implementation](../../crates/shotori-nsh/src/capsule.rs) · [Review procedure](review.md)

Motion answers a question. What did I press? Where did my selection go?
Which part of the interface just opened? Is the operation still running?
If there is no change of meaning, keep the interface still. If there is
one, implement its feedback in the first functional version.

[Watch the private Wayland capture of a disclosure](collage-motion.gif).
The example loops for review. Runtime motion plays once per change.

## Choose a response

| Event | Owner and role | Start → end | Time and easing |
| --- | --- | --- | --- |
| Reveal a new floating panel or toolbar row | `enter()`, `ENTER_MS` | Opacity 0.35 → 1, y +4 → 0 pt | 160 ms ease |
| Introduce a live deck | `enter_in_place()`, `ENTER_MS` | Opacity 0.35 → 1, scale 0.97 → 1. For a returning GTK recording bar fade only. | 160 ms ease |
| Replace a live glyph, status or recording action row | `enter()` on the changed content | Opacity 0.35 → 1, y +4 → 0 pt. Clock and adjacent targets stay still. | 160 ms ease |
| Make the preview rail available | `HOVER_MS` | Opacity 0.35 → 1. Thumb position follows input without interpolation. | 95 ms ease |
| Wait for encoder finalization or a download of unknown size | `pending_segment()`, `PENDING_MS` | Quarter-width segment, 24 pt minimum capped to the track. Travel to the far edge and back. Center under reduced motion. | 1200 ms round trip, ease-in-out (0.42, 0, 0.58, 1) per leg |
| Open or fold a detail anchored to a stable row | One progress value for the detail and chevron | Opacity 0 → 1, y +4 → 0 pt, right chevron 0 → 90° clockwise. Reverse to close. | 160 ms ease, retargetable |
| Cross an enabled command boundary | `HOVER_MS` | Rest fill ↔ `capsule_hover()` | 95 ms ease-out |
| Press, release or cancel a command | `RESPONSE_MS`, `PRESS_SCALE` | Centered child 1 ↔ 0.91. Button bounds stay fixed. | 120 ms cubic Bézier (0.2, 0.8, 0.3, 1.35) |
| Change the selected tool or sample | `slide(dx)`, `SLIDE_MS` | Marker translation x from previous minus current origin → 0 | 150 ms ease |
| Change the selected thumbnail | Same slide role, outline only | Old slot → new slot, on the same visible page | 150 ms ease |
| Snap to another suggested rectangle or extend a Shift range | `SNAP_MS` | Current visual rectangle → new rectangle, four edges | 110 ms cubic ease-out |
| Switch a setting | `HOVER_MS`, `RESPONSE_MS` | Track changes color, thumb translates to the accepted value | 95 and 120 ms ease-out |
| Change a settings page | `SLIDE_MS` | New page opacity 0.65 → 1, y ±8 → 0 pt according to page order | 150 ms ease |
| Move the settings navigation selection | `NAVIGATION_MS` | One selection backing follows the centers of visible entries | 175 ms ease-out |
| Collapse or reopen the settings sidebar on Linux and Windows | `SIDEBAR_MS` | Actual width 232 ↔ 60 pt | 180 ms cubic ease-out |
| Collapse or reopen on macOS | `SIDEBAR_MS` | Pinch below the native controls. Center the 60 pt rail 12 pt below the 84 pt capsule. Reverse to join. | 180 ms cubic ease-out |
| Displace a neighbor while editing toolbar order in settings | `REORDER_MS` | Neighbor → destination slot. Grabbed item remains attached to pointer. | 105 ms ease-out |
| Open a pin menu | `POPUP_MS` | Panel scale 0.97 → 1 | 110 ms ease |
| Show a pin notice | `NOTICE_MS` | Badge scale 0.97 → 1 | 85 ms ease |
| Hand off to another native owner | Synchronous teardown | Release grab, destroy the old surface, complete native synchronization | 0 ms. No deferred handoff. |

All times begin at the triggering change, with zero added delay. An
animation never serves as a debounce, double-click interval, dismissal
timeout, progress estimate or command lock. Default `ease` is NSH
`Easing::EASE`, CSS cubic Bézier (0.25, 0.1, 0.25, 1). Standard
`ease-out` is (0, 0, 0.58, 1). Cubic ease-out on a position interpolates
with `1 − (1 − t)³` for normalized elapsed time t clamped to [0, 1].
Only a pressure response may overshoot. Keep the resting sample at the
exact target. Advance according to elapsed time or native presentation
frames. A dropped frame should advance the timeline.

A single gesture may move two visibly related parts. Drive them with
one state change. For instance, the collage chevron belongs to the
preview it opens. Animating the bottom row, every button and the entire
window again would hide the connection.

## What stays still

- **Direct manipulation.** Crop, brush, pen, magnifier tracking, grip,
  slider and scroll inspection follow input immediately. Apply bounds,
  rounding and clamping first. Never insert a catch-up animation into
  the data path. Use a destination marker for a drag the user may cancel.
- **Existing structure.** Keep the primary toolbar still when its options
  open. Keep the collage footer still while changing the gap. Preserve the
  width of status and timer columns as their digits change.
- **Reading.** Do not pulse an idle selection or make hints follow a
  stationary pointer. A keyboard destination has an unambiguous settled
  focus indicator. Text insertion and IME composition remain native.
- **Pixels.** Animation is chrome. A user finishing during a transition
  receives the current model result at full resolution. Shadows, indicators,
  interpolated outlines and hint surfaces never become source material.
  Recorded annotations and the laser have their own pixel contract.
- **Desktop transitions.** The host owns menus, window effects, dialogs
  and notifications it presents. A native menu should not be wrapped in
  an additional simulated window transition. A custom NSH menu may have
  a content transition within the native host.

## Rules for interruption

| Situation | Commit and input | Presentation |
| --- | --- | --- |
| Press then drag away | Cancel the command on an invalid release. A new gesture can own the pointer. | Clear the pressed appearance, including after capture loss. |
| Press during entrance | Accept a hit on the real control immediately. | Continue only while this surface is current. |
| A → B → A while moving | The second change takes effect immediately. No queued action for B. | Retarget from the current presentation when the owner persists. In a rebuilt discrete row, use the last valid layout or settle directly. |
| Select an item hidden by overflow, a page change or reflow | Update the real selection. | Settle the visible marker in place. A missing origin has no travel path. |
| Close, then reopen while fading | Give the detail input only while open. Cancel an obsolete cleanup. | Reuse the same progress value. Ignore completion of a replaced animation. |
| Close the owner while work continues | Release input. Detach or cancel its callbacks according to the command contract. | Stop animating immediately. A stale task must not remount a view. |
| Output disappears or changes scale | Refit the control to the new bounds and preserve data. | Reset the layout comparison. A host remap alone does not warrant an entrance. |
| Copy, save, pin or start a fresh capture | Settle the logical command first. Release all prior windows before the next owner. | No fade-out that could enter a screenshot, hide a dialog or delay copy. |

Show loading only during real work. For bounded progress display the
actual accepted value. Never synthesize a percentage. An indeterminate
indicator runs only while the operation is pending and visible. Provide
a persistent text state and a static equivalent under reduced motion.
Clock updates, polling intervals and the laser lifetime are application
behavior. See the [recording exceptions](overlays.md#recording).

## Implementation patterns

### Fixed target and moving child

Use `capsule::button` with a localized name, a role and child content.
The Base button owns hover, disabled state, selection, press cancellation
and activation. Its pointer-transparent child has the transform. The
parent keeps the same size. Use `ButtonStyle::Marked` when the parent
row already paints the tool marker. Use `Solid { selected: false }` for
a primary action and `Solid { selected: true }` for a checked value.
The former must never be announced as a selected mode.

A plain command changes background in 95 ms. A filled command keeps the
accent and uses an opacity cue on hover. Press has an immediate opacity
cue, 0.72, in addition to the optional scale. Disabled opacity is 0.35.
These cues remain visible with motion disabled. For custom controls,
test press, release, pointer loss, disabled and keyboard paths together.

### Decide whether a layer is new

Use the [toolbar comparison](../../crates/shotori-nsh/src/bar/motion.rs)
and [mounted renderer](../../crates/shotori-nsh/src/bar/render.rs).
Separate origin updates from content changes. Compute visible identity
before constructing a dynamic child. Keep the entry owner outside the
subtree replaced on each value update. A newly opened picker can enter
while the row under it remains mounted. Selecting another value while it
is open cannot replay that entrance.

The previous center 91.5 and new center 126.5 give a start offset of
−35 points when the indicator is laid out at the new center. The last
sample is zero. When there is no previous marker, no destination, an
unrelated tool, a row break or a hidden endpoint, skip the slide.
Never let a travelling solid fill mask the glyphs it passes.

### Drive a reversible disclosure

The [collage view](../../crates/shotori-nsh/src/collage/view.rs) keeps
the detail and footer mounted under one native owner. A progress value
p changes between zero and one. Opacity is p, y is 4 × (1 − p) and
rotation is 90 × p. At p = 0.5 the content is half opaque, 2 points
down, with the chevron at 45°. Easing means this example need not occur
at half the elapsed time.

On close detach the hidden region from input and accessibility at once.
Keep the last visual only until the closing run succeeds. Guard the
completion with the current state. Never await it inside the command
receiver. The next input can reverse the transition. Expanding the
region must not rebuild the GTK window or replay the toolbar entrance.

### Reduced motion

Use `capsule::enabled()` inside NSH. Preferences use
`capsule::enabled_for(draft_reduced)` so the new choice applies while
editing. Either the operating system or Shotori can suppress animation.

| System asks for less | Shotori asks for less | Result |
| --- | --- | --- |
| No | No | Run the applicable motion once. |
| Yes | No | Show the final values immediately. |
| No | Yes | Show the final values immediately. |
| Yes | Yes | Show the same final values immediately. |

A disabled transition must preserve the same layout, command, selection,
focus, label, contrast, undo step and export. Where a user changes the
preference live, settle any affected in-flight control on refresh and
check the next action. For animated values explicitly set the target
when skipping motion. Disabling the timer alone can leave an invisible
but interactive layer.

## Evidence

`cargo test -p shotori-nsh capsule::` advances the NSH animation graph
without sleeping. It checks intermediate and settled samples, both slide
directions, and reduced motion. `bar::motion::` tests visible endpoints.
`collage::` covers thumbnail travel and input masks. The
[design check](checks.md) guards timing ownership. None can prove that
the right element was mounted in front of a user. Use the
[frame procedure](review.md#capture-a-transition) for that.

For reference, 160 ms spans roughly ten 60 Hz refresh intervals and
nineteen at 120 Hz. Compare the sequence at its recorded presentation
times. Do not require a fixed number of frames. Check the first visible
frame, at least one distinct interior frame, the exact settled state
and an unchanged idle frame. Repeat for both ways of disabling motion.
