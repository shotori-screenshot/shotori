//! Scope channels to one Wayland display.
use std::{
    hash::{Hash, Hasher},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::PathBuf,
};
pub use system::ipc::{bind_or_join_at, connect_at};

pub(crate) fn endpoint(name: &str) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(
        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "invalid channel name"
    );

    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .ok_or_else(|| anyhow::anyhow!("XDG_RUNTIME_DIR is not set"))?;
    let directory = PathBuf::from(runtime).join(format!("shotori-{name}"));
    match std::fs::DirBuilder::new().mode(0o700).create(&directory) {
        Ok(()) => (),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(error) => return Err(error.into()),
    }
    let metadata = std::fs::symlink_metadata(&directory)?;
    let uid = std::fs::metadata("/proc/self")?.uid();
    anyhow::ensure!(
        metadata.is_dir() && metadata.uid() == uid && metadata.mode() & 0o077 == 0,
        "session runtime directory must be private and owned by this user"
    );
    let display = std::env::var_os("WAYLAND_DISPLAY")
        .ok_or_else(|| anyhow::anyhow!("WAYLAND_DISPLAY is not set"))?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    display.hash(&mut hash);
    Ok(directory.join(format!("{:016x}.sock", hash.finish())))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_path_components() {
        for name in ["", "..", "a/b", "a.b"] {
            assert!(endpoint(name).is_err());
        }
    }
}
