//! Picker child transport. Preserve arbitrary filesystem bytes in the reply file.

use crate::UnixSystem;
use anyhow::{Context, ensure};
use platform::system::{DialogBackend, DialogKind, DialogRequest, ProcessBackend};

use std::{
    ffi::OsString,
    io::{Read, Seek, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

const PICKER_ARG: &str = "--file-dialog";

impl DialogBackend for UnixSystem {
    fn pick(request: DialogRequest<'_>, timeout: Duration) -> anyhow::Result<Option<PathBuf>> {
        let mode = match request.kind {
            DialogKind::Open => "open",
            DialogKind::Save => "save",
            DialogKind::Folder => "folder",
        };
        let mut cmd = Command::new(std::env::current_exe()?);
        cmd.arg(PICKER_ARG)
            .arg(mode)
            .arg(request.title)
            .arg(request.directory.unwrap_or_else(|| Path::new("")))
            .arg(request.name);
        for (label, extensions) in request.filters {
            cmd.arg(label).arg(extensions.join(","));
        }
        Self::request(&mut cmd, timeout)
    }

    fn dialog_helper(arg: Option<&std::ffi::OsStr>) -> Option<anyhow::Result<()>> {
        (arg == Some(std::ffi::OsStr::new(PICKER_ARG))).then(picker_main)
    }
}

fn picker_main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(2);
    let mode = args.next().context("missing dialog mode")?;
    let title = args.next().context("missing dialog title")?;
    let directory = args.next().context("missing dialog directory")?;
    let name = args.next().context("missing dialog filename")?;
    let title = title.to_str().context("invalid dialog title")?;
    let directory = (!directory.is_empty()).then(|| Path::new(&directory));
    let name = name.to_string_lossy();
    let mut filters = Vec::new();
    while let Some(label) = args.next() {
        let extensions = args.next().context("missing filter extensions")?;
        filters.push((
            label.into_string().ok().context("invalid filter label")?,
            extensions
                .into_string()
                .ok()
                .context("invalid extensions")?,
        ));
    }
    let native = || {
        let mut dialog = rfd::FileDialog::new()
            .set_can_create_directories(true)
            .set_title(title);
        if let Some(dir) = directory {
            dialog = dialog.set_directory(dir);
        }
        if !name.is_empty() {
            dialog = dialog.set_file_name(name.as_ref());
        }
        for (label, extensions) in &filters {
            dialog = dialog.add_filter(label, &extensions.split(',').collect::<Vec<_>>());
        }
        dialog
    };
    let path = match mode.to_str() {
        Some("open") => native().pick_file(),
        #[cfg(target_os = "linux")]
        Some("save") => linux_save(title, directory, &name, &filters)?,
        #[cfg(not(target_os = "linux"))]
        Some("save") => native().save_file(),
        Some("folder") => native().pick_folder(),
        _ => anyhow::bail!("invalid dialog mode"),
    };
    if let Some(path) = path {
        UnixSystem::reply(&path)?;
    }
    Ok(())
}

// rfd returns None for both cancellation and a failed fallback. Only
// cancellation authorizes the caller to discard a finished recording.
#[cfg(target_os = "linux")]
fn linux_save(
    title: &str,
    directory: Option<&Path>,
    name: &str,
    filters: &[(String, String)],
) -> anyhow::Result<Option<PathBuf>> {
    use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
    let mut portal = SelectedFiles::save_file()
        .title(title)
        .current_folder::<&Path>(directory)?
        .current_name((!name.is_empty()).then_some(name));
    let mut zenity = Command::new("zenity");
    zenity.args([
        "--file-selection",
        "--save",
        "--confirm-overwrite",
        "--title",
        title,
    ]);
    if let Some(dir) = directory {
        zenity.current_dir(dir);
    }
    if !name.is_empty() {
        zenity.args(["--filename", name]);
    }
    for (label, extensions) in filters {
        let mut filter = FileFilter::new(label);
        let mut spec = format!("{label} |");
        for ext in extensions.split(',') {
            let glob = if matches!(ext, "" | "*") {
                "*".into()
            } else {
                format!("*.{ext}")
            };
            filter = filter.glob(&glob);
            spec.push(' ');
            spec.push_str(&glob);
        }
        portal = portal.filter(filter);
        zenity.arg("--file-filter").arg(spec);
    }
    let reply = futures_lite::future::block_on(portal.send()).and_then(|r| r.response());
    save_reply(reply, &mut zenity)
}

#[cfg(target_os = "linux")]
fn save_reply(
    reply: ashpd::Result<ashpd::desktop::file_chooser::SelectedFiles>,
    zenity: &mut Command,
) -> anyhow::Result<Option<PathBuf>> {
    use ashpd::{Error, PortalError, desktop::ResponseError};
    match reply {
        Ok(files) => {
            let [uri] = files.uris() else {
                anyhow::bail!("expected one save destination")
            };
            Ok(Some(save_path(uri.as_str())?))
        }
        Err(
            Error::Response(ResponseError::Cancelled) | Error::Portal(PortalError::Cancelled(_)),
        ) => Ok(None),
        Err(error @ Error::Response(_)) => Err(error.into()),
        Err(error) => {
            // GTK startup failures and Cancel both default to exit 1. Give
            // explicit dismissal its own code, independent of stderr locale.
            const CANCEL: i32 = 95;
            let result = zenity
                .env("ZENITY_CANCEL", CANCEL.to_string())
                .env("ZENITY_ESC", CANCEL.to_string())
                .env_remove("ZENITY_ERROR")
                .output()
                .with_context(|| format!("launching zenity after {error}"))?;
            let path = result.stdout.strip_suffix(b"\n").unwrap_or(&result.stdout);
            if result.status.code() == Some(CANCEL) && path.is_empty() {
                return Ok(None);
            }
            ensure!(
                result.status.success() && !path.is_empty(),
                "after {error}, zenity returned {}: {}",
                result.status,
                String::from_utf8_lossy(&result.stderr)
            );
            Ok(Some(PathBuf::from(std::ffi::OsStr::from_bytes(path))))
        }
    }
}

#[cfg(target_os = "linux")]
fn save_path(uri: &str) -> anyhow::Result<PathBuf> {
    ensure!(uri.starts_with("file:/"), "expected an absolute file URI");
    let url = url::Url::parse(uri)?;
    ensure!(
        url.query().is_none() && url.fragment().is_none(),
        "expected a file URI"
    );
    url.to_file_path()
        .map_err(|_| anyhow::anyhow!("expected a local path"))
}

impl UnixSystem {
    fn request(cmd: &mut Command, timeout: Duration) -> anyhow::Result<Option<PathBuf>> {
        // An anonymous file avoids pipe capacity and EOF dependencies on
        // descendants of a portal fallback such as zenity.
        let mut reply = tempfile::tempfile()?;
        cmd.stdin(Stdio::null()).stdout(reply.try_clone()?);
        let child = UnixSystem::spawn_group(cmd)?;
        let status = UnixSystem::wait_group(child, timeout)?;
        ensure!(status.success(), "file picker exited with {status}");
        reply.rewind()?;
        let mut bytes = Vec::new();
        reply.take(65537).read_to_end(&mut bytes)?;
        if bytes.is_empty() {
            return Ok(None);
        }
        ensure!(
            bytes.len() <= 65536 && !bytes.contains(&0),
            "invalid picker response"
        );
        let path = PathBuf::from(OsString::from_vec(bytes));
        ensure!(
            path.is_absolute(),
            "file picker did not return an absolute path"
        );
        Ok(Some(path))
    }

    fn reply(path: &Path) -> std::io::Result<()> {
        let mut out = std::io::stdout().lock();
        out.write_all(path.as_os_str().as_bytes())?;
        out.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn portal_cancel_never_launches_a_second_picker() -> anyhow::Result<()> {
        use ashpd::{Error, PortalError, desktop::ResponseError};
        let mut missing = Command::new("/missing/zenity");
        for cancel in [
            Error::Response(ResponseError::Cancelled),
            Error::Portal(PortalError::Cancelled(String::new())),
        ] {
            assert_eq!(save_reply(Err(cancel), &mut missing)?, None);
        }
        assert!(save_reply(Err(Error::NoResponse), &mut missing).is_err());
        let mut command = Command::new("/bin/sh");
        let fallback = command.args(["-c", r#"exit "$ZENITY_CANCEL""#]);
        assert!(save_reply(Err(Error::Response(ResponseError::Other)), fallback).is_err());
        assert!(save_reply(Ok(Default::default()), fallback).is_err());
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fallback_distinguishes_cancel_from_startup_failure() -> anyhow::Result<()> {
        let run = |script: &str| {
            save_reply(
                Err(ashpd::Error::NoResponse),
                Command::new("/bin/sh").args(["-c", script]),
            )
        };
        assert_eq!(run(r#"exit "$ZENITY_CANCEL""#)?, None);
        assert_eq!(run(r#"echo warning >&2; exit "$ZENITY_ESC""#)?, None);
        assert_eq!(
            run(r"printf '/tmp/test\377\n'")?
                .unwrap()
                .as_os_str()
                .as_bytes(),
            b"/tmp/test\xff"
        );
        for failure in [
            "exit 0",
            "exit 255",
            r#"printf /tmp/fail; exit "$ZENITY_CANCEL""#,
            "exit 1",
            "echo 'Failed to open display' >&2; exit 1",
        ] {
            assert!(run(failure).is_err());
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn portal_save_requires_an_absolute_local_file() -> anyhow::Result<()> {
        assert_eq!(
            save_path("file:///tmp/a%20b%FF")?.as_os_str().as_bytes(),
            b"/tmp/a b\xff"
        );
        for uri in [
            "file:relative",
            "file://remote/tmp/a",
            "https://localhost/tmp/a",
            "file:///tmp/a?arg=1",
        ] {
            assert!(save_path(uri).is_err());
        }
        Ok(())
    }

    #[test]
    fn picker_handles_cancel_non_utf8_failure_and_timeout() -> anyhow::Result<()> {
        let run = |script: &str| {
            UnixSystem::request(
                Command::new("/bin/sh").args(["-c", script]),
                Duration::from_secs(1),
            )
        };
        assert_eq!(run("exit 0")?, None);
        assert_eq!(
            run(r"printf '/tmp/test\377'")?
                .unwrap()
                .as_os_str()
                .as_bytes(),
            b"/tmp/test\xff"
        );
        assert!(run("printf relative").is_err());
        assert!(run("printf /tmp/fail; exit 1").is_err());
        let error = UnixSystem::request(
            Command::new("/bin/sh").args(["-c", "printf /tmp/late; sleep 10"]),
            Duration::from_millis(50),
        )
        .unwrap_err();
        assert_eq!(
            error.downcast_ref::<std::io::Error>().unwrap().kind(),
            std::io::ErrorKind::TimedOut
        );
        Ok(())
    }
}
