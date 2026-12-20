//! Deadline-aware dispatch for dedicated capture and clipboard connections.
use std::os::fd::OwnedFd;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};
use wayland_client::{
    Connection, EventQueue,
    backend::{Backend, ObjectData, ObjectId, WaylandError, protocol::Message},
    protocol::wl_display,
};

/// A display sync has only one event (done). Use the same backend callback
/// as Connection::roundtrip so each queue need not implement wl_callback.
#[derive(Default)]
struct Sync {
    done: AtomicBool,
}

impl ObjectData for Sync {
    fn event(
        self: Arc<Self>,
        _: &Backend,
        _: Message<ObjectId, OwnedFd>,
    ) -> Option<Arc<dyn ObjectData>> {
        self.done.store(true, Ordering::Relaxed);
        None
    }
    fn destroyed(&self, _: ObjectId) {}
}

pub(crate) fn roundtrip<S: 'static>(
    conn: &Connection,
    queue: &mut EventQueue<S>,
    state: &mut S,
) -> anyhow::Result<()> {
    let sync = Arc::new(Sync::default());
    conn.send_request(
        &conn.display(),
        wl_display::Request::Sync {},
        Some(sync.clone()),
    )?;
    anyhow::ensure!(
        dispatch_until(conn, queue, state, Duration::from_secs(3), |_| sync
            .done
            .load(Ordering::Relaxed))?,
        "Wayland sync timed out"
    );
    Ok(())
}

/// False means deadline expiry. Callers decide whether partial frames are usable.
pub(crate) fn dispatch_until<S: 'static>(
    conn: &Connection,
    queue: &mut EventQueue<S>,
    state: &mut S,
    timeout: Duration,
    done: impl Fn(&S) -> bool,
) -> anyhow::Result<bool> {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    let deadline = Instant::now() + timeout;
    loop {
        conn.flush()?;
        queue.dispatch_pending(state)?;
        // A buffer announcement queues frame.copy. Without a second flush
        // niri can wait for that request while we wait for frame.ready.
        conn.flush()?;
        if done(state) {
            return Ok(true);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(false);
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let ts = Timespec::try_from(remaining)?;
        let mut fds = [PollFd::new(conn, PollFlags::IN)];
        match poll(&mut fds, Some(&ts)) {
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
            Ok(0) => return Ok(false),
            // A readable socket may hold only part of a Wayland message.
            // Keep the buffered prefix and poll again against the same deadline.
            Ok(_) => match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(e) => return Err(e.into()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
    };

    #[test]
    fn fragmented_sync_reply_survives_a_dispatch_deadline() -> anyhow::Result<()> {
        let (client, mut server) = UnixStream::pair()?;
        let conn = Connection::from_socket(client)?;
        let mut queue = conn.new_event_queue::<()>();
        let sync = Arc::new(Sync::default());
        let id = conn.send_request(
            &conn.display(),
            wl_display::Request::Sync {},
            Some(sync.clone()),
        )?;
        conn.flush()?;
        // Withhold the serial until the first wait returns. Separate writes
        // alone can be coalesced before the client gets scheduled.
        server.write_all(&id.protocol_id().to_ne_bytes())?;
        server.write_all(&(12u32 << 16).to_ne_bytes())?;
        let done = |_: &()| sync.done.load(Ordering::Relaxed);
        let mut wait = |timeout| dispatch_until(&conn, &mut queue, &mut (), timeout, done);
        assert!(!wait(Duration::from_millis(10))?);
        server.write_all(&1u32.to_ne_bytes())?;
        assert!(wait(Duration::from_secs(1))?);
        Ok(())
    }

    #[test]
    fn sync_dispatches_reply_and_idle_socket_expires() -> anyhow::Result<()> {
        let (client, mut server) = UnixStream::pair()?;
        let conn = Connection::from_socket(client)?;
        let mut queue = conn.new_event_queue::<()>();
        assert!(!dispatch_until(
            &conn,
            &mut queue,
            &mut (),
            Duration::from_millis(5),
            |_| false
        )?);
        let peer = std::thread::spawn(move || -> std::io::Result<_> {
            let mut request = [0; 12];
            server.read_exact(&mut request)?;
            server.write_all(&request[8..])?;
            server.write_all(&(12u32 << 16).to_ne_bytes())?;
            server.write_all(&1u32.to_ne_bytes())?;
            Ok(server)
        });
        roundtrip(&conn, &mut queue, &mut ())?;
        drop(peer.join().unwrap()?);
        assert!(roundtrip(&conn, &mut queue, &mut ()).is_err());
        Ok(())
    }
}
