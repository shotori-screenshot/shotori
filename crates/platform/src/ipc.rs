//! Optional private byte streams scoped to the current desktop session.
//! A missing transport is distinct from failure to contact a live owner.
use std::io::{Read, Write};

/// Blocking, unbuffered byte stream. Both directions must enforce the
/// requested inactivity timeout, including streams accepted by the listener.
pub trait Stream: Read + Write + Send {}
impl<S: Read + Write + Send> Stream for S {}

pub trait Listener: Send {
    /// Nonblocking. The listener owns the endpoint until dropped.
    fn try_accept(&self) -> anyhow::Result<Option<Box<dyn Stream>>>;
}

pub enum Channel {
    LocalOnly,

    Peer(Box<dyn Stream>),
    Owner(Box<dyn Listener>),
}
