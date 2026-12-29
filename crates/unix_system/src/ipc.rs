//! Lock-backed private Unix streams. Callers supply a trusted, owner-only directory.
use platform::ipc::{Channel, Listener, Stream};
use std::{
    fs::{File, OpenOptions},
    os::unix::{
        fs::{FileTypeExt, MetadataExt},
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
        self.accept(false)
    }

    fn try_accept_nonblocking(&self) -> anyhow::Result<Option<Box<dyn Stream>>> {
        self.accept(true)
    }
}

impl Server {
    fn accept(&self, nonblocking: bool) -> anyhow::Result<Option<Box<dyn Stream>>> {
        match self.listener.accept() {
            Ok((stream, _)) => {
                // BSD can inherit O_NONBLOCK from the listener. Set the mode
                // explicitly for both event loops and blocking workers.
                stream.set_nonblocking(nonblocking)?;
                if !nonblocking {
                    stream.set_read_timeout(Some(self.timeout))?;
                    stream.set_write_timeout(Some(self.timeout))?;
                }
                Ok(Some(Box::new(stream)))
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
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
    fn nonblocking_accept_returns_before_the_peer_writes() -> anyhow::Result<()> {
        use std::io::{ErrorKind, Write};
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("event-loop.sock");
        let timeout = Duration::from_secs(2);
        let Channel::Owner(listener) = bind_or_join_at(&path, timeout)? else {
            panic!("missing owner")
        };
        let mut peer = connect_at(&path, timeout)?.unwrap();
        let mut owner = listener.try_accept_nonblocking()?.unwrap();
        let start = std::time::Instant::now();
        assert_eq!(
            owner.read(&mut [0]).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        assert!(start.elapsed() < timeout);
        peer.write_all(b"st")?;
        let mut prefix = [0; 2];
        owner.read_exact(&mut prefix)?;
        assert_eq!(&prefix, b"st");
        Ok(())
    }

    #[test]
    fn stop_peer_waits_for_owner_to_release_accepted_stream() {
        use std::io::{Read, Write};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("r.sock");
        let timeout = Duration::from_secs(1);
        let Channel::Owner(listener) = bind_or_join_at(&path, timeout).unwrap() else {
            panic!()
        };
        let Channel::Peer(mut peer) = bind_or_join_at(&path, timeout).unwrap() else {
            panic!()
        };
        peer.write_all(b"stop\n").unwrap();
        let mut connection = listener.try_accept().unwrap().unwrap();
        let mut command = [0; 5];
        connection.read_exact(&mut command).unwrap();
        assert_eq!(&command, b"stop\n");
        drop(listener);
        assert!(!path.exists());
        connection.write_all(b"ok").unwrap();
        drop(connection);
        let mut reply = vec![];
        peer.read_to_end(&mut reply).unwrap();
        assert_eq!(&reply, b"ok");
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
