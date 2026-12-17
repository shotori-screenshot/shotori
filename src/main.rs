//! # Shotori entry point: assembly, keybindings, window creation
//!
//! Module layout (avoiding a god file):
//! - `args` / `commands`: clap CLI surface and non-overlay subcommand runners
//! - `capture`: screen freeze (wlr-screencopy; multi-output, dedicated
//!   wayland connection)
//! - `display`: capture ↔ gpui display matching and waiting
//! - `clipboard`: clipboard copy (zwlr_data_control + resident daemon)
//! - `overlay`: overlay assembly (one window per screen)
//! - `hud` / `toolbar`: the overlay's visual pieces
//! - `selection` / `export` / `image_util`: pure logic
//! - `ocr`: selection OCR (rapidocr-core; model set configurable in
//!   settings.toml)
//! - `theme`: visual constants

use gpui_kit::*;

use clap::Parser as _;
use shotori::actions::QuitOverlay;
use shotori::args::{Command, GuiArgs};
use shotori::clipboard;
use shotori::commands::TargetError;
use shotori::platform::capture;
use shotori::platform::display;
use shotori::ui::overlay::Overlay;

fn main() {
    let boot = std::time::Instant::now();
    shotori::boot_mark("main entry");

    // args_os, not args: the launcher must dispatch even when some
    // unrelated argument is non-UTF8 (std::env::args panics on those).
    // Dispatching child entry points (notify/bench/perf/clipboard)
    // compares against ASCII constants, so OsStr equality is enough.
    fn first_arg() -> Option<std::ffi::OsString> {
        std::env::args_os().nth(1)
    }

    if first_arg().as_deref() == Some(std::ffi::OsStr::new(shotori::save_dialog::PICKER_ARG)) {
        if let Err(error) = shotori::save_dialog::picker_main() {
            eprintln!("[shotori] dialog: {error:#}");
            std::process::exit(1);
        }
        return;
    }

    // Notification child: `shotori --notify <summary> <body>` (see notify.rs)
    if first_arg().as_deref() == Some(std::ffi::OsStr::new(shotori::notify::NOTIFY_ARG)) {
        std::process::exit(shotori::notify::notify_main());
    }

    // Microbenchmarks: `shotori --bench [name]` (see bench.rs) — must run
    // before clap (free-form argument) and before any GUI/theme init
    if first_arg().as_deref() == Some(std::ffi::OsStr::new(shotori::bench::BENCH_ARG)) {
        std::process::exit(shotori::bench::bench_main());
    }

    // E2E perf suites: `shotori --perf [suite...]` (see perf.rs) —
    // developer-only, compiled behind the `perf` cargo feature
    #[cfg(feature = "perf")]
    if first_arg().as_deref() == Some(std::ffi::OsStr::new(shotori::perf::PERF_ARG)) {
        std::process::exit(shotori::perf::perf_main());
    }

    // Clipboard daemon (Linux only): the background resident process
    // behind the copy action (see the resident-offer model in
    // clipboard.rs).
    #[cfg(target_os = "linux")]
    if first_arg().as_deref() == Some(std::ffi::OsStr::new(clipboard::DAEMON_ARG)) {
        if let Err(e) = clipboard::daemon_main() {
            eprintln!("[shotori] clipboard daemon exiting: {e:#}");
            std::process::exit(1);
        }
        return;
    }

    // Command line (after the internal child-process entry points above,
    // which take free-form trailing arguments and must not be flag-parsed).
    // clap handles --help/--version and bad arguments.
    let args = shotori::args::Cli::parse();
    shotori::ui::e2e::init();

    // Capture and export already need the full settings snapshot. Only
    // early exits use the standalone locale loader.
    if args.print_theme
        || matches!(
            args.command,
            Some(Command::Tray | Command::Settings(_) | Command::Outputs(_))
        )
    {
        shotori::i18n::init(args.no_config);
    } else {
        shotori::model::settings::init(&args);
        shotori::i18n::set(shotori::model::settings::current().language());
    }

    // Tray mode: a resident launcher, not a screenshot session — bail
    // out before theme init / capture. Returns when the user quits the tray.
    if matches!(args.command, Some(Command::Tray)) {
        shotori::tray::run();
        return;
    }

    // ⓪ Theme resolution (--theme / --print-theme / XDG config file);
    // must run before any window opens. --print-theme exits inside.
    shotori::ui::theme::load::init(&args);
    shotori::boot_mark("settings and theme ready");

    // ⓪" The settings window: a regular toplevel, not a capture
    // session — nothing below (settings pickup, capture, overlays)
    // applies. The window loads and reports the file itself.
    if let Some(Command::Settings(settings_args)) = &args.command {
        shotori::ui::settings::run(settings_args.page);
        return;
    }

    // Output listing (`shotori outputs`): lightweight Wayland metadata probe,
    // no screencopy or settings needed.
    if let Some(Command::Outputs(outputs_args)) = &args.command {
        std::process::exit(shotori::commands::run_outputs(outputs_args));
    }

    // ⓪' Non-overlay CLI subcommands (`full`, `ocr`, `qr`, `pin`)
    let gui_args = match &args.command {
        Some(Command::Full(full_args)) => {
            std::process::exit(shotori::commands::run_full(full_args));
        }
        Some(Command::Ocr(ocr_args)) => {
            std::process::exit(shotori::commands::run_ocr(ocr_args));
        }
        Some(Command::Qr(qr_args)) => {
            std::process::exit(shotori::commands::run_qr(qr_args));
        }
        Some(Command::Pin(pin_args)) => {
            std::process::exit(shotori::commands::run_pin(pin_args));
        }
        Some(Command::Gui(g)) => g.clone(),
        None => GuiArgs::default(),
        Some(Command::Tray | Command::Settings(_) | Command::Outputs(_)) => return,
    };

    shotori::commands::sleep_delay(gui_args.delay);

    // Window snapping + focused-output hint: ask the compositor (niri / sway /
    // Hyprland IPC) where every visible window is and which monitor holds focus.
    // Skipped completely when `capture.window_snap` is disabled unless an
    // explicit CLI target (`--window` / `--screen`) needs compositor IPC.
    let window_snap_enabled = shotori::model::settings::current().capture().window_snap;
    let target_needs_ipc = gui_args
        .target()
        .as_ref()
        .is_some_and(|t| t.uses_compositor_ipc());
    let pending_snapshot = (window_snap_enabled || target_needs_ipc)
        .then(shotori::platform::windowsnap::SnapshotQuery::start)
        .flatten();

    // ① Freeze all screens (must complete before the overlays appear)
    let effects = shotori::model::settings::current().capture_effects_config();
    let caps = match capture::capture_all_outputs_with_effects(&effects) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[shotori] capture failed: {e:#}");
            std::process::exit(1);
        }
    };
    println!(
        "[shotori] frozen {} screen(s): {} ({})",
        caps.len(),
        caps.iter()
            .map(|c| format!(
                "{} {}x{}{}",
                c.output_name,
                c.width,
                c.height,
                if c.rotated() { " (rotated)" } else { "" }
            ))
            .collect::<Vec<_>>()
            .join(" · "),
        boot.elapsed().as_millis()
    );
    shotori::boot_mark("capture done (screencopy frozen)");
    shotori::boot_mark("windowsnap wait");
    let snapshot = pending_snapshot.and_then(|query| query.finish());
    shotori::boot_mark("windowsnap received");
    println!(
        "[shotori] window snap: {}",
        if !window_snap_enabled {
            "disabled in settings".to_owned()
        } else {
            match snapshot.as_ref().map(|s| &s.rects) {
                Some(s) if !s.is_empty() => format!("{} window(s)", s.len()),
                Some(_) => "no visible windows".to_owned(),
                None => "unavailable on this compositor".to_owned(),
            }
        }
    );
    let snapshot = snapshot.unwrap_or_default();
    let interactive_snap_rects = if window_snap_enabled {
        snapshot.rects.clone()
    } else {
        Vec::new()
    };
    shotori::boot_mark("windowsnap done");

    #[cfg(target_os = "linux")]
    let preview =
        if gui_args.target().is_none() && caps.len() == 1 && shotori::ui::fast_select::eligible() {
            use shotori::ui::fast_select::{Start, start};
            match start(&caps[0], interactive_snap_rects.clone()) {
                Ok(Start::Cancelled) => return,
                Ok(Start::Drag(drag)) => Some(drag),
                Err(err) => {
                    eprintln!("[shotori] using standard overlay: {err:#}");
                    None
                }
            }
        } else {
            None
        };

    // Warm the shared OCR engine once per screenshot session.
    if let Err(err) = std::thread::Builder::new()
        .name("shotori-ocr-warmup".into())
        .spawn(shotori::ocr::warmup)
    {
        eprintln!("[shotori] OCR warmup unavailable: {err}");
    }

    // Pre-flight check for explicit CLI targets (`--output`, `--region`,
    // `--window`) before initializing Vulkan/GPUI windows: invalid output
    // names or completely off-screen regions exit 1 immediately; a missing
    // focused window warns and degrades to normal interactive selection.
    if let Some(target) = gui_args.target() {
        let dry_caps = caps
            .iter()
            .map(|c| std::sync::Arc::new(c.geometry_only()))
            .collect();
        let mut dry =
            shotori::model::session::ScreenshotSession::new(dry_caps, snapshot.rects.clone());
        match shotori::commands::apply_target(&mut dry, &target, &snapshot) {
            Ok(()) => {}
            Err(TargetError::NoFocusedWindow) => {
                eprintln!(
                    "[shotori] warning: {e}; opening interactive selection",
                    e = TargetError::NoFocusedWindow
                );
            }
            Err(err) => {
                eprintln!("[shotori] {err}");
                std::process::exit(1);
            }
        }
    }

    // ② Overlays (one per screen)
    gpui_kit::application()
        .with_assets(shotori::ui::toolbar::ToolbarSource)
        .run(move |cx| {
            shotori::boot_mark("gpui run entered");
            cx.set_app_identity(shotori::APP_ID, "Shotori");
            gpui_kit::base::init(cx);
            // The component design system's global state: the inline
            // color picker (the selected swatch's editor) comes from
            // gpui-component and needs its theme registry.
            gpui_kit::component::init(cx);
            shotori::ui::ocr_setup::init(cx);
            // Keybindings are scoped by key_context (see actions.rs);
            // `bind_keys` binds both fixed chords (nudges, text escape,
            // polyline finish) and configurable `[keys]` from `settings::current()`
            // (which already honors `--no-config`).
            shotori::actions::bind_keys(cx, shotori::model::settings::current().keys())
                .into_iter()
                .for_each(|id| eprintln!("[shotori] keys: {id} could not be bound"));
            let settings = shotori::model::settings::current();
            let custom_bindings: Vec<(&str, &str)> = settings
                .custom_actions()
                .iter()
                .filter_map(|a| Some((a.id.as_str(), a.shortcut.as_deref()?)))
                .collect();
            shotori::actions::bind_custom_keys(cx, &custom_bindings)
                .into_iter()
                .for_each(|id| eprintln!("[shotori] keys: custom:{id} could not be bound"));
            // Backstop for explicit close when the overlay has no focused view.
            // Note: dispatch_action inside a window does NOT bubble up here
            // (actions stop at the focus path — measured); the overlay's own
            // QuitOverlay handler is the real exit implementation; this line
            // only guards the rare focus-loss case
            cx.on_action(|_: &QuitOverlay, cx| cx.quit());

            // Window creation lives in an async task: displays() is always
            // empty during synchronous startup (upstream zed#46378) and
            // becomes usable after the first event-loop pass — match each
            // capture to a display_id and open windows here
            cx.spawn(async move |cx| {
                #[cfg(target_os = "linux")]
                let mut preview = preview;
                #[cfg(target_os = "linux")]
                let analyze = preview.is_none();
                #[cfg(not(target_os = "linux"))]
                let analyze = true;
                let targets = display::await_display_ids(caps, cx).await;
                shotori::boot_mark("displays matched");
                #[cfg(feature = "perf")]
                let perf_warm = std::env::var_os("SHOTORI_PERF_WARM").is_some();
                #[cfg(feature = "perf")]
                let mut warm_reopen = None;
                cx.update(|cx| {
                    let targets: Vec<_> = targets
                        .into_iter()
                        .map(|(cap, did)| (std::sync::Arc::new(cap), did))
                        .collect();
                    let session = cx.new(|_| {
                        shotori::model::session::ScreenshotSession::new(
                            targets.iter().map(|(cap, _)| cap.clone()).collect(),
                            interactive_snap_rects,
                        )
                    });
                    // Smart region detection: analyze each frozen output
                    // once on the background executor (pure pixel work,
                    // panic-free by contract — the pipeline indexes
                    // through checked accessors). Results land in the
                    // session per output; hover/click snapping lights up
                    // silently wherever the analysis found candidates.
                    // Until then the compositor snap rects alone serve
                    // the same interaction. The settings switch skips
                    // the whole pass — no detector, no analysis cost.
                    if analyze && shotori::model::settings::current().smart_region() {
                        let caps: Vec<std::sync::Arc<shotori::platform::capture::Capture>> =
                            targets.iter().map(|(cap, _)| cap.clone()).collect();
                        let session = session.clone();
                        cx.spawn(async move |cx| {
                            let results = cx
                                .background_executor()
                                .spawn(async move {
                                    caps.iter()
                                        .filter(|cap| {
                                            cap.width >= 3 && cap.height >= 3 && !cap.rgba.is_empty()
                                        })
                                        .map(|cap| {
                                            (
                                                cap.output_name.clone(),
                                                shotori::model::regiondetect::RegionDetector::analyze(
                                                    &cap.rgba,
                                                    cap.width,
                                                    cap.height,
                                                ),
                                            )
                                        })
                                        .collect::<Vec<_>>()
                                })
                                .await;
                            cx.update(|cx| {
                                session.update(cx, |session, cx| {
                                    for (name, detector) in results {
                                        println!(
                                            "[shotori] smart regions: {} candidate(s) on {name}",
                                            detector.candidate_count()
                                        );
                                        session.set_region_detector(&name, detector);
                                    }
                                    cx.notify();
                                });
                            });
                        })
                        .detach();
                        shotori::boot_mark("region detection dispatched");
                    }
                    for (cap, did) in targets {
                        if did.is_none() {
                            eprintln!(
                                "[shotori] warning: {} matched no display, placement left to the compositor",
                                cap.output_name
                            );
                        }
                        // True logical size (fractional scale + transform)
                        // for the layer surface request; see window_options
                        let (lw, lh) = cap.logical_size_f32();
                        let logical = size(px(lw), px(lh));
                        let physical_scale = cap.display_scale(lw);
                        // The GLOBAL logical rect (the session's space):
                        // pins span outputs through it (see ui::pin)
                        shotori::ui::pin::register_output(
                            Bounds::new(
                                point(px(cap.logical_pos.0 as f32), px(cap.logical_pos.1 as f32)),
                                logical,
                            ),
                            did,
                            physical_scale,
                        );
                        // perf warm-window suite: remember the first
                        // target so a second overlay can be opened later
                        #[cfg(feature = "perf")]
                        if perf_warm && warm_reopen.is_none() {
                            warm_reopen = Some((cap.clone(), did, session.clone(), logical));
                        }
                        let opened = cx.open_window(
                            Overlay::window_options(did, logical),
                            |window, cx| {
                                let overlay = cx.new(|cx| {
                                    Overlay::new(cap.clone(), session.clone(), window, cx)
                                });
                                #[cfg(target_os = "linux")]
                                if let Some(drag) = preview.take()
                                    && let Err(err) = drag.handoff(&cap.output_name, &session, window, cx)
                                {
                                    eprintln!("[shotori] preview handoff: {err:#}");
                                }
                                overlay
                            },
                        );
                        // One output's surface failing (compositor
                        // without layer-shell, geometry race) must not
                        // kill the whole screenshot: skip it and let
                        // the remaining overlays come up.
                        let handle = match opened {
                            Ok(handle) => handle,
                            Err(error) => {
                                eprintln!(
                                    "[shotori] overlay window failed to open: {error:?}"
                                );
                                continue;
                            }
                        };
                        // Needed by the save flow to unmap every overlay
                        // before the file dialog takes over the screen
                        shotori::save_dialog::register_overlay(handle.into());
                    }

                    // Apply CLI pre-selection (`--full`, `--screen`, `--output`,
                    // `--region`, `--window`) and initial annotation tool (`--tool`)
                    // after every Overlay::new has reported its window size.
                    if gui_args.target().is_some() || gui_args.tool.is_some() {
                        session.update(cx, |s, cx| {
                            if let Some(target) = gui_args.target() {
                                drop(shotori::commands::apply_target(s, &target, &snapshot));
                            }
                            if let Some(tool) = gui_args.tool {
                                s.arm_initial_tool(tool);
                            }
                            cx.notify();
                        });
                    }

                    shotori::boot_mark("windows opened (layer-shell requested)");
                });

                // perf warm-window suite: open a second overlay once the
                // first has rendered — its construct+render time shows
                // what a resident process would pay per shot (no wgpu init)
                #[cfg(feature = "perf")]
                if let Some((cap, did, session, logical)) = warm_reopen {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(400))
                        .await;
                    cx.update(|cx| {
                        shotori::boot_mark("warm reopen requested");
                        match cx.open_window(
                            Overlay::window_options(did, logical),
                            |window, cx| cx.new(|cx| Overlay::new(cap, session, window, cx)),
                        ) {
                            Ok(handle) => {
                                shotori::save_dialog::register_overlay(handle.into());
                            }
                            Err(error) => {
                                // perf-only path: a failed warm window is
                                // a lost data point, not a failure.
                                eprintln!("[shotori] warm reopen failed: {error:?}");
                            }
                        }
                    });
                }
            })
            .detach();
        });

    // ③ Save flow: Ctrl+S stashed a selection and quit the overlay — now
    // that the app loop (and the covering layer-shell surface) is gone, the
    // native save dialog can take over the screen. No-op on every other
    // exit path.
    shotori::save_dialog::complete_pending();

    // Startup-suite children report their peak RSS on the way out
    #[cfg(feature = "perf")]
    shotori::perf::report_child_rss();
}
