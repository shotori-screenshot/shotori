//! Bounded input access and atomic publication of images and configuration.
mod config;
use anyhow::Context as _;
pub use config::{ConfigLock, RollbackFailed, StagedConfig};
use image_codec::{MAX_IMAGE_BYTES, encode_png};
#[cfg(unix)]
use std::{
    fs::Permissions,
    os::unix::fs::{MetadataExt as _, PermissionsExt as _},
};
use std::{
    fs::{File, Metadata},
    io::{self, Read, Write as _},
    path::{Path, PathBuf},
};
use system::{DirectoryBackend, System};
use tempfile::NamedTempFile;

pub const MAX_CONFIG_BYTES: u64 = 2 * 1024 * 1024;
pub const MAX_HISTORY_BYTES: u64 = 520 * 1024 * 1024;

pub fn private_dir(path: &Path) -> io::Result<()> {
    System::private_dir(path)
}

/// On Unix syncing a staged file does not persist the rename in its
/// parent. Windows uses the file flush and native replacement operation.
pub fn sync_private_dir(path: &Path) -> io::Result<()> {
    if cfg!(unix) {
        System::open_history(path)?.sync_all()?;
    }
    Ok(())
}

pub fn read_limited(reader: impl Read, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("input exceeds {limit} bytes"),
        ));
    }
    Ok(bytes)
}

pub fn config_text(path: &Path) -> io::Result<String> {
    read_text(System::open_input(path)?, MAX_CONFIG_BYTES)
}

/// Missing picker state is the first-run case. Keep malformed, unreadable
/// and oversized files distinguishable for callers reporting diagnostics.
pub fn state_text(path: &Path, limit: u64) -> io::Result<Option<String>> {
    match System::open_history(path) {
        Ok(file) => read_text(file, limit).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_text(file: File, limit: u64) -> io::Result<String> {
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }
    String::from_utf8(read_limited(file, limit)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Replacement keeps concurrent picker readers from seeing partial text.
/// Unlike user exports, the latest completed choice wins.
pub fn write_state_text(path: &Path, body: &str, limit: u64) -> io::Result<()> {
    if body.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let dir = parent_dir(path);
    std::fs::create_dir_all(dir)?;
    let existing = system::replacement_metadata(path)?;
    let staged = stage(dir, true, existing.as_ref(), |file| {
        file.write_all(body.as_bytes())
    })?;
    publish(staged, path, true)
}

// Action scripts already run as the user. Keep ordinary paths and symlinks
// working, but never block the editor opening a FIFO returned by a script.
pub fn regular_image(path: &Path) -> anyhow::Result<Vec<u8>> {
    let file = System::open_input(path)?;
    anyhow::ensure!(file.metadata()?.is_file(), "expected a regular image file");
    Ok(read_limited(file, MAX_IMAGE_BYTES)?)
}

pub fn history_png(path: &Path) -> anyhow::Result<image_codec::DynamicImage> {
    // History must round-trip the largest long capture. Allow a little
    // overhead for incompressible PNG rows and chunk headers.
    let file = System::open_history(path)?;
    anyhow::ensure!(
        file.metadata()?.is_file(),
        "expected a regular history image"
    );
    let bytes = read_limited(file, MAX_HISTORY_BYTES)?;
    image_codec::decode_history(&bytes)
}

// Keep the final name out of reach of readers until the entire write,
// including any delayed I/O error reported at sync, has succeeded.
fn stage(
    dir: &Path,
    private: bool,
    existing: Option<&Metadata>,
    write: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(if private {
        ".shotori-config-"
    } else {
        ".shotori-image-"
    });
    #[cfg(unix)]
    if !private && existing.is_none() {
        // New exports use the same umask as File::create. An overwrite
        // starts private so a restrictive destination never becomes public.
        builder.permissions(Permissions::from_mode(0o666));
    }
    let mut staged = builder.tempfile_in(dir)?;
    let file = staged.as_file_mut();
    write(file)?;
    if let Some(existing) = existing {
        // Keep the file private until its owner and group match. Never
        // transfer setuid/setgid to a freshly created file.
        #[cfg(unix)]
        let permissions = {
            let new = file.metadata()?;
            if existing.uid() != new.uid() || existing.gid() != new.gid() {
                std::os::unix::fs::fchown(&*file, Some(existing.uid()), Some(existing.gid()))?;
            }
            Permissions::from_mode(existing.mode() & 0o777)
        };
        #[cfg(not(unix))]
        let permissions = existing.permissions();
        file.set_permissions(permissions)?;
    }
    file.sync_all()?;
    Ok(staged)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn replace_image(path: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let existing = system::replacement_metadata(path)?;
    let staged = stage(parent_dir(path), false, existing.as_ref(), write)?;
    publish(staged, path, existing.is_some())
}

fn publish(staged: NamedTempFile, path: &Path, replace: bool) -> io::Result<()> {
    if replace {
        staged.persist(path)
    } else {
        // If a second writer created this name while we were writing,
        // its image was never approved for replacement.
        staged.persist_noclobber(path)
    }
    .map_err(|err| err.error)?;
    Ok(())
}

/// Publish already encoded bytes at an explicitly chosen image path.
pub fn write_image(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    replace_image(path, |file| file.write_all(bytes))
        .with_context(|| format!("writing {} ({} KB)", path.display(), bytes.len() / 1024))
}

/// A name derived from a picker response has no overwrite approval.
pub fn write_new_image(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let staged = stage(parent_dir(path), false, None, |file| file.write_all(bytes))
        .with_context(|| format!("writing {} ({} KB)", path.display(), bytes.len() / 1024))?;
    staged
        .persist_noclobber(path)
        .map_err(|err| err.error)
        .with_context(|| format!("creating {}", path.display()))?;
    Ok(())
}

/// Try the generated names in order. A collision reuses the synced image
/// without encoding, copying or writing its pixels again.
pub fn write_unique_image(
    dir: &Path,
    names: impl IntoIterator<Item = String>,
    bytes: &[u8],
) -> anyhow::Result<PathBuf> {
    let mut staged = stage(dir, false, None, |file| file.write_all(bytes))
        .with_context(|| format!("writing image in {}", dir.display()))?;
    for name in names {
        anyhow::ensure!(
            Path::new(&name).file_name() == Some(name.as_ref()),
            "expected a single image filename"
        );
        let candidate = dir.join(name);
        match staged.persist_noclobber(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => staged = err.file,
            Err(err) => {
                return Err(err.error).with_context(|| format!("creating {}", candidate.display()));
            }
        }
    }
    anyhow::bail!(
        "could not find an unused image filename in {}",
        dir.display()
    )
}

/// Encode RGBA8 pixels as PNG at a user-chosen path.
pub fn save_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> anyhow::Result<()> {
    // Balanced tier on purpose: saved files are kept and shared, so size
    // beats encode time (sub-second anyway, ~0.2 s on a 1440p screen).
    // Fast tier measured +14% on real desktop content, up to multi-MB on
    // gradients/photos.
    let bytes = encode_png(w, h, rgba)?;
    write_image(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn interrupted_image_write_keeps_the_previous_image_and_leaves_no_partial_file()
    -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("chosen.png");
        let old = encode_png(1, 1, &[10; 4])?;
        let new = encode_png(1, 1, &[30; 4])?;
        for existing in [false, true] {
            if existing {
                fs::write(&path, &old)?;
            }
            let error = replace_image(&path, |file| {
                file.write_all(&new[..new.len() / 2])?;
                if existing {
                    assert_eq!(fs::read(&path)?, old);
                } else {
                    assert!(!path.try_exists()?);
                }
                Err(io::ErrorKind::StorageFull.into())
            })
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::StorageFull);
            assert_eq!(fs::read_dir(dir.path())?.count(), usize::from(existing));
        }
        assert_eq!(fs::read(&path)?, old);
        write_image(&path, &new)?;
        assert_eq!(fs::read(&path)?, new);
        Ok(())
    }

    #[test]
    fn explicit_save_preserves_a_file_created_during_staging() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("chosen.png");
        let error = replace_image(&path, |file| {
            file.write_all(b"staging")?;
            fs::write(&path, b"other writer")
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(path)?, b"other writer");
        assert_eq!(fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn image_replacement_preserves_modes_and_rejects_links_and_special_files() -> anyhow::Result<()>
    {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("chosen.png");
        let alias = dir.path().join("alias.png");
        symlink(&path, &alias)?;
        assert!(write_image(&alias, b"dangling").is_err());
        assert!(!path.exists());
        fs::write(&path, b"old")?;
        fs::set_permissions(&path, Permissions::from_mode(0o640))?;
        write_image(&path, b"new")?;
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o640);
        assert!(write_image(&alias, b"discard").is_err());
        assert!(alias.is_symlink());
        assert!(write_image(dir.path(), b"discard").is_err());
        let socket = dir.path().join("socket");
        let _listener = std::os::unix::net::UnixListener::bind(&socket)?;
        assert!(write_image(&socket, b"discard").is_err());
        // A group write bit makes readonly() false. For the unprivileged
        // owner, only the owner bits count. A privileged test runner may
        // still have write access, so use the actual access check.
        fs::set_permissions(&path, Permissions::from_mode(0o460))?;
        if File::options().write(true).open(&path).is_err() {
            assert!(write_image(&path, b"discard").is_err());
        }
        fs::set_permissions(&path, Permissions::from_mode(0o444))?;
        assert!(write_image(&path, b"discard").is_err());
        assert_eq!(fs::read(&path)?, b"new");
        assert_eq!(fs::read_dir(dir.path())?.count(), 3);
        Ok(())
    }

    #[test]
    fn generated_names_cannot_escape_the_output_folder_or_replace_existing_files()
    -> anyhow::Result<()> {
        let root = tempfile::tempdir()?;
        let dir = root.path().join("shots");
        fs::create_dir(&dir)?;
        fs::write(dir.join("same.png"), b"unchanged")?;
        for name in ["../outside.png", "same.png"] {
            assert!(write_unique_image(&dir, [name.to_owned()], b"new").is_err());
        }
        assert_eq!(fs::read(dir.join("same.png"))?, b"unchanged");
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }

    #[test]
    fn bounded_reads() {
        assert_eq!(read_limited(&b"abc"[..], 3).unwrap(), b"abc");
        assert!(read_limited(&b"abcd"[..], 3).is_err());
    }
    #[test]
    fn action_images_accept_regular_symlinks_but_reject_special_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("image");
        let alias = dir.path().join("alias");
        std::fs::write(&path, b"image").unwrap();
        #[cfg(unix)]
        System::symlink(&path, &alias).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(&path, &alias).unwrap();
        assert_eq!(regular_image(&alias).unwrap(), b"image");
        assert!(regular_image(Path::new("/dev/null")).is_err());
        assert!(regular_image(dir.path()).is_err());
        assert!(history_png(&alias).is_err());
    }
}
