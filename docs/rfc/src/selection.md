# Selection across displays

Assume the left display starts at (−100, 20) and the right at (0, 0).
Press at (80, 20) on the left. In desktop coordinates that is (−20, 40).
Release at desktop (20, 60). The original window can receive this as
local (120, 40), outside its own 100-unit width. Clamping that event to
the left edge of the seam would throw away half the selection.

## One rectangle, several views

`ScreenshotSession` in `crates/model/src/session.rs` holds a global pointer and
selection. Translate using the receiving window's origin. A newly visible
toolbar can now inspect the same pointer even if its own window has seen
no motion. On each display, translate back for local drawing. Use window
listeners for a grabbed gesture because element hit tests stop at the edge.

`crates/model/src/selection.rs` normalizes endpoints with coordinate-wise minima and
maxima. Reversing the example drag still gives a 40 by 20 rectangle.
During editing, a handle changes its own edges, a body drag translates the
box, and cancel can restore the starting bounds. The hit zone extends
farther than the visible grip (8 versus 7 logical pixels). Zoom uses a
factor of 1.1 per step. Keyboard edge changes and pointer gestures must
agree on valid desktop bounds.

`ScreenshotSession::selection_geometry` measures the logical rectangle
on a grid relative to the desktop minimum. Round opposite edges separately
so a negative half-pixel ties the same way as on its own display. Scroll
and recording require the original selection to fit one display before
rounding. Comparing the four edges directly avoids rejecting a zoomed
selection when recomputing the intersection changes its width slightly.
The physical chip uses the [export grid](export.md), including the source
image resolution in History. Check
`zoomed_crop_launches_scroll_and_record_with_the_same_edges` and
`physical_size_label_uses_output_local_edges`.

Capture shortcuts accept the cached global hover rectangle only while
the session is idle and unblocked. `select_bounds` clips it to the desktop
and chooses the output with the largest overlap before capture. This keeps
a region spanning displays intact even if the key came from another window.
Session tests compare the pin crop with the detector preview and check
that a missing target cannot trigger capture.

Before a crop exists, pressing Shift while starting a primary drag on
a [detected region](regions.md) sets both drag corners to the region's
edges. Moving across rows and columns updates the corners to enclose the
first and current regions, including the space between them. Turning from
A1 through C1 to C3 selects A1:C3. Returning to B2 shrinks it to A1:B2. The crop
can shrink back to the first region. Escape discards it. An existing
crop retains its annotation gestures.

During a drag, `confirm_selection_drag` commits the current global rectangle
before dispatch. A new selection must meet the same minimum size as on
release. A narrower or shorter drag stays active even over a snap target.
Moves and resizes use the displayed bounds so shortcut modifiers cannot
change the last pointer sample. The normal release helpers update the
toolbar host and record the selection change once.

## Choosing a screen from the keyboard

An idle editor has no toolbar host. For `select_screen` (Ctrl+A by
default), `Session::seed_focus` in `crates/shotori-nsh/src/lib.rs` matches
the pre-overlay output name against the frozen displays. A missing or
stale name falls back to the display containing the largest part of the
focused window, then the pointer, then the window receiving the key.
The compositor may grant exclusive input to the last overlay it maps.

During startup a stationary pointer seeds hover without displacing known
focus. GTK drains initial enters after all surfaces reach their monitors.
A later crossing may deliver only an enter. Win32 compares the first
mouse move with the physical cursor position before opening the overlays.
Layout replays at the same coordinates preserve the target. Aiming on
another display updates it. An existing crop keeps its host through the
screen, desktop and screen cycle.

The `select_screen_` session tests check the key recipient, a disconnected
output, pointer movement, an existing crop and the pixels on both sides of
a negative-origin seam. The two-display check in `docs/headless-e2e.md`
exercises native grabs and compares saved pixels.

## Keeping controls reachable

In a Linux [collage round](collage.md), `toolbar_row_width` measures the
same filtered row that the NSH editor renders. Both the grip hit tests
and drag limits use that measurement. The editor owns one selection and
only receives a count of the other crops.

`crates/model/src/placement.rs::toolbar_anchor` centers the bar and tries a 10-unit
gap below. With a selection ending at y=760 on an 800-high screen and a
44-high bar, 760 + 44 + 10 + 12 exceeds 800. Place the bar inside at
y=706. Clamp to an 8-unit margin. `toolbar_bounds` also accounts for a
narrow window. Rendering, cursor changes and drag tests consume the same
geometry, so empty space underneath a one-row bar stays clickable.
Within the bar, `panel_at` walks the painted panels front to back.
A picker or overflow panel clamped over a grip consumes that press,
including its padding. Only a grip on the topmost panel can initiate
a toolbar drag.

Run `cargo test --workspace cross_output_drag_normalizes_negative_origins_and_mixed_dpi`
and `cargo test -p model cross_output_reselection_cancellation_restores_the_original_toolbar_host`. Continue with
[region selection](regions.md), [editing gestures](gestures.md) or
[physical pixels](export.md).

## Moving a scroll region

After handoff, the [scroll frame](scroll.md#window-placement-and-keyboard-ownership)
uses output-local logical coordinates. The grip moves the region vertically
before the first accepted displacement. A preview on another display never
changes the sample output or its pixel scale.
