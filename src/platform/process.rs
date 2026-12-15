//! Lifetimes of external programs launched by Shotori.
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// A shell can fork instead of exec (dash running sleep, for example).
/// Only children started in their own group may use wait_group.
pub(crate) fn spawn_group(cmd: &mut Command) -> io::Result<Child> {
    cmd.process_group(0).spawn()
}

fn poll_exit(child: &mut Child, timeout: Duration) -> io::Result<Option<ExitStatus>> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Some(status));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(remaining.min(Duration::from_millis(15)));
    }
}

/// On failure stop helpers too, including any fallback dialog process.
pub(crate) fn wait_group(mut child: Child, timeout: Duration) -> io::Result<ExitStatus> {
    let error = match poll_exit(&mut child, timeout) {
        Ok(Some(status)) => return Ok(status),
        Ok(None) => io::Error::new(
            io::ErrorKind::TimedOut,
            format!("timed out after {timeout:?}"),
        ),
        Err(error) => error,
    };
    if let Some(group) = rustix::process::Pid::from_raw(child.id() as i32)
        && let Err(err) = rustix::process::kill_process_group(group, rustix::process::Signal::KILL)
        && err != rustix::io::Errno::SRCH
    {
        eprintln!("[shotori] stopping child group failed: {err}");
    }
    if let Err(err) = child.kill()
        && err.kind() != io::ErrorKind::InvalidInput
    {
        eprintln!("[shotori] stopping child failed: {err}");
    }
    if let Err(err) = child.wait() {
        eprintln!("[shotori] reaping child failed: {err}");
    }
    Err(error)
}

/// Some desktop handlers exec the viewer in place. Bound the launch
/// wait without killing a user's editor or an unsaved document.
pub(crate) fn open_target(target: impl AsRef<std::ffi::OsStr>) -> anyhow::Result<()> {
    let mut child = Command::new("xdg-open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()?;
    match poll_exit(&mut child, Duration::from_secs(5)) {
        Ok(Some(status)) => anyhow::ensure!(status.success(), "opener exited with {status}"),
        result => {
            crate::reap_child(child);
            result?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn group_timeout_closes_descendant_pipe() -> io::Result<()> {
        use std::io::Read;
        let mut child = spawn_group(
            Command::new("/bin/sh")
                .args(["-c", "sleep 10 & wait"])
                .stdout(Stdio::piped()),
        )?;
        let mut pipe = child.stdout.take().unwrap();
        assert_eq!(
            wait_group(child, Duration::from_millis(50))
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        let mut fds = [rustix::event::PollFd::new(
            &pipe,
            rustix::event::PollFlags::IN,
        )];
        assert_eq!(
            rustix::event::poll(&mut fds, Some(&Duration::from_secs(1).try_into().unwrap()))?,
            1
        );
        assert_eq!(pipe.read(&mut [0])?, 0);
        Ok(())
    }
}
