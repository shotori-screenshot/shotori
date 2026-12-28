# AI Agent Workflow, Parallel Workspaces & Hygiene

Operational rules for agents working concurrently across Shotori
workspaces.

## 1. Exploration Order

1. Read [`AGENTS.md`](../../AGENTS.md) and the single matching spec in
   [`docs/agents/`](README.md).
2. If `.codegraph/` exists at the repo root, use `codegraph_explore` (MCP)
   or `codegraph explore "<symbol or question>"` (CLI) before running broad
   `rg`/`find` sweeps — it resolves Rust trait/method dispatch and returns
   line-numbered definitions in one call.
3. Read the module header (`//!`) and neighboring tests in the target file
   before designing edits.

## 2. Version Control & Parallel Workspaces (`jj`-Only)

Shotori is a colocated Jujutsu (`.jj`) + Git repository. **Always use `jj`
for every version-control operation** (`jj status`, `jj log`, `jj diff`,
`jj commit` / `jj describe`, `jj squash`, `jj rebase`, `jj bookmark set`,
`jj git fetch`, `jj git push`) — **never** run mutating `git` commands
(`git commit`, `git checkout`, `git branch`, `git merge`, `git push`,
`git reset`). Mutating `.git` directly leaves `jj`'s working-copy `@`
pointing at the old parent so the next `jj` command snapshots the working
tree into an orphaned side-branch change.

For parallel agent streams (e.g. `../shotori-ui`, `../shotori-annotation`,
`../shotori-tests`, `../shotori-docs`):

```bash
# Spawn an isolated workspace rooted at main:
jj workspace add ../shotori-<topic> -r main

# Inspect active workspaces and their working-copy commits:
jj workspace list
```

### Multi-Agent Isolation Rules

- **Stay inside your assigned workspace.** Never edit or run `git checkout`
  / `jj edit` inside a sibling workspace where another agent or the
  maintainer has uncommitted changes.
- **Keep file scope tight to avoid merge conflicts.** An agent working on
  UI styles should not opportunistically reformat `crates/annotation/src/`, and a
  docs-only workspace should avoid unnecessary code churn in active `.rs`
  hotspots unless fixing code/doc contract bugs explicitly in scope.
- **Never touch the live Wayland desktop.** Do not invoke `shotori`,
  `shotori settings`, or `crates/vptr` against the maintainer's active
  `WAYLAND_DISPLAY`. Always isolate GPU/pixel checks inside a private
  headless `sway` instance writing to `<your-workspace>/target/headless/`
  with throwaway `HOME` and `XDG_*` directories
  ([`docs/headless-e2e.md`](../headless-e2e.md)).

## 3. Pre-Completion CI Gate

Before declaring any code change ready or opening a commit/PR, run the
checks enforced by `.github/workflows/ci.yml`:

```bash
cargo +1.97.0 check --locked --workspace
cargo check --locked -p wayland --no-default-features
cargo xtask check-design
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy --workspace --all-targets --features perf -- -D warnings
cargo test --workspace
```

## 4. Mandatory Synchronization Matrix

Code changes that alter contracts **must** update their companion files in
the same commit/branch:

| When You Change... | You Must Also Update... |
| --- | --- |
| A visible feature, new control or changed interaction | [DESIGN.md](../../DESIGN.md), the owning component page and [motion evidence](../design/review.md). Update the shared role, token test and reference media together when those change. |
| Rust paths, subsystem boundaries, algorithms or behavior | [RFC source index](../rfc/src/sources.md) and affected current chapters in the same PR. Run `mdbook build docs/rfc` and `cargo xtask check-rfc --rendered`. See [tool setup](../rfc/src/index.md#build-and-read-offline). Check examples against tests. |
| Any user-visible UI text, tooltip, or notification | `locales/ui.yml` (all explicit `Language::ALL` columns; quote YAML boolean-like keys such as `"off"`) |
| `Settings` schema, defaults, or `[keys]` / `[toolbar]` ids (`crates/settings/src/`) | [`docs/settings.example.toml`](../settings.example.toml) |
| `Theme` fields or `ColorKey` / `ThemeFile` (`crates/theme/src/`) | [`docs/theme.example.toml`](../theme.example.toml) |
| Custom OCR TOML handling (`crates/ocr/src/lib.rs`) | [`docs/ocr-custom-model.md`](../ocr-custom-model.md) |
| `SHOTORI_DEBUG_*` env vars (`crates/ui/src/e2e.rs` own environment reads) | [`docs/agents/testing-and-verification.md`](testing-and-verification.md) and [`docs/headless-e2e.md`](../headless-e2e.md) |
| Annotation tool parity or interaction rules | [`docs/annotation-parity.md`](../annotation-parity.md) and [`docs/agents/annotations.md`](annotations.md) |
| Long-capture resolved open questions (`crates/stitch/src/`) | Delete resolved items from [`docs/long-capture.md`](../long-capture.md) and move durable war stories into inline code comments |
| Top-level modules in `crates/shotori/src/` | Application entry points in [`crates/shotori/src/lib.rs`](../../crates/shotori/src/lib.rs) and [`docs/agents/architecture.md`](architecture.md) |
| App icon SVG (`assets/app/`) | Regenerate PNG/ICO set via `cargo xtask generate-icons` |
| User-facing features or CLI behavior | Describe clearly in commit/PR message — **never edit `README.md` or `README.zh-CN.md`** |

## 5. Commit & Documentation Style

- **Commits**: concise English imperative subject (`feat(qr): ...`,
  `fix(scroll): ...`, `docs(agents): ...`), one logical change per commit.
- **Inline comments vs Markdown docs**:
  - Put *local* traps, algorithm thresholds, and protocol quirks in code
    comments right next to the lines they protect — code comments move with
    refactors and are read at edit time.
  - Put *cross-cutting* contracts, module boundaries, workflows, and
    verification tables in `AGENTS.md` / `docs/agents/`.

## 6. PR handoff

Follow [AI-assisted contributions](../../CONTRIBUTING.md#ai-assisted-contributions)
and the [PR template](../../.github/pull_request_template.md). Check for
overlapping work before implementation. Use synthetic or redacted inputs.

At handoff, explain what changed, why and how the approach works in
plain language. List commands run, results and remaining platform checks.
Keep agent results separate from checks the submitter performed. Never
claim human verification on their behalf. Leave the PR as a local draft
until the submitter is familiar with the approach, has checked the result
and has authorized submission.
