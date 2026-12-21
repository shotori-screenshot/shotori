# Apple Silicon test packages

Run **macOS build** from the Actions tab. Choose the branch and select
`debug`, `release`, or `both`. The workflow only runs on manual dispatch.
It has read-only repository access. The artifacts expire after seven days
and are visible to readers of this public repository. No tags or GitHub
Releases are created.

Extract the Actions download first. In that directory, run
`shasum -a 256 -c *.sha256` to check the nested package.

- Debug ZIP — extract using Archive Utility to preserve permissions. Keep
  Shotori.app, its matching dSYM and the command file together. Double-click
  `运行调试.command` to capture a backtrace on panic and terminal output
  under `~/Library/Logs/Shotori`. Review logs for paths and recognized text
  before sharing. Pass `settings` or `--version` to the command from Terminal
  to test other entry points.
- Release DMG — open the disk image and drag Shotori into Applications.
  Launching Shotori starts its menu bar icon (click it for Screenshot and
  Settings). Use `open -a Shotori --args gui` to open the capture overlay
  directly. The Launch at login switch lives in Settings → Appearance.

These builds target macOS 14+ and use ad-hoc signatures without Apple
notarization. macOS may prompt for approval and Screen Recording access.
No Rust installation is required on the test machine. OCR setup downloads
the runtime and selected models with consent.

The script verifies the signature, architecture, library references and
CLI startup from the extracted or mounted package. It also checks symbol
UUIDs on debug builds. Screen capture permissions, menu placement and pin
interaction still need testing in a graphical session.
