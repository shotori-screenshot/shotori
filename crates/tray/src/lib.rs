//! The resident NSH background application launches short-lived commands.
use i18n::_rust_i18n_try_translate;
#[cfg(any(windows, target_os = "macos"))]
mod hotkeys;
use nsh_core::{
    element::{
        ImageSrc,
        desktop::{self, MenuItem},
    },
    prelude::*,
};
#[cfg(target_os = "linux")]
use nsh_platform_linux as host;
#[cfg(target_os = "macos")]
use nsh_platform_macos as host;
#[cfg(windows)]
use nsh_platform_windows as host;

pub fn run(no_config: bool) {
    let Some(_guard) = instance_lock::acquire() else {
        eprintln!("[shotori] tray already running");
        return;
    };
    let code = host::run_app(
        host::AppSource::Rust(host::Root::new::<Resident>(move || ResidentProps {
            no_config,
        })),
        host::AppOptions {
            background: true,
            app_id: format!("top.mengh04.{}.tray", platform::APP_ID),
            title: i18n::t!("tray.tooltip").into_owned(),
            ..Default::default()
        },
    );
    #[cfg(any(windows, target_os = "macos"))]
    hotkeys::shutdown();
    if std::process::Termination::report(code) != std::process::ExitCode::SUCCESS {
        eprintln!("[shotori] tray host failed");
    }
}

#[derive(Clone, PartialEq, Props)]
struct ResidentProps {
    no_config: bool,
}

#[component]
fn Resident(props: ResidentProps) -> impl IntoElement {
    desktop::set_quit_mode(nsh_core::desktop::QuitMode::Explicit);
    if props.no_config {
        install_tray(&Default::default());
        return view();
    }
    let initial = settings::Settings::load(settings::config_path().as_deref()).0;
    #[cfg(any(windows, target_os = "macos"))]
    let (bindings, failed) = hotkeys::start(initial.tray_keys().clone());
    // The tray outlives the settings window, so a language change there is
    // invisible here until the settings file is re-read. Polling metadata
    // (a stat every half second, parsing only after a change) refreshes the
    // menu and tooltip in place without restarting the resident process.
    let language = signal(initial.language());
    let stamp = std::cell::Cell::new(settings_stamp());
    nsh_core::element::set_interval(std::time::Duration::from_millis(500), move || {
        let current = settings_stamp();
        if current == stamp.get() {
            return;
        }
        stamp.set(current);
        let config = settings::Settings::load(settings::config_path().as_deref()).0;
        #[cfg(any(windows, target_os = "macos"))]
        if bindings.get_untracked() != *config.tray_keys() {
            bindings.set(config.tray_keys().clone());
        }
        let next = config.language();
        if next != language.get_untracked() {
            language.set(next);
        }
    });
    nsh_core::element::effect(move || {
        i18n::set(language.get());
        #[cfg(any(windows, target_os = "macos"))]
        let unavailable = failed.get();
        #[cfg(target_os = "linux")]
        let unavailable = Default::default();
        install_tray(&unavailable);
    });
    view()
}

/// Identity of the settings file for the watcher. Modification time plus
/// length catches in-place rewrites; a missing file maps to `None` so later
/// creation also registers as a change.
fn settings_stamp() -> Option<(std::time::SystemTime, u64)> {
    let path = settings::config_path()?;
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

fn invoke(id: &str) {
    let args: &[&str] = match id {
        "capture" => &["capture"],
        "pin_clipboard" => &["pin", "--clipboard"],
        "restore_pin" => &["pin", "--restore"],
        "screenshot_history" => &["history"],
        "pin_history" => &["pin", "--history"],
        #[cfg(target_os = "linux")]
        "unlock_pins" => &["pin", "--unlock"],
        "settings" => &["settings"],
        "quit" => return desktop::quit(),
        _ => return eprintln!("[shotori] unknown tray action {id}"),
    };
    launcher::launch_detached_args(args);
}

fn install_tray(unavailable: &std::collections::BTreeMap<String, String>) {
    let launch = |label: String, id: &'static str| {
        let label = if let Some(chord) = unavailable.get(id) {
            i18n::t!(
                "tray.unavailable",
                action = label,
                keys = actions::pretty_keystroke(chord)
            )
            .into_owned()
        } else {
            label
        };
        MenuItem::new(label).on_select(move || invoke(id))
    };
    // NSH menu shortcuts reach every backend (macOS NSMenuItem key
    // equivalents, GTK accelerators on Linux) and each platform lays them
    // out on the trailing edge of the row; they are menu accelerators,
    // independent of the resident application's global hotkeys.
    let tray = desktop::tray()
        .tooltip(i18n::t!("tray.tooltip").into_owned())
        .menu([
            launch(i18n::t!("tray.screenshot").into_owned(), "capture"),
            launch(i18n::t!("tray.pin_clipboard").into_owned(), "pin_clipboard"),
            launch(i18n::t!("tray.restore_pin").into_owned(), "restore_pin"),
            launch(
                i18n::t!("tray.screenshot_history").into_owned(),
                "screenshot_history",
            ),
            launch(i18n::t!("tray.pin_history").into_owned(), "pin_history"),
            #[cfg(target_os = "linux")]
            launch(i18n::t!("tray.unlock_pins").into_owned(), "unlock_pins"),
            MenuItem::separator(),
            launch(i18n::t!("tray.settings").into_owned(), "settings").shortcut("mod+,"),
            MenuItem::separator(),
            launch(i18n::t!("tray.quit").into_owned(), "quit").shortcut("mod+q"),
        ]);
    // On macOS a status item with an `onClick` leaves the menu to secondary
    // clicks; without one AppKit opens the menu on either mouse button, the
    // menu-bar convention there. Other desktops keep the primary-click
    // shortcut straight into a capture.
    #[cfg(not(target_os = "macos"))]
    let tray = tray.on_click(|_| launcher::launch_detached("capture"));
    let mut tray = tray;
    match image::load_from_memory_with_format(
        include_bytes!("../../../assets/app/shotori-64.png"),
        image::ImageFormat::Png,
    ) {
        Ok(img) => {
            tray = tray.icon(ImageSrc::rgba(
                img.width(),
                img.height(),
                img.into_rgba8().into_raw(),
            ))
        }
        Err(error) => eprintln!("[shotori] tray icon: {error}"),
    }
    desktop::set_tray(tray);
}

mod instance_lock {
    //! Single-instance guard for tray mode. `flock` semantics: the lock
    //! belongs to the open file description, so the kernel releases it on
    //! process exit — crash-safe, no stale PID file to clean up.

    use std::fs::File;
    use std::path::{Path, PathBuf};

    /// Lock file lives in XDG_RUNTIME_DIR — user-private tmpfs, cleared
    /// on logout — with the portable temp dir as a fallback.
    fn default_path() -> PathBuf {
        use ::system::{DirectoryBackend, System};
        System::runtime().join("shotori-tray.lock")
    }

    fn acquire_at(path: &Path) -> Option<File> {
        let lock = File::create(path).ok()?;
        // try_lock is an inherent File method in edition 2024 (the
        // FileExt import would be flagged unused).
        lock.try_lock().ok()?;
        Some(lock)
    }

    pub fn acquire() -> Option<File> {
        acquire_at(&default_path())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn temp_lock_path(name: &str) -> PathBuf {
            std::env::temp_dir().join(format!("shotori-test-{name}-{}.lock", std::process::id()))
        }

        #[test]
        fn second_acquire_fails_while_first_is_held() {
            let path = temp_lock_path("mutex");
            let first = acquire_at(&path).expect("first acquire must succeed");
            assert!(
                acquire_at(&path).is_none(),
                "a second lock on the same file must be refused"
            );
            // Dropping the holder must free the lock for the next caller.
            drop(first);
            assert!(acquire_at(&path).is_some(), "lock must free after drop");
            std::fs::remove_file(&path).ok();
        }

        #[test]
        fn independent_files_do_not_conflict() {
            let a = acquire_at(&temp_lock_path("a")).expect("lock a");
            let b = acquire_at(&temp_lock_path("b")).expect("lock b must be independent");
            drop((a, b));
        }
    }
}
