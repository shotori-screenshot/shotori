//! Owner-checked Unix directories for clipboard and application caches.
use rustix::fs::{Mode, OFlags, open};
use std::fs::{DirBuilder, File, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::Path;

pub fn read_flags() -> OFlags {
    OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY
}

fn check_owner(file: &File) -> io::Result<()> {
    if file.metadata()?.uid() != rustix::process::geteuid().as_raw() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a file owned by the current user",
        ));
    }
    Ok(())
}

pub fn private_dir(path: &Path) -> io::Result<()> {
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected absolute directory",
        ));
    }
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    // Check ownership and change permissions on the same open directory.
    let dir = File::from(open(
        path,
        read_flags() | OFlags::NOFOLLOW | OFlags::DIRECTORY,
        Mode::empty(),
    )?);
    check_owner(&dir)?;
    if dir.metadata()?.mode() & 0o777 != 0o700 {
        dir.set_permissions(Permissions::from_mode(0o700))?;
    }
    Ok(())
}
