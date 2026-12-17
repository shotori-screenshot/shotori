# RFC 0001 · Desktop backends

**Proposed.** Tracked in [#95](https://github.com/shotori-screenshot/shotori/issues/95).
The [capture chapter](capture.md) describes the current implementation.

## Decision under review

Can a contributor supply a frozen desktop without reproducing the editor?
Start with one small desktop interface with three operations. Discover
metadata independently, freeze a batch with its own geometry, and resolve an
output identity into GPUI's UUID space. Select the native implementation at
build time. Inject a synthetic implementation in tests.

A frame needs a nonempty unique session key, signed logical origin, logical
size or a positive finite fallback scale, displayed physical dimensions,
orientation metadata and tightly packed upright RGBA8. Validate byte counts
with checked multiplication. Keep geometry-only pin records outside that
validation. Distinguish explicit denial from an unsupported operation and
preserve other native errors. A failed frame alone cannot prove denial.

## Proposed ownership

```d2
# Each backend supplies identity and normalized frames. The editor and exporters share one implementation.
wayland: Wayland driver
test: Synthetic driver
api: Desktop interface
layout: Display matching
editor: Shared session
png: Markup and export
wayland -> api
test -> api
api -> layout: identity
api -> editor: frames
editor -> png
```

The driver should own native buffer lifetimes, format conversion and
orientation. The shared boundary should check dimensions and storage
before a session can use the bytes. The GUI should own the wait for
display IDs because it knows when the event loop is running.

| Scenario | Expected behavior | Evidence to request |
| --- | --- | --- |
| Metadata available, capture unsupported | List outputs without attempting to freeze | Probe succeeds independently |
| Recording permission denied | Preserve the denial through the caller | No preview or editor opens |
| Monitor disconnected during startup | No substitute identity based on geometry | Missing display remains unmatched |
| One native frame fails | Retain other valid frames with diagnostics | Export never reads a failed frame |
| Empty batch or duplicate keys | Reject before constructing a session | Synthetic negative tests |
| Two monitors at 1× and 2× | Preserve one global logical selection | Decode the [80 by 40 PNG](export.md) |

A missing display ID and a missing frame are different failures. The
existing GUI can delegate placement for an unmatched ID. A future port
must decide whether showing a captured frame on a different monitor is
acceptable before adopting that fallback.

## Trade-offs and migration

A mandatory enumeration before capture adds a round trip and creates a
hotplug race. A single trait covering every desktop service would require
stubs for unrelated capabilities. Keep the first boundary small. Revisit
separate identity and discovery traits if a native permission model requires
different lifetimes. Preserve the existing CLI and single-display preview.

1. Move Wayland acquisition and connector hashing behind the boundary.
2. Feed synthetic mixed-density frames through selection, markup and PNG
   export. Test missing outputs, malformed frames and denied permission.
3. Compare annotated pixels and startup milestones on isolated Sway with
   the same build profile, outputs and warm-up policy.
4. Review window roles, pin placement, clipboard ownership, window IPC and
   repeated scroll capture separately. Keep Linux dependencies target-scoped.
   The crate guards in `src/lib.rs` still require Linux and little endian.

Before a native port, verify on hardware how display identity survives
reconfiguration, when permission prompts may run, and whether captured
content is already oriented. No native macOS or Windows support is implied.
