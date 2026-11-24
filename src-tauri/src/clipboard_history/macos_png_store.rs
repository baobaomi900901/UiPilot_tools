//! QA-only, bounded image history per plugin identity, in an independent versioned namespace.
use super::{
    macos_observer::{CapturedEvent, Content, MacClipboardObserver, ObservationLease, ReadOutcome},
    macos_png_candidate::{candidate, HistoryImage, PrivatePngBoard},
    macos_store::{MacTextStore, StoreError, MAX_INDEX},
    model::MAX_ENTRIES,
    ClipboardHistoryEntrySummary, ClipboardHistorySnapshot,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{path::Path, sync::Arc};

type Result<T> = std::result::Result<T, StoreError>;
pub(super) const MAX_PNG: usize = 4 * 1024 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document<T> {
    revision: u64,
    next_id: u64,
    records: Vec<T>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    id: u64,
    captured_at: String,
    png: String,
}

// 50 * (32 KiB base64 + bounded metadata) fits the existing 2 MiB WK reply.
const PANEL_PNG: usize = 24 * 1024;
pub(super) fn panel_thumbnail(image: &HistoryImage) -> Result<String> {
    let source = &image.prepared.thumbnail_data_url;
    let payload = source
        .strip_prefix("data:image/png;base64,")
        .ok_or(StoreError::Corrupt)?;
    if payload.len() <= PANEL_PNG / 3 * 4 {
        return Ok(source.clone());
    }
    let bytes = STANDARD.decode(payload).map_err(|_| StoreError::Corrupt)?;
    let mut pixels = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .map_err(|_| StoreError::Corrupt)?
        .into_rgba8();
    loop {
        pixels = image::imageops::resize(
            &pixels,
            pixels.width().div_ceil(2),
            pixels.height().div_ceil(2),
            image::imageops::FilterType::Nearest,
        );
        let mut bytes = Vec::new();
        super::preview::encode_rgba_png_to(&mut bytes, pixels.width(), pixels.height(), &pixels)
            .map_err(|_| StoreError::Corrupt)?;
        if bytes.len() <= PANEL_PNG {
            return Ok(format!("data:image/png;base64,{}", STANDARD.encode(bytes)));
        }
    }
}

struct Entry {
    copy_lease: crate::panel_effects::EffectLease,
    record: Record,
    fingerprint: String,
    summary: ClipboardHistoryEntrySummary,
}
impl Entry {
    fn new(record: Record, image: &HistoryImage) -> Result<Self> {
        let summary = ClipboardHistoryEntrySummary::Image {
            id: record.id.to_string(),
            captured_at: record.captured_at.clone(),
            preview_data_url: panel_thumbnail(image)?,
            width: image.width,
            height: image.height,
        };
        Ok(Self {
            copy_lease: crate::panel_effects::EffectLease::new(),
            record,
            fingerprint: image.fingerprint.clone(),
            summary,
        })
    }
}

pub(super) struct PngStore {
    file: MacTextStore,
    revision: u64,
    next_id: u64,
    entries: Vec<Arc<Entry>>,
    grant: Arc<()>,
    lease: Option<ObservationLease>,
}

impl PngStore {
    pub(super) fn open(location: &Path, id: &str) -> Result<Self> {
        let file = MacTextStore::open_png_qa(location, id)?;
        let doc: Document<Record> = match file.qa_document()? {
            Some(raw) => serde_json::from_slice(raw).map_err(|_| StoreError::Corrupt)?,
            None => Document {
                revision: 0,
                next_id: 1,
                records: Vec::new(),
            },
        };
        if doc.next_id == 0 || doc.next_id - 1 > doc.revision || doc.records.len() > MAX_ENTRIES {
            return Err(StoreError::Corrupt);
        }
        let mut ids = std::collections::HashSet::new();
        let mut fingerprints = std::collections::HashSet::new();
        let mut entries = Vec::new();
        for record in doc.records {
            if record.id == 0
                || record.id >= doc.next_id
                || !ids.insert(record.id)
                || record.png.len() > MAX_PNG.div_ceil(3) * 4
                || !valid_time(&record.captured_at)
            {
                return Err(StoreError::Corrupt);
            }
            let png = STANDARD
                .decode(&record.png)
                .map_err(|_| StoreError::Corrupt)?;
            if png.len() > MAX_PNG {
                return Err(StoreError::Corrupt);
            }
            let Content::Png(image) = candidate(&png) else {
                return Err(StoreError::Corrupt);
            };
            if image.prepared.png != png || !fingerprints.insert(image.fingerprint.clone()) {
                return Err(StoreError::Corrupt);
            }
            entries.push(Arc::new(Entry::new(record, &image)?));
        }
        Ok(Self {
            file,
            revision: doc.revision,
            next_id: doc.next_id,
            entries,
            grant: Arc::new(()),
            lease: None,
        })
    }

    pub(super) fn observe(
        &mut self,
        board: &mut PrivatePngBoard,
        deliver: impl FnMut(CapturedEvent<Arc<()>>) + Send + 'static,
    ) -> Result<MacClipboardObserver> {
        if self.lease.as_ref().is_some_and(ObservationLease::is_active) {
            return Err(StoreError::InvalidInput);
        }
        let observer = board
            .observe_bound(self.grant.clone(), deliver)
            .map_err(|_| StoreError::Storage)?;
        self.lease = Some(observer.lease());
        Ok(observer)
    }

    pub(super) fn ingest(&mut self, event: CapturedEvent<Arc<()>>) -> Result<bool> {
        event
            .with_current(|outcome, owner, at| {
                if !Arc::ptr_eq(&owner, &self.grant) {
                    return Ok(false);
                }
                let ReadOutcome::Png(image) = outcome else {
                    return Ok(false);
                };
                self.save(image, at)
            })
            .unwrap_or(Ok(false))
    }

    pub(super) fn save(&mut self, image: &HistoryImage, at: &str) -> Result<bool> {
        self.file.qa_document()?;
        if image.prepared.png.len() > MAX_PNG || !valid_time(at) {
            return Err(StoreError::InvalidInput);
        }
        let mut entries = self.entries.clone();
        let mut next_id = self.next_id;
        let entry = match entries
            .iter()
            .position(|old| old.fingerprint == image.fingerprint)
        {
            Some(0) => return Ok(false),
            Some(index) => entries.remove(index),
            None => {
                next_id = next_id.checked_add(1).ok_or(StoreError::Corrupt)?;
                let record = Record {
                    id: self.next_id,
                    png: STANDARD.encode(&image.prepared.png),
                    captured_at: at.to_owned(),
                };
                Arc::new(Entry::new(record, image)?)
            }
        };
        entries.insert(0, entry);
        entries.truncate(MAX_ENTRIES);
        self.publish(entries, next_id)?;
        Ok(true)
    }

    fn publish(&mut self, mut entries: Vec<Arc<Entry>>, next_id: u64) -> Result<()> {
        let revision = self.revision.checked_add(1).ok_or(StoreError::Corrupt)?;
        let raw = loop {
            let doc = Document {
                revision,
                next_id,
                records: entries.iter().map(|entry| &entry.record).collect(),
            };
            let raw = serde_json::to_vec(&doc).map_err(|_| StoreError::Storage)?;
            if raw.len() <= MAX_INDEX {
                break raw;
            }
            if entries.len() <= 1 {
                return Err(StoreError::InvalidInput);
            }
            entries.pop();
        };
        if let Err(error) = self.file.publish_qa_document(raw) {
            if error == StoreError::CommitUncertain {
                for entry in &self.entries {
                    entry.copy_lease.revoke()
                }
            }
            return Err(error);
        }
        for old in &self.entries {
            if !entries.iter().any(|entry| Arc::ptr_eq(old, entry)) {
                old.copy_lease.revoke()
            }
        }
        self.revision = revision;
        self.next_id = next_id;
        self.entries = entries;
        Ok(())
    }

    pub(super) fn snapshot(&self) -> Result<ClipboardHistorySnapshot> {
        self.snapshot_query("")
    }

    pub(super) fn snapshot_query(&self, query: &str) -> Result<ClipboardHistorySnapshot> {
        self.file.qa_document()?;
        Ok(ClipboardHistorySnapshot {
            revision: self.revision.to_string(),
            entries: if query.trim().is_empty() {
                self.entries.iter().map(|e| e.summary.clone()).collect()
            } else {
                Vec::new()
            },
        })
    }

    fn copy_entry(&self, id: &str) -> std::result::Result<&Entry, super::macos_copy::CopyError> {
        use super::macos_copy::CopyError;
        self.file
            .qa_document()
            .map_err(|_| CopyError::RecordUnavailable)?;
        self.entries
            .iter()
            .find(|e| e.record.id.to_string() == id)
            .map(Arc::as_ref)
            .ok_or(CopyError::RecordNotFound)
    }

    pub(super) fn copy_lease(
        &self,
        id: &str,
        fingerprint: &str,
    ) -> std::result::Result<crate::panel_effects::EffectLease, super::macos_copy::CopyError> {
        let entry = self.copy_entry(id)?;
        if entry.fingerprint != fingerprint {
            return Err(super::macos_copy::CopyError::RecordUnavailable);
        }
        Ok(entry.copy_lease.clone())
    }
    pub(super) fn copy_record(
        &self,
        id: &str,
    ) -> std::result::Result<(String, Vec<u8>), super::macos_copy::CopyError> {
        use super::macos_copy::CopyError;
        let entry = self.copy_entry(id)?;
        let png = STANDARD
            .decode(&entry.record.png)
            .map_err(|_| CopyError::RecordUnavailable)?;
        Ok((entry.fingerprint.clone(), png))
    }
    pub(super) fn remove(&mut self, id: &str) -> Result<bool> {
        self.file.qa_document()?;
        let Some(index) = self
            .entries
            .iter()
            .position(|e| e.record.id.to_string() == id)
        else {
            return Ok(false);
        };
        let mut entries = self.entries.clone();
        entries.remove(index);
        self.publish(entries, self.next_id)?;
        Ok(true)
    }
}

impl Drop for PngStore {
    fn drop(&mut self) {
        if let Some(lease) = &self.lease {
            lease.request_stop()
        }
    }
}

fn valid_time(at: &str) -> bool {
    at.len() <= 64
        && time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339).is_ok()
}

/// Synthesizes thumbnails in an actual per-plugin QA store and closes it before binding.
pub(crate) fn seed_panel_png_qa(root: &Path, plugin: &str, count: u32) {
    let mut store = PngStore::open(root, plugin).unwrap();
    for seed in 1..=count {
        let mut n = seed;
        let (width, height) = if seed == 1 { (257, 2) } else { (150, 150) };
        let rgba = image::RgbaImage::from_fn(width, height, |_, _| {
            n ^= n << 13;
            n ^= n >> 17;
            n ^= n << 5;
            image::Rgba(if seed == 1 {
                [34, 68, 17, 127]
            } else {
                n.to_le_bytes()
            })
        });
        let mut bytes = std::io::Cursor::new(Vec::new());
        rgba.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        let Content::Png(img) = candidate(bytes.get_ref()) else {
            panic!("fixed PNG")
        };
        store.save(&img, "2026-11-24T00:00:00Z").unwrap();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard_history::macos_store::{tests::Temp, FailurePoint};
    use std::{io::Cursor, sync::mpsc, time::Duration};
    const A: &str = "com.example.a";
    const B: &str = "com.example.b";
    const AT: &str = "2026-11-24T00:00:00Z";
    fn png(value: u8) -> Vec<u8> {
        let pixels = image::RgbaImage::from_fn(420, 7, |x, y| {
            image::Rgba([value, x as u8, y as u8, (x % 255) as u8])
        });
        let mut bytes = Cursor::new(Vec::new());
        pixels
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }
    fn input(value: u8) -> HistoryImage {
        let Content::Png(image) = candidate(&png(value)) else {
            panic!("fixture decode")
        };
        image
    }

    #[test]
    fn replace_remove_and_uncertain_commit_recover_without_exposing_original() {
        let temp = Temp::new();
        let first = input(2);
        let second = input(3);
        let mut store = PngStore::open(&temp.0, A).unwrap();
        assert!(PngStore::open(&temp.0, A).is_err());
        assert!(store.save(&first, AT).unwrap());
        assert!(!store.save(&first, "2026-11-24T08:00:00Z").unwrap());
        let snapshot = serde_json::to_value(store.snapshot().unwrap()).unwrap();
        assert_eq!(snapshot["revision"], "1");
        let row = snapshot["entries"][0].as_object().unwrap();
        assert_eq!(row.len(), 6);
        assert_eq!(row["kind"], "image");
        assert_eq!(row["capturedAt"], AT);
        assert_eq!(row["width"], 420);
        assert_eq!(row["height"], 7);
        assert_eq!(row["id"], "1");
        assert_eq!(row["previewDataUrl"], first.prepared.thumbnail_data_url);
        assert!(!snapshot
            .to_string()
            .contains(&STANDARD.encode(&first.prepared.png)));
        assert!(snapshot.to_string().len() < 2 * 1024 * 1024);
        store.file.fail_next = Some(FailurePoint::BeforeRename);
        assert!(matches!(store.save(&second, AT), Err(StoreError::Storage)));
        drop(store);
        let mut store = PngStore::open(&temp.0, A).unwrap();
        assert_eq!(
            serde_json::to_value(store.snapshot().unwrap()).unwrap(),
            snapshot
        );
        store.file.fail_next = Some(FailurePoint::AfterRename);
        assert!(matches!(
            store.save(&second, AT),
            Err(StoreError::CommitUncertain)
        ));
        assert!(store.snapshot().is_err());
        drop(store);
        let mut store = PngStore::open(&temp.0, A).unwrap();
        assert_eq!(store.snapshot().unwrap().revision, "2");
        assert!(!store.remove("999").unwrap());
        assert!(store.save(&first, "2026-11-24T09:00:00Z").unwrap());
        assert_eq!(store.entries[0].record.id, 1);
        assert_eq!(store.entries[0].record.captured_at, AT);
        assert!(store.save(&input(4), AT).unwrap());
        assert!(store.remove("1").unwrap());
        assert!(store.remove("2").unwrap());
        drop(store);
        let mut store = PngStore::open(&temp.0, A).unwrap();
        assert_eq!(store.snapshot().unwrap().entries.len(), 1);
        assert!(store.save(&first, AT).unwrap());
        assert_eq!(store.snapshot().unwrap().entries[0].id(), "4");
    }

    #[test]
    fn capacity_evicts_oldest_and_purge_requires_exclusive_ownership() {
        let temp = Temp::new();
        let mut store = PngStore::open(&temp.0, A).unwrap();
        for value in 0..=50 {
            store.save(&input(value), AT).unwrap();
        }
        assert_eq!(store.snapshot().unwrap().entries.len(), 50);
        assert_eq!(store.entries.last().unwrap().record.id, 2);
        assert!(super::super::macos_store::purge_png_qa_history(&temp.0, A).is_err());
        let mut other = PngStore::open(&temp.0, B).unwrap();
        other.save(&input(9), AT).unwrap();
        drop(store);
        super::super::macos_store::purge_png_qa_history(&temp.0, A).unwrap();
        assert!(PngStore::open(&temp.0, A)
            .unwrap()
            .snapshot()
            .unwrap()
            .entries
            .is_empty());
        assert_eq!(other.snapshot().unwrap().entries.len(), 1);
    }

    #[test]
    fn serialized_budget_evicts_even_below_the_entry_count_limit() {
        let temp = Temp::new();
        let mut store = PngStore::open(&temp.0, A).unwrap();
        for seed in [1u32, 2] {
            let mut n = seed;
            let rgba = image::RgbaImage::from_fn(1024, 800, |_, _| {
                n ^= n << 13;
                n ^= n >> 17;
                n ^= n << 5;
                image::Rgba(n.to_le_bytes())
            });
            let mut bytes = Cursor::new(Vec::new());
            rgba.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            let Content::Png(img) = candidate(bytes.get_ref()) else {
                panic!("bounded source")
            };
            assert!(img.prepared.png.len() > 3 * 1024 * 1024);
            store.save(&img, AT).unwrap();
        }
        assert_eq!(store.entries.len(), 1);
        assert_eq!(store.entries[0].record.id, 2);
        drop(store);
        assert_eq!(
            PngStore::open(&temp.0, A)
                .unwrap()
                .snapshot()
                .unwrap()
                .revision,
            "2"
        );
    }

    #[test]
    #[ignore = "explicit QA only; creates unique pasteboard and temporary history"]
    fn private_board_to_reopened_sdk_summary_isolated_and_revocable() {
        objc2::rc::autoreleasepool(|_| {
            let temp = Temp::new();
            let mut text = MacTextStore::open(&temp.0, A).unwrap();
            text.capture("legacy QA text".into(), AT.into()).unwrap();
            let mut store = PngStore::open(&temp.0, A).unwrap();
            let mut other = PngStore::open(&temp.0, B).unwrap();
            let mut board = PrivatePngBoard::new();
            let (tx, rx) = mpsc::channel();
            let observer = store
                .observe(&mut board, move |event| tx.send(event).unwrap())
                .unwrap();
            let next = || rx.recv_timeout(Duration::from_secs(4)).unwrap();
            assert!(board.replace_fixture_png(&png(1)));
            assert!(!other.ingest(next()).unwrap());
            assert!(board.replace_fixture_png(&png(2)));
            assert!(store.ingest(next()).unwrap());
            assert!(board.replace_fixture_png(&png(3)));
            let queued = next();
            observer.stop();
            assert!(!store.ingest(queued).unwrap());
            drop(store);
            let store = PngStore::open(&temp.0, A).unwrap();
            assert_eq!(store.snapshot().unwrap().revision, "1");
            assert_eq!(store.entries[0].fingerprint, input(2).fingerprint);
            assert!(other.snapshot().unwrap().entries.is_empty());
            assert_eq!(
                text.text_record("1").unwrap().as_deref(),
                Some("legacy QA text")
            );
        });
    }
}
