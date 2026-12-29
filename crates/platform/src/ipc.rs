//! Optional private byte streams scoped to the current desktop session.
//! A missing transport is distinct from failure to contact a live owner.
use std::io::{Read, Write};

/// Unbuffered byte stream. Connections and ordinary accepted streams enforce
/// the requested inactivity timeout in both directions.
pub trait Stream: Read + Write + Send {}
impl<S: Read + Write + Send> Stream for S {}

pub trait Listener: Send {
    /// Poll for a connection and return a blocking stream with timeouts.
    fn try_accept(&self) -> anyhow::Result<Option<Box<dyn Stream>>>;

    /// Neither accepting nor reading the returned stream may wait for input.
    /// Event loops must keep incomplete commands across polls.
    fn try_accept_nonblocking(&self) -> anyhow::Result<Option<Box<dyn Stream>>>;
}

pub enum Channel {
    LocalOnly,

    Peer(Box<dyn Stream>),
    Owner(Box<dyn Listener>),
}
