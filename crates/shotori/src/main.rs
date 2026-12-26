//! # Shotori entry point: assembly, keybindings, window creation
//!
//! Convert command-line arguments to domain types here. The editor and
//! standalone windows share the desktop adapter and selected OS services.

use annotation::ShapeKind;
use clap::Parser as _;
use cli::{Command, ToolArg};
use desktop::capture;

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

    // Pins already own a native event loop. Run setup on a fresh main thread.
    if first_arg().as_deref() == Some(std::ffi::OsStr::new(shotori_nsh::panels::OCR_SETUP_ARG)) {
        model::settings::init(false);
        i18n::set(model::settings::current().language());
        let (_, _, errors) = ui::theme::load::init(None, false);
        for error in errors {
            eprintln!("[shotori] theme: {error}");
        }
        std::process::exit(match shotori_nsh::panels::setup_ocr() {
            Ok(true) => 0,
            Ok(false) => 2,
            Err(error) => {
                eprintln!("[shotori] OCR setup: {error:#}");
                1
            }
        });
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
    ui::e2e::init();

    let command = args.command.unwrap_or_default();
    if args.print_theme
        || matches!(
            command,
            Command::Tray | Command::Settings(_) | Command::Outputs(_)
        )
    {
        i18n::set(model::settings::load_language(args.no_config));
    } else {
        model::settings::init(args.no_config);
        i18n::set(model::settings::current().language());
    }

    // Tray mode: a resident launcher, not a screenshot session — bail
    // out before theme init / capture. Returns when the user quits the tray.
    if !args.print_theme && matches!(command, Command::Tray) {
        tray::run(args.no_config);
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

    let gui_args = match &command {
        Command::Settings(settings) => {
            std::process::exit(shotori_nsh::panels::run_preferences(settings.page));
        }
        Command::Outputs(outputs) => std::process::exit(shotori::commands::run_outputs(outputs)),
        Command::Full(a) => std::process::exit(shotori::commands::run_full(a)),
        Command::Ocr(a) => std::process::exit(shotori::commands::run_ocr(a)),
        Command::Qr(a) => std::process::exit(shotori::commands::run_qr(a)),
        Command::Pin(a) => std::process::exit(shotori::commands::run_pin(a)),
        Command::History(a) => std::process::exit(shotori::commands::run_history(a)),
        Command::Record(a) => std::process::exit(shotori::commands::run_record(a)),
        Command::Capture(a) => a,
        Command::Tray => return,
    };

    // The existing strip must unmap itself before its next screencopy.
    // A second editor here would photograph it and lose the collection.
    #[cfg(target_os = "linux")]
    match shotori_nsh::collage::forward_capture(gui_args) {
        Ok(true) => return,
        Ok(false) => {}
        Err(error) => {
            eprintln!("[shotori] collage shortcut: {error:#}");
            std::process::exit(1);
        }
    }

    // macOS gates ScreenCaptureKit behind Screen Recording. Ask before the
    // window snapshot starts so the user can drag Shotori's icon straight
    // into the System Settings list; other backends always report granted.
    if !shotori::commands::ensure_screen_recording() {
        return;
    }

    shotori::commands::sleep_delay(gui_args.delay);

    // Window snapping + focused-output hint: ask the compositor (niri / sway /
    // Hyprland IPC) where every visible window is and which monitor holds focus.
    // AT-SPI needs all windows for anchoring and occlusion even when
    // the user has disabled selecting whole windows.
    let window_snap_enabled = model::settings::current().capture().window_snap;
    let target_needs_ipc = gui_args
        .target()
        .as_ref()
        .is_some_and(|t| t.uses_compositor_ipc());
    let pending_snapshot = desktop::windowsnap::SnapshotQuery::start();

    // ① Freeze all screens (must complete before the overlays appear)
    let caps = match capture::capture_all_outputs() {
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

    let caps: Vec<_> = caps.into_iter().map(std::sync::Arc::new).collect();
    ::platform::boot_mark("windowsnap wait");
    // The focused screen matters on multi-display desktops even when
    // both kinds of window-assisted selection are disabled. Collect before
    // the overlays take focus, within the original discovery deadline.
    let need_snapshot = caps.len() > 1
        || window_snap_enabled
        || model::settings::current().semantic_regions()
        || target_needs_ipc;
    let snapshot = pending_snapshot
        .filter(|_| need_snapshot)
        .and_then(|query| match query.finish_result() {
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

    let mut session = model::session::ScreenshotSession::new(caps.clone(), interactive_snap_rects);
    if let Some(target) = gui_args.target() {
        match shotori::commands::apply_target(&mut session, &target, &snapshot) {
            Ok(()) => {}
            Err(e @ (TargetError::NoFocusedWindow | TargetError::NoFocusedScreen)) => {
                eprintln!("[shotori] warning: {e}; opening interactive selection")
            }
            Err(e) => {
                eprintln!("[shotori] {e}");
                std::process::exit(1);
            }
        }
    }
    if let Some(tool) = gui_args.tool {
        session.arm_initial_tool(shape_kind_for_arg(tool));
    }
    #[cfg(feature = "perf")]
    let warm = (std::env::var_os("SHOTORI_PERF_WARM").is_some()).then(|| caps.clone());
    let result = shotori_nsh::edit(caps, session, snapshot).and_then(|exit| {
        #[cfg(feature = "perf")]
        if let Some(frames) = warm {
            platform::boot_mark("warm reopen requested");
            let editor = model::session::ScreenshotSession::new(frames.clone(), vec![]);
            drop(shotori_nsh::edit(frames, editor, Default::default())?);
        }
        if let Some(exit) = exit {
            shotori::commands::deliver(exit)?;
        }
        Ok(())
    });
    // The deferred picker must run after the native layer has released input.
    if let Err(error) = result.and_then(|()| save_dialog::complete_pending()) {
        eprintln!("[shotori] {error:#}");
        std::process::exit(1);
    }

    // Startup-suite children report their peak RSS on the way out
    #[cfg(feature = "perf")]
    shotori::perf::report_child_rss();
}
