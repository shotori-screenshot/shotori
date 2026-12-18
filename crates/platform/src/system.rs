//! OS services are selected independently of the display server. Settings,
//! codecs and model storage must work before GPUI or a display is available.
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    time::Duration,
};

pub struct System;

pub trait DirectoryBackend {
    fn home() -> Option<OsString>;
    fn pictures() -> Option<PathBuf>;
    fn config() -> Option<PathBuf>;
    fn state() -> Option<PathBuf>;
    fn data() -> Option<PathBuf>;
    fn cache() -> Option<PathBuf>;
    fn runtime() -> PathBuf;
    /// Enforce private ownership without traversing a final symlink.
    fn private_dir(path: &Path) -> io::Result<()>;
    /// User-supplied links are valid. Never block on special files.
    fn open_input(path: &Path) -> io::Result<File>;
    /// Refuse links when restoring private history.
    fn open_history(path: &Path) -> io::Result<File>;
    #[cfg(feature = "test-support")]
    fn symlink(target: &Path, link: &Path) -> io::Result<()>;
}

pub struct Memory {
    pub resident_kb: Option<f64>,
    pub peak_kb: Option<f64>,
}

pub trait ProcessBackend {
    fn spawn_group(cmd: &mut Command) -> io::Result<Child>;
    /// A timeout terminates descendants as well as the direct child.
    fn wait_group(child: Child, timeout: Duration) -> io::Result<ExitStatus>;
    fn open_target(target: impl AsRef<OsStr>) -> anyhow::Result<()>;
    fn shell(script: &str) -> Command;
    fn memory(pid: u32) -> io::Result<Memory>;
    #[cfg(feature = "test-support")]
    fn process_exists(raw: i32) -> bool;
}

/// A cancelled picker returns None. A late reply cannot write the image.
pub trait DialogBackend {
    fn request(cmd: &mut Command, timeout: Duration) -> anyhow::Result<Option<PathBuf>>;
    fn reply(path: &Path) -> io::Result<()>;
}
