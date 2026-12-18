# UI Surfaces, Wayland Layer-Shell, Theme & i18n

Read before modifying anything under `crates/ui/src/`, `crates/model/src/placement.rs`,
or `locales/ui.yml`.

The default `shotori` executable via `shotori-nsh` embeds Rust NSH views in native hosts.
See [Native Shell capture](../rfc/src/startup.md#native-shell-capture).
Linux workspace builds require GTK 4.14+ and gtk4-layer-shell 1.x development
files. Keep the native input adapters in `crates/shotori-nsh/src/{linux,windows}.rs`
and the shared view in `canvas.rs`. The GPUI rules below apply to the retained GPUI packages.

## 1. Window Surface Taxonomy

Not every Shotori window is the same kind of Wayland surface. Applying
toplevel patterns to layer-shell windows (or vice versa) breaks layout
and focus:

| Surface | Module | Wayland Role | `Root` Wrapper? | `display_id` Pinning? | Notes |
| --- | --- | --- | --- | --- | --- |
| Capture `Overlay` | `crates/editor/src/overlay.rs` | `wlr-layer-shell` (`Layer::Overlay`, exclusive keyboard) | **NEVER** (bare `cx.open_window`) | **REQUIRED** (one window per output) | Unmap before launching any `xdg-desktop-portal` file dialog |
| Floating `Pin` | `crates/pin/src/lib.rs` | `wlr-layer-shell` (`Layer::Top`, on-demand keyboard) | **NEVER** | **REQUIRED** (shared scene across outputs in `desktop::display`) | Neon focus halo renders **only** on the focused pin while its surface holds focus; ghost pins exclude their body from `set_input_region` |
| `PinHistoryWindow` | `crates/pin/src/pin_history.rs` | Regular XDG toplevel (`940×640` default, client `TitleBar`) | **YES** (`gpui_kit::component::Root`) | Compositor-placed | Launched via `shotori pin --history` / detached child so `Root` never touches layer-shell pin surfaces |
| Long-capture `ScrollBar` | `crates/scroll_capture/src/scroll_bar.rs` | `wlr-layer-shell` (region frame + preview deck) | **NEVER** | **REQUIRED** | If no side strip fits on the capture output, docks preview on `other_output_than(display)` so `wlr-screencopy` never captures its own HUD |
| `SettingsWindow` | `crates/settings_ui/src/lib.rs` | Regular XDG toplevel (`1120×780` default, floating-island sidebar + client drag headers) | **YES** (`gpui_kit::component::Root`) | Compositor-placed | `Root` provides `WindowState` for managed tooltips on the collapsed sidebar; harmless on a regular toplevel |

Use `desktop::surface::SurfaceRole::plan` and `SurfacePlan::open` for all five
roles. A role resolves to a `platform::surface::SurfaceSpec` before native
dispatch. Set level, placement, keyboard, initial pointer behavior and stable
name together in `desktop`. A new role using existing primitives needs no
driver change. The optional early producer receives the same overlay spec.
The plan installs initial pass-through before GPUI draws the first frame.
Compute dynamic input regions in the
view that owns the hit geometry and pass window-local logical rectangles
to `surface::restrict_input`. An empty list must pass all input through. The raw Wayland startup preview keeps its own
connection to finish early pointer grabs. See the [role table](../rfc/src/startup.md).

### Startup & Teardown Rules

- **Open windows asynchronously after startup**: `cx.displays()` is empty
  during synchronous `App::run` setup. Always spawn an async task so one
  event-loop tick populates `cx.displays()` before matching `Capture`s to
  `DisplayId`s (`crates/desktop/src/display.rs`).
- **Flush Wayland requests before exit**: `cx.quit()` exits the loop
  without guaranteeing pending surface destroys or buffer releases have
  flushed to the Wayland socket. When surfaces must cleanly unmap or hand
  off (portal save flow, tray), set `QuitMode::Explicit`, remove windows,
  and quit after `DesktopCapabilities::close_delay` (~150 ms on Wayland).
  Pin boards consult `hide_pins_for_dialog` while a picker is open.

## 2. Single-Source Chrome Placement (`crates/model/src/placement.rs`)

Overlay chrome uses a strict **two-zone non-intersecting contract**:

- **Top zone — Dimension label (`label_anchor`)**: sits above the
  selection, or inside its top-left corner (`INSET = 12.`) when the
  selection hugs the top edge. Never flips below the selection.
- **Bottom zone — Toolbar (`toolbar_anchor`)**: sits below the selection,
  or inside its bottom-left corner when the selection reaches the screen
  bottom (`EDGE_B = 12.` margin).
  - Single-row width (no drawing tool active): `TB_W_ROW1` (`660.`),
    hugging row-one content so `flex_1` never opens a dead gap.
  - Two-row options width (tool active): `TB_W` (`672.`). Whenever row-one
    default buttons or row-two option controls grow, update the constants
    in `crates/model/src/placement.rs` and keep the probe tests green
    (`toolbar_hugs_its_content` and the 35-geometry placement sweep).
  - Narrow selections/screens: toolbar rows stay strictly single-row with no
    scrollbar; trailing controls that exceed the display's available width
    spill into a `...` overflow popover (`crates/ui/src/toolbar/row.rs`), and both rows
    stay clamped within display bounds.
- **Hit-testing & cursor alignment**: drag grips (`GRIP_W`, `BAR_PAD`),
  resize handles, and toolbar hover regions MUST read the exact bounds
  functions on `ScreenshotSession` / `placement.rs`. Never infer hit
  boxes from GPUI layout callbacks or ad-hoc padding constants.

## 3. Theme vs Settings & Component Sync

Shotori separates **chrome appearance** from **brush configuration**:

1. **Overlay & Chrome Palette (`crates/theme/src/`, `theme.toml`)**:
   - Frosted capsule chrome (floating bars, concentric rounded controls,
     rounded-rect SDF-masked loupe, elevated jewel handles) derives all colors
     from `Theme` (`Copy` struct of `0xRRGGBBAA` `u32` colors +
     `dim_opacity: f32`), installed once at startup via `theme::set` and
     read via `theme::c()`.
   - `theme.toml` picks a `base` (`shotori-dark`, `shotori-light`,
     `capsule-dark`, `capsule-light`, or a built-in community palette in
     `theme::load::BUILT_INS`) plus optional per-field overrides. Overriding
     `accent` automatically retints `pin_border` and `toolbar_selected`
     unless those keys are also explicitly overridden.
   - **System-following pair (opt-in, issue #66):** `follow_system = true`
     with `light` / `dark` palette names tracks the desktop appearance.
     `theme::install(&file, appearance)` resolves both halves once; every
     window calls `theme::follow_system(window.appearance())` when it opens
     and in its `observe_window_appearance` observer, which swaps the
     `ACTIVE` half (a fixed palette has no pair and ignores flips — the
     property that made the always-on pair retire as the default: pins
     outlive a flip). The Appearance editor edits the pair through
     `theme::reinstall` (re-resolves with `theme::current_appearance()`);
     `save` writes `follow_system = true` only while following is on, while
     preserving `base` and any explicitly chosen `light` / `dark` halves so
     toggling off and back on across restarts restores both modes.
   - Any change to `ColorKey` or `ThemeFile` in `crates/theme/src/load.rs`
     **must** update [`docs/theme.example.toml`](../theme.example.toml).
2. **`gpui-component` Shell Sync (`ui::settings::sync_theme_for(appearance, cx)`)**:
   - `SettingsWindow`, `Overlay`, `PinSurface`, and `PinHistoryWindow` call
     `sync_theme_for(e2e::window_appearance(window), cx)` when they open and
     on appearance flips — it resolves the follow pair's half and aligns
     component popovers, selects, inputs, and tooltips with the active
     Shotori palette instead of `gpui-component`'s stock theme. Always
     read the appearance through `e2e::window_appearance` so the
     `SHOTORI_DEBUG_APPEARANCE` backdoor works for headless reviews.
3. **Annotation Swatch Board (`crates/annotation/src/defaults.rs`, re-exported by `crates/settings/src/lib.rs`)**:
   - The 7 brush colors (`PALETTE = 7`, `DEFAULT_ANNOTATION_COLORS`,
     `[toolbar] colors` in `settings.toml`) are user tool configuration,
     **not** theme fields. Palette slots are opaque (`0xRRGGBBFF`) so
     exported strokes stay solid; only text outlines/backgrounds expose
     alpha (`HSLA` picker tab).

Overlay pointer listeners live in `crates/editor/src/overlay/render/pointer.rs`. Pin image
bodies and gestures live in `crates/pin/src/render/images.rs`. The custom action
manager delegates row controls, editing and SVG imports to
`crates/settings_ui/src/custom_actions/{row,editor,icons}.rs`. The SVG picker is tied
to the originating window and draft input identity.

## 4. Internationalization (`crates/i18n/src/lib.rs` & `locales/ui.yml`)

- Settings labels live in `crates/ui/src/labels.rs`. Search checks all shipped locales in `settings.search_terms` without changing the process locale.
- **Zero inline UI copy**: every user-visible label, tooltip, placeholder,
  notification body, and status string belongs in `locales/ui.yml` with
  both `en` and `zh-CN` entries, resolved through `i18n::t!("key")`.
- **Translation wiring**: `crates/i18n/src/lib.rs` embeds the shared locale
  table once. Keep its `include_str!` so Cargo rebuilds after a YAML edit.
  Consumers depend on `i18n` and `rust-i18n` and import
  `use i18n::_rust_i18n_try_translate;` at the crate root. The translation
  macro looks up this function in its caller. The key audit scans all crates.
- **YAML 1.1 boolean-key trap**: quote keys like `"on"`, `"off"`,
  `"yes"`, `"no"` in `locales/ui.yml` — unquoted YAML 1.1 parses `off:` as
  boolean `false`, silently breaking `t!("...off")` lookups (returning the
  raw key string in UI).
- **Dynamic locale switching**: `t!` reads the global locale on each
  render, so `SettingsWindow` switches languages live by calling
  `i18n::set(lang)` + triggering re-render. Note that language self-names
  (`"English"`, `"简体中文"`) stay untranslated by design so users can
  always find their language back; only `"Auto"` (`settings.general.language.system`)
  is localized.

### Static startup preview on Linux

For a plain single-output capture, `crates/editor/src/fast_select.rs` starts a Wayland
worker in `crates/wayland/src/preview.rs` immediately after screencopy. The worker shares the frozen capture
with the editor and commits one opaque SHM frame with the theme's dim
color already blended in byte space. It verifies the output name and
configured logical size. Missing protocols or unsuitable geometry leave
the normal editor in charge. Multiple captures, preselected targets and
scripted editor scenes bypass the preview.

The main thread starts gpui without waiting for the worker or a press.
The editor draws all interactive chrome, including aim crosshairs and
the initial loupe. The preview forwards early input through a bounded
channel. Replay secondary clicks, Escape and wheel events through the
same editor handlers used after startup. Drain queued pointer events before the first editor layout and
keep forwarding any ongoing grab. Retire the preview after the second
editor frame callback (the first can precede buffer attachment) and
after any outstanding release. Destroying the press surface early
would lose the implicit grab. Never wait for release on the gpui thread.
