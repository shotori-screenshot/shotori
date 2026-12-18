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
    let mut dialog = rfd::FileDialog::new()
        .set_can_create_directories(true)
        .set_title(title.to_str().context("invalid dialog title")?);
    if !directory.is_empty() {
        dialog = dialog.set_directory(directory);
    }
    if !name.is_empty() {
        dialog = dialog.set_file_name(name.to_string_lossy());
    }
    while let Some(label) = args.next() {
        let extensions = args.next().context("missing filter extensions")?;
        let list: Vec<_> = extensions
            .to_str()
            .context("invalid extensions")?
            .split(',')
            .collect();
        dialog = dialog.add_filter(label.to_str().context("invalid filter label")?, &list);
    }
    let path = match mode.to_str() {
        Some("open") => dialog.pick_file(),
        Some("save") => dialog.save_file(),
        Some("folder") => dialog.pick_folder(),
        _ => anyhow::bail!("invalid dialog mode"),
    };
    if let Some(path) = path {
        UnixSystem::reply(&path)?;
    }
    Ok(())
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
