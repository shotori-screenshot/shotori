<p align="center">
  <img src="assets/app/shotori-128.png" alt="" width="88" height="88">
</p>

<h1 align="center">Shotori</h1>

<p align="center">
  A desktop screenshot tool built with Rust and <a href="https://github.com/longbridge/nsh">Native Shell (NSH)</a>.<br>Annotate a selection, pin it above your work, capture a scrolling page, or read text locally.
</p>

<p align="center">
  <a href="https://shotori.mengh04.top"><img src="https://img.shields.io/badge/Website_%26_Live_Demos-shotori.mengh04.top-ff6a00?style=flat-square" alt="Website"></a>
  <a href="https://github.com/shotori-screenshot/shotori/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/shotori-screenshot/shotori/ci.yml?style=flat-square&label=CI" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg?style=flat-square" alt="License: MIT"></a>
</p>

[简体中文](README.zh-CN.md) · [Documentation](https://shotori.mengh04.top/) · [Example settings](docs/settings.example.toml) · [Report a bug](https://github.com/shotori-screenshot/shotori/issues)

![Shotori NSH capture overlay with an arrow annotation, selection toolbar and color controls](assets/screenshots/shotori-en.png)

## Capture and edit

Run `shotori` and drag to select a region. Press `A` to draw an arrow or `V` to select and move a mark. Click the active color again for the full palette. The default shortcuts below apply while the capture overlay is open.

| Shortcut | Action |
| --- | --- |
| `Ctrl+C` / `Ctrl+S` | Copy the annotated image or save it to a file. |
| `Ctrl+P` | Pin the selection in its own window. Drag to move it, scroll to zoom, or open the pin menu to annotate on a temporary full-screen canvas. |
| `Ctrl+L` | Scroll the page yourself and watch the stitched preview grow. |
| `Ctrl+O` / `Ctrl+Q` | Extract text or decode a QR code from the original pixels under the annotations. |

Open `shotori settings` to rearrange the toolbar, change shortcuts, select a [theme](docs/theme.example.toml) or set a default save directory.

## Get Shotori

**This README describes `main`.** The [v0.20.1 Linux packages](https://github.com/shotori-screenshot/shotori/releases/tag/v0.20.1) predate the NSH migration. Use a build from `main` to try the interface shown above.

| Platform | Current build | Desktop requirements |
| --- | --- | --- |
| Linux · Wayland | Build from source or use `paru -S shotori-git` on Arch Linux. [Tagged releases](https://github.com/shotori-screenshot/shotori/releases) also provide Debian packages and tarballs. | The compositor must support wlr-screencopy and layer-shell. X11 and GNOME Mutter are unsupported. |
| Windows · experimental | Build with the MSVC toolchain and Windows SDK. | [Hardware testing](https://github.com/shotori-screenshot/shotori/issues/103) includes mixed DPI and taskbar coverage. |
| macOS · experimental | [Apple Silicon test packages](docs/macos-build.md) are available from [manual Actions runs](https://github.com/shotori-screenshot/shotori/actions/workflows/macos-build.yml) for seven days. | macOS 14 or newer and Screen Recording permission. Test builds are ad-hoc signed and not notarized. |

### Build from source

Install [native dependencies](CONTRIBUTING.md#getting-set-up) first. Linux builds need GTK 4.14+ and gtk4-layer-shell 1.x.

```sh
git clone https://github.com/shotori-screenshot/shotori
cd shotori
cargo install --locked --path crates/shotori
shotori
```

On Linux, run `sh scripts/install-desktop.sh` from the checkout to install the launcher and icon for your user. A desktop portal provides the Save As dialog.

## Local OCR and QR codes

On first use, Shotori asks before downloading missing components. It checks the ONNX Runtime archive and library from Microsoft and the selected PP-OCR model files from ModelScope against pinned SHA-256 digests. Once installed, recognition works offline. Images stay on your device. QR scanning and normal screenshots work without OCR.

Use `shotori settings ocr` to install just the engine for a [custom model](docs/ocr-custom-model.md). For the CLI, pass `--download` to allow installation.

```sh
shotori ocr invoice.png --download --stdout
shotori qr code.png
shotori pin mockup.png
shotori pin --history
shotori full --screen --clipboard
shotori outputs --json
```

Run `shotori --help` or `shotori gui --help` for more options.

## Wayland shortcuts

<details>
<summary><strong>niri</strong> (<code>~/.config/niri/config.kdl</code>)</summary>

```kdl
spawn-at-startup "shotori" "tray"

binds {
    Mod+Shift+S { spawn "shotori"; }
    Print       { spawn "shotori" "full" "--screen" "--clipboard"; }
    Mod+Print   { spawn "shotori" "gui" "--window" "--tool" "arrow"; }
}
```
</details>

<details>
<summary><strong>Hyprland</strong> (<code>~/.config/hypr/hyprland.conf</code>)</summary>

```ini
exec-once = shotori tray

bind = SUPER SHIFT, S, exec, shotori
bind = , Print, exec, shotori full --screen --clipboard
bind = SUPER, Print, exec, shotori gui --window --tool arrow
```
</details>

<details>
<summary><strong>sway</strong> (<code>~/.config/sway/config</code>)</summary>

```ini
exec shotori tray

bindsym $mod+Shift+s exec shotori
bindsym Print exec shotori full --screen --clipboard
bindsym $mod+Print exec shotori gui --window --tool arrow
```
</details>

## Development

See the [contributing guide](CONTRIBUTING.md) and the [architecture book](docs/rfc/src/index.md). Run `cargo test --workspace` for the local test suite.

[MIT License](LICENSE)
