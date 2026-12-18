# Freezing the desktop

A display name connects three views of an output. The capture connection
owns pixels, the session owns desktop coordinates, and GPUI owns a window
destination. Two displays can both report an origin of (0, 0) through
legacy geometry. Matching by that origin can put both overlays on one panel.

```d2
# Capture and GPUI discover the same output independently. Connector identity pairs the frame with its window.
lhs: Capture connection
rhs: GPUI connection
frame: Frozen RGBA frame
display: GPUI display
pair: Match by connector UUID
overlay: Output-pinned overlay
lhs -> frame
rhs -> display
frame -> pair: name
display -> pair: UUID
pair -> overlay: display ID
```

The two connections can enumerate displays in opposite orders. Suppose
the frame list starts with DP-1 while GPUI lists HDMI-A-1 first. Pairing
the first entries would swap the desktop images. The identity join above
works even when the panels have the same resolution and scale.

## What a backend supplies

`crates/desktop/src/capture.rs` selects `BACKEND` at compile time. The
three operations on `DesktopBackend` have independent callers.

| Operation | Result | Consumer |
| --- | --- | --- |
| `outputs` | Metadata in displayed orientation | CLI listing and [pin layout](pins.md) |
| `freeze` | Owned frames with their own layout | [Selection](selection.md) and [export](export.md) |
| `display_uuid` | GPUI identity for a name, if known | Overlay and pin placement |

`capture_with` calls only `freeze`. Each frame carries a unique nonempty
name, a signed global logical origin and a positive logical extent.
When the extent is missing, divide physical dimensions by the finite
positive scale. Validate tightly packed top-down RGBA8 by multiplying
displayed width, height and four with checked arithmetic. An empty batch,
invalid frame or duplicate key fails before the preview starts. No pixel
scan or second buffer is needed.

Return `BackendError::PermissionDenied` only for an explicit refusal.
A missing protocol or unavailable operation yields `BackendError::Unsupported`.
Both survive as typed causes in `anyhow::Error`. Preserve transport errors
and report individual frame failures at the driver. A screencopy failure
alone cannot tell us whether the user refused permission.

## Wayland discovery and acquisition

In `crates/desktop/src/capture.rs`, `probe_outputs` asks for metadata only.
The CLI can list outputs or place a file pin even if the compositor lacks
screencopy. `crates/desktop/src/effects.rs` passes reversible native operations from
`crates/wayland/src/effects.rs` to the shared guard in `crates/system/src/effects.rs`.
The guard handles custom commands and stays alive across
the capture, waiting for repaint only when active. Returning releases it
even if discovery fails. Capturing does its own discovery, so a previous
list cannot silently decide which frames belong to this session.

1. `capture_frames` calls `discover` to open a private connection. One round trip discovers
   globals. The second collects names, modes and, when available, xdg
   logical origins and sizes. Without logical size, divide displayed pixel
   dimensions by the integer scale. A 1920-pixel frame at 1.5× is 1280
   logical pixels wide. An integer hint of 2 predicts only 960, so prefer
   the actual logical geometry and refine it from the window.
2. Queue every output before waiting. In `crates/wayland/src/capture/wayland.rs`, v3 can
   advertise multiple buffers. Wait for `buffer_done`, then copy once.
   Dispatch must flush again because a received event can enqueue the
   request that completes the frame. The ten-second deadline expires
   unfinished frames individually.
3. Drop the connection before conversion. Consume the mappings one at a
   time. A failed conversion skips that display. No usable frame fails the
   operation. Keep a diagnostic for partial failure.

## From native words to rows

`crates/wayland/src/capture/shm.rs` checks format and stride. The shared orientation functions
in `crates/pixels/src/lib.rs` consume packed RGBA. Take a little-endian XRGB8888
word 0x00112233. Its bytes are 33 22 11 00 in hex. The normalized RGBA
pixel is 11 22 33 FF. Respect row padding and inversion before correcting
orientation. A 3 by 2 image becomes 2 by 3 on a quarter turn. Pure rotations
use the inverse transform and each reflection is its own inverse. Applying
the transform again at export would rotate an already upright image.

The returned `Capture` holds displayed dimensions and RGBA8. Only
`crates/annotation/src/render_image.rs` converts that data for a BGRA GPUI image.
Run `cargo test -p pixels` and `cargo test -p wayland capture` for asymmetric rotation and format cases.

## Matching and startup

`crates/shotori/src/main.rs` overlaps window discovery with capture. A single untargeted
frame can start `crates/editor/src/fast_select.rs` while GPUI initializes. The static
preview and editor share the frame through an Arc. A preview failure leaves
the normal editor path available.

After the first event-loop pass, `crates/desktop/src/display.rs::await_display_ids`
polls GPUI. The Wayland driver computes UUID v5 in the DNS namespace over
the exact connector name. The matcher claims each ID at most once. Missing identities remain
unmatched. Rebuild the matches on each poll and reject ambiguous UUIDs.
Skip unresolved overlays and report failure when none can open. One-shot
CLI captures can still use session-only labels on unnamed outputs.
The session never substitutes a different output for a missing crop.
Run `cargo test -p desktop display` to exercise reordered, late and absent IDs.
