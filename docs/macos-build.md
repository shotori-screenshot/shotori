# Apple Silicon release DMG

In GitHub Actions, select **macOS build**, choose the branch and click
**Run workflow**. Each run builds one release DMG. On an Apple Silicon
Mac with the build dependencies installed, run `scripts/macos/package.sh`
to produce the same files in `target/macos/release/`.

The workflow runs manually with read-only repository access. Its artifacts
are public for seven days. It creates no tags or GitHub Releases.

Extract the Actions download and run `shasum -a 256 -c *.sha256` in the
extracted directory. Open the verified DMG and drag Shotori into Applications.

Launching Shotori starts its menu bar icon. Click it for Screenshot and
Settings. Use `open -a Shotori --args gui` to open the capture overlay
directly. The Launch at login switch lives in Settings → Appearance.

These builds target macOS 14+ and use ad-hoc signatures without Apple
notarization. macOS may prompt for approval and Screen Recording access.
No Rust installation is required on the test machine. OCR setup downloads
the runtime and selected models with consent.

The script verifies the signature, architecture, library references and
CLI startup from the mounted DMG. Screen capture permissions, menu
placement and pin interaction still need testing in a graphical session.
