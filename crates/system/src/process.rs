//! Drain all pipes concurrently, retaining bounded prefixes. A descendant
//! holding an inherited pipe must not extend the group deadline.
use crate::{ProcessBackend, System};
use anyhow::Context;
use std::{
    io::{Read, Write},
    process::{Command, Output, Stdio},
    time::Duration,
};

pub enum Input {
    None,
    Required(Vec<u8>),
    /// The command can consume a file path instead.
    Optional(Vec<u8>),
}

pub fn run(
    cmd: &mut Command,
    input: Input,
    stdout_limit: usize,
    stderr_limit: usize,
    timeout: Duration,
) -> anyhow::Result<Output> {
    cmd.stdin(if matches!(input, Input::None) {
        Stdio::null()
    } else {
        Stdio::piped()
    })
    .stdout(if stdout_limit == 0 {
        Stdio::null()
    } else {
        Stdio::piped()
    })
    .stderr(Stdio::piped());
    let mut child = System::spawn_group(cmd)?;
    let workers = (|| -> std::io::Result<_> {
        let stdin = child
            .stdin
            .take()
            .map(|mut pipe| {
                std::thread::Builder::new().spawn(move || {
                    let optional = matches!(input, Input::Optional(_));
                    let bytes = match input {
                        Input::None => return Ok(()),
                        Input::Required(bytes) | Input::Optional(bytes) => bytes,
                    };
                    match pipe.write_all(&bytes) {
                        Err(e) if optional && e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
                        result => result.context("writing command stdin"),
                    }
                })
            })
            .transpose()?;
        let stdout = child
            .stdout
            .take()
            .map(|pipe| std::thread::Builder::new().spawn(move || read_bounded(pipe, stdout_limit)))
            .transpose()?;
        let stderr = child
            .stderr
            .take()
            .map(|pipe| std::thread::Builder::new().spawn(move || read_bounded(pipe, stderr_limit)))
            .transpose()?;
        Ok((stdin, stdout, stderr))
    })();
    let (stdin, stdout, stderr) = match workers {
        Ok(handles) => handles,
        Err(error) => {
            // No reader can service the remaining pipes. Reap the group now.
            if let Err(stop) = System::wait_group_with_io(child, Duration::ZERO, || false)
                && stop.kind() != std::io::ErrorKind::TimedOut
            {
                eprintln!("[shotori] stopping child after thread failure: {stop}");
            }
            return Err(error.into());
        }
    };
    let status = System::wait_group_with_io(child, timeout, || {
        stdin.as_ref().is_none_or(|h| h.is_finished())
            && stdout.as_ref().is_none_or(|h| h.is_finished())
            && stderr.as_ref().is_none_or(|h| h.is_finished())
    })?;
    let input = stdin.map(join_pipe).transpose();
    let stdout = stdout.map(join_pipe).transpose();
    let stderr = join_pipe(stderr.context("missing command stderr")?)?;
    // A rejected payload can break stdin. Prefer the child's diagnostic.
    if status.success() {
        input?;
    }
    Ok(Output {
        status,
        stdout: stdout?.unwrap_or_default(),
        stderr,
    })
}

fn join_pipe<T>(handle: std::thread::JoinHandle<anyhow::Result<T>>) -> anyhow::Result<T> {
    handle
        .join()
        .map_err(|_| anyhow::anyhow!("command pipe worker panicked"))?
}

fn read_bounded<R: Read>(mut reader: R, cap: usize) -> anyhow::Result<Vec<u8>> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = reader.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        let room = cap.saturating_sub(buf.len());
        if room > 0 {
            buf.extend_from_slice(&chunk[..n.min(room)]);
        }
        // Keep draining until EOF so the child never blocks on SIGPIPE/EAGAIN.
    }
    Ok(buf)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    #[test]
    fn large_pipes_are_drained_past_the_retained_prefix() {
        let mut cmd = System::shell("head -c 2097152 /dev/zero >&2 && cat");
        let output = run(
            &mut cmd,
            Input::Required(vec![42; 2097152]),
            32,
            64,
            Duration::from_secs(3),
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(output.stderr, vec![0; 64]);
        assert_eq!(output.stdout, vec![42; 32]);
    }
}
