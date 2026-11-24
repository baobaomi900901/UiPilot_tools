//! Atomic mixed-history document, with scoped file references.
#[cfg(test)]
use super::macos_store::FailurePoint;
use super::macos_file_list::{FileProof,FileScope};
use super::{
    document,
    macos_history::{AccessToken, HistoryError, MacHistory},
    macos_history_image::{candidate, HistoryImage},
    macos_history_image::{panel_thumbnail, MAX_PNG},
    macos_observer::Content,
    macos_store::{
        validate_rows, validate_text_row, MacTextStore, StoreError, MAX_INDEX, MAX_TEXT,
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
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    files: BTreeMap<String, FileProof>,
}

pub(super) struct MixedStore {
    file: MacTextStore,
    scope: Option<Arc<FileScope>>,
    scope_lease: crate::panel_effects::EffectLease,
    doc: MixedDocument,
    copy_leases: BTreeMap<String, crate::panel_effects::EffectLease>,
}

/// The same active plugin read epoch owns migration, mutation and snapshot access.
#[cfg(test)]
pub(crate) struct MixedHistory {
    service: Arc<MacHistory>,
    token: AccessToken,
    store: std::sync::Mutex<Option<MixedStore>>,
}
#[cfg(test)]
impl MixedHistory {
    pub(crate) fn open_qa_owner(
        service: &Arc<MacHistory>,
        root: &std::path::Path,
        id: &str,
    ) -> Option<Arc<Self>> {
        let token = service.existing_panel_access(root, id)?;
        Self::open(service, &token).ok()
    }
    pub(super) fn belongs_to(&self, token: &AccessToken) -> bool {
        self.token.same_epoch(token)
    }
    pub(crate) fn before_next_qa_publish(&self, hook: impl FnOnce() + Send + 'static) -> bool {
        self.with(|store| {
            store.file.before_publish = Some(Box::new(hook));
            Ok(())
        })
        .is_ok()
    }
    pub(crate) fn bind_files_qa(&self, scope: &Arc<FileScope>) -> bool {
        self.with(|s| {
            if s.scope
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, scope))
            {
                return Ok(());
            }
            s.scope_lease.revoke();
            s.scope_lease = crate::panel_effects::EffectLease::new();
            s.scope = Some(scope.clone());
            Ok(())
        })
        .is_ok()
    }
    pub(crate) fn capture_files_qa(
        &self,
        board: &super::PrivatePngBoard,
        expected: isize,
        at: &str,
    ) -> bool {
        self.with(|s| {
            let scope = s.scope.as_ref().ok_or(StoreError::InvalidInput)?;
            let (paths, proof) = scope.capture(&board.read_files(expected)?)?;
            if board.count() != expected || at.len() > 64 {
                return Err(StoreError::InvalidInput);
            }
            s.capture_files(paths,proof,at)
        })
        .is_ok()
    }
    pub(crate) fn capture_png_qa(&self, bytes: &[u8], at: &str) -> bool {
        self.with(|s| {
            let Content::Png(image) = candidate(bytes) else {
                return Err(StoreError::InvalidInput);
            };
            s.capture_image(&image, at).map(|_| ())
        })
        .is_ok()
    }
    pub(super) fn open(
        service: &Arc<MacHistory>,
        token: &AccessToken,
    ) -> std::result::Result<Arc<Self>, HistoryError> {
        Self::open_with_fault(service, token, None)
    }
    fn open_with_fault(
        service: &Arc<MacHistory>,
        token: &AccessToken,
        fault: Option<FailurePoint>,
    ) -> std::result::Result<Arc<Self>, HistoryError> {
        service.with_token(token, |legacy| {
            token.mixed_owner(|| {
                let store = MixedStore::open(legacy, fault)?;
                Ok(Arc::new(Self {
                    service: service.clone(),
                    token: token.clone(),
                    store: std::sync::Mutex::new(Some(store)),
                }))
            })
        })
    }
    // Called after read and copy admission has closed and drained. Old Panel references retain no flock.
    pub(super) fn retire(&self) {
        self.store.lock().unwrap_or_else(|p| p.into_inner()).take();
    }
    pub(super) fn with<T>(
        &self,
        work: impl FnOnce(&mut MixedStore) -> Result<T>,
    ) -> std::result::Result<T, HistoryError> {
        let (result, changed) = self.service.with_token(&self.token, |_| {
            let mut guard = self.store.lock().map_err(|_| StoreError::Storage)?;
            let store = guard.as_mut().ok_or(StoreError::Storage)?;
            store.file.raw_document()?;
            let before = store.doc.history.revision.clone();
            let result = work(store)?;
            Ok((result, before != store.doc.history.revision))
        })?;
        if changed {
            self.token.changed()
        }
        Ok(result)
    }
}

// The copy dispatcher holds the same read and copy gates for both calls. Do not enter with_token again.
#[cfg(test)]
impl super::macos_png_copy::CopyRecords for MixedHistory {
    fn body(
        &self,
        id: &str,
    ) -> std::result::Result<(String, super::macos_png_copy::CopyBody), super::macos_copy::CopyError> {
        use super::macos_copy::CopyError as E;
        self.store
            .lock()
            .map_err(|_| E::RecordUnavailable)?
            .as_ref()
            .ok_or(E::RecordUnavailable)?
            .copy_body(id)
    }
    fn lease(
        &self,
        id: &str,
        expected: &str,
    ) -> std::result::Result<crate::panel_effects::EffectLease, super::macos_copy::CopyError> {
        use super::macos_copy::CopyError as E;
        self.store
            .lock()
            .map_err(|_| E::RecordUnavailable)?
            .as_mut()
            .ok_or(E::RecordUnavailable)?
            .copy_lease(id, expected)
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
    pub(super) fn copy_body(
        &self,
        id: &str,
    ) -> std::result::Result<(String, super::macos_png_copy::CopyBody), super::macos_copy::CopyError> {
        use super::{
            macos_copy::CopyError as E, macos_png_copy::CopyBody,
            ClipboardHistoryRecordPayload as Payload,
        };
        let store = self;
        store
            .file
            .raw_document()
            .map_err(|_| E::RecordUnavailable)?;
        let entry = store
            .doc
            .history
            .entries
            .iter()
            .find(|e| e.id == id)
            .ok_or(E::RecordNotFound)?;
        if let HistoryEntryPayload::Files { paths } = &entry.payload {
            let files = super::macos_file_list::FileCopy {
                scope: store.scope.clone().ok_or(E::RecordUnavailable)?,
                proof: store
                    .doc
                    .files
                    .get(id)
                    .cloned()
                    .ok_or(E::RecordUnavailable)?,
                paths: paths.clone(),
                binding: store.scope_lease.clone(),
            };
            return Ok((entry.fingerprint.clone(), CopyBody::Files(files)));
        }
        let body = match store
            .record(id)
            .map_err(|_| E::RecordUnavailable)?
            .ok_or(E::RecordNotFound)?
        {
            Payload::Text { text } => CopyBody::Text(text),
            Payload::Image { png, .. } => CopyBody::Png(png),
            _ => return Err(E::RecordUnavailable),
        };
        Ok((entry.fingerprint.clone(), body))
    }
    pub(super) fn copy_lease(
        &mut self,
        id: &str,
        expected: &str,
    ) -> std::result::Result<crate::panel_effects::EffectLease, super::macos_copy::CopyError> {
        use super::macos_copy::CopyError as E;
        let store = self;
        store
            .file
            .raw_document()
            .map_err(|_| E::RecordUnavailable)?;
        let entry = store
            .doc
            .history
            .entries
            .iter()
            .find(|e| e.id == id)
            .ok_or(E::RecordNotFound)?;
        if entry.fingerprint != expected {
            return Err(E::RecordUnavailable);
        }
        Ok(store
            .copy_leases
            .entry(id.to_owned())
            .or_insert_with(crate::panel_effects::EffectLease::new)
            .clone())
    }
    #[cfg(test)]
    fn open(legacy: &MacTextStore, fault: Option<FailurePoint>) -> Result<Self> {
        let mut file = legacy.mixed_qa_file()?;
        file.fail_next = fault;
        Self::open_file(legacy, file)
    }
    pub(super) fn open_file(legacy: &MacTextStore, mut file: MacTextStore) -> Result<Self> {
        let doc = if let Some(raw) = file.raw_document()? {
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
                files: BTreeMap::new(),
            };

            // Migration never evicts legacy rows to fit. The empty images field is omitted.
            file.publish_raw(serde_json::to_vec(&doc).map_err(|_| StoreError::Storage)?)?;
            doc
        };
        Ok(Self {
            file,
            doc,
            copy_leases: BTreeMap::new(),
            scope: None,
            scope_lease: crate::panel_effects::EffectLease::new(),
        })
    }

    fn validate(doc: &MixedDocument) -> Result<()> {
        if doc.history.schema != 2 {
            return Err(StoreError::Corrupt);
        }
        let mut pictures = 0;
        let mut lists = 0;
        validate_rows(&doc.history, |entry| match &entry.payload {
            HistoryEntryPayload::Text { .. } => validate_text_row(entry),
            HistoryEntryPayload::Files { paths } => {
                let proof = doc.files.get(&entry.id).ok_or(StoreError::Corrupt)?;
                proof.validate(paths)?;
                if proof.fingerprint(paths)? != entry.fingerprint {
                    return Err(StoreError::Corrupt);
                }
                lists += 1;
                Ok(())
            }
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
        if lists != doc.files.len() {
            return Err(StoreError::Corrupt);
        }
        if pictures != doc.images.len() {
            return Err(StoreError::Corrupt);
        }
        Ok(())
    }

    pub(super) fn advance_folder_revision(&mut self) -> Result<()> {
        self.check()?;
        let mut next = self.doc.clone();
        document::increment_revision(&mut next.history).map_err(|_| StoreError::Corrupt)?;
        let raw = serde_json::to_vec(&next).map_err(|_| StoreError::Storage)?;
        if raw.len() > MAX_INDEX {
            // Directory grants and the consuming Panel both expire on restart. When the
            // index is exactly full, notify this session without evicting history for a digit.
            self.doc.history.revision = next.history.revision;
            return Ok(());
        }
        self.commit_document(next, raw)
    }
    pub(super) fn replace_folder(
        &mut self,
        scope: Option<Arc<FileScope>>,
        lease: crate::panel_effects::EffectLease,
    ) -> crate::panel_effects::EffectLease {
        self.scope = scope;
        std::mem::replace(&mut self.scope_lease, lease)
    }
    pub(super) fn capture_bound_files(
        &mut self,
        scope: &Arc<FileScope>,
        urls: &[String],
        at: &str,
    ) -> Result<CaptureOutcome> {
        if !self
            .scope
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, scope))
        {
            return Err(StoreError::InvalidInput);
        }
        let (paths, proof) = scope.capture(urls)?;
        self.capture_files(paths, proof, at)
    }
    fn capture_files(
        &mut self,
        paths: Vec<std::path::PathBuf>,
        proof: FileProof,
        at: &str,
    ) -> Result<CaptureOutcome> {
        if at.len() > 64 {
            return Err(StoreError::InvalidInput);
        }
        let mut next = self.doc.clone();
        let change = document::capture(
            &mut next.history,
            proof.fingerprint(&paths)?,
            at.into(),
            HistoryEntryPayload::Files { paths },
        )
        .map_err(|_| StoreError::Corrupt)?;
        if let CaptureOutcome::Stored { id, .. } = &change.outcome {
            next.files.insert(id.clone(), proof);
        }
        self.finish(next, change.outcome)
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn check_paste_index(&self)->Result<()>{self.file.check_committed_stamp()}
    pub(super) fn check(&self) -> Result<()> {
        self.file.raw_document().map(|_| ())
    }
    pub(super) fn text_record(&self, id: &str) -> Result<Option<String>> {
        Ok(self
            .doc
            .history
            .entries
            .iter()
            .find(|e| e.id == id)
            .and_then(|e| match &e.payload {
                HistoryEntryPayload::Text { text, .. } => Some(text.clone()),
                _ => None,
            }))
    }
    pub(super) fn promote(&mut self, id: &str) -> Result<bool> {
        let mut next = self.doc.clone();
        if !document::promote(&mut next.history, id).map_err(|_| StoreError::Corrupt)? {
            return Ok(false);
        }
        self.publish(next)?;
        Ok(true)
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
        next.files
            .retain(|id, _| next.history.entries.iter().any(|e| &e.id == id));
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
                next.files.remove(&entry.id);
                next.images.remove(&entry.id);
            }
        };
        self.commit_document(next,raw)
    }
    fn commit_document(&mut self,next:MixedDocument,raw:Vec<u8>)->Result<()>{
        if let Err(error) = self.file.publish_raw(raw) {
            if error == StoreError::CommitUncertain {
                for lease in self.copy_leases.values() {
                    lease.revoke()
                }
            }
            return Err(error);
        }
        self.copy_leases.retain(|id, lease| {
            let retained = next.history.entries.iter().any(|e| &e.id == id);
            if !retained {
                lease.revoke()
            }
            retained
        });
        self.doc = next;
        Ok(())
    }
    pub(super) fn clear(&mut self) -> Result<()> {
        let mut next = self.doc.clone();
        document::clear(&mut next.history).map_err(|_| StoreError::Corrupt)?;
        self.publish(next)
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
                HistoryEntryPayload::Files { paths } => {
                    let mut names = paths.iter().filter_map(|p| p.file_name()?.to_str());
                    if !query.is_empty() && !names.any(|n| n.to_lowercase().contains(&query)) {
                        return None;
                    }
                    Some(ClipboardHistoryEntrySummary::Files {
                        id: e.id.clone(),
                        captured_at: e.captured_at.clone(),
                        first_file_name: paths.first()?.file_name()?.to_str()?.to_owned(),
                        file_count: paths.len(),
                        available: self.scope_lease.valid() && self
                            .scope
                            .as_ref()
                            .zip(self.doc.files.get(&e.id))
                            .is_some_and(|(s, p)| s.available(paths, p)),
                    })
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
    fn signed_history_folder_full_index_keeps_rows_at_revision_rollover() {
        let temp = Temp::new();
        let legacy = MacTextStore::open(&temp.0, ID).unwrap();
        let mut store = MixedStore::open(&legacy, None).unwrap();
        let mut next = store.doc.clone();
        for c in 'a'..='g' {
            document::capture_text(
                &mut next.history,
                c.to_string().repeat(MAX_TEXT),
                "t".into(),
            )
            .unwrap();
        }
        let mut full = next.clone();
        let sample = "z".repeat(1024);
        document::capture_text(&mut full.history, sample.clone(), "t".into()).unwrap();
        full.history.revision = "9".into();
        let room = MAX_INDEX - serde_json::to_vec(&full).unwrap().len();
        document::capture_text(&mut next.history, "z".repeat(1024 + room), "t".into()).unwrap();
        next.history.revision = "9".into();
        let raw = serde_json::to_vec(&next).unwrap();
        assert_eq!(raw.len(), MAX_INDEX);
        MixedStore::validate(&next).unwrap();
        store.commit_document(next, raw).unwrap();
        store.advance_folder_revision().unwrap();
        assert_eq!(store.doc.history.revision, "10");
        store.advance_folder_revision().unwrap();
        assert_eq!(store.doc.history.revision, "11");
        assert_eq!(store.doc.history.entries.len(), 8);
        drop(store);
        let reopened = MixedStore::open(&legacy, None).unwrap();
        assert_eq!(reopened.doc.history.entries.len(), 8);
        assert_eq!(reopened.doc.history.revision, "9");
    }

    #[test]
    fn mixed_migration_keeps_legacy_ids_times_ranks_and_routes_both_record_types() {
        let root = Temp::new();
        seed(&root);
        let old = fs::read(legacy_path(&root)).unwrap();
        let source: HistoryDocument = serde_json::from_slice(&old).unwrap();
        let service = Arc::new(MacHistory::open(&root.0).unwrap());
        let grant = service.authorize(ID).unwrap();
        let mixed = MixedHistory::open(&service, &grant).unwrap();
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
        let fresh = MixedHistory::open(&service, &next_grant).unwrap();
        assert_eq!(fresh.with(|s| s.snapshot("")).unwrap(), before);
        assert_eq!(fs::read(legacy_path(&root)).unwrap(), old);
        let other = service.authorize("com.test.other").unwrap();
        let other = MixedHistory::open(&service, &other).unwrap();
        assert!(other.with(|s| s.record("100")).unwrap().is_none());
    }

    #[test]
    #[ignore = "synthetic files and a unique AppKit pasteboard"]
    fn scoped_file_history_reopens_and_rebinds_only_explicit_scope() {
        let root = Temp::new();
        let service = Arc::new(MacHistory::open(&root.0).unwrap());
        let grant = service.authorize(ID).unwrap();
        let mixed = MixedHistory::open(&service, &grant).unwrap();
        let files = FileScope::new();
        let file = files.root().join("fixture.txt");
        fs::write(&file, []).unwrap();
        let board = super::super::PrivatePngBoard::new();
        assert!(board.replace_fixture_files(&[&file]));
        assert!(mixed.bind_files_qa(&files));
        mixed
            .with(|s| {
                s.file.fail_next = Some(FailurePoint::BeforeRename);
                Ok(())
            })
            .unwrap();
        assert!(!mixed.capture_files_qa(&board, board.count(), "before"));
        assert!(mixed.with(|s| s.snapshot("")).unwrap().entries.is_empty());
        assert!(mixed.capture_files_qa(&board, board.count(), "after"));
        service.revoke(ID).unwrap();
        let fresh = MixedHistory::open(&service, &service.authorize(ID).unwrap()).unwrap();
        let row = || {
            serde_json::to_value(fresh.with(|s| s.snapshot("")).unwrap()).unwrap()["entries"][0]
                .clone()
        };
        assert_eq!(row()["available"], false);
        assert!(fresh.bind_files_qa(&FileScope::new()));
        assert_eq!(row()["available"], false);
        assert!(fresh.bind_files_qa(&files));
        assert_eq!(row()["available"], true);
        assert_eq!(row()["capturedAt"], "after");
        assert!(!mixed.capture_files_qa(&board, board.count(), "late"));
    }

    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    #[test]
    fn signed_history_migrates_locked_legacy_then_reopens_one_mixed_revision() {
        let root = Temp::new();
        seed(&root);
        let legacy = fs::read(legacy_path(&root)).unwrap();
        let candidate = root.0.join("clipboard-history-candidate-v2").join(ID).join("index.json");
        let service = MacHistory::open_profile(&root.0,true).unwrap();
        assert!(!candidate.exists());
        let token = service.authorize(ID).unwrap();
        service.with_token(&token, |s| {
            let old=s.snapshot(None)?;
            assert_eq!(old.entries.len(),2);
            s.capture_image(&small_image(),"new png")?;
            s.capture("signed new text".into(),"new text".into())?;
            let now=s.snapshot(None)?;
            assert_eq!(now.entries.len(),4);
            assert_eq!(now.entries[2].id(),old.entries[0].id());
            assert_eq!(now.entries[3].id(),old.entries[1].id());
            Ok(())
        }).unwrap();
        let before=service.snapshot(&token,None).unwrap();
        service.shutdown();
        drop(service);
        assert_eq!(fs::read(legacy_path(&root)).unwrap(),legacy);
        let again=MacHistory::open_profile(&root.0,true).unwrap();
        let read=again.authorize(ID).unwrap();
        assert_eq!(again.snapshot(&read,None).unwrap(),before);
        fs::write(&candidate,b"corrupt").unwrap();
        assert!(again.with_token(&read,|s|s.capture_image(&small_image(),"duplicate")).is_err());
        again.shutdown();
        super::super::macos_store::purge_plugin_history(&root.0,ID).unwrap();
        assert!(!candidate.exists());
        assert!(!legacy_path(&root).exists());
    }

    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    #[test]
    fn signed_history_pins_candidate_root_across_plugins_and_regrant() {
        use std::os::unix::fs::PermissionsExt;

        let location = Temp::new();
        let candidate = location.0.join("clipboard-history-candidate-v2");
        let saved = location.0.join("original");
        let service = MacHistory::open_profile(&location.0, true).unwrap();
        assert!(!candidate.exists());
        let first = service.authorize(ID).unwrap();
        service
            .with_token(&first, |store| store.capture("original".into(), "t".into()))
            .unwrap();

        fs::rename(&candidate, &saved).unwrap();
        fs::create_dir(&candidate).unwrap();
        fs::set_permissions(&candidate, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(matches!(
            service.authorize("com.test.other"),
            Err(HistoryError::Storage)
        ));
        assert!(service.snapshot(&first, None).is_err());
        service.revoke(ID).unwrap();
        assert!(matches!(service.authorize(ID), Err(HistoryError::Storage)));
        assert_eq!(fs::read_dir(&candidate).unwrap().count(), 0);

        fs::remove_dir(&candidate).unwrap();
        fs::rename(&saved, &candidate).unwrap();
        let current = service.authorize(ID).unwrap();
        assert_eq!(service.snapshot(&current, None).unwrap().entries.len(), 1);
        assert!(service.authorize("com.test.other").is_ok());
    }

    #[test]
    fn simultaneous_opens_share_one_owner_and_retained_old_handles_cannot_block_regrant() {
        let root = Temp::new();
        let service = Arc::new(MacHistory::open(&root.0).unwrap());
        let token = service.authorize(ID).unwrap();
        let (a, b) = std::thread::scope(|scope| {
            let a = scope.spawn(|| MixedHistory::open(&service, &token).unwrap());
            let b = scope.spawn(|| MixedHistory::open(&service, &token).unwrap());
            (a.join().unwrap(), b.join().unwrap())
        });
        assert!(Arc::ptr_eq(&a, &b));
        a.with(|s| s.capture_text("one".into(), "first")).unwrap();
        assert_eq!(b.with(|s| s.snapshot("")).unwrap().entries.len(), 1);
        service.revoke(ID).unwrap();
        assert!(a.store.lock().unwrap().is_none());
        let token = service.authorize(ID).unwrap();
        let new = MixedHistory::open(&service, &token).unwrap();
        assert!(!Arc::ptr_eq(&a, &new));
        assert_eq!(new.with(|s| s.snapshot("")).unwrap().entries.len(), 1);
        assert_eq!(
            b.with(|s| s.remove("1")),
            Err(HistoryError::PermissionDenied)
        );
        service.shutdown();
        assert!(new.store.lock().unwrap().is_none());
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
        let mixed = MixedHistory::open(&service, &token).unwrap();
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
            let mixed = MixedHistory::open(&service, &grant).unwrap();
            assert_eq!(mixed.with(|s| s.snapshot("")).unwrap().entries.len(), 2);
            assert!(mixed
                .with(|s| {
                    s.file.fail_next = Some(point);
                    s.capture_image(&small_image(), "img")
                })
                .is_err());
            drop(mixed);
            let mixed = MixedHistory::open(&service, &grant).unwrap();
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
        let mixed = MixedHistory::open(&service, &token).unwrap();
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
                assert!(s.file.raw_document()?.unwrap().len() <= MAX_INDEX);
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
