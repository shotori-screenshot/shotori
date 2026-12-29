//! OS services are selected independently of the display server. Settings,
//! codecs and model storage must work before the UI or a display is available.
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata},
    io,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus},
    time::Duration,
};

/// An explicit export may replace a writable regular file. Return its
/// metadata so image writers can preserve the original owner and mode.
pub fn replacement_metadata(path: &Path) -> io::Result<Option<Metadata>> {
    // A writable parent alone permits renaming over a read-only file or
    // unlinking a symlink. Check the entry before opening it for writing.
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular export destination",
        ));
    }
    if meta.permissions().readonly() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Mode bits alone cannot tell us whether this user may write the file.
    // Opening without truncation checks access without touching its contents.
    let file = File::options().write(true).open(path)?;
    Ok(Some(file.metadata()?))
}

/// Publish a completed export at the exact path the user chose.
/// Generated names and implicit extensions always require no-clobber I/O.
pub fn rename_export(source: &Path, target: &Path) -> io::Result<()> {
    replacement_metadata(target)?;
    fs::rename(source, target)
}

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
}

pub struct Memory {
    pub resident_kb: Option<f64>,
    pub peak_kb: Option<f64>,
}

pub trait ProcessBackend {
    fn spawn_group(cmd: &mut Command) -> io::Result<Child>;
    /// A timeout terminates descendants as well as the direct child.
    fn wait_group(child: Child, timeout: Duration) -> io::Result<ExitStatus> {
        Self::wait_group_with_io(child, timeout, || true)
    }
    /// Keep the group leader unreaped until the pipes close, so a descendant
    /// cannot extend the deadline or leave us signalling a recycled group ID.
    fn wait_group_with_io(
        child: Child,
        timeout: Duration,
        io_finished: impl Fn() -> bool,
    ) -> io::Result<ExitStatus>;
    fn open_target(target: impl AsRef<OsStr>) -> anyhow::Result<()>;
    fn shell(script: &str) -> Command;
    fn memory(pid: u32) -> io::Result<Memory>;
}

pub enum DialogKind {
    Open,
    Save,
    Folder,
}

/// Localized by the caller. The first filter is the preferred format.
pub struct DialogRequest<'a> {
    pub kind: DialogKind,
    pub title: String,
    pub directory: Option<&'a Path>,
    pub name: &'a str,
    pub filters: Vec<(String, &'static [&'static str])>,
}

/// A cancelled picker returns None. A late reply cannot write the image.
pub trait DialogBackend {
    fn pick(request: DialogRequest<'_>, timeout: Duration) -> anyhow::Result<Option<PathBuf>>;
    fn dialog_helper(_arg: Option<&OsStr>) -> Option<anyhow::Result<()>> {
        None
    }
}
