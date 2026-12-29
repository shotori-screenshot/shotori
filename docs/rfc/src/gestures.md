# From a press to an undo entry

Native events enter `shotori_nsh::Session` through GTK controllers, the Win32 message pump or AppKit. They all call the shared model methods below.

Press a selected rectangle, move three logical pixels to the right and
release. Now repeat, moving three pixels right and three down. The first
gesture stays a click. The second starts a move even though neither axis
alone exceeds four pixels. Understanding that distinction helps locate a
bug where a click unexpectedly changes the exported image.

Local overlays read the shared gesture state through
`crates/model/src/session/annotations/projection.rs`. It projects marks,
marquee bounds and the loupe into the requested output. The press window
still owns the drag even outside its local bounds.

## Who receives the press?

In `crates/model/src/session/annotations.rs`, `ScreenshotSession::pointer_down`
ignores input while blocked. Otherwise it closes a keyboard nudge and
records the global pointer. With a crop in place, the first applicable
route wins.

| In priority order | State saved at press | What follows |
| --- | --- | --- |
| One selected mark, no Shift, handle hit | Index, handle, original shape and press | Resize or rotate that shape |
| Pickable mark inside the crop | Pending click with index, press and modifiers | Select or move after testing distance |
| Active drawing tool | Tool-specific state in `Annotations::begin` | Draw, erase or continue a polyline |
| Select tool or Shift on empty crop space | Marquee start and prior selection for additive mode | Select marks in the swept rectangle |
| Editable crop body or edge | Crop snapshot and edit | Move or resize the crop |
| Elsewhere with an existing crop | Pending replacement and crop snapshot | Preserve the crop until a genuine drag |

Picking is available with no tool, the Select tool or an existing mark
selection. Shift with drawing disabled tries the actual ink before the
broader interaction frame. This lets a small nested mark win inside an
already selected larger frame. Without a crop the session can start a
[fresh selection](selection.md).

## A move always starts from the press

```d2
# A body hit stays pending until movement exceeds four units. Release commits a move and cancellation restores its starting state.
pending: Pending mark click
click: Select on release
move: Snapshot moving marks
commit: Commit one edit
cancel: Restore originals
pending -> click: Within tolerance
pending -> move: Beyond tolerance
move -> commit: Release
move -> cancel: Cancel
```

`pointer_move_with` compares squared distance in global logical units.
The first example gives 9. The diagonal gives 18. A point exactly on the
circle still counts as a click. Marquee selection has a different test.
Its width or height must exceed four, so that same diagonal is too small
to complete a marquee.

```math
\text{start move}\iff (x-x_0)^2+(y-y_0)^2>4^2
```

Shift toggles membership on press. A mark removed by that toggle cannot
start a drag. A plain press on an unselected mark makes it the sole
selection when the threshold is crossed. With Alt at press or at that
transition and no Shift, create clones and move them. On cancellation
discard the clones and restore the previous selection.

For an ordinary move, snapshot every selected mark once. At each sample
apply the displacement from the press to those snapshots. This avoids
accumulating rounding error and preserves spacing across a group. A lone
magnifier has a special case. A press on the enlarged destination outside
the source moves the lens independently. A grouped move translates the
group together.

### A partly clipped mark should move by one pixel

`crates/model/src/session/editing.rs::movement_delta` clamps each axis independently.
For ink spanning [a,b] that fits within a crop of width H−L, the allowed
translation interval includes zero even when an edge is already outside.

```math
[\min(L-a,0),\;\max(H-b,0)]
```

For ink [−5,15] and a crop [0,100], the allowed interval is [0,85].
A rightward nudge of one leaves the left edge at −4. A conventional
containment clamp would jump five units. If the ink is wider than the
crop, swap the two edge differences before taking the minimum and maximum.
For [−20,120] the interval becomes [−20,20]. The crop can remain covered
as the user pans the oversized mark.

## The release sample matters

`pointer_up_with` replays the final position for a pending click, move
or handle before deciding what to commit. A release beyond the threshold
can therefore finish a move even if no intermediate motion arrived.
The model then records the group change or clone batch. See
[preview reuse](replay.md) for how the editor displays intermediate moves.

`crates/annotation/src/gesture.rs::end` applies a different rule to new marks.
A line or arrow needs length at least two. A normal box needs both
dimensions at least two. A freehand stroke or brush filter can be a dot.
A polyline keeps a live endpoint between releases. Confirming a segment
of length at least two duplicates its tip as the next live endpoint.
`finish_polyline` removes that temporary tip and records a shape only
when at least two points remain.

## Escape, Undo and Redo

At the session boundary Escape first finishes any keyboard nudge.
It cancels an active annotation gesture before a crop or toolbar drag,
then exits a remaining tool or mark selection on a later invocation.
When there is nothing left to consume, the caller can close the overlay.
Text editing also has its own focus and composition handling.

| Operation | State restored |
| --- | --- |
| Cancel crop replacement | Original bounds, hosting output and toolbar position |
| Undo a committed crop edit | Historical bounds, then reset manual toolbar placement and choose the host again |
| Undo during a handle or body drag | Original shape snapshots, without popping a previous edit |
| Release a repeated keyboard nudge | Finish one grouped edit for the held key |

`crates/annotation/src/history.rs::record_selection` clears redo only for changed
bounds. An outside click that never became a replacement therefore
leaves redo intact. During a text edit, the original mark is parked at
an index. Canvas undo refuses to shift that index under the editor.

The eraser locks its mode on press. Solid pencils have a cached per-sweep
bounding box around their vertices padded by half the stroke width and
a small tolerance. Distant samples skip polygon construction. Changes in
shape count, cuts and mid-sweep undo invalidate those bounds.

Alt with the eraser cuts only solid pencil strokes. Interpolate samples
at one quarter of the brush radius and intersect each candidate segment
with a circle expanded by half the stroke width to allow for round caps.
Keep the outside runs as separate shapes at the original stack position.
A single `Cut` history entry holds the before and after stacks. Check
`alt_cut_splits_sparse_strokes_and_undo_restores_the_entire_sweep` and
`alt_cut_misses_preserve_history_and_dots_can_be_removed`.

The ordinary eraser removes marks as it travels. Removing B and D from [A,B,C,D]
deletes index 3 before index 1. Undo reverses those removals so both
indices are valid again. A sweep merges later hits into the open removal
entry. Ending or cancelling the sweep closes it. Use Undo to restore
already removed marks. If number compaction is enabled, the entry also
remembers changed badge values and the numbering override.

### Check the transitions

- `cargo test --workspace shift_click_prefers_nested_ink_over_the_selected_outer_frame`
- `cargo test --workspace partly_clipped_marks_move_one_pixel_without_jumping_into_the_crop`
- `cargo test --workspace outside_click_and_cancelled_reselection_preserve_crop_marks_and_redo`
- `cargo test --workspace crop_and_mark_changes_undo_and_redo_in_operation_order`
- `cargo test --workspace escape_cancels_gesture_then_tool_before_closing`
