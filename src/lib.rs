//! # Shotori — a Wayland-first screenshot tool built with gpui-kit
//!
//! ## Layout
//!
//! ```text
//! main.rs / commands.rs       entry point, CLI subcommand runners
//! actions.rs / args.rs        shared action contract & clap CLI vocabulary
//! ├─ bench.rs / perf.rs       microbenchmarks and feature-gated performance harness
//! ├─ model/                   pure logic & state (unit-tested)
//! │  ├─ geometry / color      shared bounds and opaque RGB parsing
//! │  ├─ selection             Idle → Dragging → Selected lifecycle
//! │  ├─ session               state shared by all overlays (multi-monitor
//! │  │                        selections, hover, click-snap, cropping)
//! │  ├─ export                crop → PNG → disk/clipboard bytes
//! │  ├─ pin / pin_history     pure pin transforms/snapping & bounded disk history
//! │  ├─ placement             chrome geometry (label, toolbar, scroll deck)
//! │  ├─ regiondetect          pixel-based smart-selection candidates
//! │  ├─ scroll_sheet          long-screenshot stitching & preview window
//! │  └─ settings              persistent user settings in settings.toml
//! ├─ platform/                compositor & desktop integration
//! │  ├─ capture/              DesktopBackend, normalized RGBA frames,
//! │  │                        Wayland discovery and screencopy
//! │  ├─ display               capture ↔ gpui display matching
//! │  ├─ surface               window roles, keyboard and pointer policy
//! │  ├─ preview               optional startup frame and early input
//! │  ├─ pin                   scene ownership and control transport
//! │  ├─ diagnostics           advertised desktop and snapshot provider
//! │  ├─ effects               compositor transparency & blur guard
//! │  ├─ scroll_capture        live region sampling & long-capture coordinator
//! │  └─ windowsnap/           window-rect backends: niri / sway /
//! │                           Hyprland IPC
//! ├─ ui/                      gpui windows & elements
//! │  ├─ overlay               overlay assembly (one per screen):
//! │  │                        layer-shell surfaces
//! │  ├─ hud / toolbar         selection visuals & buttons
//! │  ├─ pin                   always-on-top floating crops across outputs
//! │  ├─ pin_history           regular toplevel Pin History manager (`shotori pin --history`)
//! │  ├─ scroll_bar            long-screenshot region frame & preview deck
//! │  ├─ ocr_setup             first-run OCR model dialog
//! │  ├─ settings              the settings toplevel (`shotori settings`)
//! │  ├─ e2e                   SHOTORI_DEBUG_* backdoors for headless tests
//! │  └─ theme / image_util    constants; RGBA → RenderImage
//! ├─ annotation/             in-canvas annotations: shapes / arrow / number /
//! │                          pencil / highlighter / mosaic+blur / magnifier /
//! │                          spotlight / eraser / text
//! ├─ render_image.rs         leaf RGBA8 → BGRA RenderImage conversion
//! └─ clipboard / custom_action / notify / ocr / qr / save_dialog / tray / i18n
//!      the post-selection exits & desktop surfaces: clipboard (resident
//!      daemon), custom toolbar action runner, notifications (D-Bus), OCR
//!      engine, QR scanner, native save dialog, StatusNotifierItem tray —
//!      plus the UI string tables (rust-i18n, shared engine with gpui-component)
//! ```
//!
//! The capture path flows from UI to model to platform. UI also opens
//! platform windows and invokes desktop services directly. UI and model
//! both use annotation, which owns its defaults and has no model imports.
//! The live scroll coordinator in platform drives model::scroll_sheet
//! with session geometry and scroll settings. Localized presentation
//! (including settings labels) lives in i18n. Actions and render_image
//! are shared leaves. See docs/agents/architecture.md for the boundaries.

// The i18n table lives at the CRATE ROOT (lib.rs) — rust-i18n's `t!`
// expands to `crate::_rust_i18n_translate`, so the declaration must be
// in the root module for every `crate::i18n::t!` / `use ...::t` caller
// to resolve. Same shape as gpui-component's own lib.rs.
// Cargo does not track files read inside proc-macro expansion, so a
// locales/ui.yml edit alone would NOT rebuild — cargo run would
// silently embed the stale table (the "still shows {{}}" trap). The
// include below puts the file on cargo's dependency graph.
const _LOCALES_UI_YML: &str = include_str!("../locales/ui.yml");

rust_i18n::i18n!("locales", fallback = "en");

/// Matches the desktop file basename and the installed hicolor icon name.
pub const APP_ID: &str = "shotori";

#[cfg(not(target_os = "linux"))]
compile_error!("Shotori requires Linux with Wayland.");
#[cfg(target_endian = "big")]
compile_error!("Shotori requires little-endian wl_shm pixel layouts.");

pub mod actions;

pub mod args;
pub mod commands;

/// In-binary microbenchmarks (`shotori --bench`); see bench.rs
pub mod bench;

pub mod model;
/// Developer-only E2E perf suites (`shotori --perf`); behind the
/// `perf` feature — see perf.rs
#[cfg(feature = "perf")]
pub mod perf;
pub mod platform;
pub mod ui;

// in-canvas annotation engine (private module tree: strokes, filters,
// numbering — driven by the overlay's keybindings)
mod annotation;

pub mod clipboard;
pub mod custom_action;
pub mod i18n;
pub mod notify;
pub mod ocr;
pub mod qr;
pub mod render_image;
pub mod save_dialog;
pub mod tray;

/// Boot timing trace for startup profiling, gated on `SHOTORI_BOOT=1`.
/// The epoch is the first call (main entry); every `boot_mark` prints
/// cumulative milliseconds since then, so consecutive labels read as a
/// phase breakdown of "exec to selectable layer".
pub fn boot_mark(label: &str) {
    use std::sync::OnceLock;
    use std::time::Instant;
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    if std::env::var_os("SHOTORI_BOOT").is_none() {
        return;
    }
    let epoch = *EPOCH.get_or_init(Instant::now);
    eprintln!(
        "[boot] {:>8.1} ms  {}",
        epoch.elapsed().as_secs_f64() * 1e3,
        label
    );
}

/// Re-exec ourselves with a subcommand, detached: the child outlives
/// this call and can outlive this process. The tray uses it to launch
/// sessions; the overlay's settings button uses it to hand off to the
/// settings window before the capture process exits.
pub fn launch_detached(subcommand: &str) {
    launch_detached_args(&[subcommand]);
}

/// Generalized detached re-exec supporting multi-argument CLI invocations
/// (e.g. `shotori pin --history`, `shotori pin --clipboard`, `shotori pin --restore-id <id>`).
pub fn launch_detached_args(args: &[&str]) {
    use std::process::Command;
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            eprintln!("[shotori] cannot locate own executable: {e}");
            return;
        }
    };
    let summary = args.join(" ");
    match Command::new(exe).args(args).spawn() {
        Ok(child) => {
            reap_child(child);
            println!("[shotori] launched `{summary}`");
        }
        Err(e) => eprintln!("[shotori] failed to launch `{summary}`: {e}"),
    }
}

/// A tray or pin board can outlive many helpers. Wait without holding up
/// the UI; on parent exit the OS adopts any children still serving data.
pub(crate) fn reap_child(mut child: std::process::Child) {
    if let Err(error) = std::thread::Builder::new()
        .name("shotori-reaper".into())
        .spawn(move || {
            if let Err(error) = child.wait() {
                eprintln!("[shotori] reaping child failed: {error}");
            }
        })
    {
        eprintln!("[shotori] starting child reaper failed: {error}");
    }
}
