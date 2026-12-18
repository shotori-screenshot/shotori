//! Owner-checked Unix directories for clipboard and application caches.
use crate::UnixSystem;
use platform::system::DirectoryBackend;
use rustix::fs::{Mode, OFlags, open};
use std::fs::{DirBuilder, File, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

fn read_flags() -> OFlags {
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

fn app_dir(var: &str, fallback: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| UnixSystem::home().map(|h| PathBuf::from(h).join(fallback)))
        .map(|base| base.join(platform::APP_ID))
}
impl DirectoryBackend for UnixSystem {
    fn private_dir(path: &Path) -> io::Result<()> {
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

    fn home() -> Option<std::ffi::OsString> {
        std::env::var_os("HOME")
    }

    fn config() -> Option<PathBuf> {
        app_dir("XDG_CONFIG_HOME", ".config")
    }
    fn state() -> Option<PathBuf> {
        app_dir("XDG_STATE_HOME", ".local/state")
    }
    fn data() -> Option<PathBuf> {
        app_dir("XDG_DATA_HOME", ".local/share")
    }
    fn cache() -> Option<PathBuf> {
        app_dir("XDG_CACHE_HOME", ".cache")
    }
    fn runtime() -> PathBuf {
        std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
    }
    fn pictures() -> Option<PathBuf> {
        Self::home().map(|h| PathBuf::from(h).join("Pictures"))
    }

    /// Reject blocking FIFOs. User-selected paths may follow links, private history may not.
    fn open_input(path: &Path) -> io::Result<File> {
        Ok(File::from(open(path, read_flags(), Mode::empty())?))
    }
    fn open_history(path: &Path) -> io::Result<File> {
        Ok(File::from(open(
            path,
            read_flags() | OFlags::NOFOLLOW,
            Mode::empty(),
        )?))
    }
}
#[cfg(feature = "test-support")]
impl UnixSystem {
    pub fn symlink(target: &Path, link: &Path) -> io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_directory_is_private_and_does_not_follow_links() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("cache");
        std::fs::create_dir(&path).unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o755)).unwrap();
        let link = root.path().join("link");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(UnixSystem::private_dir(&link).is_err());
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o755);
        UnixSystem::private_dir(&path).unwrap();
        assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o700);
    }
}
