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

## Discovery and acquisition

In `src/platform/capture/mod.rs`, `probe_outputs` asks for metadata only.
The CLI can list outputs or place a file pin even if the compositor lacks
screencopy. `capture_all_outputs_with_effects` holds an effects guard across
the capture, waiting for repaint only when active. Returning releases it
even if discovery fails. Capturing does its own discovery, so a previous
list cannot silently decide which frames belong to this session.

1. `capture_frames` opens a private connection. One round trip discovers
   globals. The second collects names, modes and, when available, xdg
   logical origins and sizes. Without logical size, divide displayed pixel
   dimensions by the integer scale. A 1920-pixel frame at 1.5× is 1280
   logical pixels wide. An integer hint of 2 predicts only 960, so prefer
   the actual logical geometry and refine it from the window.
2. Queue every output before waiting. In `capture/wayland.rs`, v3 can
   advertise multiple buffers. Wait for `buffer_done`, then copy once.
   Dispatch must flush again because a received event can enqueue the
   request that completes the frame. The ten-second deadline expires
   unfinished frames individually.
3. Drop the connection before conversion. Consume the mappings one at a
   time. A failed conversion skips that display. No usable frame fails the
   operation. Keep a diagnostic for partial failure.

## From native words to rows

`capture/pixels.rs` checks format and stride. Take a little-endian XRGB8888
word 0x00112233. Its bytes are 33 22 11 00 in hex. The normalized RGBA
pixel is 11 22 33 FF. Respect row padding and inversion before correcting
orientation. A 3 by 2 image becomes 2 by 3 on a quarter turn. Pure rotations
use the inverse transform and each reflection is its own inverse. Applying
the transform again at export would rotate an already upright image.

The returned `Capture` holds displayed dimensions and RGBA8. Only
`src/render_image.rs` converts that data for a BGRA GPUI image.
Run `cargo test platform::capture` for asymmetric rotation and format cases.

## Matching and startup

`src/main.rs` overlaps window discovery with capture. A single untargeted
frame can start `ui/fast_select.rs` while GPUI initializes. The static
preview and editor share the frame through an Arc. A preview failure leaves
the normal editor path available.

After the first event-loop pass, `platform/display.rs::await_display_ids`
polls GPUI. Compute UUID v5 in the DNS namespace over the exact connector
name and claim each matching ID at most once. Missing identities remain
unmatched. On timeout the GUI warns and leaves placement to the compositor.
The session never substitutes a different output for a missing crop.
Run `cargo test platform::display` to exercise reordered, late and absent IDs.
