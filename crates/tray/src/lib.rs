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
        install_tray(&Default::default(), &Default::default());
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
        // Read the bindings inside the effect so the menu shortcut hints
        // refresh whenever a global key changes, not only on language or
        // registration-failure updates.
        #[cfg(any(windows, target_os = "macos"))]
        let keys = bindings.get();
        #[cfg(target_os = "linux")]
        let keys = Default::default();
        install_tray(&unavailable, &keys);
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

/// A Shotori canonical chord (`"ctrl-alt-p"`) as an NSH menu keystroke
/// (`"mod+alt+p"`). The tray's global keys register `ctrl` as Command on
/// macOS (`CmdOrCtrl`), so the menu hint reads `mod` there and `ctrl`
/// elsewhere; `alt`, `shift` and `super` map to the NSH names, and the
/// `-` separators become `+`. `fn` has no NSH equivalent and yields `None`.
fn menu_keystroke(chord: &str) -> Option<String> {
    let parsed = actions::parse_keystroke(chord).ok()?;
    let m = parsed.modifiers;
    if m.function {
        return None;
    }
    let mut parts = Vec::new();
    if m.control {
        parts.push(if cfg!(target_os = "macos") {
            "mod"
        } else {
            "ctrl"
        });
    }
    if m.alt {
        parts.push("alt");
    }
    if m.platform {
        parts.push("cmd");
    }
    if m.shift {
        parts.push("shift");
    }
    parts.push(&parsed.key);
    Some(parts.join("+"))
}

// Registration completes asynchronously. A failure belongs to the exact
// chord we tried, and must not become an active menu accelerator or mark a
// newer binding unavailable. Settings and Quit keep their local defaults.
fn menu_binding<'a>(
    configured: Option<&'a str>,
    failed: Option<&str>,
    default: &str,
) -> (String, Option<&'a str>) {
    if let Some(chord) = configured.filter(|chord| !chord.is_empty()) {
        if failed == Some(chord) {
            return (default.to_owned(), Some(chord));
        }
        if let Some(shortcut) = menu_keystroke(chord) {
            return (shortcut, None);
        }
    }
    (default.to_owned(), None)
}

fn install_tray(
    unavailable: &std::collections::BTreeMap<String, String>,
    keys: &std::collections::BTreeMap<String, String>,
) {
    let launch = |label: String, id: &'static str, default: &str| {
        let (keystroke, failed) = menu_binding(
            keys.get(id).map(String::as_str),
            unavailable.get(id).map(String::as_str),
            default,
        );
        let label = if let Some(chord) = failed {
            i18n::t!(
                "tray.unavailable",
                action = label,
                keys = actions::pretty_keystroke(chord)
            )
            .into_owned()
        } else {
            label
        };
        let item = MenuItem::new(label).on_select(move || invoke(id));
        if keystroke.is_empty() {
            item
        } else {
            item.shortcut(&keystroke)
        }
    };
    // NSH menu shortcuts reach every backend (macOS NSMenuItem key
    // equivalents, GTK accelerators on Linux) and each platform lays them
    // out on the trailing edge of the row; they are menu accelerators,
    // independent of the resident application's global hotkeys.
    let tray = desktop::tray()
        .tooltip(i18n::t!("tray.tooltip").into_owned())
        .menu([
            launch(i18n::t!("tray.screenshot").into_owned(), "capture", ""),
            launch(
                i18n::t!("tray.pin_clipboard").into_owned(),
                "pin_clipboard",
                "",
            ),
            launch(i18n::t!("tray.restore_pin").into_owned(), "restore_pin", ""),
            launch(
                i18n::t!("tray.screenshot_history").into_owned(),
                "screenshot_history",
                "",
            ),
            launch(i18n::t!("tray.pin_history").into_owned(), "pin_history", ""),
            #[cfg(target_os = "linux")]
            launch(i18n::t!("tray.unlock_pins").into_owned(), "unlock_pins", ""),
            MenuItem::separator(),
            launch(i18n::t!("tray.settings").into_owned(), "settings", "mod+,"),
            MenuItem::separator(),
            launch(i18n::t!("tray.quit").into_owned(), "quit", "mod+q"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unavailable_global_shortcuts_only_label_the_failed_binding() {
        let failed = Some("alt-p");
        assert_eq!(menu_binding(failed, failed, ""), (String::new(), failed));
        assert_eq!(
            menu_binding(failed, failed, "mod+,"),
            ("mod+,".into(), failed)
        );
        assert_eq!(
            menu_binding(Some("alt-o"), failed, ""),
            ("alt+o".into(), None)
        );
        assert_eq!(
            menu_binding(Some(""), failed, "mod+q"),
            ("mod+q".into(), None)
        );
    }

    #[test]
    fn menu_keystroke_maps_chords_to_nsh_syntax() {
        // The tray registers `ctrl` as Command on macOS, so the hint
        // reads `mod` there; other platforms keep `ctrl`.
        let ctrl = if cfg!(target_os = "macos") {
            "mod"
        } else {
            "ctrl"
        };
        assert_eq!(
            menu_keystroke("ctrl-alt-a").as_deref(),
            Some(format!("{ctrl}+alt+a").as_str())
        );
        assert_eq!(menu_keystroke("f8").as_deref(), Some("f8"));
        assert_eq!(
            menu_keystroke("ctrl-shift-7").as_deref(),
            Some(format!("{ctrl}+shift+7").as_str())
        );
        // `fn` has no NSH menu equivalent, so it shows no accelerator.
        assert_eq!(menu_keystroke("fn-a"), None);
    }
}
