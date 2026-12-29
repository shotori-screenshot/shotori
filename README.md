<p align="center">
  <img src="assets/app/shotori-128.png" alt="" width="88" height="88">
</p>

<h1 align="center">Shotori</h1>

<p align="center">
  Capture a region, mark it up and copy it without leaving the screenshot editor.<br>Pin a reference, stitch a scrolling page or extract text offline.
</p>

<p align="center">
  <a href="README.zh-CN.md">简体中文</a> ·
  <a href="https://shotori.mengh04.top/">Website</a> ·
  <a href="https://shotori.mengh04.top/getting-started/quick-start/">Documentation</a> ·
  <a href="docs/settings.example.toml">Example settings</a> ·
  <a href="https://github.com/shotori-screenshot/shotori/issues">Report a bug</a>
</p>

![Shotori NSH capture overlay with an arrow annotation, selection toolbar and color controls](assets/screenshots/shotori-en.png)

## Install

The editor shown above uses <a href="https://github.com/longbridge/nsh">Native Shell (NSH)</a>. Download prebuilt packages from [Releases](https://github.com/shotori-screenshot/shotori/releases) or build from source.

**Linux · Wayland** requires wlr-screencopy and layer-shell. X11 and GNOME Mutter are unsupported. On Arch Linux, install with `paru -S shotori-git`.

Install [native dependencies](CONTRIBUTING.md#getting-set-up) first. Linux builds need GTK 4.14+ and gtk4-layer-shell 1.x.

```sh
git clone https://github.com/shotori-screenshot/shotori
cd shotori
cargo install --locked --path crates/shotori
shotori
```

On Linux, run `sh scripts/install-desktop.sh` from the checkout to install the launcher and icon for your user. A desktop portal provides the Save As dialog.

<details>
<summary>Windows and macOS (experimental)</summary>

**Windows** — Build with the MSVC toolchain and Windows SDK. Mixed DPI and taskbar coverage still need [hardware testing](https://github.com/shotori-screenshot/shotori/issues/103).

**macOS** — Requires Apple Silicon, macOS 14 or newer and Screen Recording permission. Release DMGs are ad-hoc signed and not notarized ([details](docs/macos-build.md)). Launching Shotori keeps it in the menu bar; Launch at login is in Settings → General.

</details>

## Your first capture

Run `shotori` and drag to select a region. Press `A` to draw an arrow, then `Ctrl+C` to copy the image. Use `V` to move an annotation. On macOS, use Command (`⌘`) in place of `Ctrl` in every shortcut, except the exit/history keys that belong to macOS menus and use Option (`⌥`) instead: `⌥P` pin, `⌥L` scroll, `⌥O` OCR, `⌥Q` QR, and `⌥H` pin history.

| Shortcut | Action |
| --- | --- |
| `Ctrl+C` / `Ctrl+S` | Copy the annotated image or save it to a file. |
| `Ctrl+P` | Pin the selection above other windows. Drag to move it or scroll to zoom. |
| `Ctrl+L` | Scroll the page yourself and watch the stitched preview grow. |
| `Ctrl+O` / `Ctrl+Q` | Extract text or decode a QR code from the original pixels under the annotations. |

On first use, Shotori asks before downloading missing OCR components. Recognition then works offline and images stay on your device. Screenshots and QR scanning work without OCR.

Open `shotori settings` to rearrange the toolbar, change shortcuts, select a [theme](docs/theme.example.toml) or set a default save directory.

## More ways to use Shotori

<details>
<summary>Command-line examples</summary>

```sh
shotori ocr invoice.png --download --stdout
shotori qr code.png
shotori pin mockup.png
shotori pin --history
shotori full --screen --clipboard
shotori outputs --json
```

Run `shotori --help` or `shotori gui --help` for more options.

</details>

<details>
<summary>OCR downloads and custom models</summary>

Shotori checks the ONNX Runtime archive and library from Microsoft and the selected PP-OCR model files from ModelScope against pinned SHA-256 digests.

Use `shotori settings ocr` to install just the engine for a [custom model](docs/ocr-custom-model.md). For the CLI, pass `--download` to allow installation.

</details>

### Wayland shortcuts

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

<details>
<summary><strong>Umbriel</strong> (<code>~/.config/umbriel/config.toml</code>)</summary>

Merge these bindings into your existing `[keybinds]` table. Defining the table replaces the default bindings. For the tray, append `"shotori tray"` to `autostart` under `[general]`.

```toml
[keybinds]
"Mod+Shift+S" = { action = "spawn shotori", repeat = false }
"Print" = { action = "spawn shotori full --screen --clipboard", repeat = false }
"Mod+Print" = { action = "spawn shotori gui --window --tool arrow", repeat = false }
```
</details>

---

[Releases](https://github.com/shotori-screenshot/shotori/releases) · [Contributing](CONTRIBUTING.md) · [Architecture](docs/rfc/src/index.md) · [MIT](LICENSE)
