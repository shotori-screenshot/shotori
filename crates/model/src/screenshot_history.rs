//! Opt-in bounded local screenshot history (`$XDG_DATA_HOME/shotori/screenshot-history`).
//!
//! Stores the final flattened cropped PNG after a successful interactive copy
//! alongside an atomic `index.json` manifest so users can save, re-copy, pin,
//! or open a previous copy in the annotation editor later (`shotori history`).
//!
//! A shared transaction protects the manifest and its private PNGs. See
//! `history` for locking, recovery and deletion rules.

use crate::history::{Entry, Store};
use ::system::{DirectoryBackend, System};
use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Environment override used by isolated headless/E2E runs and tests.
pub const SCREENSHOT_HISTORY_DIR_ENV: &str = "SHOTORI_SCREENSHOT_HISTORY_DIR";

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
        crate::history::formatted_timestamp(self.created_at_ms)
    }
}

impl Entry for ScreenshotHistoryEntry {
    const KIND: &'static str = "screenshot";
    fn id(&self) -> &str {
        &self.id
    }
    fn file(&self) -> &str {
        &self.png_file
    }
    fn set_size(&mut self, w: u32, h: u32) {
        (self.width, self.height) = (w, h);
    }
    fn from_png(id: String, created_at_ms: i64, png_file: String, width: u32, height: u32) -> Self {
        Self {
            id,
            created_at_ms,
            png_file,
            width,
            height,
        }
    }
}

/// Bounded private directory of screenshot snapshots.
pub type ScreenshotHistoryStore = Store<ScreenshotHistoryEntry>;

impl ScreenshotHistoryStore {
    /// Physical RGBA dimensions, independent of scroll capture's logical limit.
    pub fn supports_dimensions(width: u32, height: u32) -> bool {
        crate::history::supports_dimensions(width, height)
    }

    pub fn default_store() -> anyhow::Result<Self> {
        Ok(Self::at(default_history_dir()?))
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
        crate::history::validate_png(width, height, png_bytes)?;
        self.insert(width, height, png_bytes, max_entries, |_| {})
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
        let png = crate::history::encode(width, height, rgba)?;
        self.insert(width, height, &png, max_entries, |_| {})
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
