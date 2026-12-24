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

Open the verified DMG and drag Shotori into Applications. The window uses a
minimal white background with a grey arrow pointing from Shotori to
Applications, and `Install Guide.html` sits below the arrow for first-launch
help.

Launching Shotori starts its menu bar icon. Click it for Screenshot and
Settings. Use `open -a Shotori --args capture` to open the capture overlay
directly. The Launch at login switch lives in Settings → General.

These builds target macOS 14+ and use ad-hoc signatures without Apple
notarization. If macOS blocks the first launch, verify the source and checksum
before following [Apple's instructions](https://support.apple.com/102445).
Grant Screen Recording access when prompted.
No Rust installation is required on the test machine. OCR setup downloads
the runtime and selected models with consent.

The release DMG layout comes from `scripts/macos/background.tiff`, a
640×480 white artwork with a grey arrow and HiDPI pages (640×480 @72 dpi and
1280×960 @144 dpi). The artwork is replaceable: swap the TIFF (or set
`DMG_BACKGROUND`) and retune the constants at the top of the release layout
block in `package.sh` if the arrow or spacing changes. The script mounts a
read-write image and first styles it through Finder AppleScript: a 640×400
window (the lower blank strip of the artwork is cropped), 128 px icons,
background picture, Shotori.app at (160, 186), Applications at (480, 186) and
`Install Guide.html` at (320, 260) centred below the arrow. The guide is
built from `scripts/macos/dmg-guide.html` (override with `DMG_GUIDE`) and
gets a custom `scripts/macos/guide.icns` whose document glyph is ~48×58
inside the 128 px icon cell: Finder only offers one icon size per window,
so the transparent padding is what makes the guide appear smaller than the
app and Applications icons. Where Finder automation is unavailable (headless
or unauthorised sessions), it falls back to `scripts/macos/dmg_layout.py`,
which writes the same `.DS_Store` window bounds, icon positions and
background alias directly. If the artwork is missing or both layout steps
fail it falls back to a plain app + Applications image.

The script verifies the signature, architecture, library references and
CLI startup from the mounted DMG. Screen capture permissions, menu
placement and pin interaction still need testing in a graphical session.
