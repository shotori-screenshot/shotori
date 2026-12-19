//! Select an explicit library before any ORT call. Never search the working
//! directory or pass an unverified cache file to the operating system loader.

use super::{DownloadProgress, check_cancelled, sha256_file};
use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

const VERSION: &str = "1.24.4";

struct Package {
    platform: &'static str,
    size: u64,
    archive_sha: &'static str,
    library_sha: &'static str,
}

// Microsoft release asset digests and the hashes of the individual libraries.
// Pin both: the archive is checked before parsing and the library before loading.
const PACKAGES: &[Package] = &[
    Package {
        platform: "linux-aarch64",
        size: 7181958,
        archive_sha: "866109a9248d057671a039b9d725be4bd86888e3754140e6701ec621be9d4d7e",
        library_sha: "52b2a0e75e79468404284fec38ad5ee1a7a996232274f5e1b84f3e793fb07554",
    },
    Package {
        platform: "linux-x64",
        size: 8155822,
        archive_sha: "3a211fbea252c1e66290658f1b735b772056149f28321e71c308942cdb54b747",
        library_sha: "d132535d051344ff5c64c9c200004150559049a81ed330eb4422c1962fb6b7e4",
    },
    Package {
        platform: "osx-arm64",
        size: 30937282,
        archive_sha: "93787795f47e1eee369182e43ed51b9e5da0878ab0346aecf4258979b8bba989",
        library_sha: "872533f130f1839a5bc01788ddb4f75c83a189763441ba1178788ed965449289",
    },
    Package {
        platform: "win-arm64",
        size: 75182070,
        archive_sha: "47dc80aa39da792271af10be5993919536a4dab0965ec1e6043ef37f1df7a693",
        library_sha: "724d81ac50b11bfaa01ab3ce01b99fb6734a4b762259a8be4395ca662ce99fe6",
    },
    Package {
        platform: "win-x64",
        size: 74442783,
        archive_sha: "d2319fddfb6ea4db99ccc4b60c85c517bcd855721f5daa6a06d40d7cb2ee2357",
        library_sha: "b95efb2113b603bbbf3f191061c5516a871ed546893c820e4f3b7b6c358dbf2a",
    },
];

fn package() -> Option<&'static Package> {
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") if cfg!(target_env = "gnu") => "linux-x64",
        ("linux", "aarch64") if cfg!(target_env = "gnu") => "linux-aarch64",
        ("macos", "aarch64") => "osx-arm64",
        ("windows", "x86_64") => "win-x64",
        ("windows", "aarch64") => "win-arm64",
        _ => return None,
    };
    PACKAGES.iter().find(|p| p.platform == platform)
}

impl Package {
    fn base(&self) -> String {
        format!("onnxruntime-{}-{VERSION}", self.platform)
    }

    fn library(&self) -> String {
        if self.platform.starts_with("win-") {
            "onnxruntime.dll".into()
        } else if self.platform.starts_with("osx-") {
            format!("libonnxruntime.{VERSION}.dylib")
        } else {
            format!("libonnxruntime.so.{VERSION}")
        }
    }

    fn url(&self) -> String {
        let ext = if self.platform.starts_with("win-") {
            "zip"
        } else {
            "tgz"
        };
        format!(
            "https://github.com/microsoft/onnxruntime/releases/download/v{VERSION}/{}.{ext}",
            self.base()
        )
    }

    fn path(&self, dir: &Path) -> PathBuf {
        dir.join(self.base()).join(self.library())
    }

    fn valid(&self, path: &Path) -> Result<bool> {
        Ok(path.symlink_metadata().is_ok_and(|m| m.is_file())
            && sha256_file(path)? == self.library_sha)
    }

    fn extract(
        &self,
        file: &mut std::fs::File,
        out: &Path,
        progress: &DownloadProgress,
    ) -> Result<()> {
        let member = format!("{}/lib/{}", self.base(), self.library());
        // No archive-controlled paths, links or permissions reach the filesystem.
        let install = |source: &mut dyn Read| {
            super::write_verified(
                &mut source.take(128 * 1024 * 1024),
                out,
                Some(self.library_sha),
                progress,
                false,
            )
        };
        if self.platform.starts_with("win-") {
            let mut archive = zip::ZipArchive::new(file)?;
            let mut entry = archive.by_name(&member)?;
            ensure!(entry.is_file(), "invalid library entry");
            return install(&mut entry);
        }
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(file));
        for entry in archive.entries()? {
            check_cancelled(progress)?;
            let mut entry = entry?;
            if entry.path()?.as_ref() == Path::new(&member) && entry.header().entry_type().is_file()
            {
                return install(&mut entry);
            }
        }
        bail!("missing {member}")
    }

    fn download(
        &self,
        dir: &Path,
        client: &reqwest::blocking::Client,
        progress: &DownloadProgress,
    ) -> Result<()> {
        let dest = self.path(dir);
        let parent = dest.parent().context("missing runtime directory")?;
        ::fs::private_dir(parent)?;
        progress.file_idx.store(1, Ordering::Relaxed);
        progress.total.store(self.size, Ordering::Relaxed);
        let mut response = client
            .get(self.url())
            .send()?
            .error_for_status()?
            .take(self.size + 1);
        // Closing the setup process can interrupt a blocking read before
        // destructors run. Let the OS discard the anonymous staging file.
        let mut archive = tempfile::tempfile_in(parent)?;
        super::copy_download(&mut response, &mut archive, progress, true)?;
        archive.rewind()?;
        ensure!(
            super::sha256_reader(&mut archive)? == self.archive_sha,
            "ONNX Runtime archive checksum mismatch"
        );
        check_cancelled(progress)?;
        archive.rewind()?;
        self.extract(&mut archive, &dest, progress)?;
        Ok(())
    }
}

// An explicit operator override is trusted. Missing or relative overrides
// must fail visibly rather than falling through to a different library.
fn external() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("ORT_DYLIB_PATH") {
        return Some(path.into());
    }
    if let Some(dir) = option_env!("SHOTORI_ORT_LIBDIR") {
        let dir = Path::new(dir);
        for name in [
            std::env::consts::DLL_PREFIX.to_owned() + "onnxruntime" + std::env::consts::DLL_SUFFIX,
            "libonnxruntime.so.1".to_owned(),
        ] {
            let path = dir.join(name);
            if path.is_absolute() && path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn required() -> Result<&'static Package> {
    package().context("No compatible ONNX Runtime download. Set ORT_DYLIB_PATH to an absolute library path (1.24 or later)")
}

pub(super) fn present() -> bool {
    external().is_some()
        || package().is_some_and(|p| super::model_dir().is_ok_and(|dir| p.path(&dir).is_file()))
}

pub(super) fn needs_install(dir: &Path) -> Result<bool> {
    if external().is_some() {
        return Ok(false);
    }
    let pkg = required()?;
    Ok(!pkg.valid(&pkg.path(dir))?)
}

pub(super) fn install(
    dir: &Path,
    client: &reqwest::blocking::Client,
    progress: &DownloadProgress,
    download: bool,
) -> Result<()> {
    check_cancelled(progress)?;
    if download {
        required()?.download(dir, client, progress)?;
    }
    check_cancelled(progress)?;
    load(dir)?;
    Ok(())
}

// Called under the same lock as installation. Corruption returns the next
// OCR request to setup, while a loader error keeps the verified file.
pub(super) fn load(dir: &Path) -> Result<rapidocr_core::OcrRuntime> {
    let path = if let Some(path) = external() {
        ensure!(path.is_absolute(), "ORT_DYLIB_PATH must be absolute");
        path
    } else {
        let pkg = required()?;
        let path = pkg.path(dir);
        if !pkg.valid(&path)? {
            if path.symlink_metadata().is_ok() {
                std::fs::remove_file(&path)?;
            }
            bail!("ONNX Runtime missing or damaged. Reopen OCR setup to install it");
        }
        path
    };
    rapidocr_core::OcrRuntime::load_from(path).context("loading ONNX Runtime")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuse_corrupt_archive_or_library_and_cancel_cleanly() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let progress = DownloadProgress::default();
        for package in PACKAGES {
            let out = dir.path().join("library");
            std::fs::write(&out, b"damaged")?;
            assert!(!package.valid(&out)?);
            let mut bad = tempfile::tempfile()?;
            assert!(package.extract(&mut bad, &out, &progress).is_err());
            assert_eq!(std::fs::read(&out)?, b"damaged");
        }
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(install(dir.path(), &super::super::model_client()?, &progress, true).is_err());
        assert_eq!(std::fs::read_dir(dir.path())?.count(), 1);
        Ok(())
    }

    #[test]
    #[ignore = "requires the five original Microsoft release archives in SHOTORI_ORT_FIXTURES"]
    fn verify_published_archives() -> Result<()> {
        let fixtures = PathBuf::from(std::env::var("SHOTORI_ORT_FIXTURES")?);
        let dir = tempfile::tempdir()?;
        for package in PACKAGES {
            let url = package.url();
            let file = fixtures.join(url.rsplit('/').next().context("file name")?);
            assert_eq!(file.metadata()?.len(), package.size);
            assert_eq!(sha256_file(&file)?, package.archive_sha);
            let out = dir.path().join(package.library());
            package.extract(
                &mut std::fs::File::open(file)?,
                &out,
                &DownloadProgress::default(),
            )?;
            assert!(package.valid(&out)?);
        }
        Ok(())
    }
}
