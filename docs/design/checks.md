# Checking Capsule changes

From the repository root, run `cargo xtask check-design`. The Linux
documentation job runs the same command for pull requests. It reads the
working tree offline. A successful check exits silently with status zero.
On failure, follow the reported path and line, then rerun the command.
Parser fixtures run with `cargo test -p xtask design::`.

## Shared motion decisions

[The check](../../crates/xtask/src/design.rs) parses Rust files under
`crates/shotori-nsh/src/`, including platform-specific modules.
[Capsule](../../crates/shotori-nsh/src/capsule.rs) and its `capsule/`
submodules own the reusable values and motion policy. Elsewhere the
following decisions trigger a diagnostic.

| Finding | Repair |
| --- | --- |
| A nonzero numeric duration in `.duration(ms)`, `KeyframeTiming::new(ms)`, `Timing::new(ms, …)` or `.timing(target, ms, …)` | Reuse a [motion role](motion.md) such as `capsule::HOVER_MS`. If a distinct interaction needs a new role, define its value, consumer, ending state and tests together. |
| A custom curve via `.ease_bezier(…)` or `Easing::Bezier(…)` | Use the shared control or move the reusable response into Capsule. Check the behavior on press, release and cancellation. |
| A `.tooltip(…)` call in the live, recording or scrolling canvas modules | Keep guidance in the panel. A separate popup can cross the recording or stitching boundary even if the button never does. Verify with [a saved sample](overlays.md#controls-beside-a-live-sample). |
| A direct `reduce_motion()` call | Read the combined policy through Capsule. Preferences must include the unsaved selection when previewing a change. |

The duration check follows the result of closures, blocks, conditionals
and match arms. A zero fallback is legal for an immediate change, as in
`.duration(move || if animate.get() { capsule::SLIDE_MS } else { 0. })`.
A numeric threshold in the condition is independent of the duration.
Strings and comments provide examples without affecting the check.

The parser recognizes call syntax without resolving Rust types or expanding
macros. Aliases, computed values and local constants still need review.
Keep timing decisions in Capsule even when an expression passes the check.

## Durable references

The [design entry point](../../DESIGN.md), the
[repository skill](../../.agents/skills/shotori-capsule/SKILL.md) and
all Markdown under `docs/design/` form one guide. Local Markdown links,
images and reference definitions must resolve inside the repository.
Relative paths start beside the referring page. A leading slash starts at
the repository root. Fragments and query strings are ignored. External
URLs, inline code and fenced examples stay outside the file check.

Prefer relative links to versioned, sanitized examples. A link into
`target/` might work locally and break on a fresh checkout.

## What still needs a reviewer

A static check cannot detect a missing transition or a jarring remount.
Follow the [component guide](capsule.md) and [private compositor
recipe](../headless-e2e.md). Compare the first, intermediate and settled
frames, repeat with reduced motion and verify the same action and hit
geometry. Record which combinations were actually tested.

## Native motion check

With a Linux render node, Bash, Sway, grim and ImageMagick 7, run from
the repository root.

```sh
cargo build --release --locked -p shotori -p vptr
bash .agents/skills/shotori-capsule/scripts/verify-motion.sh
```

The [script](../../.agents/skills/shotori-capsule/scripts/verify-motion.sh)
also accepts paths to the Shotori and vptr executables as its two
arguments. It starts a separate headless Vulkan compositor, isolated
configuration, keyboard and pointer. It records only its own synthetic
desktop. Evidence stays under a fresh directory in `target/headless/`.

The script locates the accent action on the compact footer, triggers the
disclosure and compares samples from the detail with its endpoints. It
checks the position of the footer and a rapid close and reopen. It repeats
with just the app preference and just GTK reduction. Normal motion requires
an intermediate sample. Each reduced run must show only the same two end
colors. On a slow host inspect the saved frames and logs before diagnosing
a failure. A missed window of samples is inconclusive.

This is a local real-host test. CI also runs
`cargo test -p shotori-nsh capsule::` through the workspace tests.
The token test compares the simple nested YAML at the start of
`DESIGN.md` with the Rust base colors, common sizes, radii and motion
durations. Keep that header in two-space block form. Animation graph
tests exercise motion between the first and last values. Use the
[review matrix](review.md#review-matrix) for controls outside this smoke test.
