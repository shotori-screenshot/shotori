# Building and verifying Shotori

The virtual workspace defaults to the binary and library in `crates/shotori`.
The application assembles `shotori-nsh` and `tray`. Shared labels and
icons live in `ui`. The host owns pin and scroll windows. The
`model` crate consumes portable data, while `desktop` selects the native
driver. The image engines can run without a window host. For example, run
`cargo test -p ocr` or `cargo test -p region_detect`. Use `cargo test --workspace`
to cover all members.

The [Native Shell host](startup.md#native-shell-capture) builds with
`cargo build --locked -p shotori`. Linux requires GTK 4.14+ and
gtk4-layer-shell 1.x. CI and release builds use a pinned source archive.
The Debian release packages the library privately. The standalone tarball
requires it on the target system. On Windows verify the linked MSVC build
and taskbar coverage in addition to any GNU cross-check.

## Choose a test that can see the failure

| Question | Evidence |
| --- | --- |
| Does a refused frame change a byte? | Pure sheet tests with known buffers |
| Does Escape leave a text editor before cancelling capture? | Native session key tests and isolated input playback |
| Does a fractional-scale overlay cover the right output? | Isolated headless Sway and a physical screenshot |
| Can independent capture processes keep both histories intact? | Run `cargo test -p model history::tests` and compare committed pixels across [writer processes](exits.md#history-transactions) |
| Did faster encoding improve startup? | Separate microbenchmarks and process-level timing |

`cargo build --workspace` includes two developer tools.
`crates/vptr` injects real virtual keyboard and pointer events. Its keep
mode supplies persistent devices for an otherwise empty seat.
`command.rs` validates finite coordinates, wheel range, device extent
and key codes before use. Bad keeper lines are reported and skipped.
`devices.rs` sets the keyboard layout from an anonymous file. A missing
device or a failed round trip terminates the command with an error.
Both probes use `PointerSpace` in `wayland/src/diagnostics.rs` to map
global targets over the logical union, including negative output origins.
The global `vptr` modes obtain that layout through the bounded niri client.
For high-refresh playback use `drag 200 150 1200 660 1000 3` in keep mode.
The final argument requests a 3 ms sleep between samples. Protocol round
trips and scheduling add overhead. For a faster wheel stream,
`scroll 1 6 6` requests six one-line steps at 6 ms. The optional interval
accepts 1–40 ms for both axes. Omitting it retains the 40 ms spacing and
15 ms final delay. Test `keep_scroll_accepts_a_bounded_frame_interval`.

Run `NSH_FPS=1 shotori` in the private Linux session to inspect GTK draw
rate and frame cost in NSH's built-in panel. Repeat the gesture with
`SHOTORI_DEBUG_FPS=1 shotori` for the [Linux frame overlay](startup.md),
which measures intervals between presentations. Both work in release builds.
At 120 Hz, compare each measurement against an 8.33 ms budget.

`crates/scrollprobe` compares full and regional protocol traces with the
library path. A missing copy after buffer negotiation can be distinguished
from a bad pointer transform before investigating sheet math.
The probe follows the [shared SHM negotiation](capture.md#wayland-discovery-and-acquisition)
and reports missing outputs, malformed arguments and the five-second
frame deadline as failures. In a private compositor, try `scrollprobe full HEADLESS-1`
and `scrollprobe region HEADLESS-1 12 26 240 180`. Each should request one copy
and report a ready frame. An unknown output should fail before copying.

Follow `docs/headless-e2e.md` for a private compositor with isolated
HOME and XDG directories. Never target the user's active display.
`crates/ui/src/e2e.rs` can seed selections and actions for reproducible scenes.
These scenes can bypass the static preview, so use a normal GUI launch
when measuring preview timing. The bench module measures components.
Its group dispatcher lists only runnable groups. The XRGB conversion
group requires the backend converter. Selection and diagnostics share the
same registration order. See `unavailable_benchmark_is_excluded_from_the_suggestion`.
A failed fixture, warmup or timed sample stops the suite with a nonzero exit.
Check `failed_samples_abort_before_reporting_a_timing` for the failure path.
The perf feature adds `crates/shotori/src/perf.rs` for startup, capture, export, warm
windows and resident memory. Compare like build profiles and screen sizes.

### Native motion evidence

The local Capsule script under `.agents/skills/shotori-capsule/scripts/`
starts a private seat. It compares a sequence of preview samples with
the settled state, checks footer position and reverses a disclosure.
It exercises the two reduced-motion preferences in separate launches.
The `capsule` unit tests check the shared Rust roles against the
`DESIGN.md` header and sample the NSH animation graph. Neither the
parser nor the unit tests exercise the native compositor.

## From source to packages

`.github/workflows/ci.yml` runs format checks, locked Clippy with and without
the perf feature, locked workspace tests, Capsule checks and the RFC check. Each CI job sets a
timeout (`15` minutes for the RFC build, `30` for portable cross-checks, `45`
for Windows and `60` for Linux), and pull-request runs cancel superseded
commits on the same PR while `main` runs stay queued. All workspace members inherit
Rust 1.97 as their minimum version. Linux CI checks the locked workspace
with Rust 1.97.0 before running the stable checks. Linux CI also compiles
`shotori` with `system-onnxruntime` enabled. This checks the optional
pkg-config probe without requiring an installed runtime or running OCR.
The Linux, macOS and Windows release workflows build
their respective packages from the tagged revision. The reusable
`macos-build.yml` workflow mounts the DMG and checks the app before upload.
All platforms publish independently to the same tag. Linux publishes
`SHA256SUMS` for its tarballs and Debian packages. The macOS DMG and
Windows x64 MSI and ZIP each have a verified standalone `.sha256`.
Publisher jobs serialize same-tag
release creation and uploads without coupling the builds. Only the
GitHub publisher jobs can write contents, mint OIDC tokens or publish
per-platform provenance attestations. Release actions
are pinned to full commit SHAs and checkouts do not persist credentials.

Linux Release runs share one queue because different tags can update
the same AUR repositories. macOS and Windows each use a separate per-tag queue.
Up to 100 runs can wait. Timeouts are 10 minutes for tag resolution,
90 per Linux build, 60 for macOS or Windows, 20 for GitHub publication and 30 for AUR.
Each workflow supports a dry run (leave its Tag input empty). Linux-only
historical tags cannot be backfilled by Release macOS.
Each platform can publish while others fail or wait for a runner.
Retry the failed platform and its dependent jobs on the original run.
For a tag created before the split, use fresh manual dispatches of the
updated workflows from main with that existing tag. Rerunning an older
workflow retains its original job dependencies.
Actions retains intermediate build artifacts for seven days.
This limit does not apply to files published on GitHub Releases.

On Windows, `scripts/windows/package.ps1` checks the tag against Cargo,
embeds the icon and version, and stages the console binary, a windowless
launcher, app-local VC runtime files and licenses. The launcher starts
the sibling CLI with `CREATE_NO_WINDOW` so a console cannot cover the
capture. The script rejects a WiX archive with the wrong digest and
checks the extracted ZIP executable's version. The hosted runner installs
the per-user MSI, checks the CLI and three shortcuts, then uninstalls it
before upload. The stable upgrade code identifies successive versions.

On a rerun, the publisher compares each same-name asset, including
its checksum, byte for byte before uploading any missing files. Legacy
combined manifests remain unchanged, with the platform's entries verified.
A mismatch or failed download stops the affected publisher. Only Linux
publication gates AUR.
Changed archives require a new tag. A fresh DMG can differ even for the
same source revision. Retry failed publication jobs with the original
build artifacts. Both Linux formats use the target commit time as
`SOURCE_DATE_EPOCH` and root ownership.
The tarball sorts directory entries and omits gzip timestamps and filenames.
For standalone Debian builds, set `SOURCE_DATE_EPOCH` explicitly to normalize
staged files and control metadata. Compare SHA256 sums from two packaging
runs with identical inputs. This check does not cover compiler output or
changes to the runner's system libraries and packaging tools.

AUR packaging uses the templates under `packaging/aur`. Inspect `scripts/build-deb.sh`
for Debian layout, which recommends `xdg-desktop-portal` and
`mesa-vulkan-drivers | vulkan-driver` alongside the detected shared-library
dependencies. Run on the target distribution with `dpkg-dev`. A missing
or failed `dpkg-shlibdeps` stops the build. The release layout scans the
private layer-shell library as well as the executable and excludes only
the self-dependency. Without a private copy the native library package
must appear in Depends. `scripts/check-deb.sh` exercises the missing tool
and the private-library path against a linked test executable.

All three AUR recipes and Debian metadata list FFmpeg for GIF export
and GStreamer for portal recording. Check `gst-inspect-1.0` for
`pipewiresrc`, `vapostproc`, the requested VA encoder, its parser and
`mp4mux`. Audio requires `pulsesrc` and `fdkaacenc`. Plugin availability
depends on the distribution build and the hardware driver.

The three AUR recipes and the Debian builder call
`scripts/install-desktop.sh /usr` with an existing package directory in
`DESTDIR`. The helper stages the launcher and icons under `usr/share`.
It rejects missing destinations and the filesystem root. Package managers
refresh desktop and icon caches after installation. Without arguments or
a staging directory, the helper installs under `~/.local/share` and warns
if a cache refresh fails.
Before any AUR push, the publisher downloads both release tarballs and
checks their SHA256 sums against the corresponding local artifacts.
A failed download or mismatch stops all three updates, including on
AUR-only reruns. Dry runs skip these binary downloads.
The publisher trusts only the pinned Ed25519 host key for AUR SSH.
If it changes, publication stops. Verify the replacement fingerprint
against an official Arch Linux announcement before updating the key in
`packaging/aur/publish.sh`.
The publisher updates `shotori` and `shotori-bin` for new releases. For
`shotori-git`, it compares the template with the AUR recipe using the
published `pkgver` and `pkgrel`. A new tag alone skips the push because
`pkgver()` derives the version at build time. A changed recipe uses the
new version or increments `pkgrel` for a same-version update.
Regenerate icon variants with `cargo xtask generate-icons` when the master
asset changes.

## Repository tools

`cargo xtask` runs the locked maintenance crate from the repository root.
It is independent of the application. `generate-icons` renders the SVG with
`rsvg-convert` and packs native PNG frames into the ICO. On macOS,
`dmg-layout` stores a Carbon alias and binary property lists in a single
Finder leaf. Oversized records fail before writing and packaging can fall
back to a plain image.

The Linux documentation job also runs `cargo xtask check-design`. It
parses the Rust syntax in `shotori-nsh` for motion decisions that belong
in Capsule. On the recording and scrolling surfaces it also flags
`.tooltip()` calls because native popups can leak into a live crop.
It checks local links and images in the design guide and
repository skill. A missing file or a local animation duration reports the
source and fails the job. Run `cargo test -p xtask design::` for parser
fixtures. The checks cannot tell whether a surface stayed mounted during
a transition. Use a private compositor to observe the intermediate frames.

Linux canvas and pin runs start private headless Sway directly with an
empty inherited environment and isolated runtime paths. The runner checks
the output mode before injecting input. Canvas comparisons reject incomplete
gestures and changed workloads. Pin reports correlate presented layers with
client counters, check image pixels and require a complete comparison matrix.
The runner waits for the foreground pin to reach its final presented bounds
before checking pixels. Timing out here fails the run without extending the
measurement window.
Run `cargo test -p xtask` for offline fixtures.

## Maintaining the book

Run `mdbook build docs/rfc` and `cargo xtask check-rfc --rendered`
from the root. The check compares each chapter’s diagram and equation counts
with its rendered HTML. A moved or new Rust file needs a row in the [source index](sources.md).
Assign one primary chapter and explain the actual change there. When an
algorithm changes, recompute examples and run the named tests. Reviewers
should ask which example would have been wrong before the documentation
edit. For a rename with unchanged behavior, updating the path may suffice.

### Keep regression examples runnable

A test filter that matches nothing still exits successfully. The Rust CI
job checks simple inline cargo test commands against the test harness
inventory. For example, `cargo test --workspace background_crop_keeps_the_requested_geometry_across_later_edits`
should lead to a real regression case. After renaming a test, run the
following from the repository root.

```sh
cargo test --workspace -- --list > target/rfc-tests.txt
cargo xtask check-rfc --test-list target/rfc-tests.txt
```

The check follows substring matching for plain filters, including module
paths. It recognizes workspace and single-package filters. Package selection,
ignored-test execution and the meaning of a test still need review. Keep the example specific enough that a different
test cannot accidentally stand in for the intended one.

### Diagrams and equations

Use the [pinned tools](index.md#build-and-read-offline). Write diagrams
in a top-level fenced block tagged `d2`. Start with a single line
beginning with `# ` that describes the takeaway for a screen reader.
Keep labels short enough for narrow displays. Keep all shapes in the
block. Local file imports are disabled. Use a top-level `math` fence for
display TeX, without dollar signs. Define symbols and units in prose
and work a small example alongside each formula.

`docs/rfc/figures.mjs` renders D2 to embedded SVG images and KaTeX to
native MathML. This keeps diagrams isolated from each other's SVG IDs
on the combined print page. Invalid syntax fails the build with the
chapter and line number. Inspect the HTML at phone and desktop widths
and compare diagram order with the example. A valid graph layout can
still put the left monitor on the right.
