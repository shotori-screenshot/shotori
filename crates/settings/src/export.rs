//! `[export]` settings: default save directory, direct-save mode (issue #42),
//! dialog folder memory, filename template, image format, and compression.

use ::system::{DirectoryBackend, System};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use anyhow::Context as _;
use serde::Deserialize;

/// Factory filename stem (without extension). Supports `chrono` strftime
/// tokens (`%Y`, `%m`, `%d`, `%H`, `%M`, `%S`, `%3f`, …) plus `{w}` and
/// `{h}` for the exported physical width and height.
pub const DEFAULT_FILENAME_TEMPLATE: &str = "Shotori_%Y-%m-%d_%H-%M-%S_%3f";

/// Default display string shown when `save_dir` is unset (`None`).
pub const DEFAULT_SAVE_DIR_DISPLAY: &str = "~/Pictures/Shotori";

pub use image_codec::{ExportFormat, PngCompression};

/// The conventional save directory `~/Pictures/Shotori` (dialog default /
/// created on demand)
fn save_dir() -> anyhow::Result<PathBuf> {
    Ok(System::pictures()
        .context("missing pictures directory")?
        .join("Shotori"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportSettings {
    /// Custom default save directory (`None` = `~/Pictures/Shotori`).
    /// Stored un-expanded so `~/...` stays portable across home paths.
    pub save_dir: Option<String>,
    /// Save directly to `save_dir` on Save / Ctrl+S without opening the
    /// native file dialog (issue #42).
    pub auto_save: bool,
    /// When the file dialog is used, start in the directory chosen during
    /// the previous dialog save (persisted under `$XDG_STATE_HOME/shotori`).
    pub remember_last_dir: bool,
    /// Filename stem template (strftime + `{w}`, `{h}`).
    pub filename_template: String,
    /// Default file format for saved images.
    pub format: ExportFormat,
    /// DEFLATE effort when `format == ExportFormat::Png`.
    pub png_compression: PngCompression,
    /// Quality (`1..=100`) when `format == ExportFormat::Jpeg`.
    pub jpeg_quality: u8,
    /// Also copy the image to the clipboard whenever saving to disk.
    pub copy_on_save: bool,
    /// Automatically write a backup copy into `save_dir` whenever copying to
    /// the clipboard.
    pub save_on_copy: bool,
    /// Also save copied images to a private runtime file and offer
    /// `text/uri-list` alongside `image/png`, so X11/Xwayland apps without
    /// `INCR` selection support can paste large screenshots. Off by default
    /// because offering `text/*` triggers text-history watchers such as
    /// `wl-paste --type text --watch cliphist store`.
    pub clipboard_file_uri: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            save_dir: None,
            auto_save: false,
            remember_last_dir: false,
            filename_template: DEFAULT_FILENAME_TEMPLATE.to_owned(),
            format: ExportFormat::Png,
            png_compression: PngCompression::Balanced,
            jpeg_quality: 90,
            copy_on_save: false,
            save_on_copy: false,
            clipboard_file_uri: false,
        }
    }
}

impl ExportSettings {
    /// Human-readable folder string for the Settings UI (`~/Pictures/Shotori`
    /// when using the factory default).
    pub fn display_save_dir(&self) -> &str {
        self.save_dir.as_deref().unwrap_or(DEFAULT_SAVE_DIR_DISPLAY)
    }

    /// Resolve the configured save directory (`~` expanded), falling back to
    /// `~/Pictures/Shotori` when `save_dir` is unset.
    pub fn resolved_save_dir(&self) -> anyhow::Result<PathBuf> {
        match self.save_dir.as_deref() {
            Some(custom) => expand_tilde_path(custom),
            None => save_dir(),
        }
    }

    /// Normalize and set `save_dir` (`None` or blank resets to default).
    pub fn set_save_dir(&mut self, dir: Option<String>) {
        self.save_dir = dir.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    }

    /// Validate and set `filename_template`; invalid input returns an
    /// explanation without mutating the current template.
    pub fn set_filename_template(&mut self, raw: &str) -> Result<(), &'static str> {
        let valid = validate_filename_template(raw)?;
        self.filename_template = valid;
        Ok(())
    }
}

/// Expand a leading `~` or `~/` against `$HOME`. Relative or absolute paths
/// without `~` pass through unchanged.
pub fn expand_tilde_path(raw: &str) -> anyhow::Result<PathBuf> {
    let trimmed = raw.trim();
    if trimmed == "~" {
        let home = System::home().context("HOME environment variable is not set")?;
        return Ok(PathBuf::from(home));
    }
    if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = System::home().context("HOME environment variable is not set")?;
        return Ok(PathBuf::from(home).join(rest));
    }
    Ok(PathBuf::from(trimmed))
}

/// Validate a filename stem template: must be a single path component (no
/// `/`, `\`, NUL, or `..`) and contain valid `chrono` strftime specifiers.
pub fn validate_filename_template(raw: &str) -> Result<String, &'static str> {
    let trimmed = raw.trim().trim_matches('.');
    if trimmed.is_empty() {
        return Err("filename template cannot be empty");
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed.contains('\0') {
        return Err("filename template cannot contain path separators");
    }
    if trimmed == "." || trimmed == ".." {
        return Err("filename template cannot be a relative directory marker");
    }
    let probe = trimmed.replace("{w}", "1920").replace("{h}", "1080");
    if chrono::format::StrftimeItems::new(&probe)
        .any(|item| matches!(item, chrono::format::Item::Error))
    {
        return Err("filename template contains an invalid % format specifier");
    }
    Ok(trimmed.to_owned())
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct ExportFile {
    save_dir: Option<String>,
    auto_save: Option<bool>,
    remember_last_dir: Option<bool>,
    filename_template: Option<String>,
    format: Option<String>,
    png_compression: Option<String>,
    jpeg_quality: Option<i64>,
    copy_on_save: Option<bool>,
    save_on_copy: Option<bool>,
    clipboard_file_uri: Option<bool>,
}

impl ExportFile {
    pub(super) fn resolve(self, path: &Path, errors: &mut Vec<String>) -> ExportSettings {
        let defaults = ExportSettings::default();
        let save_dir = self
            .save_dir
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .and_then(|dir| {
                if dir.contains('\0') {
                    errors.push(format!(
                        "{}: export.save_dir contains NUL byte (using default)",
                        path.display()
                    ));
                    None
                } else {
                    Some(dir)
                }
            });

        let filename_template = match self.filename_template {
            None => defaults.filename_template,
            Some(raw) => match validate_filename_template(&raw) {
                Ok(valid) => valid,
                Err(reason) => {
                    errors.push(format!(
                        "{}: export.filename_template {raw:?}: {reason} (using {:?})",
                        path.display(),
                        DEFAULT_FILENAME_TEMPLATE
                    ));
                    defaults.filename_template
                }
            },
        };

        let format = match self.format.as_deref() {
            None => defaults.format,
            Some(id) => ExportFormat::from_id(id).unwrap_or_else(|| {
                errors.push(format!(
                    "{}: unknown export.format {id:?} (using png)",
                    path.display()
                ));
                defaults.format
            }),
        };

        let png_compression = match self.png_compression.as_deref() {
            None => defaults.png_compression,
            Some(id) => PngCompression::from_id(id).unwrap_or_else(|| {
                errors.push(format!(
                    "{}: unknown export.png_compression {id:?} (using balanced)",
                    path.display()
                ));
                defaults.png_compression
            }),
        };

        let jpeg_quality = match self.jpeg_quality {
            None => defaults.jpeg_quality,
            Some(q) if (1..=100).contains(&q) => q as u8,
            Some(q) => {
                errors.push(format!(
                    "{}: export.jpeg_quality = {q} must be in 1..=100 (using {})",
                    path.display(),
                    defaults.jpeg_quality
                ));
                defaults.jpeg_quality
            }
        };

        ExportSettings {
            save_dir,
            auto_save: self.auto_save.unwrap_or(defaults.auto_save),
            remember_last_dir: self.remember_last_dir.unwrap_or(defaults.remember_last_dir),
            filename_template,
            format,
            png_compression,
            jpeg_quality,
            copy_on_save: self.copy_on_save.unwrap_or(defaults.copy_on_save),
            save_on_copy: self.save_on_copy.unwrap_or(defaults.save_on_copy),
            clipboard_file_uri: self
                .clipboard_file_uri
                .unwrap_or(defaults.clipboard_file_uri),
        }
    }
}

impl ExportSettings {
    pub(super) fn write_toml(
        &self,
        root: &mut toml::map::Map<String, toml::Value>,
        path: &Path,
    ) -> Result<(), String> {
        let section = root
            .entry("export")
            .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
        let Some(export) = section.as_table_mut() else {
            return Err(format!(
                "{}: [export] is not a table — refusing to overwrite",
                path.display()
            ));
        };
        match &self.save_dir {
            Some(dir) => {
                export.insert("save_dir".into(), toml::Value::from(dir.as_str()));
            }
            None => {
                export.remove("save_dir");
            }
        }
        export.insert("auto_save".into(), toml::Value::from(self.auto_save));
        export.insert(
            "remember_last_dir".into(),
            toml::Value::from(self.remember_last_dir),
        );
        export.insert(
            "filename_template".into(),
            toml::Value::from(self.filename_template.as_str()),
        );
        export.insert("format".into(), toml::Value::from(self.format.id()));
        export.insert(
            "png_compression".into(),
            toml::Value::from(self.png_compression.id()),
        );
        export.insert(
            "jpeg_quality".into(),
            toml::Value::from(i64::from(self.jpeg_quality)),
        );
        export.insert("copy_on_save".into(), toml::Value::from(self.copy_on_save));
        export.insert("save_on_copy".into(), toml::Value::from(self.save_on_copy));
        export.insert(
            "clipboard_file_uri".into(),
            toml::Value::from(self.clipboard_file_uri),
        );
        Ok(())
    }
}

// Accommodate a long Windows path encoded as UTF-8 without treating
// arbitrary state file sizes as valid directory names.
const MAX_DIR_BYTES: u64 = 128 * 1024;

fn last_dir_state_path() -> Option<PathBuf> {
    System::state().map(|base| base.join("last-save-dir"))
}

fn read_dir_state(path: &Path) -> io::Result<Option<PathBuf>> {
    let Some(raw) = fs::state_text(path, MAX_DIR_BYTES)? else {
        return Ok(None);
    };
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err(io::Error::new(
            ErrorKind::InvalidData,
            "invalid saved directory",
        ));
    }
    // Preserve spaces in names written by the picker.
    let dir = PathBuf::from(raw.trim_end_matches(['\r', '\n']));
    match std::fs::metadata(&dir) {
        Ok(info) if info.is_dir() => Ok(Some(dir)),
        Ok(_) => Err(io::ErrorKind::NotADirectory.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn read_last_save_dir() -> Option<PathBuf> {
    let path = last_dir_state_path()?;
    read_dir_state(&path).unwrap_or_else(|e| {
        eprintln!("[shotori] reading {}: {e}", path.display());
        None
    })
}

pub fn write_last_save_dir(dir: &Path) {
    let Some(path) = last_dir_state_path() else {
        return;
    };
    let Some(value) = dir.to_str() else {
        eprintln!("[shotori] cannot remember a non-UTF-8 directory");
        return;
    };
    if let Err(e) = fs::write_state_text(&path, value, MAX_DIR_BYTES) {
        eprintln!("[shotori] writing {}: {e}", path.display());
    }
}

fn clear_dir_state(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn clear_last_save_dir() -> anyhow::Result<()> {
    if let Some(path) = last_dir_state_path() {
        clear_dir_state(&path).with_context(|| format!("removing {}", path.display()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_state_distinguishes_missing_invalid_and_unremovable_entries() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let state = root.path().join("last-save-dir");
        assert_eq!(read_dir_state(&state)?, None);
        clear_dir_state(&state)?;
        let folder = root.path().join("photos 2026");
        std::fs::create_dir(&folder)?;
        let value = folder.to_str().unwrap();
        fs::write_state_text(&state, value, MAX_DIR_BYTES)?;
        assert_eq!(read_dir_state(&state)?.as_deref(), Some(folder.as_path()));
        assert!(fs::write_state_text(&state, value, 1).is_err());
        assert_eq!(read_dir_state(&state)?, Some(folder.clone()));
        std::fs::remove_dir(&folder)?;
        assert_eq!(read_dir_state(&state)?, None);
        for bad in [
            &b""[..],
            b"\xff",
            b"\0",
            &vec![b'a'; MAX_DIR_BYTES as usize + 1],
        ] {
            std::fs::write(&state, bad)?;
            assert_eq!(
                read_dir_state(&state).unwrap_err().kind(),
                ErrorKind::InvalidData
            );
        }
        clear_dir_state(&state)?;
        std::fs::create_dir(&state)?;
        assert!(read_dir_state(&state).is_err());
        assert!(clear_dir_state(&state).is_err());
        assert!(state.is_dir());
        Ok(())
    }

    #[test]
    fn format_and_compression_ids_round_trip() {
        for fmt in ExportFormat::ALL {
            assert_eq!(ExportFormat::from_id(fmt.id()), Some(fmt));
        }
        assert_eq!(ExportFormat::from_id("jpg"), Some(ExportFormat::Jpeg));
        assert_eq!(ExportFormat::from_id("JPG"), Some(ExportFormat::Jpeg));
        assert_eq!(ExportFormat::from_id("tiff"), None);

        for comp in PngCompression::ALL {
            assert_eq!(PngCompression::from_id(comp.id()), Some(comp));
        }
        assert_eq!(PngCompression::from_id("ultra"), None);
    }

    #[test]
    fn filename_template_validation_guards_separators_and_bad_strftime() {
        assert_eq!(
            validate_filename_template("Shotori_%Y-%m-%d_{w}x{h}").unwrap(),
            "Shotori_%Y-%m-%d_{w}x{h}"
        );
        assert!(validate_filename_template("").is_err());
        assert!(validate_filename_template("   ").is_err());
        assert!(validate_filename_template("../escape").is_err());
        assert!(validate_filename_template("sub/file").is_err());
        assert!(validate_filename_template("sub\\file").is_err());
        assert!(validate_filename_template("trailing_%").is_err());
    }

    #[test]
    fn tilde_expansion_handles_home_and_plain_paths() {
        let plain = expand_tilde_path("/tmp/shots").unwrap();
        assert_eq!(plain, PathBuf::from("/tmp/shots"));
        if let Some(home) = System::home() {
            assert_eq!(
                expand_tilde_path("~/Desktop/Shots").unwrap(),
                PathBuf::from(&home).join("Desktop/Shots")
            );
            assert_eq!(expand_tilde_path("~").unwrap(), PathBuf::from(home));
        }
    }
}
