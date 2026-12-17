# Building and verifying Shotori

The root package builds a binary and library. `src/lib.rs` maps the
dependency direction from UI to model to platform. Capture and display
provide the platform data the model consumes. Live scroll coordination
is an explicit exception because it drives the pure sheet. Shared action
types and image conversion keep these layers from importing the overlay.

## Choose a test that can see the failure

| Question | Evidence |
| --- | --- |
| Does a refused frame change a byte? | Pure sheet tests with known buffers |
| Does Escape leave a text editor before cancelling capture? | GPUI widget tests with actual focus and actions |
| Does a fractional-scale overlay cover the right output? | Isolated headless Sway and a physical screenshot |
| Did faster encoding improve startup? | Separate microbenchmarks and process-level timing |

`cargo build --workspace` includes two developer tools.
`tools/vptr` injects real virtual keyboard and pointer events. Its keep
mode supplies persistent devices for an otherwise empty seat.
`tools/scrollprobe` compares full and regional protocol traces with the
library path. A missing copy after buffer negotiation can be distinguished
from a bad pointer transform before investigating sheet math.

Follow `docs/headless-e2e.md` for a private compositor with isolated
HOME and XDG directories. Never target the user's active display.
`src/ui/e2e.rs` can seed selections and actions for reproducible scenes.
These scenes can bypass the static preview, so use a normal GUI launch
when measuring preview timing. The bench module measures components.
The perf feature adds `src/perf.rs` for startup, capture, export, warm
windows and resident memory. Compare like build profiles and screen sizes.

## From source to packages

`.github/workflows/ci.yml` runs format checks, Clippy with and without
the perf feature, tests and the RFC check. The release workflow resolves
the source revision, builds Linux artifacts by architecture, packages
tarballs and Debian archives, and publishes checksums. AUR packaging
uses the templates under `packaging/aur`. Inspect `scripts/build-deb.sh`
for Debian layout and `scripts/install-desktop.sh` for local integration.
Regenerate icon variants with `scripts/generate-icons.py` when the master
asset changes.

## Maintaining the book

Run `python3 scripts/check-rfc.py` and `mdbook build docs/rfc` from the
root. A moved or new Rust file needs a row in the [source index](sources.md).
Assign one primary chapter and explain the actual change there. When an
algorithm changes, recompute examples and run the named tests. Reviewers
should ask which example would have been wrong before the documentation
edit. For a rename with unchanged behavior, updating the path may suffice.
