# RFC 0001 · Desktop backends

## Decision

Select a platform driver in `desktop`. The two operations in
`DesktopBackend` enumerate metadata and freeze frames independently.
Native Shell hosts consume the stable native names in the frames.
Only the Linux host uses layer-shell. Windows uses a topmost popup
covering the entire monitor and macOS uses a borderless AppKit window.

A frame needs a nonempty unique session key, signed logical origin, logical
size or a positive finite fallback scale, displayed physical dimensions,
orientation metadata and tightly packed upright RGBA8. Validate byte counts
with checked multiplication. Keep geometry-only pin records outside that
validation. Distinguish explicit denial from an unsupported operation and
preserve other native errors. A failed frame alone cannot prove denial.

## Ownership

```d2
# Each backend supplies identity and normalized frames. The editor and exporters share one implementation.
wayland: Wayland driver
mac: ScreenCaptureKit and AppKit
win: Win32 driver
test: Synthetic driver
api: Desktop interface
layout: Display matching
editor: Shared session
png: Markup and export
wayland -> api
mac -> api
win -> api
test -> api
api -> layout: identity
api -> editor: frames
editor -> png
```

The driver owns native buffer lifetimes, format conversion and
orientation. The shared boundary checks dimensions and storage
before a session can use the bytes. The host in `shotori-nsh` resolves the matching screen.

| Scenario | Expected behavior | Regression check |
| --- | --- | --- |
| Metadata available, capture unsupported | List outputs without attempting to freeze | `metadata_only_backend_can_place_a_pin_without_screen_capture` |
| Recording permission denied | Preserve the denial through the caller | `backend_preserves_denial_and_independent_capability_errors` |
| Monitor disconnected during startup | No substitute identity based on geometry | `refuse_ambiguous_targets_and_truncated_frames` |
| One native frame fails | Retain other valid frames with diagnostics | `timeout_preserves_completed_outputs_only` |
| Empty batch or duplicate keys | Reject before constructing a session | `backend_checks_layout_and_frame_storage_before_editing` |
| Two monitors at 1× and 2× | Preserve one global logical selection | Decode the [80 by 40 PNG](export.md) |

## Boundaries and checks

The model and its cache operate on logical units and upright pixels.
The dependency-free `geometry` crate uses half-open bounds so a point
on a seam belongs to one output. Preserve negative origins and round
physical edges independently. Run `cargo test -p geometry -p model`.
The annotation rasterizer uses Lyon paths. No window event loop is
needed for geometry, compositing, key parsing or preview completion.

The host owns input capture, window placement, key translation and
teardown. Check `cargo test -p shotori-nsh` for session behavior,
then verify grabs and stacking on a private compositor or native device.
The [capture chapter](capture.md) covers native identities and denial.
