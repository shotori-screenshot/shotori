//! Picker child transport. Preserve arbitrary filesystem bytes in the reply file.

use crate::system::{DialogBackend, ProcessBackend, System};
use anyhow::ensure;
use std::{
    ffi::OsString,
    io::{Read, Seek, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

impl DialogBackend for System {
    fn request(cmd: &mut Command, timeout: Duration) -> anyhow::Result<Option<PathBuf>> {
        // An anonymous file avoids pipe capacity and EOF dependencies on
        // descendants of a portal fallback such as zenity.
        let mut reply = tempfile::tempfile()?;
        cmd.stdin(Stdio::null()).stdout(reply.try_clone()?);
        let child = System::spawn_group(cmd)?;
        let status = System::wait_group(child, timeout)?;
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
            System::request(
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
        let error = System::request(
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
