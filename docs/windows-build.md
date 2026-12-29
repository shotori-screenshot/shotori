# Windows x64 packages

Use 64-bit Windows, PowerShell 5.1 or newer and the x64 MSVC Rust toolchain.
The [workspace minimum](../Cargo.toml) is Rust 1.97. The
[release workflow](../.github/workflows/release-windows.yml) uses stable Rust.

Install Visual Studio with Desktop development with C++, x64 redistributable
files and the Windows SDK (including `rc.exe` and `fxc.exe`). Use the
default Visual Studio and SDK installation directories. The Windows
Installer service must be available for WiX validation.

Run from the repository root:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/windows/package.ps1
```

The script reads the workspace version through Cargo and uses the locked
release build. Pass `-Tag v0.22.1` to require that exact version. Only
three-part numeric versions within MSI limits are accepted. The first
run downloads the WiX 3.14.1 binaries to `target/wix314.zip`. The script
checks the pinned SHA-256 before extracting them. For offline packaging,
prepopulate that file and the Cargo cache.

Find the following files under `target/windows` (or the configured Cargo
target directory). Each package has a matching `.sha256` file.

- `Shotori-<version>-windows-x64.zip` contains a single folder. Extract
  the whole folder and double-click `ShotoriLauncher.exe` for capture.
  Use `shotori.exe --help` in a terminal. The ZIP uses the usual user
  configuration and cache directories.
- `Shotori-<version>-windows-x64.msi` installs for the current user under
  `%LOCALAPPDATA%\Programs\Shotori`. Start menu shortcuts open capture,
  tray and settings. Close running Shotori processes before upgrading.
  Uninstall through Installed apps. The installer leaves user settings
  and downloaded models alone and does not modify PATH or enable autostart.

The packages include the app-local x64 VC runtime DLLs. OCR components
are still provisioned on demand. Packages are unsigned. Check the hash
with `Get-FileHash .\target\windows\*.msi, .\target\windows\*.zip`.

The Release Windows workflow builds on version tags. Dispatch with an
empty tag for a dry run. The hosted runner tests installation and removal.
Publication uses the shared platform publisher and preserves existing
release assets. Retry publication using the original build artifacts.
Rebuilding produces fresh MSI identifiers and may change both hashes.
