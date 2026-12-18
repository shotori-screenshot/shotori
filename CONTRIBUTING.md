# Contributing to Shotori

Thanks for your interest! Bug reports, compositor-compatibility
feedback and patches are all welcome.

## Ways to help

- **Bug reports** — open an
  [issue](https://github.com/shotori-screenshot/shotori/issues) with your
  compositor + version, output layout (monitors, scales, rotation) and
  steps to reproduce. A screenshot or the terminal output of the run
  helps a lot.
- **Compositor reports** — Shotori is currently tested on niri and
  Hyprland only. Reports from other wlroots-adjacent compositors
  (sway, KWin, labwc, river, Wayfire, COSMIC, …) are valuable even
  when everything works.
- **Patches** — the checklist below applies.

## Getting set up

Fresh machines need the native build deps (what CI installs):

```sh
# Debian/Ubuntu
sudo apt install pkg-config libfontconfig1-dev libfreetype-dev \
                 libxkbcommon-dev libwayland-dev
# Fedora
sudo dnf install pkgconf fontconfig-devel freetype-devel \
                 libxkbcommon-devel wayland-devel
```

```sh
git clone https://github.com/shotori-screenshot/shotori
cd shotori
cargo build              # the app (default package only)
cargo test --workspace   # unit tests — no compositor needed
```

Install from the repository with `cargo install --locked --path crates/shotori`.
All workspace packages are private. Release builds still produce Linux
archives and Debian packages.

## Before you open a PR

CI runs exactly these — match it locally:

```sh
cargo check --locked -p wayland --no-default-features
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features perf -- -D warnings
cargo test --workspace
```

Keep commits to concise English imperative messages, one logical
change per commit.

## Finding your way around

- [`AGENTS.md`](AGENTS.md) and [`docs/agents/README.md`](docs/agents/README.md)
  — engineering invariants, Wayland/gpui traps, and subsystem specs for
  contributors and coding agents alike.
- The [workspace map](docs/agents/architecture.md) describes dependency
  directions and the roles of the crates. Run `cargo test -p annotation`
  for canvas tests or `cargo test -p editor` for overlay interactions.
- Keep compositor-free state in `model`. Register shared shortcuts in
  `actions`. Window handlers consume those actions on the focus path.
- Keep `SHOTORI_DEBUG_*` hooks in `crates/editor/src/e2e.rs` and
  `crates/ui/src/e2e.rs` for isolated headless runs.

## Code conventions

- English everywhere: doc comments, inline comments, identifiers, test
  names. User-facing UI strings are the sole exception: add them to
  `locales/ui.yml` (`en` + `zh-CN`) and resolve via `i18n::t!`,
  never inline.
- Comments explain **why**, not what — especially traps and rejected
  alternatives, next to the code they concern.
- No `unwrap()`/`expect()` on runtime paths; no `let _ =` on fallible
  operations (write `drop(...)` when the drop is intended).
- Tests live in-file next to the logic (`mod tests`); prefer extending
  existing files over creating new small ones.
- One geometry source per concept — visual, cursor and hit-test rects
  derive from the same constants (`crates/model/src/placement.rs`).
- Failure paths (offline, corrupt files, missing protocols) are
  mandatory testing for lazy-loading designs; a success-path test
  alone is not enough.
- App icon assets live in `assets/app/`; after changing the SVG,
  regenerate the PNG/ICO set with `python3 scripts/generate-icons.py`
  (requires `rsvg-convert`).
