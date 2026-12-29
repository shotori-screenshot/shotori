# Shotori agent guides

Start with [AGENTS.md](../../AGENTS.md) and choose the guide relevant to
your change. Module comments and nearby tests often explain platform
quirks and design choices.

## Engineering guides

| File | Scope |
| --- | --- |
| [`architecture.md`](architecture.md) | Dependency DAG, multi-process architecture, coordinate spaces, and step-by-step checklists for adding actions, settings, CLI flags, or module splits |
| [`platform-and-exits.md`](platform-and-exits.md) | `wlr-screencopy` v3/shm pixel rules, display matching, compositor window-snap IPC, capture actions and child processes |
| [`ui-and-wayland.md`](ui-and-wayland.md) | Window surface taxonomy (layer-shell vs regular toplevel), placement math (`crates/model/src/placement.rs`), theme (`theme.toml` and native appearance), and i18n (`locales/ui.yml`) |
| [`annotations.md`](annotations.md) | `crates/annotation/src/` data model, live preview vs `raster.rs` export parity, spotlight/magnifier compositing rules, undo/selection/focus invariants |
| [`testing-and-verification.md`](testing-and-verification.md) | 4-tier test strategy (`#[test]`, NSH session tests, headless sway + `grim`, `--bench`/`--perf`), complete `SHOTORI_*` env var table, edge cases |
| [`workflow.md`](workflow.md) | Verification, documentation updates and PR handoff |

## Features and configuration

| File | Scope |
| --- | --- |
| [`../headless-e2e.md`](../headless-e2e.md) | Isolated Wayland capture and input testing with Sway and `grim` |
| [`../annotation-parity.md`](../annotation-parity.md) | Annotation capability matrix, PixPin parity scope, interaction rules, and visual acceptance gates |
| [`../long-capture.md`](../long-capture.md) | Working design notes, open tradeoffs, and pixel-exact fixtures for `scroll_sheet` + `scroll_capture` |
| [`../macos-build.md`](../macos-build.md) | Apple Silicon release DMG and startup checks |
| [`../ocr-custom-model.md`](../ocr-custom-model.md) | Custom `rapidocr-core` TOML schema, stage flags, and path resolution rules |
| [`../settings.example.toml`](../settings.example.toml) | Canonical user-facing `settings.toml` reference — keep synced with `crates/settings/src/` |
| [`../theme.example.toml`](../theme.example.toml) | Canonical user-facing `theme.toml` reference — keep synced with `crates/theme/src/load.rs` |
