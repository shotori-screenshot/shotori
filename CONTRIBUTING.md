# Contributing to Shotori

Shotori shares a Rust editor across three Native Shell (NSH) hosts.
For a bug report, include the Shotori version or commit, OS version,
display arrangement and scaling, steps to reproduce, and expected result.
On Wayland, also include the compositor and version. Check screenshots
and logs for private information before posting them on the
[issue tracker](https://github.com/shotori-screenshot/shotori/issues).

## AI-assisted contributions

You may use AI to investigate issues, write code and tests, or draft a PR.
The person submitting the PR is responsible for the entire change. We do
not accept unattended agent submissions.

- **Check for overlap.** Search existing issues and PRs first. If another
  PR covers the same problem, explain what your approach adds. Keep
  unrelated mechanical edits out of the patch.
- **Protect private data.** Use synthetic examples or redact screenshots,
  recordings, OCR text, clipboard contents and logs before sharing them
  with an AI service or posting them for review.
- **Know what changed.** Be able to describe in your own words what
  the AI changed, what problem it addressed and how the approach works
  in broad terms.
- **Check the result.** Run the relevant checks and try the affected
  workflow yourself. Report what you could not test. For example, a
  passing stitching test alone cannot verify live scrolling on Wayland.
- **Disclose substantive AI assistance.** In the PR, name the tool and
  describe what it contributed and what you verified. Routine spelling
  fixes and editor completions need no separate disclosure.

## Getting set up

Use current stable Rust and a native toolchain for your host. The workspace supports Rust 1.97 and newer.

- **Windows** — use the MSVC toolchain, Visual Studio C++ Build Tools and
  a Windows SDK with `fxc.exe`. CI builds the app and tests the native helpers.
- **macOS** — use Apple Silicon, macOS 14 or newer and Xcode Command Line
  Tools. See [test packages](docs/macos-build.md) for a build without local Rust.
- **Linux** — install GTK 4.14 or newer and gtk4-layer-shell 1.x, including
  their development files. For Ubuntu 24.04, install the build dependencies
  below and follow the [CI layer-shell build](.github/workflows/ci.yml)
  if the distribution does not provide gtk4-layer-shell. Set `PKG_CONFIG_PATH`
  and `LD_LIBRARY_PATH` for a non-system prefix.

```sh
sudo apt install build-essential pkg-config libfontconfig1-dev libfreetype-dev \
    libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libgtk-4-dev \
    meson ninja-build wayland-protocols
pkg-config --atleast-version=4.14 gtk4
pkg-config --atleast-version=1 gtk4-layer-shell-0
```

```sh
git clone https://github.com/shotori-screenshot/shotori
cd shotori
cargo build --locked     # the app (default package only)
cargo test --workspace   # unit tests — no compositor needed
```

Install from the repository with `cargo install --locked --path crates/shotori`.
All workspace packages are private. Release builds still produce Linux
archives and Debian packages. The default build loads the OCR engine on
demand. See [OCR setup](docs/ocr-custom-model.md) for the distro library
option and offline deployments.

## Building a visible feature

Start with [Shotori Capsule](DESIGN.md) even when the task is a functional
change. Choose a sibling surface and reuse its shared controls. The first
working version should include press and cancellation behavior, selection,
focus, motion and its reduced equivalent. Use the [component worksheet
and review matrix](docs/design/review.md) when adding a new pattern.
A [repository skill](.agents/skills/shotori-capsule/SKILL.md) points
coding agents at exactly the same files. No external skill is required.

Include sanitized evidence in your PR. Show a transition in progress
and at rest, plus the result with motion disabled. Describe which hosts,
palettes and scales you tested. Use the [isolated test guide](docs/headless-e2e.md)
and [design checks](docs/design/checks.md). Never include private desktop data.

## Before you open a PR

Run the checks that apply to your change and platform. List anything
you could not verify in the PR. The commands below cover the Linux
workspace. [CI](.github/workflows/ci.yml) also checks portable crates,
Windows startup and the [RFC book](docs/rfc/src/index.md).

```sh
cargo +1.97.0 check --locked --workspace
cargo check --locked -p wayland --no-default-features
cargo xtask check-design
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features perf -- -D warnings
cargo test --workspace
```

Keep commits to concise English imperative messages, one logical
change per commit.

## Finding your way around

- [`AGENTS.md`](AGENTS.md) and [`docs/agents/README.md`](docs/agents/README.md)
  — engineering invariants, Wayland/NSH traps, and subsystem specs for
  contributors and coding agents alike.
- The [workspace map](docs/agents/architecture.md) describes dependency
  directions and the roles of the crates. Run `cargo test -p annotation`
  for canvas tests or `cargo test -p shotori-nsh` for overlay interactions.
- Keep compositor-free state in `model`. Register shared shortcuts in
  `actions`. Window handlers consume those actions on the focus path.
- Keep `SHOTORI_DEBUG_*` hooks in `crates/ui/src/e2e.rs` for isolated headless runs.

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
  regenerate the PNG/ICO set with `cargo xtask generate-icons`
  (requires `rsvg-convert`).
