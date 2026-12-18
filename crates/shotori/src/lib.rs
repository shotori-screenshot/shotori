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
//! │  ├─ scroll_sheet          re-export of the stitch crate
//! │  └─ settings              persistent user settings in settings.toml
//! ├─ platform/                select the native backend and adapt GPUI types
//! ├─ scroll_capture/          live capture coordinator and preview scheduling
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
//! The app drives stitch via platform::scroll::FrameSource. The wayland
//! crate implements desktop services. Both stitch and platform depend
//! on pixels and have no dependency on the native backend. Presentation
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
const _LOCALES_UI_YML: &str = include_str!("../../../locales/ui.yml");

rust_i18n::i18n!("../../locales", fallback = "en");

/// Matches the desktop file basename and the installed hicolor icon name.
pub use ::platform::APP_ID;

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
pub mod scroll_capture;
pub mod tray;

pub use ::platform::boot_mark;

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

pub(crate) use ::platform::reap_child;
