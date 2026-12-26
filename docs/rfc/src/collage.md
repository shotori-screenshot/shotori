# Combining separate captures

On Linux Wayland, select an area in the desktop editor and choose **Add to
collage** (default Ctrl+J). Switch to a different full-screen app. Select
**Capture next**, drag over the same coordinates and press Enter. The
clipboard receives both images in capture order. Until that final action
the original clipboard owner and screenshot history stay untouched.

## One frozen desktop at a time

`shotori::commands::collage::run` keeps the collection on the main thread
across a sequence of editors. The first Add hands off a rendered
`RasterSelection` through `Exit::Collage`. Each subsequent editor works
on a new set of screens and window anchors. Each round contributes one
crop. Shift still modifies existing selection and annotation gestures.
While the strip is open, the usual screenshot shortcut requests another
round in that draft. This also works when the launcher is a tray command.

```d2
# Each desktop capture closes before returning to the strip or publishing one combined result.
initial: Desktop editor
strip: Floating strip
snap: Fresh desktop
round: Editor with count
plan: Compose marked crops
exit: Copy, save or pin
initial -> strip: Add
shortcut: Desktop capture shortcut
shortcut -> strip: Next in current draft
strip -> snap: Capture next or replace
snap -> round: New screens
round -> strip: Add or cancel
strip -> plan: Finish
round -> plan: Add and finish
plan -> exit: One image
exit -> strip: Retry or keep open
```

The overlay and the strip each own their input channel and native
surfaces. The GTK host destroys its windows, stops each NSH view and
calls `display.sync()` before returning. This puts the unmap ahead of
a new screencopy on a separate connection. A timer alone cannot establish
that order. The round trip does not guarantee completion of compositor
animations. Test the actual exported pixels over the old strip.

The strip uses a layer-shell Overlay with keyboard mode None and exclusive
zone −1. The surface covers the monitor but only the control accepts input.
GTK keeps the surface stationary and moves the NSH widget, so multiple
motion events cannot count one displacement several times. When the monitor
disappears or its logical bounds change, the host remaps the strip and
clamps its position. The collection survives a switch to another output.
One maximum-height NSH view holds a persistent footer and a separate
detail panel. `Placement` clamps the bottom according to the visible
height. Its input region includes the open panels and excludes the gap.
The first presentation enters once. Display remapping skips that cue.
The disclosure changes opacity, vertical offset and chevron rotation with
one 160 ms value. Folding removes the detail from input immediately.
Only a completed close can release its last frame. Reopening interrupts
the pending close. Same-page thumbnail changes translate a single outline
when the visible geometry is stable. A page break, width or count change
skips the slide. Both reduced-motion paths settle immediately.
Each new NSH RGBA image has its own texture key. Uploading the same
images again when only the index changed left the thumbnails blank for
one frame on GTK. A same-page selection reuses the current preview and
thumbnail sources. A page change or recovery from a notice refreshes
them. Tests cover texture identity, the input gap, top-edge clamp and
thumbnail endpoints.

On Wayland the strip keeps keyboard focus in the underlying app. Each
capture or replacement samples [screen focus](selection.md#choosing-a-screen-from-the-keyboard)
again so Ctrl+A can follow a display change between rounds. Bare
`shotori`, `shotori capture` and `shotori gui` check for the display's
private `collage` endpoint before freezing any screens. Explicit targets,
tools and nonzero delays keep their own behavior. The launcher sends
`SHTRNXT1` and waits for a one-byte reply. The owner reports a queued
request (1) or a busy session (0). Neither reply opens a second editor.
After sending, a broken reply is an error because a capture may have
started. No images or input coordinates travel over this connection.

The strip owns the listener across rounds. Each mounted surface supplies
one weak route to its own action queue. The worker consumes that route
on the first valid request. The same `Action::Next` handles button and
launcher input, including the discard prompt and the 32-image limit.
Rearm on a rejected action or a fresh mount. Closing the queue invalidates
the old route before the next screencopy. Dropping the strip releases
the listener even if a pin keeps the process alive. Check
`shortcuts_are_consumed_once_and_never_cross_rounds` and
`targeted_delayed_and_prearmed_captures_bypass_shortcut_discovery`.

The chip in the fresh editor
includes the pending count when size labels are enabled. During replacement
the count excludes the old item. Escape unwinds editor interactions before
abandoning the round.

`Session::command_allowed` guards shortcuts before they can confirm a
hover or drag, and guards dispatch from the toolbar. A subsequent round
allows marks, Add, cancellation and the three final actions. Enter, the
configured copy shortcut and enabled double-click all finish the whole
collection. Raw recognition, custom commands, recording, scrolling and
opening settings are unavailable. A marked crop always goes through
`crop_for_pin`. The collection cannot reveal the source under a redaction.

## Native pixels and editing

`model::collage::Collection` owns each rendered buffer through a shared
reference. Slot IDs survive reordering and replacement. Numbers follow
list order. Click the thumbnail and count to open the preview. Drag a
thumbnail within its page of five, or use the move buttons across pages.
Releasing outside the row cancels the move. Select an item to remove or
recapture it. A canceled replacement leaves the previous buffer in place.
Undo and redo restore crops, order and layout. After removal of the last
item, capture and undo still work. Discard requires confirmation while the
collection or its history has data.

The [ordinary crop path](export.md) resolves each region's own scale
before the collection sees it. A cross-screen 80 × 40 crop followed by
a 20 × 20 crop on a 1× screen therefore makes an 80 × 68 image at the
default gap. Reusing the first crop's scale for the second would add 20
unwanted rows.

| Ordered crops | Layout | Origins | Result |
| --- | --- | --- | --- |
| 900 × 360, 640 × 160 | Vertical, start, gap 8 | (0, 0), (0, 368) | 900 × 528 |
| 640 × 160, 900 × 360 | Vertical, center, gap 8 | (130, 0), (0, 168) | 900 × 528 |
| 640 × 160, 900 × 360 | Horizontal, center, gap 8 | (0, 100), (648, 0) | 1548 × 360 |

`Collection::plan` sums the main axis with a 0–128 physical pixel gap
between neighbors, takes the maximum cross-axis size and distributes
spare space according to alignment. Center uses integer division, so
the trailing side gets the odd pixel. Uncovered space is opaque white.
Export copies RGBA rows directly, including transparent display holes.
A preview scales the planned edges independently into an 800 × 420
pixel budget. Each sample comes from inside its own crop.

The model accepts up to 32 images and 64 undo steps. Count each distinct
buffer capacity once across live items and history. A successful addition
clears redo and trims the oldest undo entries to stay within 256 MiB.
A failed addition changes neither the items nor history. The destination
has its own 256 MiB cap, checked arithmetic and a fallible reservation.
The 80,000 pixel side limit matches the history decoder. An oversized plan
keeps the items editable while disabling export.

## Delivering one result

The controller commits the pending crop before starting composition.
Only one command can run while the strip is closed. The composition worker
finishes before delivery, with no mid-export cancellation. On failure the
strip returns with all committed items, so retry cannot append the last
crop again. A canceled file picker also returns to the strip.

- Copy uses `copy_interactive` once, including configured history and backup.
- Save honors direct save, the picker and copy-on-save. Choose the
  [default format](export.md#choosing-an-image-format) from the combined
  dimensions including gaps. Keep-open options return to the strip after
  successful copy or save.
- Pin fits the flattened result to the last output or a remaining display.
  The pin owner releases the draft after acceptance, before its resident
  event loop. Failure during setup leaves the collection available.

Drafts live only in memory. Process failure loses them. Run
`cargo test --workspace collage` for the model, shortcuts, release outside
a thumbnail, marking and dispatch tests. The [verification guide](engineering.md)
explains how to isolate native tests. Follow the cross-workspace and
page-scroll recipe in `docs/headless-e2e.md`.
