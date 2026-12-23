# Apple Silicon release DMG

For tagged releases, download `Shotori-<version>-arm64-release.dmg` and
`SHA256SUMS` from the same GitHub Release. Compare the output of
`shasum -a 256 Shotori-<version>-arm64-release.dmg` with the matching line
in `SHA256SUMS`, substituting the version number in the filename.

For a standalone test build, select **macOS build** in GitHub Actions, choose the branch and click
**Run workflow**. Each run builds one release DMG. On an Apple Silicon
Mac with the build dependencies installed, run `scripts/macos/package.sh`
to produce the same files in `target/macos/release/`.

The standalone run has read-only repository access. Its artifacts are
public for seven days. It creates no tags or GitHub Releases.

Extract the Actions download and run `shasum -a 256 -c *.sha256` in the
extracted directory.

Open the verified DMG, drag Shotori into Applications and optionally open
`Install Guide.html` for first-launch troubleshooting in Simplified Chinese
or English. The window uses the branded background artwork and places
Shotori, Applications and the guide on their label plates.

Launching Shotori starts its menu bar icon. Click it for Screenshot and
Settings. Use `open -a Shotori --args capture` to open the capture overlay
directly. The Launch at login switch lives in Settings → Appearance.

These builds target macOS 14+ and use ad-hoc signatures without Apple
notarization. If macOS blocks the first launch, verify the source and checksum
before following [Apple's instructions](https://support.apple.com/102445).
Grant Screen Recording access when prompted.
No Rust installation is required on the test machine. OCR setup downloads
the runtime and selected models with consent.

The release DMG layout comes from `scripts/macos/background.tiff` and
`scripts/macos/dmg-guide.html` (rendered with `{{APP_NAME}}` / `{{VOLUME}}`
applied to the staged `Install Guide.html`). The script mounts a read-write
image and first styles it through Finder AppleScript:
window bounds from the artwork, 72 px icons, background picture and the three
item positions. Where Finder automation is unavailable (headless or
unauthorised sessions), it falls back to `scripts/macos/dmg_layout.py`,
which writes the same `.DS_Store` window bounds, icon positions and
background alias directly. If the artwork is missing or both layout steps
fail it falls back to a plain app + Applications image. Position constants
in the script and the label plates baked into the artwork share the same
coordinates (app x=130, Applications x=525, guide x=636, icon centre
y=362). The TIFF is a multi-page HiDPI image carrying both the 736×545
@72 dpi and 1472×1090 @144 dpi representations, so Finder renders it
sharply on Retina displays.

The script verifies the signature, architecture, library references and
CLI startup from the mounted DMG. Screen capture permissions, menu
placement and pin interaction still need testing in a graphical session.
