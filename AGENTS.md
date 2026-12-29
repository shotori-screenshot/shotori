# Working on Shotori

Shotori is a Rust workspace for a native screenshot and recording app.
It supports custom capture actions and, on Linux, multi-capture collages.
The entry point is [crates/shotori](crates/shotori/src/lib.rs). See the
[workspace map](docs/agents/architecture.md) for crate boundaries and the
[agent guides](docs/agents/README.md) for subsystem details.

## Build and test

```sh
cargo build --locked          # Build the app
cargo test -p model           # Example focused test run
cargo test --workspace        # Run the workspace suite
```

Start with tests for the affected crate. For bug fixes, add a regression
test alongside the existing tests when possible. See [CONTRIBUTING.md](CONTRIBUTING.md)
for setup, code conventions and [pre-PR checks](CONTRIBUTING.md#before-you-open-a-pr).

For automated capture and input tests, use an [isolated desktop](docs/headless-e2e.md).
Running against a live session can steal focus or capture private content.
Use synthetic or redacted examples in reports.

## Shotori conventions

- Keep session logic in `model` so it can be tested without a compositor.
  Register shortcuts in `actions` and handle native events in `shotori-nsh`.
- For cross-screen drags, track the pointer in desktop coordinates. The
  window that received the press can receive the release outside its bounds.
- Compute crop scale from captured pixel width and logical window width.
  Round each edge independently to avoid one-pixel seams.
- For UI changes, follow [DESIGN.md](DESIGN.md) and the matching component
  guide. Put UI strings in [locales/ui.yml](locales/ui.yml) and use `i18n::t!`.
- When behavior or configuration changes, update the relevant
  [documentation and examples](docs/agents/workflow.md#documentation) and [RFC chapters](docs/rfc/src/sources.md).

For [AI-assisted contributions](CONTRIBUTING.md#ai-assisted-contributions),
explain the approach, report the checks you ran and flag anything still
needing human or platform verification.
