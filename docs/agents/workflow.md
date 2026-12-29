# Working on a change

## Verification

Start with the [tests for the affected subsystem](testing-and-verification.md).
See [CONTRIBUTING.md](../../CONTRIBUTING.md#before-you-open-a-pr) for the full
pre-PR checks.

## Documentation

Use the rows that match the change.

| Change | Related files and checks |
| --- | --- |
| A visible feature, new control or changed interaction | [DESIGN.md](../../DESIGN.md), the owning component page and [motion evidence](../design/review.md). Update the shared role, token test and reference media together when those change. |
| Rust paths, subsystem boundaries, algorithms or behavior | [RFC source index](../rfc/src/sources.md) and affected current chapters in the same PR. Run `mdbook build docs/rfc` and `cargo xtask check-rfc --rendered`. See [tool setup](../rfc/src/index.md#build-and-read-offline). Check examples against tests. |
| Any user-visible UI text, tooltip, or notification | `locales/ui.yml` (all explicit `Language::ALL` columns; quote YAML boolean-like keys such as `"off"`) |
| `Settings` schema, defaults, or `[keys]` / `[toolbar]` ids (`crates/settings/src/`) | [`docs/settings.example.toml`](../settings.example.toml) |
| `Theme` fields or `ColorKey` / `ThemeFile` (`crates/theme/src/`) | [`docs/theme.example.toml`](../theme.example.toml) |
| Custom OCR TOML handling (`crates/ocr/src/lib.rs`) | [`docs/ocr-custom-model.md`](../ocr-custom-model.md) |
| `SHOTORI_DEBUG_*` env vars (`crates/ui/src/e2e.rs` own environment reads) | [`docs/agents/testing-and-verification.md`](testing-and-verification.md) and [`docs/headless-e2e.md`](../headless-e2e.md) |
| Annotation tool parity or interaction rules | [`docs/annotation-parity.md`](../annotation-parity.md) and [`docs/agents/annotations.md`](annotations.md) |
| Long-capture stitching (`crates/stitch/src/`) | Update [`docs/long-capture.md`](../long-capture.md) and explain algorithm choices near the code |
| Top-level modules in `crates/shotori/src/` | Application entry points in [`crates/shotori/src/lib.rs`](../../crates/shotori/src/lib.rs) and [`docs/agents/architecture.md`](architecture.md) |
| App icon SVG (`assets/app/`) | Regenerate PNG/ICO set via `cargo xtask generate-icons` |

## PR handoff

Follow [AI-assisted contributions](../../CONTRIBUTING.md#ai-assisted-contributions)
and the [PR template](../../.github/pull_request_template.md). Check for
overlapping work before implementation. Use synthetic or redacted inputs.

At handoff, explain what changed, why and how the approach works in
plain language. List commands run, results and remaining platform checks.
Keep agent results separate from checks the submitter performed. Never
claim human verification on their behalf. Leave the PR as a local draft
until the submitter is familiar with the approach, has checked the result
and has authorized submission.
