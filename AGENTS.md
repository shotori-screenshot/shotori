# AGENTS.md

Guidance for coding agents working in this repository (`CLAUDE.md`
imports this file so every harness shares one source of truth). Keep it
high-signal: root rules are traps we have actually fallen into plus a
task router into [`docs/agents/`](docs/agents/README.md). Detailed
reasoning lives in code comments next to the logic it guards.

## Project Overview

Shotori is a screenshot tool built with Native Shell (NSH) and on-device
OCR (PP-OCRv5/v6 via `rapidocr-core`). It freezes each screen into a
native overlay, supports in-canvas annotations,
and routes a selection to six exits: **clipboard**, **save** (portal
dialog or direct save), **OCR**, **QR scan**, **pin** (floating
always-on-top crop), and **long-capture** (`scroll`).

The virtual workspace defaults to `crates/shotori`. See the
[package map](docs/agents/architecture.md) for dependency directions.
`vptr` and `scrollprobe` are dev-only Wayland tools.

## Read Before Editing (Progressive Disclosure)

Load **only** the docs relevant to your task:

| Task / Area | Read First |
| --- | --- |
| Any task / orientation | `crates/shotori/src/lib.rs` header · [`docs/agents/README.md`](docs/agents/README.md) |
| Preparing a contribution or PR | [AI-assisted contributions](CONTRIBUTING.md#ai-assisted-contributions) · [agent handoff](docs/agents/workflow.md#6-pr-handoff) |
| Module boundaries, CLI, actions, coordinates, adding settings/shortcuts | [`docs/agents/architecture.md`](docs/agents/architecture.md) |
| Wayland screencopy, pixel formats, window snap IPC, exits & daemons | [`docs/agents/platform-and-exits.md`](docs/agents/platform-and-exits.md) |
| **Any visible feature or change**, including functional work that adds UI | [DESIGN.md](DESIGN.md) · [Shotori Capsule skill](.agents/skills/shotori-capsule/SKILL.md) · matching component page |
| Overlays, pins, settings window, Wayland layer-shell, themes, i18n | [`docs/agents/ui-and-wayland.md`](docs/agents/ui-and-wayland.md) · [`docs/theme.example.toml`](docs/theme.example.toml) |
| Canvas annotations, toolbar options, rasterizer, undo/selection/focus | [`docs/agents/annotations.md`](docs/agents/annotations.md) · [`docs/annotation-parity.md`](docs/annotation-parity.md) |
| Unit tests, native session tests, headless pixel review, `SHOTORI_DEBUG_*`, perf | [`docs/agents/testing-and-verification.md`](docs/agents/testing-and-verification.md) · [`docs/headless-e2e.md`](docs/headless-e2e.md) |
| Long-screenshot stitching, foreground matcher, scroll preview | [`docs/long-capture.md`](docs/long-capture.md) |
| Custom ONNX / `rapidocr-core` model pipelines | [`docs/ocr-custom-model.md`](docs/ocr-custom-model.md) |
| Parallel `jj` workspaces, CodeGraph, CI gate, config/doc sync | [`docs/agents/workflow.md`](docs/agents/workflow.md) · [`docs/settings.example.toml`](docs/settings.example.toml) |

If `.codegraph/` exists at the workspace root, query CodeGraph
(`codegraph_explore` MCP tool or `codegraph explore "<symbol or question>"`)
before grepping or reading broad file trees.

## First working version of a UI

- Use the repository skill `shotori-capsule` and [design index](DESIGN.md)
  before editing. Read the skill file directly if the host cannot load it.
  Pick a sibling control, its shared implementation and its motion roles.
  A new feature includes its visual states and transitions in the same change.
- Keep the motion owner mounted across data updates. Recreating the collage
  window on each disclosure erased continuity. A hover color or final
  screenshot alone cannot demonstrate press, selection or disclosure feedback.
- Follow the [review matrix](docs/design/review.md). Show intermediate and
  settled frames, cancellation and reduced motion, or name the missing
  verification. Document deliberate immediate responses and scoped exceptions.

## Commands & CI Gate

```bash
cargo build                                                # default package only (NOT --workspace)
cargo build --workspace                                    # includes crates/vptr + crates/scrollprobe
cargo check --locked -p wayland --no-default-features
cargo xtask check-design                                   # motion policy and design references
cargo fmt --all --check                                    # CI gate 1
cargo clippy --workspace --all-targets -- -D warnings                  # CI gate 2
cargo clippy --workspace --all-targets --features perf -- -D warnings  # CI gate 3 (perf feature)
cargo test --workspace                                                 # CI gate 4 (unit + headless widget tests)
cargo run --release -- --bench                             # deterministic pixel/encode microbenchmarks
cargo run --release --features perf -- --perf              # E2E latency & RSS harness
```

CI (`.github/workflows/ci.yml`) runs the standalone backend check, `fmt` + both `clippy` +
`test` commands above — run these checks locally before finishing a task.
Fresh Linux machines need `pkg-config libfontconfig1-dev libfreetype-dev
libxkbcommon-dev libwayland-dev`, GTK 4.14+ and gtk4-layer-shell 1.x.

## Architecture Invariants

- **Strict dependency DAG**: `shotori-nsh → ui → model → platform`.
  Keep backend selection in `desktop`, protocol code in `wayland` and
  live region coordination in `scroll_capture`.
- **Pure logic**: keep state machines, placement math, smart regions and
  stitching in their model or algorithm crates with compositor-free tests.
- **Debug backdoors stay isolated**: `crates/ui/src/e2e.rs` owns `SHOTORI_DEBUG_*` entry points.

### Windows & the Wayland compositor

- **Use native output identity.** Match GTK connectors, Win32 device names
  and CoreGraphics UUIDs directly. Legacy Wayland origins can all be zero.
- **Cover the physical monitor.** Anchor GTK layer-shell overlays on all
  edges with zone −1. Check Win32 client corners against the full monitor
  after DPI changes. Keep AppKit window calls on the main thread.
- **Close all overlays before launching a picker.** Exclusive keyboard
  input can otherwise hide a portal dialog behind the capture.

- **Implicit grab delivers the entire gesture — including release — to
  the press window**, with out-of-bounds local coordinates after a
  cross-screen drag. Handle pointer gestures in window-level listeners,
  not element `on_mouse_down` (hit-testing drops out-of-bounds events).
- **Pointer position is desktop-global session state**
  (`session.pointer_global`), updated by whichever window receives an
  event. Per-window pointer caches go stale when chrome appears under a
  window the pointer has not moved over yet.

### Multi-monitor geometry & pixels

- **`window.scale_factor()` misreports across monitors.** Always compute
  crop/raster scale as `captured_physical_width / window_logical_width`.
- **Round each edge independently** (`round_px`); never compute opposite
  edges as `round(l) + round(w)` ("the 1px white-line bleed bug").
- **Keep RGBA8 throughout** from normalized capture to NSH and export.
- **Single geometry source per concept.** Visual layout, cursor regions,
  and hit-test rects must read the same constants (e.g.
  `crates/model/src/placement.rs` and `session.toolbar_bounds()`), never layout side
  effects ("the grip/cursor alignment trap").

### Runtime pitfalls

- Keep runtime keystroke parsing in `actions` and dispatch in the NSH session.
- Fallible OCR engine initialization must leave `OnceLock` unset for retry.
- **`reqwest::blocking` panics inside async executors** — run model
  downloads on a dedicated OS thread (`std::thread::spawn`).
- **Outliving work runs as re-exec'd child processes** (`--notify`,
  `--clipboard-daemon`), matched on `argv[1]` before `clap` runs so
  `process::exit` in the parent never kills active notifications or
  Wayland clipboard offers.

### Dependencies

- Keep `geometry` independent of any toolkit and free of dependencies.
- Keep `reqwest` on `0.12` (matches `rapidocr-core`; `0.13` duplicates
  the entire HTTP/TLS dependency tree).

## Code Style

- **English everywhere**: doc comments, inline comments, identifiers,
  commit messages, test names. **The sole exception is user-facing UI
  copy**, which MUST live in `locales/ui.yml` (`en` + `zh-CN`, fallback
  `en`) and resolve via `i18n::t!` — never inline UI strings.
- **No god files**: when a file mixes a shell with pages or a core type
  with large vocabularies (~1000+ lines of non-test code), split into
  `foo.rs` + `foo/*.rs` children and keep external paths stable with
  `pub use` (`shotori-nsh`, `settings`, `annotation`).
- **Comments explain *why*, not *what*** — preserve war stories,
  measured numbers, and rejected alternatives next to the code.
- **Zero runtime panics / silent drops**: no `unwrap()`/`expect()` on
  runtime paths; no `let _ =` on fallible operations (use explicit
  `drop(...)` when intentionally releasing a guard/value).
- **In-file unit tests**: keep `mod tests` next to the logic it covers;
  prefer extending existing modules over proliferating tiny test files.

## Testing Summary

- **Never open windows on the maintainer's live desktop** — it steals
  focus and switches workspaces. For pixel inspection, always run a
  private headless Sway session writing to
  `target/headless/` with isolated `HOME`/`XDG_*` dirs
  ([`docs/headless-e2e.md`](docs/headless-e2e.md)).
- Use pure `#[test]` for model/geometry/config logic,
  native session tests for widget focus/menus/events without a compositor,
  and `SHOTORI_DEBUG_*` backdoors for headless pixel verification. Full
  tier guide and env var table:
  [`docs/agents/testing-and-verification.md`](docs/agents/testing-and-verification.md).
- Always test failure paths (corrupt TOML, missing files, offline/cancel,
  fractional scales, empty/1px bounds) alongside happy paths.

## Living RFCs

Use the [RFC source index](docs/rfc/src/sources.md) to find the current
chapter before editing. Add or move its row when a Rust path changes.
Keep the current chapters and diagrams in sync with code in the same PR.
Cover changed boundaries, behavior, algorithms, failure modes and tests.
Keep proposals separate until implemented. If the explanation still holds,
say why in the PR. Run `mdbook build docs/rfc` and
`cargo xtask check-rfc --rendered` before handoff. Follow the
[book setup](docs/rfc/src/index.md#build-and-read-offline) for the pinned
D2 and KaTeX tools. Keep diagram and formula sources in the chapter.

## Documentation Duties & Rules Hygiene

- **Use `jj` exclusively for all VCS operations** (`jj status`, `jj diff`,
  `jj commit` / `jj describe`, `jj bookmark set`, `jj git fetch`,
  `jj git push`) — never mutate commits, branches, or working trees with
  raw `git` commands in this colocated repo (running `git commit` behind
  `jj`'s back leaves `@` on the old parent and snapshots a duplicate
  side-branch commit on the next `jj` invocation).
- **Never edit `README.md` or `README.zh-CN.md`** (maintainer-owned;
  note user-visible changes in commit/PR descriptions instead).
- Keep [`docs/settings.example.toml`](docs/settings.example.toml),
  [`docs/theme.example.toml`](docs/theme.example.toml), `locales/ui.yml`,
  and [`docs/agents/`](docs/agents/README.md) in sync whenever settings,
  theme keys, shortcuts, `SHOTORI_DEBUG_*` knobs, or architecture seams
  change.
- Root `AGENTS.md` accepts only non-obvious, high-cost, actionable traps.
  Put subsystem maps, extension checklists, and reference tables in
  `docs/agents/` or inline rustdoc comments next to the code.
