//! Snapshot advertised session metadata without opening IPC connections.
pub struct Session {
    pub protocol: &'static str,
    pub display: String,
    pub desktop: String,
    pub snap_backend: Option<&'static str>,
}
