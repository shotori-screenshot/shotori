<p align="center">
  <img src="assets/app/shotori-128.png" alt="" width="88" height="88">
</p>

<h1 align="center">Shotori</h1>

<p align="center">
  用 Rust 和 <a href="https://github.com/longbridge/nsh">Native Shell (NSH)</a> 构建的桌面截图工具。<br>框选后直接标注、贴到桌面、滚动长截图，或在本机提取文字。
</p>

<p align="center">
  <a href="https://shotori.mengh04.top/zh-cn/"><img src="https://img.shields.io/badge/%E5%AE%98%E7%BD%91%E4%B8%8E%E5%AE%9E%E6%9C%BA%E6%BC%94%E7%A4%BA-shotori.mengh04.top-ff6a00?style=flat-square" alt="官方网站"></a>
  <a href="https://github.com/shotori-screenshot/shotori/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/shotori-screenshot/shotori/ci.yml?style=flat-square&label=CI" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/License-MIT-blue.svg?style=flat-square" alt="License: MIT"></a>
</p>

[English](README.md) · [使用文档](https://shotori.mengh04.top/zh-cn/) · [配置示例](docs/settings.example.toml) · [反馈问题](https://github.com/shotori-screenshot/shotori/issues)

![Shotori 的 NSH 截图界面，选区中有箭头标注，下方是工具栏与调色板](assets/screenshots/shotori-zh-CN.png)

## 截图与标注

运行 `shotori`，拖动鼠标框选区域。按 `A` 画箭头，按 `V` 选中并移动标注。再次点击当前颜色即可打开调色板。以下是截图界面的默认快捷键。

| 快捷键 | 操作 |
| --- | --- |
| `Ctrl+C` / `Ctrl+S` | 复制带标注的图片，或保存到文件。 |
| `Ctrl+P` | 将选区贴到桌面。每张贴图使用独立窗口，拖动可移动，滚轮可缩放。从贴图菜单进入二次标注时，会打开临时全屏画布。 |
| `Ctrl+L` | 手动滚动页面，在预览中查看长截图拼接结果。 |
| `Ctrl+O` / `Ctrl+Q` | 识别文字或扫描二维码。识别使用原图，画上去的标注不会遮挡内容。 |

运行 `shotori settings` 可以拖动调整工具栏、修改快捷键、选择[主题](docs/theme.example.toml)或设置默认保存目录。

## 获取 Shotori

**本文介绍的是 `main` 分支。** [v0.20.1 的 Linux 安装包](https://github.com/shotori-screenshot/shotori/releases/tag/v0.20.1) 发布于 NSH 迁移之前。要体验上图中的界面，请使用基于 `main` 构建的版本。

| 平台 | 获取方式 | 运行要求与进度 |
| --- | --- | --- |
| Linux · Wayland | 从源码安装，Arch Linux 也可以运行 `paru -S shotori-git`。[正式发行版](https://github.com/shotori-screenshot/shotori/releases)另有 Debian 安装包和压缩包。 | 合成器需要支持 wlr-screencopy 和 layer-shell。暂不支持 X11 和 GNOME Mutter。 |
| Windows · 实验性 | 使用 MSVC 工具链和 Windows SDK 构建。 | 混合 DPI 和任务栏覆盖情况仍需[实机验证](https://github.com/shotori-screenshot/shotori/issues/103)。 |
| macOS · 实验性 | 从 [Actions 手动构建记录](https://github.com/shotori-screenshot/shotori/actions/workflows/macos-build.yml)下载 [Apple Silicon 测试包](docs/macos-build.md)，产物保留 7 天。 | 需要 macOS 14 或更新版本并授予屏幕录制权限。测试包使用临时签名，未经 Apple 公证。 |

### 从源码安装

请先安装[构建依赖](CONTRIBUTING.md#getting-set-up)。Linux 需要 GTK 4.14 及以上版本和 gtk4-layer-shell 1.x。

```sh
git clone https://github.com/shotori-screenshot/shotori
cd shotori
cargo install --locked --path crates/shotori
shotori
```

Linux 用户可在仓库根目录执行 `sh scripts/install-desktop.sh`，为当前用户安装启动器和图标。“另存为”对话框由桌面门户提供。

## 本地文字识别与二维码

首次使用 OCR 时，Shotori 会先征得同意，再下载缺少的组件。程序会用预置的 SHA-256 摘要校验微软发布的 ONNX Runtime 压缩包和动态库，以及 ModelScope 上的 PP-OCR 模型文件。安装后可以离线识别，图片不会上传。普通截图和扫码无需安装 OCR。

使用[自定义模型](docs/ocr-custom-model.md)时，可以在 `shotori settings ocr` 中单独安装引擎。命令行模式需要显式传入 `--download` 才会下载组件。

```sh
shotori ocr invoice.png --download --stdout
shotori qr code.png
shotori pin mockup.png
shotori pin --history
shotori full --screen --clipboard
shotori outputs --json
```

运行 `shotori --help` 或 `shotori gui --help` 查看更多参数。

## Wayland 快捷键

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

## 参与开发

参阅[贡献指南](CONTRIBUTING.md)和[架构手册](docs/rfc/src/index.md)。运行 `cargo test --workspace` 执行工作区测试。

[MIT 许可证](LICENSE)
