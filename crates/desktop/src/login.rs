//! User-scoped login items. Only the settings toggle changes the OS.
//! Bare invocations capture on Linux and Windows, so pass `tray` explicitly.
use anyhow::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Off,
    Enabled,
    RequiresApproval,
}

impl State {
    /// A pending item is still registered and can be removed.
    pub fn registered(self) -> bool {
        self != Self::Off
    }
}

pub use backend::state;

#[cfg(target_os = "macos")]
pub fn open_settings() {
    smappservice_rs::AppService::open_system_settings_login_items();
}

/// Save the preference only after registration succeeds. Restore the actual
/// registration on write failure, even if the file was already out of sync.
pub fn set_enabled(enabled: bool, save: impl FnOnce() -> Result<()>) -> Result<State> {
    update(enabled, save, state, backend::set)
}

fn update(
    enabled: bool,
    save: impl FnOnce() -> Result<()>,
    read: impl Fn() -> Result<State>,
    set: impl Fn(bool) -> Result<()>,
) -> Result<State> {
    let previous = read()?;
    let changed = previous.registered() != enabled;
    if changed && let Err(error) = set(enabled) {
        // Windows writes Run before StartupApproved. A failure in the
        // second write can still leave a new login item behind.
        if read().is_ok_and(|s| s.registered() == enabled)
            && let Err(rollback) = set(previous.registered())
        {
            anyhow::bail!("{error} (login item rollback failed: {rollback})");
        }
        return Err(error);
    }
    let result = read().and_then(|current| {
        anyhow::ensure!(current.registered() == enabled, "login item update failed");
        save()?;
        Ok(current)
    });
    if let Err(error) = &result
        && changed
        && let Err(rollback) = set(previous.registered())
    {
        anyhow::bail!("{error} (login item rollback failed: {rollback})");
    }
    result
}

#[cfg(target_os = "macos")]
mod backend {
    use super::*;
    use auto_launch::{AutoLaunch, MacOSLaunchMode};
    use smappservice_rs::{AppService, ServiceStatus, ServiceType};

    pub fn state() -> Result<State> {
        // AutoLaunch::is_enabled collapses revoked consent into "off".
        Ok(match AppService::new(ServiceType::MainApp).status() {
            ServiceStatus::Enabled => State::Enabled,
            ServiceStatus::RequiresApproval => State::RequiresApproval,
            ServiceStatus::NotRegistered | ServiceStatus::NotFound => State::Off,
        })
    }

    pub(super) fn set(enabled: bool) -> Result<()> {
        let empty: &[&str] = &[];
        let item = AutoLaunch::new("", "", MacOSLaunchMode::SMAppService, empty, empty, "");
        if enabled {
            item.enable()?
        } else {
            item.disable()?
        }
        Ok(())
    }
}

#[cfg(windows)]
mod backend {
    use super::*;
    use anyhow::Context;
    use auto_launch::{AutoLaunch, WindowsEnableMode};
    use windows_registry::CURRENT_USER;

    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const NAME: &str = "Shotori";
    const FILE_NOT_FOUND: i32 = 0x80070002_u32 as i32;

    pub fn state() -> Result<State> {
        match CURRENT_USER.open(RUN).and_then(|key| key.get_string(NAME)) {
            Ok(_) => Ok(State::Enabled),
            Err(error) if error.code().0 == FILE_NOT_FOUND => Ok(State::Off),
            Err(error) => Err(error.into()),
        }
    }

    pub(super) fn set(enabled: bool) -> Result<()> {
        if enabled {
            let exe = std::env::current_exe()?;
            let exe = exe.to_str().context("invalid executable path")?;
            AutoLaunch::new(NAME, exe, WindowsEnableMode::CurrentUser, &["tray"]).enable()?;
        } else {
            // auto-launch 0.6 tries HKLM first even in CurrentUser mode.
            CURRENT_USER
                .options()
                .write()
                .open(RUN)?
                .remove_value(NAME)?;
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod backend {
    use super::*;
    use anyhow::Context;
    use std::{
        fs,
        io::Write,
        path::{Path, PathBuf},
    };

    fn entry() -> Result<PathBuf> {
        // auto-launch 0.6 hardcodes ~/.config even with XDG_CONFIG_HOME.
        Ok(dirs::config_dir()
            .context("missing XDG config directory")?
            .join("autostart/top.mengh04.shotori.tray.desktop"))
    }

    pub fn state() -> Result<State> {
        Ok(if entry()?.try_exists()? {
            State::Enabled
        } else {
            State::Off
        })
    }

    pub(super) fn set(enabled: bool) -> Result<()> {
        let path = entry()?;
        if enabled {
            install(&path, &std::env::current_exe()?)
        } else {
            Ok(fs::remove_file(path)?)
        }
    }

    pub(super) fn install(path: &Path, exe: &Path) -> Result<()> {
        let exe = exe.to_str().context("invalid executable path")?;
        anyhow::ensure!(!exe.contains(char::is_control), "invalid executable path");
        // Desktop Entry string escapes are decoded before Exec quoting.
        let mut quoted = String::new();
        for c in exe.chars() {
            match c {
                '\\' => quoted.push_str(r"\\\\"),
                '"' | '$' | '`' => {
                    quoted.push_str(r"\\");
                    quoted.push(c);
                }
                '%' => quoted.push_str("%%"),
                _ => quoted.push(c),
            }
        }
        let parent = path.parent().context("invalid autostart directory")?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        writeln!(
            file,
            "[Desktop Entry]\nType=Application\nName=Shotori\nExec=\"{quoted}\" tray\nTerminal=false"
        )?;
        file.persist(path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn pending_consent_stays_registered_until_explicit_removal() {
        let state = Cell::new(State::Off);
        let set = |enabled| {
            state.set(if enabled {
                State::RequiresApproval
            } else {
                State::Off
            });
            Ok(())
        };
        assert_eq!(
            update(true, || Ok(()), || Ok(state.get()), set).unwrap(),
            State::RequiresApproval
        );
        update(
            true,
            || Ok(()),
            || Ok(state.get()),
            |_| panic!("duplicate registration"),
        )
        .unwrap();
        update(false, || Ok(()), || Ok(state.get()), set).unwrap();
        assert_eq!(state.get(), State::Off);
    }

    #[test]
    fn failed_save_restores_registration_and_failed_registration_skips_save() {
        for previous in [State::Off, State::Enabled] {
            let current = Cell::new(previous);
            let result = update(
                !previous.registered(),
                || anyhow::bail!("save"),
                || Ok(current.get()),
                |enabled| {
                    current.set(if enabled { State::Enabled } else { State::Off });
                    Ok(())
                },
            );
            assert_eq!(result.unwrap_err().to_string(), "save");
            assert_eq!(current.get(), previous);
        }
        assert!(
            update(
                true,
                || panic!("unexpected save"),
                || Ok(State::Off),
                |_| anyhow::bail!("denied")
            )
            .is_err()
        );
    }

    #[test]
    fn partial_registration_is_undone_before_reporting_the_error() {
        let state = Cell::new(State::Off);
        let result = update(
            true,
            || panic!("unexpected save"),
            || Ok(state.get()),
            |enabled| {
                if enabled {
                    state.set(State::Enabled);
                    anyhow::bail!("access denied");
                }
                state.set(State::Off);
                Ok(())
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "access denied");
        assert_eq!(state.get(), State::Off);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn xdg_entry_quotes_the_executable_and_starts_the_tray() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir
            .path()
            .join("autostart/top.mengh04.shotori.tray.desktop");
        backend::install(&path, r#"/opt/My App/$x%f/"shotori"#.as_ref()).unwrap();
        let entry = std::fs::read_to_string(&path).unwrap();
        assert!(
            entry
                .lines()
                .any(|line| line == r#"Exec="/opt/My App/\\$x%%f/\\"shotori" tray"#)
        );
        assert!(backend::install(&path, "/bad\nExec=other".as_ref()).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), entry);
    }
}
