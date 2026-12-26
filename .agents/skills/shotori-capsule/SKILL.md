---
name: shotori-capsule
description: Design, implement or review native Shotori UI with the Capsule design language. Use for any visible feature, control, window, annotation, layout, styling, motion, feedback or accessibility change, including functional work that introduces UI. Skip pure backend work with no visible impact.
---

# Shotori Capsule

Work from the repository root. Read [AGENTS.md](../../../AGENTS.md)
and [DESIGN.md](../../../DESIGN.md). All decisions and numbers live in
the repository. Use this skill for routing even if the request mentions
only a new command.

1. Find the closest existing surface in the
   [guide](../../../docs/design/capsule.md) and read its implementation.
   For a new floating panel compare both the
   [toolbar](../../../docs/design/toolbar.md) and
   [collage](../../../docs/design/collage.md). Check differences marked
   as legacy before borrowing values.
2. Before editing, identify the content, trigger, action owner and exit.
   Map pointer and key inputs to visible states. Include losing the
   pointer, repeat activation, failure and dismissal. Use the
   [component worksheet](../../../docs/design/review.md) for new patterns.
3. Use the [foundations](../../../docs/design/foundations.md),
   [controls](../../../docs/design/controls.md) and
   [motion table](../../../docs/design/motion.md). Start floating controls
   with [capsule.rs](../../../crates/shotori-nsh/src/capsule.rs).
   Keep the motion owner mounted across data updates. Never delay input,
   capture, export, teardown or focus transfer for a transition. Preserve
   feedback under either reduced-motion setting.
4. Add tests for the transition decision and failure path. Exercise the
   visible result in a [private session](../../../docs/headless-e2e.md).
   Never touch the live desktop. Take intermediate frames, reverse the
   transition and compare the settled result with motion disabled. Check
   the two palettes, fractional scale, clipping and output pixels where
   relevant. A control with a hover fill still needs its press, selection
   and disclosure behavior where applicable. For recording and scrolling,
   use [the shared live controls](../../../docs/design/overlays.md#controls-beside-a-live-sample).
   Hold the pointer over an edge command and inspect the saved video
   frames or stitched rows for popups escaping the panel.
5. Update the owning design page, RFC and examples together. Run
   `cargo xtask check-design` and the checks in AGENTS.md. Include evidence
   and limitations in the handoff. If a platform cannot be tested, name the
   missing check and avoid claiming visual acceptance there.

For review-only work report concrete gaps with reproduction steps, the
affected user action and file locations. Avoid editing the project during
a review unless asked. If the brief asks for a new pattern, define its role,
geometry, every transition, exceptions and verification before reusing it.

When changing the shared floating control or collage disclosure on Linux,
run the [native smoke test](../../../docs/design/checks.md#native-motion-check)
with the [bundled script](scripts/verify-motion.sh). It creates its own
private desktop. Test the specific new interaction separately.
