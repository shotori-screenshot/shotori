//! Serialize Shotori's read/merge/replace operations on a stable sibling
//! lock. Locking the settings file itself would lose exclusion on rename.
use super::*;
use std::io::ErrorKind;

pub struct ConfigLock {
    _file: File,
    dir: PathBuf,
}

impl ConfigLock {
    pub fn acquire(path: &Path) -> io::Result<Self> {
        let dir = parent_dir(path);
        std::fs::create_dir_all(dir)?;
        let lock = dir.join(".settings.lock");
        let file = match File::create_new(&lock) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => System::open_history(&lock)?,
            Err(e) => return Err(e),
        };
        if !file.metadata()?.is_file() {
            return Err(ErrorKind::InvalidInput.into());
        }
        file.lock()?;
        Ok(Self {
            _file: file,
            dir: dir.into(),
        })
    }

    pub fn stage<'a>(&'a self, path: &'a Path, body: &'a str) -> io::Result<StagedConfig<'a>> {
        if parent_dir(path) != self.dir || body.len() as u64 > MAX_CONFIG_BYTES {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "invalid configuration directory or size",
            ));
        }
        let existing = system::replacement_metadata(path)?;
        let staged = stage(&self.dir, true, existing.as_ref(), |file| {
            file.write_all(body.as_bytes())
        })?;
        Ok(StagedConfig {
            lock: self,
            staged,
            path,
            body,
            replace: existing.is_some(),
        })
    }

    pub fn write(&self, path: &Path, body: &str) -> io::Result<()> {
        self.stage(path, body)?.commit()
    }
}

/// Borrows the lock through staging and publication, including any rollback.
pub struct StagedConfig<'a> {
    lock: &'a ConfigLock,
    staged: NamedTempFile,
    path: &'a Path,
    body: &'a str,
    replace: bool,
}

#[derive(Debug)]
pub struct RollbackFailed {
    write: io::Error,
    rollback: io::Error,
}

impl std::fmt::Display for RollbackFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "second configuration write failed ({}), rollback failed ({})",
            self.write, self.rollback
        )
    }
}

impl std::error::Error for RollbackFailed {}

impl StagedConfig<'_> {
    pub fn commit(self) -> io::Result<()> {
        publish(self.staged, self.path, self.replace)
    }

    /// Prepare an exact rollback before either rename. This recovers from a
    /// failed second write, but two renames cannot be atomic across a crash.
    pub fn commit_pair(self, next: StagedConfig<'_>, original: Option<&str>) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.path != next.path
                && std::ptr::eq(self.lock, next.lock)
                && original.is_some() == self.replace,
            "inconsistent settings snapshot"
        );
        let backup = original
            .map(|text| self.lock.stage(self.path, text))
            .transpose()?;
        let path = self.path;
        let body = self.body;
        self.commit()?;
        if let Err(write) = next.commit() {
            // Never undo an edit made by an uncooperative external writer.
            let rollback = config_text(path).and_then(|current| {
                if current != body {
                    return Err(io::Error::other("configuration changed during rollback"));
                }
                match backup {
                    Some(file) => file.commit(),
                    None => std::fs::remove_file(path),
                }
            });
            if let Err(rollback) = rollback {
                return Err(RollbackFailed { write, rollback }.into());
            }
            return Err(write.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_publish_failure_restores_original_bytes_or_absence() -> anyhow::Result<()> {
        for original in [None, Some("# keep comments\nlanguage = 'zh-CN'\n")] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("settings.toml");
            let theme = dir.path().join("theme.toml");
            if let Some(text) = original {
                std::fs::write(&path, text)?;
            }
            let lock = ConfigLock::acquire(&path)?;
            let settings = lock.stage(&path, "language = 'auto'")?;
            let palette = lock.stage(&theme, "base = 'shotori-dark'")?;
            // Another application creates the theme between stage and publish.
            std::fs::write(&theme, "external")?;
            let err = settings.commit_pair(palette, original).unwrap_err();
            assert_eq!(
                err.downcast_ref::<io::Error>().unwrap().kind(),
                ErrorKind::AlreadyExists
            );
            assert_eq!(config_text(&theme)?, "external");
            if let Some(text) = original {
                assert_eq!(config_text(&path)?, text);
            } else {
                assert!(!path.try_exists()?);
            }
            assert!(!std::fs::read_dir(dir.path())?.any(|entry| {
                entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".shotori-config-")
            }));
        }
        Ok(())
    }
}
