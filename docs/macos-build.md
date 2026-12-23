# Apple Silicon release DMG

For tagged releases, download `Shotori-<version>-arm64-release.dmg` and
its corresponding `.dmg.sha256` from the same GitHub Release. In the
download directory, run `shasum -a 256 -c *.dmg.sha256`.
For older releases that used a combined `SHA256SUMS`, compare the
DMG's SHA-256 digest against its line in that file. Linux packages can
appear before the Mac DMG while its runner is queued.

For a standalone test build, select **macOS build** in GitHub Actions, choose the branch and click
**Run workflow**. Each run builds one release DMG. On an Apple Silicon
Mac with the build dependencies installed, run `scripts/macos/package.sh`
to produce the same files in `target/macos/release/`.

The standalone run has read-only repository access. Its artifacts are
public for seven days. It creates no tags or GitHub Releases.

Extract the Actions download and run `shasum -a 256 -c *.sha256` in the
extracted directory.

Open the verified DMG and drag Shotori into Applications.

Launching Shotori starts its menu bar icon. Click it for Screenshot and
Settings. Use `open -a Shotori --args capture` to open the capture overlay
directly. The Launch at login switch lives in Settings → General.

These builds target macOS 14+ and use ad-hoc signatures without Apple
notarization. If macOS blocks the first launch, verify the source and checksum
before following [Apple's instructions](https://support.apple.com/102445).
Grant Screen Recording access when prompted.
No Rust installation is required on the test machine. OCR setup downloads
the runtime and selected models with consent.

The script verifies the signature, architecture, library references and
CLI startup from the mounted DMG. Screen capture permissions, menu
placement and pin interaction still need testing in a graphical session.
