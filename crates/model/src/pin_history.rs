//! Persistent bounded floating-pin history (`$XDG_DATA_HOME/shotori/pin-history`).
//!
//! Stores lossless PNG snapshots alongside an atomic `index.json` manifest so
//! closed pins can be restored across processes (`shotori pin --restore`,
//! `Ctrl+Shift+T`, tray menu) and browsed in the Pin History window
//! (`shotori pin --history`).
//!
//! A shared transaction protects the manifest and its private PNGs. See
//! `history` for locking, recovery and deletion rules.

use crate::history::{Entry, Store};
use ::geometry::{Bounds, Pixels, point, px, size};
use ::system::{DirectoryBackend, System};
use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Environment override used by isolated headless/E2E runs and tests.
pub const HISTORY_DIR_ENV: &str = "SHOTORI_PIN_HISTORY_DIR";

/// Input bundle when recording a newly created floating pin.
pub struct NewPinRecord<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
    pub rect: Bounds<Pixels>,
    pub opacity: u8,
    pub label: Option<String>,
}

/// Metadata for one persisted pin snapshot (ordered newest-first in `index.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PinHistoryEntry {
    pub id: String,
    pub created_at_ms: i64,
    pub width: u32,
    pub height: u32,
    /// Desktop-global logical `[x, y, width, height]` at creation or last close.
    pub rect: [f32; 4],
    #[serde(default = "default_opacity")]
    pub opacity: u8,
    pub png_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

const fn default_opacity() -> u8 {
    100
}

impl PinHistoryEntry {
    pub fn logical_bounds(&self) -> Bounds<Pixels> {
        let [x, y, w, h] = self.rect;
        let clean = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
        Bounds::new(
            point(px(clean(x, 0.)), px(clean(y, 0.))),
            size(
                px(clean(w, self.width.max(1) as f32).max(1.)),
                px(clean(h, self.height.max(1) as f32).max(1.)),
            ),
        )
    }

    pub fn formatted_timestamp(&self) -> String {
        use chrono::{Local, TimeZone as _};
        Local
            .timestamp_millis_opt(self.created_at_ms)
            .single()
            .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_else(|| "—".to_owned())
    }
}

impl Entry for PinHistoryEntry {
    const KIND: &'static str = "pin";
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
            rect: [0., 0., width as f32, height as f32],
            opacity: default_opacity(),
            label: None,
        }
    }
}

/// Bounded private directory of pin snapshots.
pub type PinHistoryStore = Store<PinHistoryEntry>;

impl PinHistoryStore {
    pub fn default_store() -> anyhow::Result<Self> {
        Ok(Self::at(default_history_dir()?))
    }

    /// Persist a newly created pin when `max_entries > 0`.
    pub fn record(
        &self,
        rec: NewPinRecord<'_>,
        max_entries: u16,
    ) -> anyhow::Result<Option<PinHistoryEntry>> {
        let NewPinRecord {
            width,
            height,
            rgba,
            rect,
            opacity,
            label,
        } = rec;
        if max_entries == 0 {
            return Ok(None);
        }
        let rect = bounds_to_array(rect)?;
        let png = crate::history::encode(width, height, rgba)?;
        self.insert(width, height, &png, max_entries, |entry| {
            entry.rect = rect;
            entry.opacity = opacity.clamp(20, 100);
            entry.label = label.and_then(|s| {
                let t = s.trim();
                (!t.is_empty()).then(|| truncate_chars(t, 80))
            });
        })
    }

    /// Update an existing entry's geometry, opacity, and optionally its raster
    /// (e.g. when a pin was moved, zoomed, rotated, or annotated before closing).
    pub fn update_entry(
        &self,
        id: &str,
        rect: Bounds<Pixels>,
        opacity: u8,
        updated_raster: Option<(u32, u32, &[u8])>,
    ) -> anyhow::Result<bool> {
        let rect = bounds_to_array(rect)?;
        let raster = updated_raster
            .map(|(w, h, rgba)| crate::history::encode(w, h, rgba).map(|png| (w, h, png)))
            .transpose()?;
        self.replace(id, raster, |entry, file| {
            if let Some(name) = file {
                entry.png_file = name;
            }
            entry.rect = rect;
            entry.opacity = opacity.clamp(20, 100);
        })
    }
}

/// Resolve the XDG data directory used for persistent pin history.
pub fn default_history_dir() -> anyhow::Result<PathBuf> {
    if let Some(override_dir) = std::env::var_os(HISTORY_DIR_ENV).filter(|v| !v.is_empty()) {
        return Ok(PathBuf::from(override_dir));
    }
    Ok(System::data()
        .context("missing application data directory")?
        .join("pin-history"))
}

/// Ensure the history directory exists on disk and return it (for "Open folder").
pub fn ensure_history_dir() -> anyhow::Result<PathBuf> {
    let dir = default_history_dir()?;
    crate::input::private_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

fn bounds_to_array(b: Bounds<Pixels>) -> anyhow::Result<[f32; 4]> {
    let rect = [
        f32::from(b.origin.x),
        f32::from(b.origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height),
    ];
    anyhow::ensure!(rect.iter().all(|v| v.is_finite()), "invalid pin geometry");
    Ok(rect)
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => format!("{}…", &s[..idx]),
        None => s.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{NewPinRecord, PinHistoryStore};
    use ::geometry::{Bounds, point, px, size};

    fn sample_rgba(w: u32, h: u32, r: u8) -> Vec<u8> {
        (0..(w * h)).flat_map(|_| [r, 40, 90, 255]).collect()
    }

    #[test]
    fn record_load_update_prune_and_clear_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let store = PinHistoryStore::at(tmp.path().join("history"));

        // Zero cap disables persistence cleanly.
        assert!(
            store
                .record(
                    NewPinRecord {
                        width: 4,
                        height: 3,
                        rgba: &sample_rgba(4, 3, 10),
                        rect: Bounds::new(point(px(10.), px(20.)), size(px(4.), px(3.))),
                        opacity: 100,
                        label: None,
                    },
                    0
                )
                .unwrap()
                .is_none()
        );
        assert!(store.entries().is_empty());

        // Record 3 entries with max_entries = 2 -> oldest is pruned + PNG removed.
        let e1 = store
            .record(
                NewPinRecord {
                    width: 4,
                    height: 3,
                    rgba: &sample_rgba(4, 3, 11),
                    rect: Bounds::new(point(px(1.), px(2.)), size(px(40.), px(30.))),
                    opacity: 90,
                    label: Some("first".into()),
                },
                2,
            )
            .unwrap()
            .unwrap();
        let e2 = store
            .record(
                NewPinRecord {
                    width: 4,
                    height: 3,
                    rgba: &sample_rgba(4, 3, 22),
                    rect: Bounds::new(point(px(5.), px(6.)), size(px(40.), px(30.))),
                    opacity: 85,
                    label: Some("second".into()),
                },
                2,
            )
            .unwrap()
            .unwrap();
        let e3 = store
            .record(
                NewPinRecord {
                    width: 2,
                    height: 2,
                    rgba: &sample_rgba(2, 2, 33),
                    rect: Bounds::new(point(px(9.), px(10.)), size(px(20.), px(20.))),
                    opacity: 75,
                    label: None,
                },
                2,
            )
            .unwrap()
            .unwrap();

        assert!(
            !store.png_path(&e1).exists(),
            "evicted PNG must be unlinked"
        );
        let list = store.entries();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, e3.id);
        assert_eq!(list[1].id, e2.id);

        // Update geometry, opacity, and edited raster on close.
        let edited = sample_rgba(6, 4, 99);
        assert!(
            store
                .update_entry(
                    &e3.id,
                    Bounds::new(point(px(100.), px(200.)), size(px(60.), px(40.))),
                    65,
                    Some((6, 4, &edited)),
                )
                .unwrap()
        );

        let (loaded, rgba) = store.load_entry(&e3.id).unwrap();
        assert_eq!((loaded.width, loaded.height), (6, 4));
        assert_eq!(loaded.opacity, 65);
        assert_eq!(
            loaded.logical_bounds(),
            Bounds::new(point(px(100.), px(200.)), size(px(60.), px(40.)))
        );
        assert_eq!(rgba, edited);

        assert!(store.remove(&e2.id).unwrap());
        assert_eq!(store.entries().len(), 1);
        store.clear().unwrap();
        assert!(store.entries().is_empty());
    }

    #[test]
    fn oversized_index_does_not_trigger_orphan_cleanup() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("index.json");
        let size = crate::input::MAX_CONFIG_BYTES + 1;
        std::fs::File::create(&path).unwrap().set_len(size).unwrap();
        let pin = tmp.path().join("old.png");
        std::fs::write(&pin, b"keep").unwrap();
        let store = PinHistoryStore::at(tmp.path().to_owned());
        assert!(store.entries().is_empty());
        assert!(
            store
                .record(
                    NewPinRecord {
                        width: 1,
                        height: 1,
                        rgba: &[0; 4],
                        rect: Bounds::default(),
                        opacity: 100,
                        label: None,
                    },
                    10
                )
                .is_err()
        );
        assert!(pin.exists());
        assert_eq!(path.metadata().unwrap().len(), size);
    }

    #[test]
    fn corrupt_manifest_and_missing_png_degrade_without_panicking() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.json"), b"{not valid json!!").unwrap();

        let store = PinHistoryStore::at(dir.clone());
        assert!(store.entries().is_empty());

        // Subsequent record recovers the store cleanly.
        let saved = store
            .record(
                NewPinRecord {
                    width: 2,
                    height: 2,
                    rgba: &sample_rgba(2, 2, 77),
                    rect: Bounds::new(point(px(0.), px(0.)), size(px(2.), px(2.))),
                    opacity: 100,
                    label: None,
                },
                10,
            )
            .unwrap()
            .unwrap();
        assert_eq!(store.entries().len(), 1);

        // External deletion of the PNG hides the broken entry instead of failing `entries()`.
        std::fs::remove_file(store.png_path(&saved)).unwrap();
        assert!(store.entries().is_empty());
        assert!(store.load_entry(&saved.id).is_err());
    }
}
