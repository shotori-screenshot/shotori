//! Capture guards survive until the last sample. An explicit restore and
//! a later drop must never run the exit command twice.
use crate::{ProcessBackend, System};
#[cfg(test)]
use platform::effects::CaptureRegion;
use platform::effects::{EffectsConfig, EffectsMode, EffectsScope};
use std::time::Duration;

/// Hard wall-clock cap for custom shell enter/exit commands so a hung user
/// hook never freezes capture startup or exit.
const CUSTOM_CMD_TIMEOUT: Duration = Duration::from_secs(3);

pub struct EffectsGuard {
    entered: bool,
    restore: Option<Box<dyn FnOnce() + Send>>,
}

impl EffectsGuard {
    pub fn noop() -> Self {
        Self {
            entered: false,
            restore: None,
        }
    }

    pub fn active(restore: impl FnOnce() + Send + 'static) -> Self {
        Self {
            entered: true,
            restore: Some(Box::new(restore)),
        }
    }

    pub fn is_active(&self) -> bool {
        self.entered
    }

    pub fn enter(
        scope: &EffectsScope,
        config: &EffectsConfig,
        auto: impl FnOnce(&EffectsScope) -> Self,
    ) -> Self {
        match config.mode {
            EffectsMode::Off => Self::noop(),
            EffectsMode::Auto => auto(scope),
            EffectsMode::Custom => enter_custom(
                scope,
                config.enter_command.as_deref(),
                config.exit_command.as_deref(),
            ),
        }
    }

    pub fn restore(&mut self) {
        if let Some(restore) = self.restore.take() {
            restore();
        }
    }
}

impl Drop for EffectsGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn enter_custom(
    scope: &EffectsScope,
    enter_cmd: Option<&str>,
    exit_cmd: Option<&str>,
) -> EffectsGuard {
    let env = scope.clone();
    let enter_cmd = enter_cmd.map(str::trim).filter(|s| !s.is_empty());
    let exit_cmd = exit_cmd.map(str::trim).filter(|s| !s.is_empty());

    let entered = if let Some(cmd) = enter_cmd {
        run_shell_command("enter", cmd, &env, CUSTOM_CMD_TIMEOUT);
        true
    } else {
        false
    };
    let mut guard = EffectsGuard {
        entered,
        restore: None,
    };
    if let Some(command) = exit_cmd {
        let command = command.to_owned();
        guard.restore = Some(Box::new(move || {
            run_shell_command("exit", &command, &env, CUSTOM_CMD_TIMEOUT);
        }));
    }
    guard
}

/// Run a user-supplied shell command with a bounded timeout.
/// Returns `true` when the command exited cleanly with status 0.
fn run_shell_command(phase: &str, script: &str, env: &EffectsScope, timeout: Duration) -> bool {
    let mut cmd = System::shell(script);
    let EffectsScope { output, rect } = env;
    cmd.env("SHOTORI_SCROLL_OUTPUT", output)
        .env("SHOTORI_SCROLL_X", rect.x.to_string())
        .env("SHOTORI_SCROLL_Y", rect.y.to_string())
        .env("SHOTORI_SCROLL_W", rect.width.to_string())
        .env("SHOTORI_SCROLL_H", rect.height.to_string());
    match crate::process::run(&mut cmd, crate::process::Input::None, 0, 4096, timeout) {
        Ok(output) if output.status.success() => return true,
        Ok(output) => eprintln!(
            "[shotori] scroll: {phase} command exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => eprintln!("[shotori] scroll: {phase} command failed: {error:#}"),
    }
    false
}

#[cfg(test)]
fn test_scope() -> EffectsScope {
    EffectsScope {
        output: "DP-1".into(),
        rect: CaptureRegion {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_restores_only_once() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let calls = Arc::new(AtomicUsize::new(0));
        let count = calls.clone();
        let cfg = EffectsConfig {
            mode: EffectsMode::Auto,
            ..EffectsConfig::off()
        };
        let mut guard = EffectsGuard::enter(&test_scope(), &cfg, |_| {
            EffectsGuard::active(move || {
                count.fetch_add(1, Ordering::Relaxed);
            })
        });
        assert!(guard.is_active());
        guard.restore();
        drop(guard);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}

// These scripts exercise POSIX shell syntax.
#[cfg(all(test, target_os = "linux"))]
mod shell_tests {
    use super::*;
    use std::time::Instant;
    fn enter(scope: &EffectsScope, cfg: &EffectsConfig) -> EffectsGuard {
        EffectsGuard::enter(scope, cfg, |_| unreachable!())
    }

    #[test]
    fn custom_commands_run_with_env_and_restore_exactly_once_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("events.log");
        let scope = EffectsScope {
            output: "DP-1".into(),
            rect: CaptureRegion {
                x: 12,
                y: 34,
                width: 560,
                height: 780,
            },
        };
        let cfg = EffectsConfig {
            mode: EffectsMode::Custom,
            enter_command: Some(format!(
                "echo \"enter:$SHOTORI_SCROLL_OUTPUT:$SHOTORI_SCROLL_X,$SHOTORI_SCROLL_Y,$SHOTORI_SCROLL_W,$SHOTORI_SCROLL_H\" >> '{}'",
                log.display()
            )),
            exit_command: Some(format!(
                "echo \"exit:$SHOTORI_SCROLL_OUTPUT\" >> '{}'",
                log.display()
            )),
        };

        let mut guard = enter(&scope, &cfg);
        assert!(guard.is_active());
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "enter:DP-1:12,34,560,780\n"
        );

        // Explicit restore + subsequent drop must run exit_command only once.
        guard.restore();
        drop(guard);
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "enter:DP-1:12,34,560,780\nexit:DP-1\n"
        );
    }

    #[test]
    fn off_mode_and_failing_custom_commands_never_panic() {
        let scope = test_scope();
        let off = EffectsConfig {
            mode: EffectsMode::Off,
            enter_command: Some("exit 1".into()),
            exit_command: Some("exit 1".into()),
        };
        let guard = enter(&scope, &off);
        assert!(!guard.is_active());
        drop(guard);

        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("restored");
        let failing_enter = EffectsConfig {
            mode: EffectsMode::Custom,
            enter_command: Some("echo oops >&2; exit 42".into()),
            exit_command: Some(format!("touch '{}'", marker.display())),
        };
        {
            let _guard = enter(&scope, &failing_enter);
        }
        assert!(
            marker.exists(),
            "exit_command must still run after a failing enter_command"
        );
    }

    #[test]
    fn hung_custom_command_is_killed_after_timeout() {
        let env = test_scope();
        let start = Instant::now();
        let ok = run_shell_command("test", "sleep 10", &env, Duration::from_millis(80));
        assert!(!ok);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "hung command must be killed promptly, took {:?}",
            start.elapsed()
        );
    }
}
