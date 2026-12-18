//! File-backed clipboard offers need a distinct immutable path on every copy.
//! The caller chooses a private runtime directory and the native URI encoding.
use std::{
    io::Write,
    path::{Path, PathBuf},
};

const FILE_URI_KEEP: usize = 20;
const FILE_URI_PREFIX: &str = "shotori-clipboard-";

pub fn publish(dir: &Path, png: &[u8]) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(
        dir.is_absolute(),
        "clipboard file directory must be absolute: {}",
        dir.display()
    );
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default();
    let mut file = tempfile::Builder::new()
        .prefix(&format!("{FILE_URI_PREFIX}{stamp:016}-"))
        .suffix(".png")
        .tempfile_in(dir)?;
    file.write_all(png)?;
    file.flush()?;
    let (_, path) = file.keep()?;
    // Multiple copies can share one timestamp. Protect this offer regardless
    // of the random suffix's sort order.
    prune_old_copies_keeping(dir, FILE_URI_KEEP, &path);
    Ok(path)
}

/// Keep only the newest `keep` clipboard files, dropping the rest: a chat
/// client still pointing at a pruned path re-fetches its image from its own
/// server, and bounding the count keeps tmpfs usage strictly capped. Names
/// use zero-padded millisecond timestamps, making lexicographical order
/// chronological.
fn prune_old_copies_keeping(dir: &Path, keep: usize, current: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<_> = entries
        .flatten()
        .map(|entry| entry.file_name())
        .filter(|name| {
            let name = name.to_string_lossy();
            dir.join(name.as_ref()) != current
                && name.starts_with(FILE_URI_PREFIX)
                && name.ends_with(".png")
        })
        .collect();
    names.sort();
    for name in names.into_iter().rev().skip(keep.saturating_sub(1)) {
        let path = dir.join(name);
        if let Err(err) = std::fs::remove_file(&path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "[shotori] failed pruning old clipboard file {}: {err}",
                path.display()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rapid_copies_preserve_the_new_offer() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..30u8 {
            let file = publish(dir.path(), &[n]).unwrap();
            assert_eq!(std::fs::read(file).unwrap(), [n]);
        }
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            FILE_URI_KEEP
        );
    }
    #[test]
    fn prune_old_copies_keeps_newest_and_preserves_unrelated_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let unrelated = dir.path().join("keep-me.png");
        std::fs::write(&unrelated, b"keep").unwrap();

        for stamp in 1u128..=5 {
            let path = dir
                .path()
                .join(format!("{FILE_URI_PREFIX}{stamp:016}-1.png"));
            std::fs::write(&path, stamp.to_le_bytes()).unwrap();
        }

        prune_old_copies_keeping(
            dir.path(),
            2,
            &dir.path().join(format!("{FILE_URI_PREFIX}{:016}-1.png", 5)),
        );

        for stamp in 1u128..=3 {
            let path = dir
                .path()
                .join(format!("{FILE_URI_PREFIX}{stamp:016}-1.png"));
            assert!(!path.exists(), "older file {stamp} should be pruned");
        }
        for stamp in 4u128..=5 {
            let path = dir
                .path()
                .join(format!("{FILE_URI_PREFIX}{stamp:016}-1.png"));
            assert!(path.exists(), "newest file {stamp} must be kept");
        }
        assert!(unrelated.exists(), "unrelated file must never be deleted");
    }
}
