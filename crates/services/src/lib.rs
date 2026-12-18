//! Desktop exits and process handoffs shared by application windows.
use ::platform::system::{ProcessBackend, System};
use i18n::_rust_i18n_try_translate;
pub mod clipboard;
pub mod custom_action;
pub mod notify;
pub mod ocr;
pub mod save_dialog;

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

pub use ::platform::reap_child;

/// Hand a file path or URL to the session (xdg-open) — the config
/// editor buttons and the About page's links share this. Reaped on a
/// plain thread so the UI never blocks and no zombie lingers.
/// Failures surface as a notification — the click has no other
/// natural error surface, and a silent no-op reads as broken.
pub fn open_external(target: impl Into<std::ffi::OsString>) {
    let target = target.into();
    std::thread::spawn(move || {
        let Err(detail) = System::open_target(target) else {
            return;
        };
        crate::notify::send(
            i18n::t!("settings.general.open_failed.title").as_ref(),
            i18n::t!(
                "settings.general.open_failed.body",
                error = detail.to_string()
            )
            .as_ref(),
        );
    });
}
