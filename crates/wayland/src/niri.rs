//! Window discovery and opacity changes use the same ordered snapshot.
//! niri-ipc's Socket hides the stream, so use its typed protocol directly
//! to bound I/O even after the one-second foreground query budget expires.
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
    time::Duration,
};

use niri_ipc::{Output, Reply, Request, Response, Window, Workspace};

const TIMEOUT: Duration = Duration::from_millis(800);

pub(crate) struct Snapshot {
    pub windows: Vec<Window>,
    pub workspaces: Vec<Workspace>,
    pub outputs: HashMap<String, Output>,
}

pub(crate) struct Client(Option<BufReader<UnixStream>>);

impl Client {
    pub fn connect() -> Option<Self> {
        let path = std::env::var_os(niri_ipc::socket::SOCKET_PATH_ENV)?;
        Self::new(UnixStream::connect(path).ok()?, TIMEOUT).ok()
    }

    fn new(stream: UnixStream, timeout: Duration) -> std::io::Result<Self> {
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(Self(Some(BufReader::new(stream))))
    }

    pub fn request(&mut self, request: Request) -> Option<Reply> {
        // An incomplete exchange loses framing. In particular, don't
        // mistake a late toggle response for the next window's success.
        let mut socket = self.0.take()?;
        let mut bytes = serde_json::to_vec(&request).ok()?;
        bytes.push(b'\n');
        socket.get_mut().write_all(&bytes).ok()?;
        bytes.clear();
        socket.read_until(b'\n', &mut bytes).ok()?;
        let reply = serde_json::from_slice(bytes.strip_suffix(b"\n")?).ok()?;
        self.0 = Some(socket);
        Some(reply)
    }

    pub fn snapshot(&mut self) -> Option<Snapshot> {
        let Response::Windows(windows) = self.request(Request::Windows)?.ok()? else {
            return None;
        };
        let Response::Workspaces(workspaces) = self.request(Request::Workspaces)?.ok()? else {
            return None;
        };
        let Response::Outputs(outputs) = self.request(Request::Outputs)?.ok()? else {
            return None;
        };
        Some(Snapshot {
            windows,
            workspaces,
            outputs,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_actions_share_one_buffered_connection() -> std::io::Result<()> {
        let (client, mut peer) = UnixStream::pair()?;
        peer.set_read_timeout(Some(TIMEOUT))?;
        let mut client = Client::new(client, TIMEOUT)?;
        for reply in [
            Ok(Response::Windows(vec![])),
            Ok(Response::Workspaces(vec![])),
            Ok(Response::Outputs(HashMap::new())),
            Err("gone".to_string()),
            Ok(Response::Handled),
        ] {
            writeln!(peer, "{}", serde_json::to_string(&reply)?)?;
        }
        let scene = client.snapshot().unwrap();
        assert!(
            scene.windows.is_empty() && scene.workspaces.is_empty() && scene.outputs.is_empty()
        );
        assert_eq!(
            client.request(Request::Windows).unwrap().unwrap_err(),
            "gone"
        );
        assert!(matches!(
            client.request(Request::Outputs),
            Some(Ok(Response::Handled))
        ));
        let mut lines = BufReader::new(peer).lines();
        for request in [
            Request::Windows,
            Request::Workspaces,
            Request::Outputs,
            Request::Windows,
            Request::Outputs,
        ] {
            assert_eq!(lines.next().unwrap()?, serde_json::to_string(&request)?);
        }
        Ok(())
    }

    #[test]
    fn a_silent_peer_times_out_and_the_stream_is_retired() -> std::io::Result<()> {
        let (stream, _silent) = UnixStream::pair()?;
        let mut client = Client::new(stream, Duration::from_millis(35))?;
        assert!(client.request(Request::Windows).is_none());
        assert!(client.0.is_none());
        Ok(())
    }

    #[test]
    fn invalid_disconnect_and_truncated_json_cannot_acknowledge_an_action() -> std::io::Result<()> {
        for reply in [&b""[..], b"invalid\n", br#"{"Ok":"Handled"}"#] {
            let (stream, mut peer) = UnixStream::pair()?;
            let mut client = Client::new(stream, TIMEOUT)?;
            peer.write_all(reply)?;
            peer.shutdown(std::net::Shutdown::Write)?;
            assert!(client.request(Request::Windows).is_none());
            assert!(client.0.is_none());
        }
        Ok(())
    }
}
