<p align="center">
  <img src="assets/app/shotori-128.png" alt="" width="88" height="88">
</p>

<h1 align="center">Shotori</h1>

<p align="center">
  框选、标注、复制，一次完成。<br>也可以把选区贴在桌面上，滚动截取长页面，或离线提取文字。
</p>

<p align="center">
  <a href="README.md">English</a> ·
  <a href="https://shotori.mengh04.top/zh-cn/">官网</a> ·
  <a href="https://shotori.mengh04.top/zh-cn/getting-started/quick-start/">使用文档</a> ·
  <a href="docs/settings.example.toml">配置示例</a> ·
  <a href="https://github.com/shotori-screenshot/shotori/issues">反馈问题</a>
</p>

![Shotori 的 NSH 截图界面，选区中有箭头标注，下方是工具栏与调色板](assets/screenshots/shotori-zh-CN.png)

## 安装

上图是基于 <a href="https://github.com/longbridge/nsh">Native Shell (NSH)</a> 的编辑器，可在[发行版页面](https://github.com/shotori-screenshot/shotori/releases)下载预构建包或从源码构建。

**Linux · Wayland** 需要合成器支持 wlr-screencopy 和 layer-shell。暂不支持 X11 和 GNOME Mutter。Arch Linux 可用 `paru -S shotori-git` 安装。

请先安装[构建依赖](CONTRIBUTING.md#getting-set-up)。Linux 需要 GTK 4.14 及以上版本和 gtk4-layer-shell 1.x。

```sh
git clone https://github.com/shotori-screenshot/shotori
cd shotori
cargo install --locked --path crates/shotori
shotori
```

Linux 用户可在仓库根目录执行 `sh scripts/install-desktop.sh`，为当前用户安装启动器和图标。“另存为”对话框由桌面门户提供。

<details>
<summary>Windows 和 macOS（实验性）</summary>

**Windows** — 使用 MSVC 工具链和 Windows SDK 构建。混合 DPI 和任务栏覆盖情况仍需[实机验证](https://github.com/shotori-screenshot/shotori/issues/103)。

**macOS** — 需要 Apple Silicon、macOS 14 或更新版本并授予屏幕录制权限。发行版 DMG 使用临时签名，未经 Apple 公证（见[安装说明](docs/macos-build.md)）。启动后常驻菜单栏，可在「设置 → 通用」中开启开机启动。

</details>

## 第一次截图

运行 `shotori`，拖动鼠标框选区域。按 `A` 画箭头，再按 `Ctrl+C` 复制图片。要调整标注位置，按 `V` 后拖动。macOS 上，下文快捷键中的 Ctrl 对应 Command（⌘）；但贴图、长截图、OCR、扫码和贴图历史为避免与系统菜单（打开/打印/退出/隐藏）冲突改用 Option（⌥）：`⌥P`、`⌥L`、`⌥O`、`⌥Q`、`⌥H`。

| 快捷键 | 操作 |
| --- | --- |
| `Ctrl+C` / `Ctrl+S` | 复制带标注的图片，或保存到文件。 |
| `Ctrl+P` | 将选区贴在桌面上。拖动贴图调整位置，滚动滚轮缩放。 |
| `Ctrl+L` | 手动滚动页面，在预览中查看长截图拼接结果。 |
| `Ctrl+O` / `Ctrl+Q` | 识别文字或扫描二维码。识别使用原图，画上去的标注不会遮挡内容。 |

首次识别文字时，Shotori 会先询问是否下载缺少的组件。安装后可离线识别，图片不会上传。截图和扫码无需安装 OCR。

运行 `shotori settings` 可以拖动调整工具栏、修改快捷键、选择[主题](docs/theme.example.toml)或设置默认保存目录。

## 更多用法

<details>
<summary>命令行示例</summary>

```sh
shotori ocr invoice.png --download --stdout
shotori qr code.png
shotori pin mockup.png
shotori pin --history
shotori full --screen --clipboard
shotori outputs --json
```

运行 `shotori --help` 或 `shotori gui --help` 查看更多参数。

</details>

<details>
<summary>OCR 组件下载与自定义模型</summary>

Shotori 用预置的 SHA-256 摘要校验微软发布的 ONNX Runtime 压缩包和动态库，以及 ModelScope 上的 PP-OCR 模型文件。

使用[自定义模型](docs/ocr-custom-model.md)时，可以在 `shotori settings ocr` 中单独安装引擎。命令行模式需要显式传入 `--download` 才会下载组件。

</details>

### Wayland 快捷键

<details>
<summary><strong>niri</strong>（<code>~/.config/niri/config.kdl</code>）</summary>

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
<summary><strong>Hyprland</strong>（<code>~/.config/hypr/hyprland.conf</code>）</summary>

```ini
exec-once = shotori tray

bind = SUPER SHIFT, S, exec, shotori
bind = , Print, exec, shotori full --screen --clipboard
bind = SUPER, Print, exec, shotori gui --window --tool arrow
```
</details>

<details>
<summary><strong>sway</strong>（<code>~/.config/sway/config</code>）</summary>

```ini
exec shotori tray

bindsym $mod+Shift+s exec shotori
bindsym Print exec shotori full --screen --clipboard
bindsym $mod+Print exec shotori gui --window --tool arrow
```
</details>

<details>
<summary><strong>Umbriel</strong>（<code>~/.config/umbriel/config.toml</code>）</summary>

把这些快捷键合并到现有的 `[keybinds]` 中。新建该表会覆盖默认快捷键。如需托盘，将 `"shotori tray"` 加入 `[general]` 的 `autostart` 列表。

```toml
[keybinds]
"Mod+Shift+S" = { action = "spawn shotori", repeat = false }
"Print" = { action = "spawn shotori full --screen --clipboard", repeat = false }
"Mod+Print" = { action = "spawn shotori gui --window --tool arrow", repeat = false }
```
</details>

---

[发行版](https://github.com/shotori-screenshot/shotori/releases) · [贡献指南](CONTRIBUTING.md) · [架构手册](docs/rfc/src/index.md) · [MIT 许可证](LICENSE)
