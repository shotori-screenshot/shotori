//! Opt-in bounded local screenshot history (`$XDG_DATA_HOME/shotori/screenshot-history`).
//!
//! Stores the final flattened cropped PNG after a successful interactive copy
//! alongside an atomic `index.json` manifest so users can save, re-copy, pin,
//! or open a previous copy in the annotation editor later (`shotori history`).
//!
//! Privacy and resilience contracts:
//! - Isolated from `pin-history` and from user save directories; eviction and
//!   clearing only remove files inside this store's private directory.
//! - Directory is created via `fs::private_dir` (`0o700`, owner-checked,
//!   no-follow on Unix) and PNG payloads are read through `fs::history_png`
//!   (`O_NOFOLLOW`, bounded decode).
//! - Missing directory or `index.json` yields an empty list with no error.
//! - Corrupt `index.json` degrades to an empty list with a stderr warning.
//! - Entries whose `.png` payload was externally deleted are skipped cleanly.
//! - Every write uses a temporary sibling file + `persist` so concurrent
//!   readers never observe a half-written manifest or truncated PNG.

use ::system::{DirectoryBackend, System};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::Context as _;
use serde::{Deserialize, Serialize};

const INDEX_FILE: &str = "index.json";
/// Environment override used by isolated headless/E2E runs and tests.
pub const SCREENSHOT_HISTORY_DIR_ENV: &str = "SHOTORI_SCREENSHOT_HISTORY_DIR";

static NEXT_SEQ: AtomicU32 = AtomicU32::new(1);

/// Metadata for one cached copied screenshot (ordered newest-first in `index.json`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotHistoryEntry {
    pub id: String,
    pub created_at_ms: i64,
    pub width: u32,
    pub height: u32,
    pub png_file: String,
}

impl ScreenshotHistoryEntry {
    pub fn formatted_timestamp(&self) -> String {
        use chrono::{Local, TimeZone as _};
        Local
            .timestamp_millis_opt(self.created_at_ms)
            .single()
            .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_else(|| "—".to_owned())
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct HistoryManifest {
    version: u32,
    entries: Vec<ScreenshotHistoryEntry>,
}

/// Bounded private directory-backed store of copied screenshot snapshots.
#[derive(Clone, Debug)]
pub struct ScreenshotHistoryStore {
    dir: PathBuf,
}

impl ScreenshotHistoryStore {
    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn default_store() -> anyhow::Result<Self> {
        Ok(Self::at(default_history_dir()?))
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn png_path(&self, entry: &ScreenshotHistoryEntry) -> PathBuf {
        // Prevent path traversal if `index.json` was hand-edited.
        let file_name = Path::new(&entry.png_file)
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("invalid.png"));
        self.dir.join(file_name)
    }

    /// List valid history entries (newest first), skipping any whose PNG was removed.
    pub fn entries(&self) -> Vec<ScreenshotHistoryEntry> {
        self.try_entries().unwrap_or_else(|error| {
            eprintln!("[shotori] screenshot history unavailable: {error:#}");
            Vec::new()
        })
    }

    // A read failure may hide valid entries. Never run orphan cleanup on the
    // empty fallback used for display.
    fn try_entries(&self) -> anyhow::Result<Vec<ScreenshotHistoryEntry>> {
        Ok(self
            .read_manifest()?
            .entries
            .into_iter()
            .filter(|e| {
                e.width > 0 && e.height > 0 && !e.png_file.is_empty() && self.png_path(e).is_file()
            })
            .collect())
    }

    /// Most recently recorded valid history entry.
    pub fn latest(&self) -> Option<ScreenshotHistoryEntry> {
        self.entries().into_iter().next()
    }

    /// Persist a copied screenshot from already-encoded PNG bytes when `max_entries > 0`.
    pub fn record_png(
        &self,
        width: u32,
        height: u32,
        png_bytes: &[u8],
        max_entries: u16,
    ) -> anyhow::Result<Option<ScreenshotHistoryEntry>> {
        if max_entries == 0 {
            return Ok(None);
        }
        anyhow::ensure!(width > 0 && height > 0, "empty screenshot dimensions");
        anyhow::ensure!(!png_bytes.is_empty(), "empty PNG payload");

        self.ensure_private_dir()?;

        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let seq = NEXT_SEQ.fetch_add(1, Ordering::Relaxed);
        let id = format!("{now_ms}-{}-{seq:04}", std::process::id());
        let png_file = format!("{id}.png");
        let mut entries = self.try_entries()?;
        write_atomic(&self.dir.join(&png_file), png_bytes)?;

        let entry = ScreenshotHistoryEntry {
            id,
            created_at_ms: now_ms,
            width,
            height,
            png_file,
        };

        entries.insert(0, entry.clone());
        self.prune_and_save(&mut entries, usize::from(max_entries))?;
        Ok(Some(entry))
    }

    /// Persist a copied screenshot from raw RGBA8 pixels when `max_entries > 0`.
    pub fn record(
        &self,
        width: u32,
        height: u32,
        rgba: &[u8],
        max_entries: u16,
    ) -> anyhow::Result<Option<ScreenshotHistoryEntry>> {
        if max_entries == 0 {
            return Ok(None);
        }
        anyhow::ensure!(width > 0 && height > 0, "empty screenshot dimensions");
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
            .context("screenshot dimensions overflow")?;
        anyhow::ensure!(rgba.len() == expected, "invalid RGBA byte length");
        let png_bytes = crate::export::encode_png_fast(width, height, rgba)?;
        self.record_png(width, height, &png_bytes, max_entries)
    }

    /// Decode `(entry, rgba8)` for one stored screenshot by ID.
    pub fn load_entry(&self, id: &str) -> anyhow::Result<(ScreenshotHistoryEntry, Vec<u8>)> {
        let entry = self
            .entries()
            .into_iter()
            .find(|e| e.id == id)
            .with_context(|| format!("screenshot history entry '{id}' not found"))?;
        let path = self.png_path(&entry);
        let decoded = super::input::history_png(&path)
            .with_context(|| format!("decoding {}", path.display()))?
            .into_rgba8();
        let (w, h) = decoded.dimensions();
        let mut resolved = entry;
        resolved.width = w;
        resolved.height = h;
        Ok((resolved, decoded.into_raw()))
    }

    /// Delete a single history entry and its backing PNG file.
    pub fn remove(&self, id: &str) -> anyhow::Result<bool> {
        let mut manifest = self.read_manifest()?;
        let before = manifest.entries.len();
        let mut removed_files = Vec::new();
        manifest.entries.retain(|e| {
            if e.id == id {
                removed_files.push(self.png_path(e));
                false
            } else {
                true
            }
        });
        if manifest.entries.len() == before {
            return Ok(false);
        }
        for path in removed_files {
            drop(std::fs::remove_file(path));
        }
        let valid: Vec<_> = manifest
            .entries
            .into_iter()
            .filter(|e| self.png_path(e).is_file())
            .collect();
        self.write_manifest(&valid)?;
        Ok(true)
    }

    /// Delete every recorded history snapshot in this store.
    pub fn clear(&self) -> anyhow::Result<()> {
        if !self.dir.exists() {
            return Ok(());
        }
        if let Ok(read_dir) = std::fs::read_dir(&self.dir) {
            for item in read_dir.flatten() {
                let path = item.path();
                if path.is_file() {
                    drop(std::fs::remove_file(path));
                }
            }
        }
        self.write_manifest(&[])
    }

    fn ensure_private_dir(&self) -> anyhow::Result<()> {
        super::input::private_dir(&self.dir)
            .with_context(|| format!("creating private history dir {}", self.dir.display()))
    }

    fn read_manifest(&self) -> anyhow::Result<HistoryManifest> {
        let path = self.dir.join(INDEX_FILE);
        let text = match super::input::config_text(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(HistoryManifest::default());
            }
            Err(e) => {
                return Err(e).with_context(|| format!("reading {}", path.display()));
            }
        };
        match serde_json::from_str::<HistoryManifest>(&text) {
            Ok(m) => Ok(m),
            Err(e) => {
                eprintln!(
                    "[shotori] corrupt screenshot history manifest {} (resetting in memory): {e}",
                    path.display()
                );
                Ok(HistoryManifest::default())
            }
        }
    }

    fn prune_and_save(
        &self,
        entries: &mut Vec<ScreenshotHistoryEntry>,
        max_entries: usize,
    ) -> anyhow::Result<()> {
        if entries.len() > max_entries {
            for evicted in entries.drain(max_entries..) {
                drop(std::fs::remove_file(self.png_path(&evicted)));
            }
        }
        self.write_manifest(entries)?;
        self.sweep_orphan_pngs(entries);
        Ok(())
    }

    fn write_manifest(&self, entries: &[ScreenshotHistoryEntry]) -> anyhow::Result<()> {
        self.ensure_private_dir()?;
        let payload = serde_json::to_vec_pretty(&HistoryManifest {
            version: 1,
            entries: entries.to_vec(),
        })
        .context("serializing screenshot history manifest")?;
        write_atomic(&self.dir.join(INDEX_FILE), &payload)
    }

    fn sweep_orphan_pngs(&self, kept: &[ScreenshotHistoryEntry]) {
        let keep_names: std::collections::BTreeSet<&str> =
            kept.iter().map(|e| e.png_file.as_str()).collect();
        let Ok(read_dir) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for item in read_dir.flatten() {
            let name = item.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if name_str.ends_with(".png") && !keep_names.contains(name_str) {
                drop(std::fs::remove_file(item.path()));
            }
        }
    }
}

/// Resolve the XDG data directory used for opt-in screenshot history.
pub fn default_history_dir() -> anyhow::Result<PathBuf> {
    if let Some(override_dir) =
        std::env::var_os(SCREENSHOT_HISTORY_DIR_ENV).filter(|v| !v.is_empty())
    {
        return Ok(PathBuf::from(override_dir));
    }
    Ok(System::data()
        .context("missing application data directory")?
        .join("screenshot-history"))
}

fn write_atomic(dest: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    let parent = dest
        .parent()
        .context("target path has no parent directory")?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .with_context(|| format!("creating temp file in {}", parent.display()))?;
    std::io::Write::write_all(&mut tmp, bytes)
        .with_context(|| format!("writing temp file for {}", dest.display()))?;
    tmp.persist(dest)
        .map_err(|e| e.error)
        .with_context(|| format!("persisting {}", dest.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::ScreenshotHistoryStore;

    fn sample_rgba(w: u32, h: u32, r: u8) -> Vec<u8> {
        (0..(w * h)).flat_map(|_| [r, 55, 110, 255]).collect()
    }

    #[test]
    fn record_load_evict_remove_and_clear_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let store = ScreenshotHistoryStore::at(tmp.path().join("screenshot-history"));
        let external = tmp.path().join("explicit-save.png");
        std::fs::write(&external, b"keep-me").unwrap();

        // Zero cap disables persistence cleanly.
        assert!(
            store
                .record(4, 3, &sample_rgba(4, 3, 10), 0)
                .unwrap()
                .is_none()
        );
        assert!(store.entries().is_empty());

        let e1 = store
            .record(4, 3, &sample_rgba(4, 3, 11), 2)
            .unwrap()
            .unwrap();
        let e2 = store
            .record(4, 3, &sample_rgba(4, 3, 22), 2)
            .unwrap()
            .unwrap();
        let e3 = store
            .record(2, 2, &sample_rgba(2, 2, 33), 2)
            .unwrap()
            .unwrap();

        // Oldest entry evicted and unlinked; newest-first order preserved.
        assert!(!store.png_path(&e1).exists());
        let list = store.entries();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, e3.id);
        assert_eq!(list[1].id, e2.id);

        let (loaded, rgba) = store.load_entry(&e3.id).unwrap();
        assert_eq!((loaded.width, loaded.height), (2, 2));
        assert_eq!(rgba, sample_rgba(2, 2, 33));

        assert!(store.remove(&e2.id).unwrap());
        assert_eq!(store.entries().len(), 1);
        store.clear().unwrap();
        assert!(store.entries().is_empty());

        // Eviction and clear must never touch files outside the store.
        assert_eq!(std::fs::read(&external).unwrap(), b"keep-me");
    }

    #[cfg(unix)]
    #[test]
    fn store_directory_uses_private_permissions() {
        use std::os::unix::fs::PermissionsExt as _;

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("private-history");
        let store = ScreenshotHistoryStore::at(dir.clone());
        store
            .record(2, 2, &sample_rgba(2, 2, 42), 5)
            .unwrap()
            .unwrap();
        assert_eq!(dir.metadata().unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[test]
    fn oversized_index_does_not_trigger_orphan_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("oversized");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("index.json");
        let size = crate::input::MAX_CONFIG_BYTES + 1;
        std::fs::File::create(&path).unwrap().set_len(size).unwrap();
        let keep = dir.join("old.png");
        std::fs::write(&keep, b"keep").unwrap();
        let store = ScreenshotHistoryStore::at(dir);
        assert!(store.entries().is_empty());
        assert!(store.record(1, 1, &[0; 4], 10).is_err());
        assert!(keep.exists());
        assert_eq!(path.metadata().unwrap().len(), size);
    }

    #[test]
    fn corrupt_manifest_and_missing_png_degrade_without_panicking() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.json"), b"{not valid json!!").unwrap();

        let store = ScreenshotHistoryStore::at(dir);
        assert!(store.entries().is_empty());

        let saved = store
            .record(2, 2, &sample_rgba(2, 2, 77), 10)
            .unwrap()
            .unwrap();
        assert_eq!(store.entries().len(), 1);

        std::fs::remove_file(store.png_path(&saved)).unwrap();
        assert!(store.entries().is_empty());
        assert!(store.load_entry(&saved.id).is_err());
    }

    #[test]
    fn path_traversal_in_manifest_is_contained_to_store_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        let store = ScreenshotHistoryStore::at(dir.clone());
        let entry = super::ScreenshotHistoryEntry {
            id: "1".into(),
            created_at_ms: 0,
            width: 1,
            height: 1,
            png_file: "../../escape.png".into(),
        };
        assert_eq!(store.png_path(&entry), dir.join("escape.png"));
    }
}
