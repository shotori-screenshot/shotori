# RFC 0001 · Desktop backends

**Proposed.** Tracked in [#95](https://github.com/shotori-screenshot/shotori/issues/95).
The [current capture chapter](capture.md) describes the implementation on main.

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
