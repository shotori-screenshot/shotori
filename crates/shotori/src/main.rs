//! # Shotori entry point: assembly, keybindings, window creation
//!
//! Convert command-line arguments to domain types here. The editor and
//! standalone windows share the desktop adapter and selected OS services.

use gpui_kit::*;

use actions::QuitOverlay;
use annotation::ShapeKind;
use clap::Parser as _;
use cli::{Command, GuiArgs, ToolArg};
use desktop::capture;
use desktop::display;
use editor::overlay::Overlay;

use shotori::commands::TargetError;

fn shape_kind_for_arg(tool: ToolArg) -> ShapeKind {
    match tool {
        ToolArg::Select => ShapeKind::Select,
        ToolArg::Rectangle => ShapeKind::Rectangle,
        ToolArg::Ellipse => ShapeKind::Ellipse,
        ToolArg::Line => ShapeKind::Line,
        ToolArg::Polyline => ShapeKind::Polyline,
        ToolArg::Arrow => ShapeKind::Arrow,
        ToolArg::Number => ShapeKind::Number,
        ToolArg::Text => ShapeKind::Text,
        ToolArg::Pencil => ShapeKind::Pencil,
        ToolArg::Highlighter => ShapeKind::Highlighter,
        ToolArg::Mosaic => ShapeKind::Mosaic,
        ToolArg::Blur => ShapeKind::Blur,
        ToolArg::Magnifier => ShapeKind::Magnifier,
        ToolArg::Spotlight => ShapeKind::Spotlight,
        ToolArg::Eraser => ShapeKind::Eraser,
    }
}

fn settings_section(page: cli::SettingsPage) -> settings_ui::Section {
    use cli::SettingsPage as P;
    match page {
        P::Appearance => settings_ui::Section::Appearance,
        P::Capture => settings_ui::Section::Capture,
        P::Annotation => settings_ui::Section::Annotation,
        P::Export => settings_ui::Section::Export,
        P::Desktop => settings_ui::Section::Desktop,
        P::Keys => settings_ui::Section::Keys,
        P::Ocr => settings_ui::Section::Ocr,
        P::Advanced => settings_ui::Section::Advanced,
        P::About => settings_ui::Section::About,
    }
}

fn main() {
    desktop::initialize();
    let boot = std::time::Instant::now();
    ::platform::boot_mark("main entry");

    // args_os, not args: the launcher must dispatch even when some
    // unrelated argument is non-UTF8 (std::env::args panics on those).
    // Dispatching child entry points (notify/bench/perf/clipboard)
    // compares against ASCII constants, so OsStr equality is enough.
    fn first_arg() -> Option<std::ffi::OsString> {
        std::env::args_os().nth(1)
    }

    use ::system::{DialogBackend, System};
    if let Some(result) = System::dialog_helper(first_arg().as_deref()) {
        if let Err(error) = result {
            eprintln!("[shotori] dialog: {error:#}");
            std::process::exit(1);
        }
        return;
    }

    // Notification child: `shotori --notify <summary> <body>` (see notify.rs)
    if first_arg().as_deref() == Some(std::ffi::OsStr::new(notification::NOTIFY_ARG)) {
        std::process::exit(notification::notify_main());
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

    if let Some(result) = clipboard::run_helper(first_arg().as_deref()) {
        if let Err(e) = result {
            eprintln!("[shotori] clipboard daemon exiting: {e:#}");
            std::process::exit(1);
        }
        return;
    }

    // Command line (after the internal child-process entry points above,
    // which take free-form trailing arguments and must not be flag-parsed).
    // clap handles --help/--version and bad arguments.
    let args = cli::Cli::parse();
    editor::e2e::init();

    // Capture and export already need the full settings snapshot. Only
    // early exits use the standalone locale loader.
    if args.print_theme
        || matches!(
            args.command,
            Some(Command::Tray | Command::Settings(_) | Command::Outputs(_))
        )
    {
        i18n::set(model::settings::load_language(args.no_config));
    } else {
        model::settings::init(args.no_config);
        i18n::set(model::settings::current().language());
    }

    // Tray mode: a resident launcher, not a screenshot session — bail
    // out before theme init / capture. Returns when the user quits the tray.
    if matches!(args.command, Some(Command::Tray)) {
        tray::run();
        return;
    }

    // ⓪ Theme resolution (--theme / --print-theme / XDG config file);
    // must run before any window opens. --print-theme exits inside.
    {
        let (file, source, errors) = ui::theme::load::init(args.theme.as_deref(), args.no_config);
        for error in &errors {
            eprintln!("[shotori] theme: {error}");
        }
        if args.print_theme {
            // A reader such as head may legitimately close the pipe early.
            if let Err(error) =
                ui::theme::load::print_theme(&file, &source, &mut std::io::stdout().lock())
                && error.kind() != std::io::ErrorKind::BrokenPipe
            {
                eprintln!("[shotori] could not print theme: {error}");
                std::process::exit(1);
            }
            std::process::exit(i32::from(!errors.is_empty()));
        }
    }
    ::platform::boot_mark("settings and theme ready");

    // ⓪" The settings window: a regular toplevel, not a capture
    // session — nothing below (settings pickup, capture, overlays)
    // applies. The window loads and reports the file itself.
    if let Some(Command::Settings(settings_args)) = &args.command {
        settings_ui::run(settings_args.page.map(settings_section));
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
    let window_snap_enabled = model::settings::current().capture().window_snap;
    let target_needs_ipc = gui_args
        .target()
        .as_ref()
        .is_some_and(|t| t.uses_compositor_ipc());
    let pending_snapshot = (window_snap_enabled || target_needs_ipc)
        .then(desktop::windowsnap::SnapshotQuery::start)
        .flatten();

    // ① Freeze all screens (must complete before the overlays appear)
    let effects = model::settings::current().capture_effects_config();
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
    ::platform::boot_mark("capture done (screencopy frozen)");

    // The splash shares the frozen pixels with the editor. Never wait for
    // pointer input (or even a successful splash) to initialize gpui.
    let caps: Vec<_> = caps.into_iter().map(std::sync::Arc::new).collect();
    let preview = match caps.as_slice() {
        [cap] if gui_args.target().is_none() => editor::fast_select::start(cap.clone()),
        _ => None,
    };

    // Warm the shared OCR engine once per screenshot session.
    if let Err(err) = std::thread::Builder::new()
        .name("shotori-ocr-warmup".into())
        .spawn(ocr_service::warmup)
    {
        eprintln!("[shotori] OCR warmup unavailable: {err}");
    }

    ::platform::boot_mark("windowsnap wait");
    let snapshot = pending_snapshot.and_then(|query| match query.finish_result() {
        Ok(snapshot) => Some(snapshot),
        Err(error) => {
            if target_needs_ipc {
                eprintln!("[shotori] window discovery failed: {error:#}");
            }
            None
        }
    });
    ::platform::boot_mark("windowsnap received");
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
    ::platform::boot_mark("windowsnap done");

    // Pre-flight check for explicit CLI targets (`--output`, `--region`,
    // `--window`) before initializing Vulkan/GPUI windows: invalid output
    // names or completely off-screen regions exit 1 immediately; a missing
    // focused window or screen warns and degrades to normal interactive selection.
    if let Some(target) = gui_args.target() {
        // The preflight session borrows the same frozen images through Arc.
        let mut dry = model::session::ScreenshotSession::new(caps.clone(), snapshot.rects.clone());
        match shotori::commands::apply_target(&mut dry, &target, &snapshot) {
            Ok(()) => {}
            Err(e @ (TargetError::NoFocusedWindow | TargetError::NoFocusedScreen)) => {
                eprintln!("[shotori] warning: {e}; opening interactive selection",);
            }
            Err(err) => {
                eprintln!("[shotori] {err}");
                std::process::exit(1);
            }
        }
    }

    // ② Overlays (one per screen)
    let startup_failed = std::rc::Rc::new(std::cell::Cell::new(false));
    let failed = startup_failed.clone();
    gpui_kit::application()
        .with_assets(ui::toolbar::ToolbarSource)
        .run(move |cx| {
            ::platform::boot_mark("gpui run entered");
            cx.set_app_identity(::platform::APP_ID, "Shotori");
            gpui_kit::base::init(cx);
            // The component design system's global state: the inline
            // color picker (the selected swatch's editor) comes from
            // gpui-component and needs its theme registry.
            gpui_kit::component::init(cx);
            editor::ocr_setup::init(cx);
            // Keybindings are scoped by key_context (see actions.rs);
            // `bind_keys` binds both fixed chords (nudges, text escape,
            // polyline finish) and configurable `[keys]` from `settings::current()`
            // (which already honors `--no-config`).
            actions::bind_keys(cx, model::settings::current().keys())
                .into_iter()
                .for_each(|id| eprintln!("[shotori] keys: {id} could not be bound"));
            let settings = model::settings::current();
            let custom_bindings: Vec<(&str, &str)> = settings
                .custom_actions()
                .iter()
                .filter_map(|a| Some((a.id.as_str(), a.shortcut.as_deref()?)))
                .collect();
            actions::bind_custom_keys(cx, &custom_bindings)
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
                let mut preview = preview;
                let targets = display::await_display_ids(caps, cx).await;
                ::platform::boot_mark("displays matched");
                #[cfg(feature = "perf")]
                let perf_warm = std::env::var_os("SHOTORI_PERF_WARM").is_some();
                #[cfg(feature = "perf")]
                let mut warm_reopen = None;
                let session = cx.update(|cx| {
                    let layout = targets
                        .iter()
                        .map(|(cap, id)| (capture::DisplayGeometry::from(cap.as_ref()), *id));
                    display::install_layout(cx, layout);
                    let session = cx.new(|_| {
                        model::session::ScreenshotSession::new(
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
                    if model::settings::current().smart_region() {
                        let caps: Vec<std::sync::Arc<desktop::capture::Capture>> =
                            targets.iter().map(|(cap, _)| cap.clone()).collect();
                        let session = session.clone();
                        cx.spawn(async move |cx| {
                            let results = cx
                                .background_executor()
                                .spawn(async move {
                                    caps.iter()
                                        .filter(|cap| {
                                            cap.width >= 3
                                                && cap.height >= 3
                                                && !cap.rgba.is_empty()
                                        })
                                        .map(|cap| {
                                            (
                                                cap.output_name.clone(),
                                                model::regiondetect::RegionDetector::analyze(
                                                    &cap.rgba, cap.width, cap.height,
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
                        ::platform::boot_mark("region detection dispatched");
                    }
                    session
                });
                let mut opened_any = false;
                for (cap, did) in targets {
                    // True logical size (fractional scale + transform)
                    // for the layer surface request; see surface_plan
                    let (lw, lh) = cap.logical_size_f32();
                    let logical = size(px(lw), px(lh));
                    // perf warm-window suite: remember the first
                    // target so a second overlay can be opened later
                    #[cfg(feature = "perf")]
                    if perf_warm && warm_reopen.is_none() {
                        warm_reopen = Some((cap.clone(), did, session.clone(), logical));
                    }
                    let opened = match Overlay::surface_plan(did, logical) {
                        Ok(options) => {
                            let session = session.clone();
                            let cap = cap.clone();
                            let preview = preview.take();
                            options
                                .open(cx, move |window, cx| {
                                    let overlay =
                                        cx.new(|cx| Overlay::new(cap, session.clone(), window, cx));
                                    if let Some(preview) = preview {
                                        preview.handoff(session, overlay.clone(), window, cx);
                                    }
                                    overlay
                                })
                                .await
                        }
                        Err(error) => Err(error),
                    };
                    // One output's surface failing (compositor
                    // without layer-shell, geometry race) must not
                    // kill the whole screenshot: skip it and let
                    // the remaining overlays come up.
                    let handle = match opened {
                        Ok(handle) => handle,
                        Err(error) => {
                            eprintln!(
                                "[shotori] overlay window failed to open on {}: {error:?}",
                                cap.output_name
                            );
                            continue;
                        }
                    };
                    // Needed by the save flow to unmap every overlay
                    // before the file dialog takes over the screen
                    cx.update(|cx| desktop::lifecycle::register_overlay(handle.into(), cx));
                    opened_any = true;
                }
                if !opened_any {
                    failed.set(true);
                    cx.update(|cx| cx.quit());
                    return;
                }

                cx.update(|cx| {
                    // Apply CLI pre-selection (`--full`, `--screen`, `--output`,
                    // `--region`, `--window`) and initial annotation tool (`--tool`)
                    // after every Overlay::new has reported its window size.
                    if gui_args.target().is_some() || gui_args.tool.is_some() {
                        session.update(cx, |s, cx| {
                            if let Some(target) = gui_args.target() {
                                drop(shotori::commands::apply_target(s, &target, &snapshot));
                            }
                            if let Some(tool) = gui_args.tool {
                                s.arm_initial_tool(shape_kind_for_arg(tool));
                            }
                            cx.notify();
                        });
                    }

                    ::platform::boot_mark("overlay windows opened");
                });

                // perf warm-window suite: open a second overlay once the
                // first has rendered — its construct+render time shows
                // what a resident process would pay per shot (no wgpu init)
                #[cfg(feature = "perf")]
                if let Some((cap, did, session, logical)) = warm_reopen {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(400))
                        .await;
                    ::platform::boot_mark("warm reopen requested");
                    let opened = match Overlay::surface_plan(did, logical) {
                        Ok(options) => {
                            options
                                .open(cx, move |window, cx| {
                                    cx.new(|cx| Overlay::new(cap, session, window, cx))
                                })
                                .await
                        }
                        Err(error) => Err(error),
                    };
                    match opened {
                        Ok(handle) => {
                            cx.update(|cx| desktop::lifecycle::register_overlay(handle.into(), cx));
                        }
                        Err(error) => {
                            // perf-only path: a failed warm window is
                            // a lost data point, not a failure.
                            eprintln!("[shotori] warm reopen failed: {error:?}");
                        }
                    }
                }
            })
            .detach();
        });

    if startup_failed.get() {
        std::process::exit(1);
    }

    // ③ Save flow: Ctrl+S stashed a selection and quit the overlay — now
    // that the app loop (and the covering layer-shell surface) is gone, the
    // native save dialog can take over the screen. No-op on every other
    // exit path.
    save_dialog::complete_pending();

    // Startup-suite children report their peak RSS on the way out
    #[cfg(feature = "perf")]
    shotori::perf::report_child_rss();
}
