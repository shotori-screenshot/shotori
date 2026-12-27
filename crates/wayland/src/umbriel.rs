//! Umbriel IPC shared by window discovery and scroll effects.
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde_json::Value;

pub(crate) fn socket_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("UMBRIEL_SOCKET").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    // Launchers can inherit WAYLAND_DISPLAY without the compositor's
    // private variables. Only advertise a real socket for this display.
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")?;
    let display = std::env::var("WAYLAND_DISPLAY").ok()?;
    default_socket(Path::new(&runtime), &display)
}

fn default_socket(runtime: &Path, display: &str) -> Option<PathBuf> {
    if display.is_empty() || display.contains('/') || !runtime.is_absolute() {
        return None;
    }
    let path = runtime.join(format!("umbriel-{display}.sock"));
    path.metadata()
        .ok()?
        .file_type()
        .is_socket()
        .then_some(path)
}

pub(crate) fn current_desktop() -> bool {
    std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktop| {
        desktop
            .split(':')
            .any(|name| name.eq_ignore_ascii_case("umbriel"))
    })
}

/// Umbriel 1.1 closes its connection after a single reply. Keep the
/// envelope so callers can distinguish a rejection from a lost reply.
pub(crate) fn request(
    path: &Path,
    command: &str,
    args: &[&str],
    deadline: Instant,
) -> Option<Value> {
    let stream = UnixStream::connect(path).ok()?;
    exchange(stream, command, args, deadline)
}

fn exchange(
    mut stream: UnixStream,
    command: &str,
    args: &[&str],
    deadline: Instant,
) -> Option<Value> {
    let remaining = || deadline.checked_duration_since(Instant::now());
    stream.set_write_timeout(Some(remaining()?)).ok()?;
    let mut message = serde_json::json!({"cmd":command});
    if !args.is_empty() {
        message["args"] = serde_json::json!(args);
    }
    let mut bytes = serde_json::to_vec(&message).ok()?;
    bytes.push(b'\n');
    stream.write_all(&bytes).ok()?;

    // Don't wait for EOF. Bound both the line size and the time a slow
    // peer can keep this worker alive by trickling partial replies.
    let mut reader = BufReader::new(stream);
    let mut reply = Vec::new();
    loop {
        reader.get_ref().set_read_timeout(Some(remaining()?)).ok()?;
        let chunk = reader.fill_buf().ok()?;
        if chunk.is_empty() {
            return None;
        }
        let end = chunk.iter().position(|&b| b == b'\n');
        let n = end.unwrap_or(chunk.len());
        if reply.len() + n > 1 << 20 {
            return None;
        }
        reply.extend_from_slice(&chunk[..n]);
        if end.is_some() {
            return serde_json::from_slice(&reply).ok();
        }
        reader.consume(n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::time::Duration;

    #[test]
    fn reads_one_line_without_waiting_for_eof_and_rejects_truncation() {
        for (reply, valid) in [("{\"ok\":null}\n", true), ("{\"ok\":null}", false)] {
            let (client, mut server) = UnixStream::pair().unwrap();
            server.write_all(reply.as_bytes()).unwrap();
            if !valid {
                server.shutdown(std::net::Shutdown::Write).unwrap();
            }
            let got = exchange(
                client,
                "config-unset",
                &["window_rule"],
                Instant::now() + Duration::from_secs(1),
            );
            assert_eq!(got.is_some(), valid);
            let mut command = String::new();
            BufReader::new(server).read_line(&mut command).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&command).unwrap(),
                serde_json::json!({"cmd":"config-unset","args":["window_rule"]})
            );
        }
    }

    #[test]
    fn fallback_requires_a_socket_for_this_display() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("umbriel-wayland-0.sock");
        let _listener = UnixListener::bind(&path).unwrap();
        assert_eq!(default_socket(dir.path(), "wayland-0"), Some(path));
        std::fs::write(dir.path().join("umbriel-wayland-1.sock"), []).unwrap();
        assert!(default_socket(dir.path(), "wayland-1").is_none());
        assert!(default_socket(dir.path(), "wayland-2").is_none());
    }
}
