//! A CLI capture has no retry HUD. Save playable footage under a normal
//! filename when capture stops early or clipboard-only delivery fails.
use anyhow::{Context, Result};
use cli::RecordArgs;
use save_dialog::gif;
use std::path::{Path, PathBuf};

pub(super) fn deliver(
    args: &RecordArgs,
    source: PathBuf,
    destination: &Path,
    interruption: Option<&str>,
) -> i32 {
    if let Some(reason) = interruption {
        eprintln!("[shotori] recording stopped early: {reason}");
    }
    deliver_with(
        args,
        source,
        destination,
        interruption,
        save_dialog::copy_video,
    )
}

fn deliver_with(
    args: &RecordArgs,
    source: PathBuf,
    destination: &Path,
    interruption: Option<&str>,
    copy_temp: impl FnOnce(PathBuf) -> Result<PathBuf>,
) -> i32 {
    let copy_only = args.clipboard && args.path.is_none();
    if copy_only && interruption.is_none() {
        match copy_temp(source.clone()) {
            Ok(path) => {
                if !args.no_notify {
                    notification::video_copied(&path);
                }
                return 0;
            }
            Err(error) => eprintln!("[shotori] copy recording failed: {error:#}"),
        }
    }

    // Never treat a saved fallback as successful delivery of a requested
    // copy, conversion or uninterrupted capture.
    let mut fallback = copy_only;
    let saved = if gif::is_gif(destination) {
        let result = if interruption.is_some() {
            gif::export(&source, destination, gif::Publish::Unique)
        } else {
            gif::finish(source.clone(), destination)
        };
        result.or_else(|error| {
            eprintln!("[shotori] GIF export failed: {error:#}");
            fallback = true;
            save_mp4(&source, &destination.with_extension("mp4"))
        })
    } else if source == destination || source == destination.with_extension("recovered.mp4") {
        // Exact MP4 targets and native partial recoveries may already
        // be published. Both backends leave generated names for save_mp4.
        Ok(source.clone())
    } else {
        save_mp4(&source, destination)
    };
    let path = match saved {
        Ok(path) => path,
        Err(error) => {
            eprintln!(
                "[shotori] saving recording to {} failed: {error:#}. MP4 retained at {}",
                destination.display(),
                source.display()
            );
            return 1;
        }
    };

    if interruption.is_some() {
        eprintln!("[shotori] partial recording at {}", path.display());
        if !args.no_notify {
            notification::video_partial(&path);
        }
        return 1;
    }
    eprintln!("[shotori] recording saved at {}", path.display());
    if args.clipboard && !fallback {
        if let Err(error) = clipboard::copy_file(&path) {
            eprintln!("[shotori] copy recording failed: {error:#}");
            return 1;
        }
        if !args.no_notify {
            notification::video_copied(&path);
        }
    } else if !args.no_notify {
        notification::video_saved(&path);
    }
    i32::from(fallback)
}

fn save_mp4(source: &Path, destination: &Path) -> Result<PathBuf> {
    let target = std::path::absolute(destination)?;
    system::clipboard_files::move_file_unique_with_progress(
        target.parent().context("missing output directory")?,
        source,
        &target
            .file_name()
            .context("missing recording name")?
            .to_string_lossy(),
        '_',
        |_, _| {},
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn cli_generated_recordings_publish_once_without_replacing_existing_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let args = RecordArgs {
            path: Some(dir.path().to_owned()),
            no_notify: true,
            ..Default::default()
        };
        let output = super::super::resolve_record_path(args.path.as_deref());
        let target = output.path();
        let stem = target.file_stem().unwrap().to_string_lossy();
        let source = dir.path().join(".shotori-part-staged.mp4");
        fs::write(target, b"previous")?;
        for index in 1..=2 {
            fs::write(&source, [index])?;
            assert_eq!(deliver(&args, source.clone(), target, None), 0);
            assert!(!source.exists());
            assert_eq!(fs::read(target)?, b"previous");
            let saved = dir.path().join(format!("{stem}_{index}.mp4"));
            assert_eq!(fs::read(&saved)?, [index]);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                assert_eq!(fs::metadata(saved)?.permissions().mode() & 0o777, 0o600);
            }
        }
        Ok(())
    }

    #[test]
    fn cli_copy_failure_saves_the_recording_without_replacing_a_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join(".staged.mp4");
        let output = super::super::resolve_record_path(Some(dir.path()));
        let destination = output.path();
        fs::write(destination, b"previous")?;
        let args = RecordArgs {
            clipboard: true,
            no_notify: true,
            ..Default::default()
        };
        for (index, reason) in [None, Some("write failed")].into_iter().enumerate() {
            fs::write(&source, b"footage")?;
            let code = deliver_with(&args, source.clone(), destination, reason, |path| {
                assert!(reason.is_none(), "an interruption goes straight to Save");
                assert_eq!(path, source);
                anyhow::bail!("cannot stage file")
            });
            assert_eq!(code, 1);
            assert!(!source.exists());
            assert_eq!(fs::read(destination)?, b"previous");
            let name = destination.file_stem().unwrap().to_string_lossy();
            let file = dir.path().join(format!("{name}_{}.mp4", index + 1));
            assert_eq!(fs::read(file)?, b"footage");
        }
        Ok(())
    }

    #[test]
    fn cli_fallback_save_failure_keeps_the_only_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join(".staged.mp4");
        let target = dir.path().join("missing/out.mp4");
        fs::write(&source, b"footage")?;
        let args = RecordArgs {
            path: Some(target.clone()),
            no_notify: true,
            ..Default::default()
        };
        assert_eq!(
            deliver(&args, source.clone(), &target, Some("write failed")),
            1
        );
        assert_eq!(fs::read(source)?, b"footage");
        Ok(())
    }

    #[test]
    fn failed_cli_gif_export_saves_mp4_beside_the_requested_target() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join(".staged.mp4");
        let target = dir.path().join("clip.gif");
        fs::write(&source, b"invalid for conversion")?;
        fs::write(&target, b"previous")?;
        fs::write(dir.path().join("clip.mp4"), b"unrelated")?;
        let args = RecordArgs {
            path: Some(target.clone()),
            no_notify: true,
            ..Default::default()
        };
        let code = deliver(&args, source.clone(), &target, Some("encoder stopped"));
        assert_eq!(code, 1);
        assert!(!source.exists());
        assert_eq!(
            fs::read(dir.path().join("clip_1.mp4"))?,
            b"invalid for conversion"
        );
        assert_eq!(fs::read(dir.path().join("clip.mp4"))?, b"unrelated");
        assert_eq!(fs::read(target)?, b"previous");
        Ok(())
    }

    #[test]
    fn interrupted_cli_gif_uses_a_unique_destination() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join(".staged.mp4");
        let target = dir.path().join("clip.gif");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:rate=30",
                "-frames:v",
                "2",
                "-c:v",
                "mpeg4",
            ])
            .arg(&source)
            .status();
        if matches!(&status, Err(error) if error.kind() == std::io::ErrorKind::NotFound) {
            return Ok(());
        }
        assert!(status?.success());
        fs::write(&target, b"previous")?;
        let args = RecordArgs {
            path: Some(target.clone()),
            no_notify: true,
            ..Default::default()
        };
        assert_eq!(
            deliver(&args, source.clone(), &target, Some("encoder stopped")),
            1
        );
        assert!(!source.exists());
        assert_eq!(fs::read(target)?, b"previous");
        assert!(fs::read(dir.path().join("clip_1.gif"))?.starts_with(b"GIF89a"));
        Ok(())
    }
}
