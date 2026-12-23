//! GIF is an explicit, post-stop export. A failed conversion must leave
//! both the completed MP4 and any previous destination untouched.
use anyhow::{Context, Result, ensure};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

pub(super) fn is_gif(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))
}

pub(super) fn finish(source: PathBuf, target: &Path) -> Result<PathBuf> {
    if !is_gif(target) {
        return Ok(source);
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(parent)?;
    // Stream the palette pass separately so a long recording doesn't
    // queue every decoded frame behind palette generation.
    let input = source.canonicalize()?;
    let palette = tempfile::NamedTempFile::new_in(parent)?;
    let filter = "fps=15:round=up,scale=min(1280\\,iw):-1:flags=lanczos";
    let run = |args: &[&str], output: &tempfile::NamedTempFile| -> Result<()> {
        let status = Command::new("ffmpeg")
            .args(["-nostdin", "-loglevel", "error", "-y", "-i"])
            .arg(&input)
            .args(args)
            .stdout(output.reopen()?)
            .status()
            .context("starting ffmpeg for GIF export")?;
        ensure!(
            status.success() && output.as_file().metadata()?.len() > 0,
            "GIF export failed ({status})"
        );
        Ok(())
    };
    run(
        &[
            "-vf",
            &format!("{filter},palettegen"),
            "-frames:v",
            "1",
            "-f",
            "image2pipe",
            "-c:v",
            "png",
            "pipe:1",
        ],
        &palette,
    )?;
    let palette_path = palette.path().canonicalize()?;
    run(
        &[
            "-i",
            palette_path.to_str().context("invalid palette path")?,
            "-filter_complex",
            &format!("[0:v]{filter}[v];[v][1:v]paletteuse"),
            "-loop",
            "0",
            "-f",
            "gif",
            "pipe:1",
        ],
        &tmp,
    )?;
    tmp.persist(target)?;
    if let Err(e) = std::fs::remove_file(&source) {
        eprintln!(
            "[shotori] could not remove intermediate {}: {e}",
            source.display()
        );
    }
    Ok(target.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_export_preserves_source_and_destination() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("bad.mp4");
        let output = dir.path().join("existing.GIF");
        std::fs::write(&input, b"bad").unwrap();
        std::fs::write(&output, b"keep").unwrap();
        assert!(finish(input.clone(), &output).is_err());
        assert!(input.exists());
        assert_eq!(std::fs::read(output).unwrap(), b"keep");
    }
    #[test]
    fn gif_is_published_after_encoding() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("test.mp4");
        let output = dir.path().join("test.gif");
        let Ok(status) = Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:duration=0.4",
                "-c:v",
                "mpeg4",
            ])
            .arg(&input)
            .status()
        else {
            return;
        };
        assert!(status.success());
        finish(input.clone(), &output).unwrap();
        assert!(std::fs::read(output).unwrap().starts_with(b"GIF89a"));
        assert!(!input.exists());
    }
}
