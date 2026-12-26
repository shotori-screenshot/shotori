//! Post-stop GIF export for the recording HUD and CLI. FFmpeg never
//! opens the destination and the original MP4 survives any failure.
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::NamedTempFile;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Publish {
    /// The user explicitly chose the complete path.
    Replace,
    /// The picker returned a stem. Appending an extension grants no overwrite approval.
    CreateNew,
    /// Automatic exports take the first available numbered name.
    Unique,
}

pub fn is_gif(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
}

/// CLI recordings already live at their final path unless conversion was requested.
pub fn finish(source: PathBuf, target: &Path) -> Result<PathBuf> {
    if is_gif(target) {
        export(&source, target, Publish::Replace)
    } else {
        Ok(source)
    }
}

/// Convert a completed temporary recording and return the actual published path.
pub fn export(source: &Path, target: &Path, mode: Publish) -> Result<PathBuf> {
    export_with(source, target, mode, |_| Ok(()))
}

/// A clipboard export needs a native acknowledgement as well as a complete
/// file. Keep the original recording until the recipient accepts the URI.
pub(super) fn export_with(
    source: &Path,
    target: &Path,
    mode: Publish,
    deliver: impl FnOnce(&Path) -> Result<()>,
) -> Result<PathBuf> {
    ensure!(is_gif(target), "expected a GIF destination");
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    // If another writer wins a previously free name while both passes run,
    // do not overwrite their new file.
    let replace = mode == Publish::Replace && writable_target(target)?;
    let input = source.canonicalize()?;
    if replace {
        ensure!(input != target.canonicalize()?, "cannot replace GIF source");
    }
    let output = NamedTempFile::new_in(parent)?;
    encode(&input, &output)?;
    output.as_file().sync_all()?;
    let path = if replace {
        ensure!(writable_target(target)?, "GIF destination disappeared");
        output.persist(target).map_err(|e| e.error)?;
        target.to_path_buf()
    } else {
        publish_new(output, target, mode == Publish::Unique)?
    };
    if let Err(error) = deliver(&path) {
        // A rejected clipboard offer owns only the newly allocated name.
        // Keep the source available for retry and avoid leaking a second
        // full-size file on every failed attempt.
        if mode == Publish::Unique
            && let Err(cleanup) = std::fs::remove_file(&path)
        {
            eprintln!(
                "[shotori] removing unclaimed GIF {}: {cleanup}",
                path.display()
            );
        }
        return Err(error);
    }
    if let Err(e) = std::fs::remove_file(source) {
        eprintln!(
            "[shotori] could not remove intermediate {}: {e}",
            source.display()
        );
    }
    Ok(path)
}

fn writable_target(path: &Path) -> Result<bool> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    // Rename alone can replace a read-only file or unlink a symlink.
    ensure!(meta.is_file(), "expected a regular GIF destination");
    ensure!(!meta.permissions().readonly(), "read-only GIF destination");
    File::options().write(true).open(path)?;
    Ok(true)
}

fn publish_new(mut output: NamedTempFile, target: &Path, unique: bool) -> Result<PathBuf> {
    let mut path = target.to_path_buf();
    for index in 0..10_000 {
        if index > 0 {
            let mut name = target.file_stem().context("missing GIF name")?.to_owned();
            name.push(format!("_{index}."));
            name.push(target.extension().context("missing GIF extension")?);
            path.set_file_name(name);
        }
        match output.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if unique && e.error.kind() == io::ErrorKind::AlreadyExists => output = e.file,
            Err(e) => return Err(e.error.into()),
        }
    }
    anyhow::bail!("could not find an unused GIF filename")
}

#[derive(Debug)]
struct MissingFfmpeg;

impl std::fmt::Display for MissingFfmpeg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ffmpeg executable not found")
    }
}

/// A missing recording or output folder also reports NotFound. Only a
/// missing executable should trigger installation guidance.
pub fn missing_ffmpeg(error: &anyhow::Error) -> bool {
    error.is::<MissingFfmpeg>()
}

fn run(command: &mut Command, stage: &str) -> Result<()> {
    let mut child = command
        .spawn()
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => anyhow::Error::new(error).context(MissingFfmpeg),
            _ => error.into(),
        })
        .with_context(|| format!("starting ffmpeg for GIF {stage}"))?;
    let status = child.wait()?;
    ensure!(status.success(), "GIF {stage} failed ({status})");
    Ok(())
}

fn encode(input: &Path, output: &NamedTempFile) -> Result<()> {
    // Run the palette pass separately so a long recording doesn't queue
    // every decoded frame behind palette generation. Take the latest
    // repaint in each 1/15 s interval, including a partial last interval.
    // Rounding all timestamps up could move the final repaint past EOF.
    let filter = r"fps=15:round=down:eof_action=pass,scale=min(1280\,iw):-1:flags=lanczos";
    let ffmpeg = || {
        let mut cmd = Command::new("ffmpeg");
        cmd.args([
            "-nostdin",
            "-loglevel",
            "error",
            "-xerror",
            "-abort_on",
            "empty_output",
            "-i",
        ])
        .arg(input);
        cmd
    };
    // Pass the palette by descriptor. No path encoding conversion is needed.
    let mut palette = tempfile::tempfile()?;
    run(
        ffmpeg()
            .args([
                "-vf",
                &format!("{filter},palettegen"),
                "-frames:v",
                "1",
                "-f",
                "image2pipe",
                "-c:v",
                "png",
                "pipe:1",
            ])
            .stdout(palette.try_clone()?),
        "palette generation",
    )?;
    palette.rewind()?;
    run(
        ffmpeg()
            .args([
                "-i",
                "pipe:0",
                "-filter_complex",
                &format!("[0:v]{filter}[v];[v][1:v]paletteuse"),
                "-loop",
                "0",
                "-f",
                "gif",
                "pipe:1",
            ])
            .stdin(palette)
            .stdout(output.reopen()?),
        "export",
    )?;
    check_output(output.as_file())
}

fn check_output(mut output: &File) -> Result<()> {
    // A failed final flush can leave partial bytes despite an apparently
    // successful encoder exit. Check the signature, dimensions and trailer.
    output.rewind()?;
    let mut header = [0; 10];
    output.read_exact(&mut header)?;
    ensure!(
        &header[..6] == b"GIF89a" && header[6..8] != [0, 0] && header[8..10] != [0, 0],
        "invalid GIF header"
    );
    output.seek(SeekFrom::End(-2))?;
    let mut trailer = [0; 2];
    output.read_exact(&mut trailer)?;
    ensure!(&trailer == b"\x00;", "incomplete GIF output");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Write};

    fn recording(path: &Path, video: &str, frames: &str) -> Result<bool> {
        let result = Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                video,
                "-frames:v",
                frames,
                "-c:v",
                "mpeg4",
            ])
            .arg(path)
            .status();
        if matches!(&result, Err(e) if e.kind() == io::ErrorKind::NotFound) {
            // FFmpeg is optional in minimal CI containers.
            return Ok(false);
        }
        ensure!(result?.success(), "could not create test video");
        Ok(true)
    }

    #[test]
    fn only_a_missing_executable_needs_ffmpeg_installation() -> Result<()> {
        let root = tempfile::tempdir()?;
        let missing = root.path().join("missing");
        let err = run(&mut Command::new(&missing), "export").unwrap_err();
        assert!(missing_ffmpeg(&err.context("export failed")));
        let target = root.path().join("file.gif");
        let err = export(&missing, &target, Publish::Replace).unwrap_err();
        assert!(!missing_ffmpeg(&err));
        Ok(())
    }

    #[test]
    fn failed_export_preserves_source_and_destination() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("bad.mp4");
        let output = dir.path().join("existing.GIF");
        fs::write(&input, b"bad")?;
        fs::write(&output, b"keep")?;
        assert_eq!(finish(input.clone(), &input)?, input);
        assert!(finish(input.clone(), &output).is_err());
        assert_eq!(fs::read(input)?, b"bad");
        assert_eq!(fs::read(output)?, b"keep");
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
        Ok(())
    }

    #[test]
    fn gif_copy_keeps_the_recording_until_the_file_offer_is_accepted() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("clip.mp4");
        if !recording(&input, "testsrc2=size=64x64:rate=30", "2")? {
            return Ok(());
        }
        let original = fs::read(&input)?;
        let prior = dir.path().join("clip.gif");
        fs::write(&prior, b"prior offer")?;
        let rejected = export_with(&input, &prior, Publish::Unique, |path| {
            assert!(fs::read(path)?.starts_with(b"GIF89a"));
            assert!(input.is_file());
            anyhow::bail!("clipboard unavailable")
        });
        assert_eq!(rejected.unwrap_err().to_string(), "clipboard unavailable");
        assert_eq!(fs::read(&input)?, original);
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
        let accepted = export_with(&input, &prior, Publish::Unique, |path| {
            assert!(fs::read(path)?.starts_with(b"GIF89a"));
            assert!(input.is_file());
            Ok(())
        })?;
        assert!(accepted.is_file());
        assert!(!input.exists());
        assert_eq!(fs::read(prior)?, b"prior offer");
        Ok(())
    }

    #[test]
    fn gif_is_published_after_encoding() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("test.mp4");
        let output = dir.path().join("replace.GIF");
        if !recording(&input, "testsrc2=size=64x64:rate=30", "12")? {
            return Ok(());
        }
        fs::write(&output, b"old")?;
        assert_eq!(finish(input.clone(), &output)?, output);
        assert!(!input.exists());
        let bytes = fs::read(&output)?;
        assert!(bytes.starts_with(b"GIF89a"));
        let repeat = b"NETSCAPE2.0\x03\x01\0\0";
        assert!(bytes.windows(repeat.len()).any(|w| w == repeat));
        // 12 frames at 30 fps should decode into six frames at 15 fps.
        let decoded = Command::new("ffmpeg")
            .args(["-nostdin", "-loglevel", "error", "-xerror", "-i"])
            .arg(output)
            .args([
                "-fps_mode",
                "passthrough",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgb24",
                "pipe:1",
            ])
            .output()?;
        assert!(
            decoded.status.success(),
            "{}",
            String::from_utf8_lossy(&decoded.stderr)
        );
        assert_eq!(decoded.stdout.len(), 6 * 64 * 64 * 3);
        Ok(())
    }

    #[test]
    fn final_repaint_shorter_than_a_gif_tick_survives_resampling() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("last.mp4");
        let output = dir.path().join("last.gif");
        // The last of eight 60 Hz frames turns white only 16.7 ms before
        // EOF. Rounding its timestamp up put it past the final GIF tick.
        if !recording(
            &input,
            "color=c=black:s=64x64:r=60,drawbox=color=white:t=fill:enable='eq(n,7)'",
            "8",
        )? {
            return Ok(());
        }
        export(&input, &output, Publish::CreateNew)?;
        let decoded = Command::new("ffmpeg")
            .args(["-nostdin", "-loglevel", "error", "-xerror", "-i"])
            .arg(output)
            .args([
                "-fps_mode",
                "passthrough",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "gray",
                "pipe:1",
            ])
            .output()?;
        assert!(decoded.status.success());
        assert_eq!(decoded.stdout.len(), 2 * 64 * 64);
        let (first, last) = decoded.stdout.split_at(64 * 64);
        assert!(first.iter().all(|p| *p < 10));
        assert!(last.iter().all(|p| *p > 245));
        Ok(())
    }

    #[test]
    fn short_recording_keeps_one_frame_and_protects_unconfirmed_names() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let input = dir.path().join("test.mp4");
        if !recording(&input, "testsrc2=size=2560x64:rate=240", "1")? {
            return Ok(());
        }
        let output = dir.path().join("shotori.gif");
        let second = dir.path().join("shotori_1.gif");
        fs::write(&output, b"keep")?;
        fs::write(&second, b"keep too")?;
        assert!(export(&input, &output, Publish::CreateNew).is_err());
        assert!(input.exists());
        let path = export(&input, &output, Publish::Unique)?;
        assert_eq!(path, dir.path().join("shotori_2.gif"));
        assert_eq!(fs::read(output)?, b"keep");
        assert_eq!(fs::read(second)?, b"keep too");
        assert!(!input.exists());
        assert_eq!(&fs::read(path)?[..10], b"GIF89a\0\x05\x20\0");
        assert_eq!(fs::read_dir(dir.path())?.count(), 3);
        Ok(())
    }

    #[test]
    fn truncated_encoder_output_is_not_publishable() -> Result<()> {
        for bytes in [
            b"".as_slice(),
            b"GIF89a\x40\0\x40\0\x80",
            b"GIF89a\0\0\x40\0\x00;",
            b"not a gif\0\0;",
        ] {
            let mut out = tempfile::tempfile()?;
            out.write_all(bytes)?;
            assert!(check_output(&out).is_err());
        }
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn gif_replacement_rejects_links_and_nonwritable_destinations() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir()?;
        let dest = dir.path().join("shotori.gif");
        let alias = dir.path().join("alias.gif");
        symlink(&dest, &alias)?;
        assert!(writable_target(&alias).is_err());
        assert!(!writable_target(&dest)?);
        fs::write(&dest, b"keep")?;
        assert!(writable_target(&alias).is_err());
        assert!(writable_target(dir.path()).is_err());
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o444))?;
        assert!(writable_target(&dest).is_err());
        assert_eq!(fs::read(&dest)?, b"keep");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_paths_round_trip_without_loss() -> Result<()> {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let dir = tempfile::tempdir()?;
        let parent = dir.path().join(OsStr::from_bytes(b"\xff"));
        fs::create_dir(&parent)?;
        let input = parent.join("record.mp4");
        if !recording(&input, "testsrc2=size=64x64:rate=30", "1")? {
            return Ok(());
        }
        let output = parent.join(OsStr::from_bytes(b"\xfe.gif"));
        assert_eq!(export(&input, &output, Publish::CreateNew)?, output);
        assert!(output.is_file());
        assert!(!input.exists());
        Ok(())
    }
}
