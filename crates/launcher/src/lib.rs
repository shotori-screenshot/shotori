//! Process launches shared by the tray and application windows.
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
