//! One private socket per display and channel. Preserve the lock inode
//! when recovering a stale socket to avoid concurrent owners.
use platform::ipc::{Channel, Listener, Stream};
use std::{
    fs::{File, OpenOptions},
    hash::{Hash, Hasher},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

/// Keep the lock inode stable. Only the elected owner may unlink a stale
/// socket, and removal must happen before releasing the lock.
struct Ownership {
    socket: PathBuf,
    identity: (u64, u64),
    _lock: File,
}

impl Drop for Ownership {
    fn drop(&mut self) {
        // The endpoint may have been replaced while the owner was alive.
        if let Ok(meta) = std::fs::symlink_metadata(&self.socket)
            && meta.file_type().is_socket()
            && (meta.dev(), meta.ino()) == self.identity
            && let Err(error) = std::fs::remove_file(&self.socket)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("[shotori] removing session socket: {error}");
        }
    }
}

struct Server {
    listener: UnixListener,
    timeout: Duration,
    _ownership: Ownership,
}

impl Listener for Server {
    fn try_accept(&self) -> anyhow::Result<Option<Box<dyn Stream>>> {
        match self.listener.accept() {
            Ok((stream, _)) => {
                let timeout = self.timeout;
                stream.set_read_timeout(Some(timeout))?;
                stream.set_write_timeout(Some(timeout))?;
                Ok(Some(Box::new(stream)))
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
}

pub(crate) fn endpoint(name: &str) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "invalid channel name"
    );

    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .ok_or_else(|| anyhow::anyhow!("XDG_RUNTIME_DIR is not set"))?;
    let directory = PathBuf::from(runtime).join(format!("shotori-{name}"));
    match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.into()),
    }
    let metadata = std::fs::symlink_metadata(&directory)?;
    let uid = std::fs::metadata("/proc/self")?.uid();
    anyhow::ensure!(
        metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0,
        "session runtime directory must be private and owned by this user"
    );
    let display = std::env::var_os("WAYLAND_DISPLAY")
        .ok_or_else(|| anyhow::anyhow!("WAYLAND_DISPLAY is not set"))?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    display.hash(&mut hash);
    Ok(directory.join(format!("{:016x}.sock", hash.finish())))
}

fn connect_to_owner(socket: &Path, timeout: Duration) -> anyhow::Result<UnixStream> {
    let mut connection = None;
    for _ in 0..40 {
        match UnixStream::connect(socket) {
            Ok(stream) => {
                connection = Some(stream);
                break;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
                ) =>
            {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => return Err(error.into()),
        }
    }
    let stream = connection
        .ok_or_else(|| anyhow::anyhow!("session owner is starting or closing; try again"))?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    Ok(stream)
}

pub fn connect_at(socket: &Path, timeout: Duration) -> anyhow::Result<Option<Box<dyn Stream>>> {
    let lock = match OpenOptions::new()
        .read(true)
        .write(true)
        .open(socket.with_extension("lock"))
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    match lock.try_lock() {
        Ok(()) => Ok(None),
        Err(std::fs::TryLockError::WouldBlock) => {
            Ok(Some(Box::new(connect_to_owner(socket, timeout)?)))
        }
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

pub fn bind_or_join_at(socket: &Path, timeout: Duration) -> anyhow::Result<Channel> {
    let lock_path = socket.with_extension("lock");
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)?;
    match lock.try_lock() {
        Ok(()) => {
            // Only a socket can be stale. Never delete a file or symlink that
            // happens to share the endpoint name.
            match std::fs::symlink_metadata(socket) {
                Ok(metadata) => {
                    anyhow::ensure!(
                        metadata.file_type().is_socket(),
                        "unexpected session endpoint"
                    );
                    std::fs::remove_file(socket)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
            let listener = UnixListener::bind(socket)?;
            let meta = std::fs::symlink_metadata(socket)?;
            let ownership = Ownership {
                identity: (meta.dev(), meta.ino()),
                socket: socket.to_owned(),
                _lock: lock,
            };
            listener.set_nonblocking(true)?;
            Ok(Channel::Owner(Box::new(Server {
                listener,
                timeout,
                _ownership: ownership,
            })))
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            Ok(Channel::Peer(Box::new(connect_to_owner(socket, timeout)?)))
        }
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_path_components() {
        for name in ["", "..", "a/b", "a.b"] {
            assert!(endpoint(name).is_err());
        }
    }
    #[test]
    fn discovery_never_binds_and_claiming_preserves_foreign_files() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let timeout = Duration::from_millis(100);
        assert!(connect_at(&socket, timeout).unwrap().is_none());
        assert!(!socket.with_extension("lock").exists());
        std::fs::write(&socket, b"keep").unwrap();
        assert!(bind_or_join_at(&socket, timeout).is_err());
        assert_eq!(std::fs::read(socket).unwrap(), b"keep");
    }
    #[test]
    fn shutdown_preserves_a_replacement_endpoint() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let owner = bind_or_join_at(&socket, Duration::from_secs(1)).unwrap();
        std::fs::rename(&socket, dir.path().join("old.sock")).unwrap();
        let _replacement = UnixListener::bind(&socket).unwrap();
        drop(owner);
        assert!(socket.exists());
    }

    #[test]
    fn stalled_stream_times_out_on_both_ends() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("test.sock");
        let timeout = Duration::from_millis(50);
        let Channel::Owner(listener) = bind_or_join_at(&socket, timeout).unwrap() else {
            panic!()
        };
        let mut peer = connect_at(&socket, timeout).unwrap().unwrap();
        let mut owner = listener.try_accept().unwrap().unwrap();
        for stream in [&mut peer, &mut owner] {
            assert!(matches!(
                stream.read_exact(&mut [0]).unwrap_err().kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ));
        }
    }
    #[test]
    fn stale_socket_is_recovered_only_by_the_lock_owner() {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("pins.sock");
        drop(std::os::unix::net::UnixListener::bind(&socket).unwrap());
        let prepared = bind_or_join_at(&socket, Duration::from_secs(1)).unwrap();
        assert!(matches!(prepared, Channel::Owner(..)));
        assert!(socket.exists());
        drop(prepared);
        assert!(!socket.exists());
    }
}
