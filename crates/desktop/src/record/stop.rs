//! The CLI, portal and recording HUD all poll the same stop protocol.
use platform::ipc::{Listener, Stream};
use std::io::{self, ErrorKind, Read};
use std::time::{Duration, Instant};

pub(crate) const COMMAND: &[u8; 5] = b"stop\n";
/// Keep individual reads shorter than the overall release deadline.
pub const IO_TIMEOUT: Duration = Duration::from_secs(1);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);
const RELEASE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PEERS: usize = 32;

/// Only orderly EOF acknowledges release. The owner may still need a human
/// decision about where to save, so this is not a file delivery receipt.
pub fn request(stream: &mut dyn Stream) -> io::Result<()> {
    stream.write_all(COMMAND)?;
    stream.flush()?;
    wait_for_release(stream, RELEASE_TIMEOUT)
}

fn wait_for_release(stream: &mut dyn Stream, timeout: Duration) -> io::Result<()> {
    let start = Instant::now();
    while start.elapsed() < timeout {
        match stream.read(&mut [0; 16]) {
            Ok(0) => {
                if start.elapsed() < timeout {
                    return Ok(());
                }
                break;
            }
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                // The transport has a shorter inactivity timeout than export.
                std::thread::sleep(
                    Duration::from_millis(5).min(timeout.saturating_sub(start.elapsed())),
                );
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        ErrorKind::TimedOut,
        "timed out waiting for recording owner to close",
    ))
}

struct Peer {
    stream: Box<dyn Stream>,
    accepted: Instant,
    received: usize,
}

/// Hold completed requests until export finishes or interactive delivery
/// begins. Dropping the channel releases the owner and acknowledges its peers.
#[derive(Default)]
pub struct StopChannel {
    listener: Option<Box<dyn Listener>>,
    peers: Vec<Peer>,
    accept_failed: bool,
}

impl StopChannel {
    pub fn new(listener: Box<dyn Listener>) -> Self {
        Self {
            listener: Some(listener),
            ..Self::default()
        }
    }

    /// Bound work per tick. A slow writer must not delay the HUD or a
    /// second caller with a complete request.
    #[must_use]
    pub fn poll(&mut self) -> bool {
        let Some(listener) = &self.listener else {
            return false;
        };
        if self.peers.len() < MAX_PEERS {
            match listener.try_accept_nonblocking() {
                Ok(stream) => {
                    self.accept_failed = false;
                    if let Some(stream) = stream {
                        self.peers.push(Peer {
                            stream,
                            accepted: Instant::now(),
                            received: 0,
                        });
                    }
                }
                Err(error) => {
                    if !self.accept_failed {
                        eprintln!("[shotori] accepting recording stop request: {error:#}");
                        self.accept_failed = true;
                    }
                }
            }
        }

        let mut requested = false;
        self.peers.retain_mut(|peer| {
            if peer.received == COMMAND.len() {
                return true;
            }
            if peer.accepted.elapsed() >= REQUEST_TIMEOUT {
                eprintln!("[shotori] incomplete recording stop request timed out");
                return false;
            }
            let expected = &COMMAND[peer.received..];
            let mut buf = [0; COMMAND.len()];
            match peer.stream.read(&mut buf[..expected.len()]) {
                // A second launch may check ownership and close without sending.
                Ok(0) => false,
                Ok(n) if expected.starts_with(&buf[..n]) => {
                    peer.received += n;
                    requested |= peer.received == COMMAND.len();
                    true
                }
                Ok(_) => {
                    eprintln!("[shotori] invalid recording stop request");
                    false
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {
                    true
                }
                Err(e) => {
                    eprintln!("[shotori] reading recording stop request: {e}");
                    false
                }
            }
        });
        requested
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};

    #[test]
    fn stop_retries_transient_reads_but_needs_eof_by_the_deadline() {
        struct Waiting(Vec<ErrorKind>);
        impl Write for Waiting {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl Read for Waiting {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                self.0.pop().map_or(Ok(0), |kind| Err(kind.into()))
            }
        }
        let mut stream = Waiting(vec![
            ErrorKind::TimedOut,
            ErrorKind::Interrupted,
            ErrorKind::WouldBlock,
        ]);
        assert_eq!(
            request(&mut stream).unwrap_err().kind(),
            ErrorKind::BrokenPipe
        );
        wait_for_release(&mut stream, Duration::from_secs(1)).unwrap();
        assert!(stream.0.is_empty());
        let mut stalled = Waiting(vec![ErrorKind::WouldBlock; 8]);
        let err = wait_for_release(&mut stalled, Duration::from_millis(2)).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::TimedOut);
    }

    #[test]
    fn incomplete_or_expired_stop_does_not_prevent_a_later_stop() {
        struct Idle;
        impl Listener for Idle {
            fn try_accept(&self) -> anyhow::Result<Option<Box<dyn Stream>>> {
                panic!("blocking accept")
            }
            fn try_accept_nonblocking(&self) -> anyhow::Result<Option<Box<dyn Stream>>> {
                Ok(None)
            }
        }
        let mut channel = StopChannel::new(Box::new(Idle));
        let peer = |bytes: &[u8], age| Peer {
            stream: Box::new(Cursor::new(bytes.to_vec())),
            accepted: Instant::now() - age,
            received: 0,
        };
        channel.peers.extend([
            peer(b"st", Duration::ZERO),
            peer(b"stops", Duration::ZERO),
            peer(COMMAND, REQUEST_TIMEOUT),
        ]);
        assert!(!channel.poll());
        assert_eq!(channel.peers.len(), 1);
        channel.peers.push(peer(COMMAND, Duration::ZERO));
        assert!(channel.poll());
        assert!(!channel.poll(), "the same request fired twice");
        assert_eq!(channel.peers.len(), 1);
    }
}
