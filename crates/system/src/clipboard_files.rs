//! File-backed clipboard offers need a distinct immutable path on every copy.
//! The caller chooses a private runtime directory and the native URI encoding.
use std::{
    io::Write,
    path::{Path, PathBuf},
};

const FILE_URI_KEEP: usize = 20;
const FILE_URI_PREFIX: &str = "shotori-clipboard-";
const VIDEO_KEEP: usize = 10;
const VIDEO_PREFIX: &str = "shotori_";
const COPY_CHUNK_BYTES: usize = 1024 * 1024;
const TEMP_REC_PREFIX: &str = ".shotori_rec_";
const PART_PREFIX: &str = ".shotori-part-";

fn write_temp_copy_with_progress(
    src: &Path,
    parent: &Path,
    mut on_progress: impl FnMut(u64, u64),
) -> anyhow::Result<tempfile::NamedTempFile> {
    use std::io::Read;

    let total = std::fs::metadata(src)?.len();
    on_progress(0, total);
    let mut reader = std::fs::File::open(src)?;
    // NamedTempFile creates a 0o600 sibling on Unix and auto-unlinks on drop if
    // any read/write/sync fails, so an existing `dst` is never truncated or deleted.
    let mut temp = tempfile::Builder::new()
        .prefix(".shotori-copy-")
        .tempfile_in(parent)?;
    let mut buf = vec![0u8; COPY_CHUNK_BYTES];
    let mut copied = 0u64;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        temp.write_all(&buf[..n])?;
        copied = copied.saturating_add(n as u64);
        on_progress(copied.min(total), total);
    }
    temp.as_file().sync_all()?;
    on_progress(total, total);
    Ok(temp)
}

fn parent_dir(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// Copy `src` to `dst` in 1 MiB chunks via a sibling temporary file, reporting
/// `(copied_bytes, total_bytes)` progress and atomically replacing `dst` only
/// after `sync_all()` succeeds (never following a symlink at `dst`).
pub fn copy_file_with_progress(
    src: &Path,
    dst: &Path,
    on_progress: impl FnMut(u64, u64),
) -> anyhow::Result<()> {
    let replace = crate::replacement_metadata(dst)?.is_some();
    let temp = write_temp_copy_with_progress(src, parent_dir(dst), on_progress)?;
    // A long transfer can outlive the original write permission. A target
    // that appeared during the copy was never approved for replacement.
    if replace && crate::replacement_metadata(dst)?.is_some() {
        temp.persist(dst)
    } else {
        temp.persist_noclobber(dst)
    }
    .map_err(|err| err.error)?;
    Ok(())
}

/// Same as [`copy_file_with_progress`], but fails with `AlreadyExists` instead
/// of overwriting an existing file or symlink at `dst`.
pub fn copy_file_noclobber_with_progress(
    src: &Path,
    dst: &Path,
    on_progress: impl FnMut(u64, u64),
) -> anyhow::Result<()> {
    let temp = write_temp_copy_with_progress(src, parent_dir(dst), on_progress)?;
    temp.persist_noclobber(dst).map_err(|err| err.error)?;
    Ok(())
}

/// Move `src` to `dst`, preferring an instant same-filesystem `rename` and
/// falling back to atomic chunked progress-reporting copy + delete across devices.
pub fn move_file_with_progress(
    src: &Path,
    dst: &Path,
    mut on_progress: impl FnMut(u64, u64),
) -> anyhow::Result<()> {
    let total = std::fs::metadata(src).map(|m| m.len()).unwrap_or(0);
    match crate::rename_export(src, dst) {
        Ok(()) => {
            on_progress(total, total);
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices => {
            copy_file_with_progress(src, dst, on_progress)?;
            remove_recording(src);
            Ok(())
        }
        Err(err) => Err(err.into()),
    }
}

/// Atomically move `src` to the first unused path under `dir` derived from
/// `filename` (`stem.ext`, `stem-1.ext`, ...), never clobbering an existing
/// file or following a symlink. Enforces `0o600` on Unix.
pub fn move_file_unique_with_progress(
    dir: &Path,
    src: &Path,
    filename: &str,
    sep: char,
    on_progress: impl FnMut(u64, u64),
) -> anyhow::Result<PathBuf> {
    publish_unique(dir, src, filename, sep, on_progress, Publication::Move)
}

/// Keep the source at its original path until the recipient acknowledges
/// the new name. On rejection only the newly allocated name is disposable.
pub fn deliver_file_unique_with_progress(
    dir: &Path,
    src: &Path,
    filename: &str,
    sep: char,
    on_progress: impl FnMut(u64, u64),
    deliver: impl FnOnce(&Path) -> anyhow::Result<()>,
) -> anyhow::Result<PathBuf> {
    let candidate = publish_unique(dir, src, filename, sep, on_progress, Publication::Offer)?;
    let result = deliver(&candidate);
    remove_recording(if result.is_ok() { src } else { &candidate });
    result?;
    Ok(candidate)
}

fn remove_recording(path: &Path) {
    if let Err(error) = std::fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!(
            "[shotori] failed removing temporary recording {}: {error}",
            path.display()
        );
    }
}

enum Publication {
    Move,
    Offer,
}

fn publish_unique(
    dir: &Path,
    src: &Path,
    filename: &str,
    sep: char,
    mut on_progress: impl FnMut(u64, u64),
    publication: Publication,
) -> anyhow::Result<PathBuf> {
    anyhow::ensure!(
        dir.is_absolute(),
        "destination directory must be absolute: {}",
        dir.display()
    );
    let parsed = Path::new(filename);
    let stem = parsed
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("shotori");
    let ext = parsed
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("mp4");
    let total = std::fs::metadata(src).map(|m| m.len()).unwrap_or(0);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if let Ok(meta) = std::fs::metadata(src) {
            let mut perms = meta.permissions();
            perms.set_mode(0o600);
            if let Err(err) = std::fs::set_permissions(src, perms) {
                eprintln!(
                    "[shotori] failed setting 0600 on recording {}: {err}",
                    src.display()
                );
            }
        }
    }

    let mut copied = None;
    for idx in 0..=100u32 {
        let candidate = if idx == 0 {
            dir.join(format!("{stem}.{ext}"))
        } else {
            dir.join(format!("{stem}{sep}{idx}.{ext}"))
        };
        // Reuse one synced copy across collisions on a different volume.
        let staged = if let Some(file) = copied.take() {
            file
        } else {
            let published = match publication {
                Publication::Offer => std::fs::hard_link(src, &candidate),
                Publication::Move => {
                    // Removable volumes may support exclusive rename but no
                    // hard links. A failed move must never drop the only MP4.
                    let mut path = tempfile::TempPath::try_from_path(src)?;
                    path.disable_cleanup(true);
                    path.persist_noclobber(&candidate).map_err(|err| err.error)
                }
            };
            match published {
                Ok(()) => {
                    on_progress(total, total);
                    return Ok(candidate);
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) if err.kind() == std::io::ErrorKind::CrossesDevices => {
                    write_temp_copy_with_progress(src, dir, &mut on_progress)?
                }
                Err(err) => return Err(err.into()),
            }
        };
        match staged.persist_noclobber(&candidate) {
            Ok(_) => {
                if matches!(publication, Publication::Move) {
                    remove_recording(src);
                }
                return Ok(candidate);
            }
            Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => {
                copied = Some(err.file);
            }
            Err(err) => return Err(err.error.into()),
        }
    }
    anyhow::bail!("could not allocate unique video filename")
}

/// Move a recorded video into a durable private clipboard directory under a
/// non-colliding filename so `text/uri-list` pastes survive process exit.
pub fn stage_video(dir: &Path, src: &Path, filename: &str) -> anyhow::Result<PathBuf> {
    stage_video_with_progress(dir, src, filename, |_, _| {})
}

/// Same as [`stage_video`], reporting byte transfer progress on cross-device moves.
pub fn stage_video_with_progress(
    dir: &Path,
    src: &Path,
    filename: &str,
    on_progress: impl FnMut(u64, u64),
) -> anyhow::Result<PathBuf> {
    let dest = move_file_unique_with_progress(dir, src, filename, '-', on_progress)?;
    prune_old_recordings(&dest);
    Ok(dest)
}

/// Remove abandoned temporary recording files (`.shotori_rec_*.mp4` and
/// `.shotori-part-*`) older than `max_age`.
pub fn cleanup_stale_temp_recordings(dir: &Path, max_age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let is_temp = (name_str.starts_with(TEMP_REC_PREFIX) && name_str.ends_with(".mp4"))
            || name_str.contains(PART_PREFIX);
        if !is_temp {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if now.duration_since(modified).is_ok_and(|age| age > max_age) {
            let path = entry.path();
            if let Err(err) = std::fs::remove_file(&path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!(
                    "[shotori] failed cleaning stale temp recording {}: {err}",
                    path.display()
                );
            }
        }
    }
}

// The two no-clobber writers append "-N" for MP4 and "_N" for GIF.
// Never prune a screenshot, an active recording, or an unrelated animation.
fn recording_name(name: &str) -> bool {
    const STAMP: &[u8] = b"0000-00-00_00-00-00";
    let Some((stamp, suffix)) = name
        .strip_prefix(VIDEO_PREFIX)
        .and_then(|s| s.strip_suffix(".mp4").or_else(|| s.strip_suffix(".gif")))
        .and_then(|s| s.split_at_checked(STAMP.len()))
    else {
        return false;
    };
    stamp.bytes().zip(STAMP).all(|(byte, &pattern)| {
        if pattern == b'0' {
            byte.is_ascii_digit()
        } else {
            byte == pattern
        }
    }) && (suffix.is_empty()
        || suffix
            .strip_prefix(['-', '_'])
            .is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())))
}

/// Keep the current offer and the newest earlier recordings in one cache.
/// A lexical sort gets same-second collisions wrong across formats.
pub fn prune_old_recordings(current: &Path) {
    let Ok(entries) = std::fs::read_dir(parent_dir(current)) else {
        return;
    };
    let mut recordings: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path == current || !recording_name(entry.file_name().to_str()?) {
                return None;
            }
            let metadata = entry.metadata().ok()?;
            if !metadata.is_file() {
                return None;
            }
            Some((metadata.modified().ok()?, path))
        })
        .collect();
    recordings.sort_unstable();
    for (_, path) in recordings.into_iter().rev().skip(VIDEO_KEEP - 1) {
        if let Err(err) = std::fs::remove_file(&path)
            && err.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!(
                "[shotori] failed pruning old clipboard recording {}: {err}",
                path.display()
            );
        }
    }
}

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

    #[test]
    fn unique_move_preserves_the_source_on_error_and_name_exhaustion() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join(".source.mp4");
        std::fs::write(&src, b"footage")?;
        let save = |parent: &Path| {
            move_file_unique_with_progress(parent, &src, "clip.mp4", '_', |_, _| {})
        };
        assert!(save(&dir.path().join("missing")).is_err());
        assert_eq!(std::fs::read(&src)?, b"footage");

        std::fs::write(dir.path().join("clip.mp4"), b"previous")?;
        for i in 1..=100 {
            std::fs::write(dir.path().join(format!("clip_{i}.mp4")), [i])?;
        }
        assert!(save(dir.path()).is_err());
        assert_eq!(std::fs::read(&src)?, b"footage");
        assert_eq!(std::fs::read(dir.path().join("clip.mp4"))?, b"previous");
        for i in 1..=100 {
            assert_eq!(
                std::fs::read(dir.path().join(format!("clip_{i}.mp4")))?,
                [i]
            );
        }

        let last = dir.path().join("clip_100.mp4");
        std::fs::remove_file(&last)?;
        let mut ticks = Vec::new();
        let saved =
            move_file_unique_with_progress(dir.path(), &src, "clip.mp4", '_', |done, total| {
                ticks.push((done, total));
            })?;
        assert_eq!(ticks, [(7, 7)]);
        assert_eq!(saved, last);
        assert_eq!(std::fs::read(saved)?, b"footage");
        assert!(!src.exists());
        Ok(())
    }

    #[test]
    fn rejected_recording_offer_keeps_original_and_previous_clipboard() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let name = "shotori_2026-12-21_10-00-00.mp4";
        let prior = dir.path().join(name);
        let src = dir.path().join(".shotori_rec_source.mp4");
        std::fs::write(&prior, b"previous")?;
        std::fs::write(&src, b"recoverable")?;
        let stage = |accept: bool| {
            deliver_file_unique_with_progress(
                dir.path(),
                &src,
                name,
                '-',
                |_, _| {},
                |path| {
                    assert_ne!(path, prior);
                    assert_eq!(std::fs::read(path)?, b"recoverable");
                    assert!(src.is_file());
                    anyhow::ensure!(accept, "clipboard rejected the file");
                    Ok(())
                },
            )
        };
        assert!(stage(false).is_err());
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 2);
        assert_eq!(std::fs::read(&src)?, b"recoverable");
        assert_eq!(std::fs::read(&prior)?, b"previous");
        let offered = stage(true)?;
        assert_eq!(std::fs::read(offered)?, b"recoverable");
        assert!(!src.exists());
        assert_eq!(std::fs::read(prior)?, b"previous");
        Ok(())
    }

    #[test]
    fn stage_video_moves_avoids_collisions_and_prunes_old_copies() {
        let dir = tempfile::tempdir().unwrap();
        let unrelated = dir.path().join("keep.mp4");
        std::fs::write(&unrelated, b"keep").unwrap();

        let src1 = dir.path().join("tmp1.mp4");
        let src2 = dir.path().join("tmp2.mp4");
        std::fs::write(&src1, b"first").unwrap();
        std::fs::write(&src2, b"second").unwrap();

        let err = stage_video(Path::new("relative"), &src1, "shotori_test.mp4").unwrap_err();
        assert!(err.to_string().contains("absolute"));

        let d1 = stage_video(dir.path(), &src1, "shotori_2026-12-21_10-00-00.mp4").unwrap();
        let d2 = stage_video(dir.path(), &src2, "shotori_2026-12-21_10-00-00.mp4").unwrap();
        assert_ne!(d1, d2);
        assert!(!src1.exists());
        assert!(!src2.exists());
        assert_eq!(std::fs::read(&d1).unwrap(), b"first");
        assert_eq!(std::fs::read(&d2).unwrap(), b"second");

        for i in 1..=12u32 {
            let tmp = dir.path().join(format!("batch_{i}.mp4"));
            std::fs::write(&tmp, format!("v{i}")).unwrap();
            let staged = stage_video(
                dir.path(),
                &tmp,
                &format!("shotori_2026-12-21_11-{i:02}-00.mp4"),
            )
            .unwrap();
            assert!(staged.exists());
        }

        let video_count = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.starts_with(VIDEO_PREFIX) && n.ends_with(".mp4")
            })
            .count();
        assert_eq!(video_count, VIDEO_KEEP);
        assert!(unrelated.exists());
    }

    #[test]
    fn recording_cache_shares_one_limit_and_protects_the_current_offer() -> anyhow::Result<()> {
        use std::time::{Duration, UNIX_EPOCH};
        let dir = tempfile::tempdir()?;
        let unrelated = [
            "shotori_demo.gif",
            "shotori_2026-12-21_10-00-00.png",
            ".shotori_rec_2026-12-21_10-00-00_123_1.mp4",
            "shotori_2026-12-21_10-00-00_preview.gif",
        ];
        for filename in unrelated {
            std::fs::write(dir.path().join(filename), b"keep")?;
        }
        let mut paths = Vec::new();
        for i in 0..(VIDEO_KEEP + 3) {
            let suffix = if i % 2 == 0 {
                format!("_{i}.gif")
            } else {
                format!("-{i}.mp4")
            };
            let path = dir
                .path()
                .join(format!("shotori_2026-12-21_10-00-00{suffix}"));
            std::fs::File::create(&path)?
                .set_modified(UNIX_EPOCH + Duration::from_secs(1_700_000_000 + i as u64))?;
            paths.push(path);
        }
        prune_old_recordings(&paths[0]);
        for (index, path) in paths.iter().enumerate() {
            assert_eq!(path.exists(), index == 0 || index > 3);
        }
        for filename in unrelated {
            assert!(dir.path().join(filename).exists());
        }
        Ok(())
    }

    #[test]
    fn staged_copy_rechecks_the_destination_after_transfer() -> anyhow::Result<()> {
        use std::fs;
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source.mp4");
        let target = dir.path().join("target.mp4");
        fs::write(&source, b"recording")?;
        fs::write(&target, b"previous")?;
        let original = target.metadata()?.permissions();
        let result = copy_file_with_progress(&source, &target, |done, total| {
            if done == total {
                let mut read_only = original.clone();
                read_only.set_readonly(true);
                fs::set_permissions(&target, read_only).unwrap();
            }
        });
        fs::set_permissions(&target, original)?;
        assert!(result.is_err());
        assert_eq!(fs::read(&source)?, b"recording");
        assert_eq!(fs::read(&target)?, b"previous");
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);

        // An explicitly named writable file still permits replacement.
        move_file_with_progress(&source, &target, |_, _| {})?;
        assert_eq!(fs::read(target)?, b"recording");
        assert!(!source.exists());
        Ok(())
    }

    #[test]
    fn copy_file_with_progress_reports_monotonic_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("source.bin");
        let dst = dir.path().join("dest.bin");
        let size = COPY_CHUNK_BYTES * 2 + 512 * 1024;
        let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src, &data).unwrap();

        let mut ticks = Vec::new();
        copy_file_with_progress(&src, &dst, |done, total| ticks.push((done, total))).unwrap();

        assert!(ticks.len() >= 4, "expected chunked ticks, got {ticks:?}");
        assert_eq!(ticks.first(), Some(&(0, size as u64)));
        assert_eq!(ticks.last(), Some(&(size as u64, size as u64)));
        for pair in ticks.windows(2) {
            assert!(pair[0].0 <= pair[1].0);
            assert_eq!(pair[0].1, size as u64);
        }
        assert_eq!(std::fs::read(&dst).unwrap(), data);
    }

    #[test]
    fn copy_noclobber_preserves_existing_file_and_cleanup_removes_only_stale_temps() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src.bin");
        let existing = dir.path().join("existing.mp4");
        std::fs::write(&src, b"new").unwrap();
        std::fs::write(&existing, b"original").unwrap();

        assert!(copy_file_noclobber_with_progress(&src, &existing, |_, _| {}).is_err());
        assert_eq!(std::fs::read(&existing).unwrap(), b"original");

        let fresh = dir.path().join(".shotori_rec_fresh.mp4");
        std::fs::write(&fresh, b"fresh").unwrap();
        cleanup_stale_temp_recordings(dir.path(), std::time::Duration::from_secs(3600));
        assert!(fresh.exists());
        assert!(existing.exists());
    }
}
