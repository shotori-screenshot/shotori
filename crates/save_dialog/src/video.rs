//! Only a completed recording can be published. The picker runs on the
//! main thread, while conversion and cross-device copies run on a worker.
use super::{FIXED_PATH, Picker, gif, picker_dir};
use anyhow::{Context, Result, ensure};
use model::settings;
use std::path::{Path, PathBuf};
use system::{DirectoryBackend, System, clipboard_files};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RecordingFormat {
    #[default]
    Mp4,
    Gif,
}

impl RecordingFormat {
    const MAX_FORMAT_BYTES: u64 = 16;
    const STATE_FILE: &'static str = "last-record-format";

    /// Editor state is independent of explicit CLI destinations, one-off
    /// picker overrides and the screenshot format in settings.toml.
    pub fn last_selected() -> Self {
        System::state()
            .as_deref()
            .map(Self::read_from)
            .unwrap_or_default()
    }

    fn read_from(dir: &Path) -> Self {
        let path = dir.join(Self::STATE_FILE);
        match fs::state_text(&path, Self::MAX_FORMAT_BYTES) {
            Ok(Some(value)) if value.trim().eq_ignore_ascii_case("gif") => Self::Gif,
            Ok(_) => Self::Mp4,
            Err(error) => {
                eprintln!("[shotori] reading {}: {error}", path.display());
                Self::Mp4
            }
        }
    }

    pub fn remember(self) -> Result<()> {
        self.write_to(&System::state().context("recording state directory unavailable")?)
    }

    fn write_to(self, dir: &Path) -> Result<()> {
        fs::write_state_text(
            &dir.join(Self::STATE_FILE),
            self.extension(),
            Self::MAX_FORMAT_BYTES,
        )?;
        Ok(())
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Mp4 => "mp4",
            Self::Gif => "gif",
        }
    }

    pub(super) fn suggested_name(self) -> String {
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H-%M-%S");
        format!("shotori_{stamp}.{}", self.extension())
    }
}

/// The native picker confirms only the exact path it returned. Appending
/// an extension must never grant permission to overwrite another file.
#[derive(Clone, Debug)]
pub struct VideoDestination {
    path: PathBuf,
    format: RecordingFormat,
    implicit: bool,
}

impl VideoDestination {
    fn chosen(mut path: PathBuf, preferred: RecordingFormat) -> Result<Self> {
        let implicit = path.extension().is_none_or(|ext| ext.is_empty());
        let format = if implicit {
            ensure!(
                path.set_extension(preferred.extension()),
                "missing recording filename"
            );
            preferred
        } else if gif::is_gif(&path) {
            RecordingFormat::Gif
        } else {
            ensure!(
                path.extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4")),
                "expected a .gif or .mp4 recording path"
            );
            RecordingFormat::Mp4
        };
        Ok(Self {
            path,
            format,
            implicit,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn format(&self) -> RecordingFormat {
        self.format
    }

    // A rename is the fast path for an explicitly chosen MP4. GIF export
    // must never take this shortcut, even on the same filesystem.
    pub fn try_move(&self, source: &Path) -> Result<bool> {
        if self.format == RecordingFormat::Gif {
            return Ok(false);
        }
        let moved = if self.implicit {
            std::fs::hard_link(source, &self.path)
        } else {
            system::rename_export(source, &self.path)
        };
        match moved {
            Ok(()) => {
                if self.implicit {
                    remove_source(source);
                }
                saved(&self.path, true);
                Ok(true)
            }
            Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save(&self, source: &Path, progress: impl FnMut(u64, u64)) -> Result<PathBuf> {
        match self.format {
            RecordingFormat::Gif => {
                let mode = if self.implicit {
                    gif::Publish::CreateNew
                } else {
                    gif::Publish::Replace
                };
                gif::export(source, &self.path, mode)?;
            }
            RecordingFormat::Mp4 if self.implicit => {
                clipboard_files::copy_file_noclobber_with_progress(source, &self.path, progress)?;
                remove_source(source);
            }
            RecordingFormat::Mp4 => {
                clipboard_files::move_file_with_progress(source, &self.path, progress)?
            }
        }
        saved(&self.path, true);
        Ok(self.path.clone())
    }
}

fn remove_source(source: &Path) {
    if let Err(error) = std::fs::remove_file(source) {
        eprintln!(
            "[shotori] could not remove temporary recording {}: {error}",
            source.display()
        );
    }
}

pub fn choose_video_destination(preferred: RecordingFormat) -> Result<Option<VideoDestination>> {
    if let Some(path) = FIXED_PATH.get() {
        // Debug paths are literal, even when the test uses a nonstandard suffix.
        return Ok(Some(VideoDestination {
            path: path.clone(),
            format: if gif::is_gif(path) {
                RecordingFormat::Gif
            } else {
                preferred
            },
            implicit: false,
        }));
    }
    let picker = Picker::Video(preferred);
    let dir = picker_dir();
    let name = preferred.suggested_name();
    let Some(path) = picker.choose(Some(&dir), &name)? else {
        return Ok(None);
    };
    VideoDestination::chosen(path, preferred).map(Some)
}

pub fn save_video_direct_with_progress(
    source: PathBuf,
    format: RecordingFormat,
    progress: impl FnMut(u64, u64),
) -> Result<PathBuf> {
    // Remembering the last picker location must never redirect automatic saves.
    let dir = std::path::absolute(settings::current().export().resolved_save_dir()?)?;
    std::fs::create_dir_all(&dir)?;
    let name = format.suggested_name();
    let dest = match format {
        RecordingFormat::Mp4 => {
            clipboard_files::move_file_unique_with_progress(&dir, &source, &name, '_', progress)?
        }
        RecordingFormat::Gif => gif::export(&source, &dir.join(name), gif::Publish::Unique)?,
    };
    saved(&dest, false);
    Ok(dest)
}

// Only the controller knows whether to announce a complete or partial recording.
fn saved(dest: &Path, manual: bool) {
    let current = settings::current();
    let export = current.export();
    if manual
        && FIXED_PATH.get().is_none()
        && export.remember_last_dir
        && let Some(parent) = dest.parent().filter(|d| !d.as_os_str().is_empty())
    {
        settings::write_last_save_dir(parent);
    }
    println!("[shotori] saved recording → {}", dest.display());
    if export.copy_on_save
        && let Err(err) = clipboard::copy_file(dest)
    {
        eprintln!("[shotori] video copy_on_save failed: {err:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn recording_format_survives_reopen_and_is_independent_of_picker_overrides() -> Result<()> {
        use RecordingFormat::*;
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state");
        let read = || RecordingFormat::read_from(&state);
        assert_eq!(read(), Mp4);
        Gif.write_to(&state)?;
        assert_eq!(read(), Gif);
        let dest = VideoDestination::chosen("one-off.mp4".into(), read())?;
        assert_eq!(dest.format(), Mp4);
        assert_eq!(read(), Gif);
        Mp4.write_to(&state)?;
        assert_eq!(read(), Mp4);
        let file = state.join(RecordingFormat::STATE_FILE);
        for bad in [&b""[..], b"avi", b"gif\xff", b"gif               corrupted"] {
            fs::write(&file, bad)?;
            assert_eq!(read(), Mp4);
        }
        assert!(Gif.write_to(&file).is_err());
        assert_eq!(read(), Mp4);
        Ok(())
    }

    #[test]
    fn recording_destination_honors_explicit_format_and_protects_implicit_names() -> Result<()> {
        use RecordingFormat::*;
        for (name, preferred, expected, implicit, format) in [
            ("clip", Mp4, "clip.mp4", true, Mp4),
            ("clip", Gif, "clip.gif", true, Gif),
            ("clip.", Gif, "clip.gif", true, Gif),
            ("clip.GiF", Mp4, "clip.GiF", false, Gif),
            ("clip.MP4", Gif, "clip.MP4", false, Mp4),
            ("take.2.gif", Gif, "take.2.gif", false, Gif),
        ] {
            let dest = VideoDestination::chosen(name.into(), preferred)?;
            assert_eq!(dest.path(), Path::new(expected));
            assert_eq!(dest.format(), format);
            assert_eq!(dest.implicit, implicit);
        }
        assert!(VideoDestination::chosen("clip.avi".into(), Mp4).is_err());
        assert!(VideoDestination::chosen(PathBuf::new(), Gif).is_err());
        assert!(Gif.suggested_name().ends_with(".gif"));
        assert!(Mp4.suggested_name().ends_with(".mp4"));
        Ok(())
    }

    #[test]
    #[cfg(unix)]
    fn explicit_mp4_picker_rejects_read_only_files_and_links_on_both_paths() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("source.mp4");
        let target = dir.path().join("target.mp4");
        let alias = dir.path().join("alias.mp4");
        fs::write(&source, b"recording")?;
        let reject = |path: &Path| -> Result<()> {
            let dest = VideoDestination::chosen(path.to_owned(), RecordingFormat::Mp4)?;
            assert!(dest.try_move(&source).is_err());
            assert!(dest.save(&source, |_, _| {}).is_err());
            assert_eq!(fs::read(&source)?, b"recording");
            Ok(())
        };
        symlink(&target, &alias)?;
        reject(&alias)?;
        assert!(!target.exists());
        fs::write(&target, b"previous")?;
        reject(&alias)?;
        assert!(alias.is_symlink());
        fs::set_permissions(&target, fs::Permissions::from_mode(0o444))?;
        reject(&target)?;
        assert_eq!(fs::read(target)?, b"previous");
        Ok(())
    }

    #[test]
    fn rename_never_delivers_mp4_bytes_as_gif_or_clobbers_a_completed_name() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join("original.mp4");
        fs::write(&source, b"original")?;
        for format in [RecordingFormat::Mp4, RecordingFormat::Gif] {
            let dest = VideoDestination::chosen(dir.path().join("clip"), format)?;
            fs::write(dest.path(), b"kept")?;
            let moved = dest.try_move(&source);
            if format == RecordingFormat::Gif {
                assert!(!moved?);
            } else {
                assert!(moved.is_err());
                assert!(dest.save(&source, |_, _| {}).is_err());
            }
            assert_eq!(fs::read(dest.path())?, b"kept");
            assert_eq!(fs::read(&source)?, b"original");
        }
        let dest = VideoDestination::chosen(dir.path().join("new.GIF"), RecordingFormat::Mp4)?;
        assert!(!dest.try_move(&source)?);
        assert!(!dest.path().exists());
        assert_eq!(fs::read(&source)?, b"original");
        Ok(())
    }
}
