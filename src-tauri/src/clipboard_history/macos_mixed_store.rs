//! QA-only V2. A single publication commits metadata and normalized PNG bytes together.
use super::{
    document,
    macos_history::{AccessToken, HistoryError, MacHistory},
    macos_observer::Content,
    macos_png_candidate::{candidate, HistoryImage},
    macos_png_store::{panel_thumbnail, MAX_PNG},
    macos_store::{
        validate_rows, validate_text_row, FailurePoint, MacTextStore, StoreError, MAX_INDEX,
        MAX_TEXT,
    },
    model::{HistoryDocument, HistoryEntryPayload},
    CaptureOutcome, ClipboardHistoryEntrySummary, ClipboardHistorySnapshot,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io::Cursor, sync::Arc};

type Result<T> = std::result::Result<T, StoreError>;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct MixedDocument {
    #[serde(flatten)]
    history: HistoryDocument,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    images: BTreeMap<String, String>,
}

pub(super) struct MixedStore {
    file: MacTextStore,
    doc: MixedDocument,
}

/// The same active plugin read epoch owns migration, mutation and snapshot access.
pub(super) struct MixedHistory {
    service: Arc<MacHistory>,
    token: AccessToken,
    store: MixedStore,
}
impl MixedHistory {
    pub(super) fn open(
        service: &Arc<MacHistory>,
        token: &AccessToken,
    ) -> std::result::Result<Self, HistoryError> {
        Self::open_with_fault(service, token, None)
    }
    fn open_with_fault(
        service: &Arc<MacHistory>,
        token: &AccessToken,
        fault: Option<FailurePoint>,
    ) -> std::result::Result<Self, HistoryError> {
        let store = service.with_token(token, |legacy| MixedStore::open(legacy, fault))?;
        Ok(Self {
            service: service.clone(),
            token: token.clone(),
            store,
        })
    }
    pub(super) fn with<T>(
        &mut self,
        work: impl FnOnce(&mut MixedStore) -> Result<T>,
    ) -> std::result::Result<T, HistoryError> {
        self.service.with_token(&self.token, |_| {
            self.store.file.qa_document()?;
            work(&mut self.store)
        })
    }
}

fn image_payload(image: &HistoryImage, id: &str) -> Result<HistoryEntryPayload> {
    let thumbnail_data_url = panel_thumbnail(image)?;
    let data = STANDARD
        .decode(
            thumbnail_data_url
                .strip_prefix("data:image/png;base64,")
                .ok_or(StoreError::Corrupt)?,
        )
        .map_err(|_| StoreError::Corrupt)?;
    let (thumbnail_width, thumbnail_height) =
        image::ImageReader::with_format(Cursor::new(data), image::ImageFormat::Png)
            .into_dimensions()
            .map_err(|_| StoreError::Corrupt)?;
    Ok(HistoryEntryPayload::Image {
        width: image.width,
        height: image.height,
        png_file: format!("{id}.png"),
        png_bytes: image.prepared.png.len() as u64,
        thumbnail_data_url,
        thumbnail_width,
        thumbnail_height,
    })
}

impl MixedStore {
    fn open(legacy: &MacTextStore, fault: Option<FailurePoint>) -> Result<Self> {
        let mut file = legacy.mixed_qa_file()?;
        let doc = if let Some(raw) = file.qa_document()? {
            let doc: MixedDocument =
                serde_json::from_slice(raw).map_err(|_| StoreError::Corrupt)?;
            Self::validate(&doc)?;
            doc
        } else {
            let mut history = legacy.locked_legacy_document()?;
            history.schema = 2;
            let doc = MixedDocument {
                history,
                images: BTreeMap::new(),
            };
            file.fail_next = fault;
            // Migration never evicts legacy rows to fit. The empty images field is omitted.
            file.publish_qa_document(serde_json::to_vec(&doc).map_err(|_| StoreError::Storage)?)?;
            doc
        };
        Ok(Self { file, doc })
    }

    fn validate(doc: &MixedDocument) -> Result<()> {
        if doc.history.schema != 2 {
            return Err(StoreError::Corrupt);
        }
        let mut pictures = 0;
        validate_rows(&doc.history, |entry| match &entry.payload {
            HistoryEntryPayload::Text { .. } => validate_text_row(entry),
            HistoryEntryPayload::Files { .. } => Err(StoreError::Corrupt),
            HistoryEntryPayload::Image { .. } => {
                let encoded = doc.images.get(&entry.id).ok_or(StoreError::Corrupt)?;
                if encoded.len() > MAX_PNG.div_ceil(3) * 4 {
                    return Err(StoreError::Corrupt);
                }
                let bytes = STANDARD.decode(encoded).map_err(|_| StoreError::Corrupt)?;
                if bytes.len() > MAX_PNG {
                    return Err(StoreError::Corrupt);
                }
                let Content::Png(image) = candidate(&bytes) else {
                    return Err(StoreError::Corrupt);
                };
                if bytes != image.prepared.png
                    || entry.fingerprint != image.fingerprint
                    || entry.payload != image_payload(&image, &entry.id)?
                {
                    return Err(StoreError::Corrupt);
                }
                pictures += 1;
                Ok(())
            }
        })?;
        if pictures != doc.images.len() {
            return Err(StoreError::Corrupt);
        }
        Ok(())
    }

    pub(super) fn capture_text(&mut self, text: String, at: &str) -> Result<CaptureOutcome> {
        if text.len() > MAX_TEXT || at.len() > 64 {
            return Err(StoreError::InvalidInput);
        }
        let mut next = self.doc.clone();
        let change = document::capture_text(&mut next.history, text, at.into())
            .map_err(|_| StoreError::Corrupt)?;
        self.finish(next, change.outcome)
    }
    pub(super) fn capture_image(
        &mut self,
        image: &HistoryImage,
        at: &str,
    ) -> Result<CaptureOutcome> {
        if image.prepared.png.len() > MAX_PNG || at.len() > 64 {
            return Err(StoreError::InvalidInput);
        }
        let mut next = self.doc.clone();
        let payload = image_payload(image, "")?;
        let change = document::capture(
            &mut next.history,
            image.fingerprint.clone(),
            at.into(),
            payload,
        )
        .map_err(|_| StoreError::Corrupt)?;
        if let CaptureOutcome::Stored { id, .. } = &change.outcome {
            next.images
                .insert(id.clone(), STANDARD.encode(&image.prepared.png));
        }
        self.finish(next, change.outcome)
    }
    fn finish(&mut self, next: MixedDocument, outcome: CaptureOutcome) -> Result<CaptureOutcome> {
        if !matches!(outcome, CaptureOutcome::Unchanged { .. }) {
            self.publish(next)?
        }
        Ok(outcome)
    }
    fn publish(&mut self, mut next: MixedDocument) -> Result<()> {
        next.images
            .retain(|id, _| next.history.entries.iter().any(|e| &e.id == id));
        let raw = loop {
            let raw = serde_json::to_vec(&next).map_err(|_| StoreError::Storage)?;
            if raw.len() <= MAX_INDEX {
                break raw;
            }
            if next.history.entries.len() <= 1 {
                return Err(StoreError::InvalidInput);
            }
            if let Some(entry) = next.history.entries.pop() {
                next.images.remove(&entry.id);
            }
        };
        self.file.publish_qa_document(raw)?;
        self.doc = next;
        Ok(())
    }
    pub(super) fn remove(&mut self, id: &str) -> Result<bool> {
        let mut next = self.doc.clone();
        if !document::remove(&mut next.history, id).map_err(|_| StoreError::Corrupt)? {
            return Ok(false);
        }
        self.publish(next)?;
        Ok(true)
    }
    pub(super) fn snapshot(&self, query: &str) -> Result<ClipboardHistorySnapshot> {
        if query.chars().count() > 512 {
            return Err(StoreError::InvalidQuery);
        }
        let query = query.trim().to_lowercase();
        let entries = self
            .doc
            .history
            .entries
            .iter()
            .filter_map(|e| match &e.payload {
                HistoryEntryPayload::Text { text, .. }
                    if query.is_empty() || text.to_lowercase().contains(&query) =>
                {
                    document::text_summary(e)
                }
                HistoryEntryPayload::Image {
                    width,
                    height,
                    thumbnail_data_url,
                    ..
                } if query.is_empty() => Some(ClipboardHistoryEntrySummary::Image {
                    id: e.id.clone(),
                    captured_at: e.captured_at.clone(),
                    width: *width,
                    height: *height,
                    preview_data_url: thumbnail_data_url.clone(),
                }),
                _ => None,
            })
            .collect();
        Ok(ClipboardHistorySnapshot {
            revision: self.doc.history.revision.clone(),
            entries,
        })
    }
    pub(super) fn record(&self, id: &str) -> Result<Option<super::ClipboardHistoryRecordPayload>> {
        use super::ClipboardHistoryRecordPayload as Payload;
        self.doc
            .history
            .entries
            .iter()
            .find(|e| e.id == id)
            .map(|e| match &e.payload {
                HistoryEntryPayload::Text { text, .. } => Ok(Payload::Text { text: text.clone() }),
                HistoryEntryPayload::Image { width, height, .. } => Ok(Payload::Image {
                    width: *width,
                    height: *height,
                    png: STANDARD
                        .decode(self.doc.images.get(id).ok_or(StoreError::Corrupt)?)
                        .map_err(|_| StoreError::Corrupt)?,
                }),
                _ => Err(StoreError::Corrupt),
            })
            .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::super::{macos_store::tests::Temp, ClipboardHistoryRecordPayload as Payload};
    use super::*;
    use std::fs;
    const ID: &str = "com.test.mixed";
    fn small_image() -> HistoryImage {
        let rgba =
            image::RgbaImage::from_fn(513, 3, |x, y| image::Rgba([x as u8, y as u8, 10, 111]));
        let mut data = Cursor::new(Vec::new());
        rgba.write_to(&mut data, image::ImageFormat::Png).unwrap();
        let Content::Png(img) = candidate(data.get_ref()) else {
            panic!("fixed PNG")
        };
        img
    }
    fn legacy_path(root: &Temp) -> std::path::PathBuf {
        root.0.join("clipboard-history").join(ID).join("index.json")
    }
    fn mixed_path(root: &Temp) -> std::path::PathBuf {
        root.0
            .join("clipboard-history-mixed-qa-v2")
            .join(ID)
            .join("index.json")
    }
    fn seed(root: &Temp) {
        let mut legacy = MacTextStore::open(&root.0, ID).unwrap();
        legacy
            .capture("retired".into(), "old time verbatim".into())
            .unwrap();
        legacy.capture("match A".into(), "first A".into()).unwrap();
        legacy.capture("B".into(), "first B".into()).unwrap();
        legacy.remove("1").unwrap();
        drop(legacy);
        let path = legacy_path(root);
        let mut doc: HistoryDocument = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        doc.next_id = "100".into(); // Accepted by schema 1 independently of revision.
        fs::write(path, serde_json::to_vec(&doc).unwrap()).unwrap();
    }

    #[test]
    fn mixed_migration_keeps_legacy_ids_times_ranks_and_routes_both_record_types() {
        let root = Temp::new();
        seed(&root);
        let old = fs::read(legacy_path(&root)).unwrap();
        let source: HistoryDocument = serde_json::from_slice(&old).unwrap();
        let service = Arc::new(MacHistory::open(&root.0).unwrap());
        let grant = service.authorize(ID).unwrap();
        let mut mixed = MixedHistory::open(&service, &grant).unwrap();
        mixed.with(|s| {
            let mut initial=s.doc.history.clone();initial.schema=1;
            assert_eq!(initial,source);
            let img=small_image();
            assert!(matches!(s.capture_image(&img,"image first")?,CaptureOutcome::Stored{id,..} if id=="100"));
            assert!(matches!(s.capture_text("C".into(),"first C")?,CaptureOutcome::Stored{id,..} if id=="101"));
            assert!(matches!(s.capture_image(&img,"later")?,CaptureOutcome::MovedToFront{id,..} if id=="100"));
            let repeat=s.snapshot("")?;
            assert!(matches!(s.capture_image(&img,"latest")?,CaptureOutcome::Unchanged{..}));
            assert_eq!(s.snapshot("")?,repeat);
            assert!(matches!(s.capture_text("match A".into(),"later A")?,CaptureOutcome::MovedToFront{id,..} if id=="2"));
            assert_eq!(s.snapshot(" MATCH ")?.entries[0].id(),"2");
            assert_eq!(s.snapshot("image")?.entries.len(),0);
            let snap=serde_json::to_value(s.snapshot("")?).unwrap();
            assert_eq!(snap["entries"][0]["capturedAt"],"first A");
            assert_eq!(snap["entries"][1]["capturedAt"],"image first");
            assert!(!snap.to_string().contains(&STANDARD.encode(&img.prepared.png)));
            assert!(matches!(s.record("2")?,Some(Payload::Text{text}) if text=="match A"));
            assert!(matches!(s.record("100")?,Some(Payload::Image{png,..}) if png==img.prepared.png));
            assert!(s.remove("101")?);
            Ok(())
        }).unwrap();
        let before = mixed.with(|s| s.snapshot("")).unwrap();
        service.revoke(ID).unwrap();
        let next_grant = service.authorize(ID).unwrap();
        assert_eq!(
            mixed.with(|s| s.remove("100")),
            Err(HistoryError::PermissionDenied)
        );
        drop(mixed);
        let mut fresh = MixedHistory::open(&service, &next_grant).unwrap();
        assert_eq!(fresh.with(|s| s.snapshot("")).unwrap(), before);
        assert_eq!(fs::read(legacy_path(&root)).unwrap(), old);
        let other = service.authorize("com.test.other").unwrap();
        let mut other = MixedHistory::open(&service, &other).unwrap();
        assert!(other.with(|s| s.record("100")).unwrap().is_none());
    }

    #[test]
    fn legacy_at_exact_index_budget_migrates_without_eviction_or_staging_cleanup() {
        let root = Temp::new();
        seed(&root);
        let mut old = HistoryDocument::default();
        for ch in b'A'..=b'H' {
            document::capture_text(
                &mut old,
                char::from(ch).to_string().repeat(MAX_TEXT),
                "old".into(),
            )
            .unwrap();
        }
        let overhead = serde_json::to_vec(&old).unwrap().len() - MAX_INDEX;
        let last = &mut old.entries[0];
        let HistoryEntryPayload::Text { text, .. } = &mut last.payload else {
            unreachable!()
        };
        text.truncate(text.len() - overhead);
        last.fingerprint = super::super::preview::text_fingerprint(text);
        let raw = serde_json::to_vec(&old).unwrap();
        assert_eq!(raw.len(), MAX_INDEX);
        fs::write(legacy_path(&root), &raw).unwrap();
        let service = Arc::new(MacHistory::open(&root.0).unwrap());
        let token = service.authorize(ID).unwrap();
        let pending = legacy_path(&root).with_file_name("index.pending");
        fs::write(&pending, b"unrelated legacy staging fixture").unwrap();
        let mut mixed = MixedHistory::open(&service, &token).unwrap();
        assert_eq!(mixed.with(|s| s.snapshot("")).unwrap().entries.len(), 8);
        assert_eq!(fs::read(mixed_path(&root)).unwrap().len(), MAX_INDEX);
        assert_eq!(fs::read(legacy_path(&root)).unwrap(), raw);
        assert_eq!(
            fs::read(pending).unwrap(),
            b"unrelated legacy staging fixture"
        );
    }
    #[test]
    fn migration_and_mutation_failures_reopen_authoritative_generation_only() {
        for point in [FailurePoint::BeforeRename, FailurePoint::AfterRename] {
            let root = Temp::new();
            seed(&root);
            let before = fs::read(legacy_path(&root)).unwrap();
            let service = Arc::new(MacHistory::open(&root.0).unwrap());
            let grant = service.authorize(ID).unwrap();
            assert!(MixedHistory::open_with_fault(&service, &grant, Some(point)).is_err());
            assert_eq!(
                mixed_path(&root).exists(),
                point == FailurePoint::AfterRename
            );
            let mut mixed = MixedHistory::open(&service, &grant).unwrap();
            assert_eq!(mixed.with(|s| s.snapshot("")).unwrap().entries.len(), 2);
            assert!(mixed
                .with(|s| {
                    s.file.fail_next = Some(point);
                    s.capture_image(&small_image(), "img")
                })
                .is_err());
            drop(mixed);
            let mut mixed = MixedHistory::open(&service, &grant).unwrap();
            assert_eq!(
                mixed.with(|s| s.snapshot("")).unwrap().entries.len(),
                if point == FailurePoint::AfterRename {
                    3
                } else {
                    2
                }
            );
            mixed
                .with(|s| s.capture_image(&small_image(), "retry"))
                .unwrap();
            assert_eq!(mixed.with(|s| s.snapshot("")).unwrap().entries.len(), 3);
            assert_eq!(fs::read(legacy_path(&root)).unwrap(), before);
        }
    }

    #[test]
    fn mixed_count_and_index_budgets_evict_across_types() {
        let root = Temp::new();
        let service = Arc::new(MacHistory::open(&root.0).unwrap());
        let token = service.authorize(ID).unwrap();
        let mut mixed = MixedHistory::open(&service, &token).unwrap();
        mixed
            .with(|s| {
                let img = small_image();
                s.capture_image(&img, "img")?;
                for n in 0..50 {
                    s.capture_text(n.to_string(), "t")?;
                }
                assert_eq!(s.snapshot("")?.entries.len(), 50);
                assert!(s.doc.images.is_empty());
                let large = "\u{0001}".repeat(MAX_TEXT);
                s.capture_text(large.clone(), "escaped")?;
                s.capture_image(&img, "again")?;
                s.capture_text("\u{0002}".repeat(MAX_TEXT), "new")?;
                assert_eq!(s.snapshot("")?.entries.len(), 2);
                assert!(s
                    .snapshot("")?
                    .entries
                    .iter()
                    .any(|e| matches!(e, ClipboardHistoryEntrySummary::Image { .. })));
                assert!(s.file.qa_document()?.unwrap().len() <= MAX_INDEX);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn unknown_or_corrupt_schema_never_replaces_either_document() {
        let root = Temp::new();
        seed(&root);
        let old = fs::read(legacy_path(&root)).unwrap();
        let service = Arc::new(MacHistory::open(&root.0).unwrap());
        let mut unknown: serde_json::Value = serde_json::from_slice(&old).unwrap();
        unknown["schema"] = serde_json::json!(99);
        for raw in [b"{}".to_vec(), serde_json::to_vec(&unknown).unwrap()] {
            fs::write(legacy_path(&root), &raw).unwrap();
            assert!(service.authorize(ID).is_err());
            assert_eq!(fs::read(legacy_path(&root)).unwrap(), raw);
            assert!(!mixed_path(&root).exists());
        }
        fs::write(legacy_path(&root), &old).unwrap();
        let token = service.authorize(ID).unwrap();
        drop(MixedHistory::open(&service, &token).unwrap());
        let migrated = fs::read(mixed_path(&root)).unwrap();
        for key in ["schema", "extraUnknown"] {
            let mut value: serde_json::Value = serde_json::from_slice(&migrated).unwrap();
            value[key] = serde_json::json!(99);
            let raw = serde_json::to_vec(&value).unwrap();
            fs::write(mixed_path(&root), &raw).unwrap();
            assert!(MixedHistory::open(&service, &token).is_err());
            assert_eq!(fs::read(mixed_path(&root)).unwrap(), raw);
        }
        assert_eq!(fs::read(legacy_path(&root)).unwrap(), old);
    }
}
