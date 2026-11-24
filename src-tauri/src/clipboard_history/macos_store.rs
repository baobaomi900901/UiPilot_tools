//! Private, text-only storage. No native clipboard or plugin runtime is installed.
use std::{collections::BTreeSet, fs::File, io::{Read, Write}, os::fd::AsRawFd,
    path::{Component, Path, PathBuf}};
use rustix::{fd::OwnedFd, fs::{self, AtFlags, FlockOperation, Mode, OFlags}, io::Errno};
use super::{document, model::{HistoryDocument, HistoryEntryPayload, INDEX_SCHEMA, MAX_ENTRIES},
    preview::{text_fingerprint, text_preview}, CaptureOutcome, ClipboardHistorySnapshot};

pub(super) const MAX_TEXT: usize = 1024 * 1024;
pub(super) const MAX_INDEX: usize = 8 * 1024 * 1024;
#[cfg(test)]
const MIXED_QA_ROOT: &str = "clipboard-history-mixed-qa-v2";
#[cfg(test)]
const PNG_QA_ROOT: &str = "clipboard-history-png-qa-v1";
const SIGNED_ROOT: &str = "clipboard-history-candidate-v2";
const ROOT: &str = "clipboard-history";
const CURRENT: &str = "index.json";
const STAGE: &str = "index.pending";
const DIR_FLAGS: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StoreError { Storage, Corrupt, InvalidInput, InvalidQuery, CommitUncertain }
type Result<T> = std::result::Result<T, StoreError>;
fn storage<T, E>(result: std::result::Result<T, E>) -> Result<T> { result.map_err(|_| StoreError::Storage) }

pub(super) fn valid_id(id: &str) -> bool {
    crate::manifest::valid_plugin_id(id) && matches!(
        (Path::new(id).components().next(), Path::new(id).components().nth(1)),
        (Some(Component::Normal(_)), None))
}
fn no_acl(fd: &impl AsRawFd) -> bool {
    unsafe extern "C" {
        fn acl_get_fd_np(fd: libc::c_int, kind: libc::c_int) -> *mut libc::c_void;
        fn acl_free(acl: *mut libc::c_void) -> libc::c_int;
    }
    // Darwin NULL/ENOENT means no extended ACL. Reject all supplied ACLs.
    let acl = unsafe { acl_get_fd_np(fd.as_raw_fd(), 0x100) };
    if acl.is_null() { return std::io::Error::last_os_error().raw_os_error() == Some(libc::ENOENT); }
    unsafe { acl_free(acl); }
    false
}
fn local(fd: &impl AsRawFd) -> bool {
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    unsafe { libc::fstatfs(fd.as_raw_fd(), stat.as_mut_ptr()) == 0
        && stat.assume_init().f_flags & libc::MNT_LOCAL as u32 != 0 }
}
fn check_dir(fd: &OwnedFd, private: bool) -> Result<()> {
    let stat = storage(fs::fstat(fd))?;
    if stat.st_uid != unsafe { libc::geteuid() } || !local(fd) || !no_acl(fd)
        || (if private { stat.st_mode & 0o7777 != 0o700 } else { stat.st_mode & 0o022 != 0 }) {
        return Err(StoreError::Storage);
    }
    Ok(())
}
fn check_file(file: &File) -> Result<()> {
    let stat = storage(fs::fstat(file))?;
    if fs::FileType::from_raw_mode(stat.st_mode) != fs::FileType::RegularFile
        || stat.st_uid != unsafe { libc::geteuid() } || stat.st_mode & 0o7777 != 0o600
        || stat.st_nlink != 1 || !local(file) || !no_acl(file) { return Err(StoreError::Storage); }
    Ok(())
}
fn child(parent: &OwnedFd, name: &str) -> Result<OwnedFd> {
    match fs::mkdirat(parent, name, Mode::RWXU) {
        Ok(()) => { storage(fs::fsync(parent))?; },
        Err(Errno::EXIST) => {},
        Err(_) => return Err(StoreError::Storage),
    }
    let directory = storage(fs::openat(parent, name, DIR_FLAGS, Mode::empty()))?;
    check_dir(&directory, true)?;
    Ok(directory)
}
fn same_named(parent: &OwnedFd, name: &str, held: &OwnedFd) -> Result<()> {
    let named = storage(fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW))?;
    let held = storage(fs::fstat(held))?;
    if (named.st_dev, named.st_ino) != (held.st_dev, held.st_ino) { return Err(StoreError::Storage); }
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct RootIdentity { parent: (u64, u64), root: (u64, u64) }
#[cfg(feature = "macos-plugin-runtime-acceptance")]
pub(super) struct CandidateRoot {
    // Keep the inode alive even if all plugin stores close during a revoke/regrant.
    _directory: OwnedFd,
    identity: RootIdentity,
}
fn identity(fd: &OwnedFd) -> Result<(u64, u64)> {
    let stat = storage(fs::fstat(fd))?;
    Ok((stat.st_dev as u64, stat.st_ino as u64))
}

// Compare a validated atomic publication without re-reading its entire index on the UI thread.
#[derive(Clone, Copy, Eq, PartialEq)]
struct IndexStamp {
    device: u64,
    inode: u64,
    bytes: i64,
    changed: (i64, i64),
    modified: (i64, i64),
}
impl IndexStamp {
    fn from_stat(stat: &fs::Stat) -> Self {
        Self {
            device: stat.st_dev as u64,
            inode: stat.st_ino as u64,
            bytes: stat.st_size,
            changed: (stat.st_ctime, stat.st_ctime_nsec),
            modified: (stat.st_mtime, stat.st_mtime_nsec),
        }
    }
}
pub(super) struct MacTextStore {
    location: PathBuf, namespace: &'static str, id: String, parent: OwnedFd, root: OwnedFd, directory: OwnedFd,
    committed:Option<IndexStamp>,
    document: HistoryDocument, raw: Option<Vec<u8>>, poisoned: bool,
    #[cfg(feature = "macos-plugin-runtime-acceptance")] mixed: Option<Box<super::macos_mixed_store::MixedStore>>,
    #[cfg(test)] pub(super) fail_next: Option<FailurePoint>,
    #[cfg(test)] pub(super) before_publish: Option<Box<dyn FnOnce() + Send>>,
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
impl super::macos_png_copy::CopyRecords for std::sync::Mutex<MacTextStore> {
    fn body(
        &self,
        id: &str,
    ) -> std::result::Result<(String, super::macos_png_copy::CopyBody), super::macos_copy::CopyError> {
        use super::macos_copy::CopyError as E;
        self.lock()
            .map_err(|_| E::RecordUnavailable)?
            .mixed
            .as_ref()
            .ok_or(E::RecordUnavailable)?
            .copy_body(id)
    }
    fn lease(
        &self,
        id: &str,
        fingerprint: &str,
    ) -> std::result::Result<crate::panel_effects::EffectLease, super::macos_copy::CopyError> {
        use super::macos_copy::CopyError as E;
        self.lock()
            .map_err(|_| E::RecordUnavailable)?
            .mixed
            .as_mut()
            .ok_or(E::RecordUnavailable)?
            .copy_lease(id, fingerprint)
    }
}

impl MacTextStore {
    pub(super) fn prepare_root(location: &Path) -> Result<RootIdentity> {
        let parent = storage(crate::atomic_file::open_data_directory(location, false))?;
        check_dir(&parent, false)?;
        let root = child(&parent, ROOT)?;
        let named = storage(crate::atomic_file::open_data_directory(location, false))?;
        if identity(&named)? != identity(&parent)? { return Err(StoreError::Storage); }
        same_named(&parent, ROOT, &root)?;
        Ok(RootIdentity { parent: identity(&parent)?, root: identity(&root)? })
    }
    pub(super) fn open(location: &Path, id: &str) -> Result<Self> {
        Self::open_expected(location, id, None)
    }
    pub(super) fn open_bound(location: &Path, id: &str, expected: RootIdentity) -> Result<Self> {
        Self::open_expected(location, id, Some(expected))
    }
    fn open_expected(location: &Path, id: &str, expected: Option<RootIdentity>) -> Result<Self> {
        let mut store = Self::open_namespace(location, id, expected, ROOT)?;
        if let Some(raw) = &store.raw {
            let document = serde_json::from_slice(raw).map_err(|_| StoreError::Corrupt)?;
            validate_document(&document)?;
            store.document = document;
        }
        Ok(store)
    }
    #[cfg(test)]
    pub(super) fn open_png_qa(location: &Path, id: &str) -> Result<Self> {
        Self::open_namespace(location, id, None, PNG_QA_ROOT)
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(super) fn pin_candidate_root(&self) -> Result<CandidateRoot> {
        self.validate_location()?;
        let directory = child(&self.parent, SIGNED_ROOT)?;
        same_named(&self.parent, SIGNED_ROOT, &directory)?;
        let identity = RootIdentity {
            parent: identity(&self.parent)?,
            root: identity(&directory)?,
        };
        Ok(CandidateRoot { _directory: directory, identity })
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(super) fn enable_candidate(&mut self, root: &CandidateRoot) -> Result<()> {
        let file = Self::open_namespace(&self.location, &self.id, Some(root.identity), SIGNED_ROOT)?;
        self.mixed = Some(Box::new(super::macos_mixed_store::MixedStore::open_file(
            self, file,
        )?));
        Ok(())
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn folder_store(&mut self) -> Result<&mut super::macos_mixed_store::MixedStore> {
        self.mixed.as_deref_mut().ok_or(StoreError::InvalidInput)
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn mixed_files(&mut self) -> Result<&mut super::macos_mixed_store::MixedStore> {
        let store = self.mixed.as_mut().ok_or(StoreError::InvalidInput)?;
        store.check()?;
        Ok(store)
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(super) fn capture_image(
        &mut self,
        image: &super::macos_history_image::HistoryImage,
        at: &str,
    ) -> Result<CaptureOutcome> {
        let mixed = self.mixed.as_mut().ok_or(StoreError::InvalidInput)?;
        mixed.check()?;
        mixed.capture_image(image, at)
    }
    #[cfg(test)]
    pub(super) fn mixed_qa_file(&self) -> Result<Self> {
        if self.namespace != ROOT {return Err(StoreError::InvalidInput)}
        self.check_current()?;
        let file = Self::open_namespace(&self.location, &self.id, None, MIXED_QA_ROOT)?;
        if identity(&file.parent)? != identity(&self.parent)? {return Err(StoreError::Storage)}
        Ok(file)
    }
    #[cfg(any(test, feature = "macos-plugin-runtime-acceptance"))]
    pub(super) fn locked_legacy_document(&self) -> Result<HistoryDocument> {
        self.check_current()?;
        if self.namespace != ROOT {return Err(StoreError::InvalidInput)}
        validate_document(&self.document)?;
        Ok(self.document.clone())
    }
    fn open_namespace(location: &Path, id: &str, expected: Option<RootIdentity>, namespace: &'static str) -> Result<Self> {
        if !valid_id(id) { return Err(StoreError::InvalidInput); }
        let parent = storage(crate::atomic_file::open_data_directory(location, false))?;
        check_dir(&parent, false)?;
        let root = if let Some(expected) = expected {
            let root = storage(fs::openat(&parent, namespace, DIR_FLAGS, Mode::empty()))?;
            check_dir(&root, true)?;
            if identity(&parent)? != expected.parent || identity(&root)? != expected.root {
                return Err(StoreError::Storage);
            }
            root
        } else { child(&parent, namespace)? };
        let directory = child(&root, id)?;
        storage(fs::flock(&directory, FlockOperation::NonBlockingLockExclusive))?;
        let mut store = Self { location: location.to_owned(), namespace, id: id.to_owned(), parent, root, directory,
            committed:None, document: HistoryDocument::default(), raw: None, poisoned: false,
            #[cfg(feature = "macos-plugin-runtime-acceptance")] mixed: None, #[cfg(test)] fail_next: None, #[cfg(test)] before_publish: None };
        store.validate_location()?;
        store.discard_orphan_stage()?;
        if let Some((raw,stamp))=store.read_current_with_stamp()? {
            store.raw=Some(raw);
            store.committed=Some(stamp);
        }
        Ok(store)
    }
    fn validate_location(&self) -> Result<()> {
        if self.poisoned { return Err(StoreError::CommitUncertain); }
        let named = storage(crate::atomic_file::open_data_directory(&self.location, false))?;
        check_dir(&named, false)?;
        let a = storage(fs::fstat(&named))?;
        let b = storage(fs::fstat(&self.parent))?;
        if (a.st_dev, a.st_ino) != (b.st_dev, b.st_ino) { return Err(StoreError::Storage); }
        check_dir(&self.parent, false)?;
        check_dir(&self.root, true)?;
        check_dir(&self.directory, true)?;
        same_named(&self.parent, self.namespace, &self.root)?;
        same_named(&self.root, &self.id, &self.directory)
    }
    fn discard_orphan_stage(&self) -> Result<()> {
        self.validate_location()?;
        let fd = match fs::openat(&self.directory, STAGE,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()) {
            Ok(fd) => fd, Err(Errno::NOENT) => return Ok(()), Err(_) => return Err(StoreError::Storage),
        };
        let file = File::from(fd);
        check_file(&file)?;
        let held = storage(fs::fstat(&file))?;
        let named = storage(fs::statat(&self.directory, STAGE, AtFlags::SYMLINK_NOFOLLOW))?;
        if (held.st_dev, held.st_ino) != (named.st_dev, named.st_ino) { return Err(StoreError::Storage); }
        self.validate_location()?;
        // The fixed staging namespace is never read or restored. Only a verified
        // private regular single-link orphan can be discarded under flock.
        storage(fs::unlinkat(&self.directory, STAGE, AtFlags::empty()))?;
        storage(fs::fsync(&self.directory))?;
        self.validate_location()
    }
    fn read_current(&self)->Result<Option<Vec<u8>>> {
        Ok(self.read_current_with_stamp()?.map(|(raw,_)| raw))
    }
    fn read_current_with_stamp(&self) -> Result<Option<(Vec<u8>,IndexStamp)>> {
        self.validate_location()?;
        let fd = match fs::openat(&self.directory, CURRENT,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::empty()) {
            Ok(fd) => fd, Err(Errno::NOENT) => return Ok(None), Err(_) => return Err(StoreError::Storage),
        };
        let file = File::from(fd);
        check_file(&file)?;
        let before=IndexStamp::from_stat(&storage(fs::fstat(&file))?);
        if storage(file.metadata())?.len() > MAX_INDEX as u64 { return Err(StoreError::Corrupt); }
        let mut bytes = Vec::new();
        storage((&file).take((MAX_INDEX + 1) as u64).read_to_end(&mut bytes))?;
        if bytes.len() > MAX_INDEX { return Err(StoreError::Corrupt); }
        check_file(&file)?;
        let held = storage(fs::fstat(&file))?;
        let named = storage(fs::statat(&self.directory, CURRENT, AtFlags::SYMLINK_NOFOLLOW))?;
        if (held.st_dev, held.st_ino) != (named.st_dev, named.st_ino) { return Err(StoreError::Storage); }
        self.validate_location()?;
        let stamp=IndexStamp::from_stat(&held);
        if before!=stamp || IndexStamp::from_stat(&named)!=stamp{return Err(StoreError::Storage);}
        Ok(Some((bytes,stamp)))
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn check_committed_stamp(&self) -> Result<()> {
        self.validate_location()?;
        let named = storage(fs::statat(
            &self.directory,
            CURRENT,
            AtFlags::SYMLINK_NOFOLLOW,
        ))?;
        if self.committed != Some(IndexStamp::from_stat(&named)) {
            return Err(StoreError::Storage);
        }
        Ok(())
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(super) fn check_paste_index(&self) -> Result<()> {
        self.mixed
            .as_ref()
            .ok_or(StoreError::InvalidInput)?
            .check_paste_index()
    }
    fn check_current(&self) -> Result<()> {
        if self.read_current()? != self.raw { return Err(StoreError::Storage); }
        Ok(())
    }
    pub(super) fn snapshot(&self, query: Option<&str>) -> Result<ClipboardHistorySnapshot> {
        #[cfg(feature = "macos-plugin-runtime-acceptance")] if let Some(mixed)=self.mixed.as_ref(){mixed.check()?; return mixed.snapshot(query.unwrap_or(""));}
        if query.is_some_and(|query| query.chars().count() > 512) { return Err(StoreError::InvalidQuery); }
        self.check_current()?;
        let query = query.unwrap_or("").trim().to_lowercase();
        Ok(ClipboardHistorySnapshot { revision: self.document.revision.clone(), entries: self.document.entries.iter()
            .filter(|entry| match &entry.payload { HistoryEntryPayload::Text { text, .. } => text.to_lowercase().contains(&query), _ => false })
            .filter_map(document::text_summary).collect() })
    }
    pub(super) fn text_record(&self, id: &str) -> Result<Option<String>> {
        #[cfg(feature = "macos-plugin-runtime-acceptance")] if let Some(mixed)=self.mixed.as_ref(){mixed.check()?; return mixed.text_record(id);}
        self.check_current()?;
        Ok(self.document.entries.iter().find(|entry| entry.id == id).and_then(|entry|
            match &entry.payload { HistoryEntryPayload::Text { text, .. } => Some(text.clone()), _ => None }))
    }
    pub(super) fn capture(&mut self, text: String, captured_at: String) -> Result<CaptureOutcome> {
        #[cfg(feature = "macos-plugin-runtime-acceptance")] if let Some(mixed)=self.mixed.as_mut(){mixed.check()?; return mixed.capture_text(text,&captured_at);}
        if text.len() > MAX_TEXT || captured_at.len() > 64 { return Err(StoreError::InvalidInput); }
        self.check_current()?;
        let mut candidate = self.document.clone();
        let mutation = document::capture_text(&mut candidate, text, captured_at).map_err(|_| StoreError::Corrupt)?;
        if matches!(mutation.outcome, CaptureOutcome::Unchanged { .. }) { return Ok(mutation.outcome); }
        self.persist(candidate)?;
        Ok(mutation.outcome)
    }
    pub(super) fn promote(&mut self, id: &str) -> Result<bool> {
        #[cfg(feature = "macos-plugin-runtime-acceptance")] if let Some(mixed)=self.mixed.as_mut(){mixed.check()?; return mixed.promote(id);}
        self.check_current()?;
        let mut candidate = self.document.clone();
        if !document::promote(&mut candidate,id).map_err(|_|StoreError::Corrupt)? {return Ok(false);}
        self.persist(candidate)?;
        Ok(true)
    }
    pub(super) fn remove(&mut self, id: &str) -> Result<bool> {
        #[cfg(feature = "macos-plugin-runtime-acceptance")] if let Some(mixed)=self.mixed.as_mut(){mixed.check()?; return mixed.remove(id);}
        self.check_current()?;
        let mut candidate = self.document.clone();
        if !document::remove(&mut candidate, id).map_err(|_| StoreError::Corrupt)? { return Ok(false); }
        self.persist(candidate)?;
        Ok(true)
    }
    pub(super) fn clear(&mut self) -> Result<()> {
        #[cfg(feature = "macos-plugin-runtime-acceptance")] if let Some(mixed)=self.mixed.as_mut(){mixed.check()?; return mixed.clear();}
        self.check_current()?;
        let mut candidate = self.document.clone();
        document::clear(&mut candidate).map_err(|_| StoreError::Corrupt)?;
        self.persist(candidate)
    }
    fn persist(&mut self, mut candidate: HistoryDocument) -> Result<()> {
        let raw = loop {
            let raw = serde_json::to_vec(&candidate).map_err(|_| StoreError::Corrupt)?;
            if raw.len() <= MAX_INDEX { break raw; }
            if candidate.entries.len() <= 1 { return Err(StoreError::InvalidInput); }
            candidate.entries.pop();
        };
        validate_document(&candidate)?;
        self.publish_raw(raw)?;
        self.document = candidate;
        Ok(())
    }
    #[cfg(any(test, feature = "macos-plugin-runtime-acceptance"))]
    pub(super) fn raw_document(&self) -> Result<Option<&[u8]>> {
        self.check_current()?;
        Ok(self.raw.as_deref())
    }
    pub(super) fn publish_raw(&mut self, raw: Vec<u8>) -> Result<()> {
        if raw.len() > MAX_INDEX { return Err(StoreError::InvalidInput); }
        self.check_current()?;
        let fd = storage(fs::openat(&self.directory, STAGE, OFlags::WRONLY | OFlags::CREATE
            | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::RUSR | Mode::WUSR))?;
        let mut stage = File::from(fd);
        let identity = storage(fs::fstat(&stage))?;
        let before = (|| {
            check_file(&stage)?;
            storage(stage.write_all(&raw))?;
            storage(stage.sync_all())?;
            #[cfg(test)] if let Some(hook) = self.before_publish.take() { hook(); }
            #[cfg(test)] if self.fail_next == Some(FailurePoint::BeforeRename) {
                self.fail_next = None; return Err(StoreError::Storage);
            }
            self.check_current()?;
            check_file(&stage)?;
            let named = storage(fs::statat(&self.directory, STAGE, AtFlags::SYMLINK_NOFOLLOW))?;
            if (identity.st_dev, identity.st_ino) != (named.st_dev, named.st_ino) { return Err(StoreError::Storage); }
            storage(fs::renameat(&self.directory, STAGE, &self.directory, CURRENT))
        })();
        if let Err(error) = before {
            if fs::statat(&self.directory, STAGE, AtFlags::SYMLINK_NOFOLLOW).is_ok_and(|named|
                (identity.st_dev, identity.st_ino) == (named.st_dev, named.st_ino)) {
                let _ = fs::unlinkat(&self.directory, STAGE, AtFlags::empty());
            }
            return Err(error);
        }
        let after = (|| {
            #[cfg(test)] if self.fail_next == Some(FailurePoint::AfterRename) {
                self.fail_next = None; return Err(StoreError::Storage);
            }
            storage(fs::fsync(&self.directory))?;
            self.validate_location()?;
            let (actual,stamp)=self.read_current_with_stamp()?.ok_or(StoreError::Storage)?;
            if actual!=raw {return Err(StoreError::Storage);}
            Ok(stamp)
        })();
        let Ok(stamp)=after else {self.poisoned=true;return Err(StoreError::CommitUncertain);};
        self.committed=Some(stamp);
        self.raw = Some(raw);
        Ok(())
    }
}

impl Drop for MacTextStore {
    fn drop(&mut self) {
        // A forked child's inherited description may outlive this object. Revoke
        // the advisory lock explicitly before closing our authoritative handle.
        let _ = fs::flock(&self.directory, FlockOperation::Unlock);
    }
}

fn decimal(value: &str) -> Result<u64> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0')) { return Err(StoreError::Corrupt); }
    value.parse().map_err(|_| StoreError::Corrupt)
}
fn validate_document(document: &HistoryDocument) -> Result<()> {
    if document.schema != INDEX_SCHEMA {return Err(StoreError::Corrupt)}
    validate_rows(document, validate_text_row)
}
pub(super) fn validate_text_row(entry: &super::model::HistoryEntry) -> Result<()> {
    let HistoryEntryPayload::Text { text, text_preview: preview } = &entry.payload else { return Err(StoreError::Corrupt); };
    if text.len() > MAX_TEXT || entry.fingerprint != text_fingerprint(text) || *preview != text_preview(text) {
        return Err(StoreError::Corrupt);
    }
    Ok(())
}
pub(super) fn validate_rows(document: &HistoryDocument, mut payload: impl FnMut(&super::model::HistoryEntry) -> Result<()>) -> Result<()> {
    if document.entries.len() > MAX_ENTRIES { return Err(StoreError::Corrupt); }
    decimal(&document.revision)?;
    let next_id = decimal(&document.next_id)?;
    let next_rank = decimal(&document.next_recency_rank)?;
    if next_id == 0 || next_rank == 0 { return Err(StoreError::Corrupt); }
    let mut ids = BTreeSet::new(); let mut ranks = BTreeSet::new(); let mut fingerprints = BTreeSet::new();
    let mut previous_rank = u64::MAX;
    for entry in &document.entries {
        let id = decimal(&entry.id)?; let rank = decimal(&entry.recency_rank)?;
        if id == 0 || rank == 0 || id >= next_id || rank >= next_rank || rank > previous_rank
            || !ids.insert(id) || !ranks.insert(rank) || !fingerprints.insert(&entry.fingerprint) || entry.captured_at.len() > 64 {
            return Err(StoreError::Corrupt);
        }
        previous_rank = rank;
        payload(entry)?;
    }
    Ok(())
}

#[cfg(test)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum FailurePoint { BeforeRename, AfterRename }
#[cfg(test)]
#[path = "macos_store_tests.rs"]
pub(super) mod tests;

/// Full uninstall deletes only the two known owner files after proving private
/// directory and file identity under the same flock used by the live writer.
pub(crate) fn purge_text_history(location: &Path, id: &str) -> std::result::Result<(), ()> {
    purge_history_namespace(location, id, ROOT).map_err(|_| ())
}
#[cfg(test)]
pub(super) fn purge_png_qa_history(location: &Path, id: &str) -> Result<()> {
    purge_history_namespace(location, id, PNG_QA_ROOT)
}
/// Follow the management cleanup receipt. The QA namespaces exist only in test builds.
pub(crate) fn purge_plugin_history(location: &Path, id: &str) -> std::result::Result<(), ()> {
    purge_history_namespace(location, id, SIGNED_ROOT).map_err(|_| ())?;
    purge_text_history(location, id)?;
    #[cfg(test)]
    {
        purge_history_namespace(location, id, PNG_QA_ROOT).map_err(|_| ())?;
        purge_history_namespace(location, id, MIXED_QA_ROOT).map_err(|_| ())?;
    }
    Ok(())
}

fn purge_history_namespace(location: &Path, id: &str, namespace: &'static str) -> Result<()> {
    if !valid_id(id) { return Err(StoreError::Storage); }
    let parent = storage(crate::atomic_file::open_data_directory(location, false))?;
    check_dir(&parent, false)?;
    let root = match fs::openat(&parent, namespace, DIR_FLAGS, Mode::empty()) {
        Ok(root) => root, Err(Errno::NOENT) => return Ok(()), Err(_) => return Err(StoreError::Storage),
    };
    check_dir(&root, true)?;
    let directory = match fs::openat(&root, id, DIR_FLAGS, Mode::empty()) {
        Ok(directory) => directory, Err(Errno::NOENT) => return storage(fs::fsync(&root)), Err(_) => return Err(StoreError::Storage),
    };
    check_dir(&directory, true)?;
    storage(fs::flock(&directory, FlockOperation::NonBlockingLockExclusive))?;
    let verify = || -> Result<()> {
        let named = storage(crate::atomic_file::open_data_directory(location, false))?;
        if identity(&named)? != identity(&parent)? { return Err(StoreError::Storage); }
        same_named(&parent, namespace, &root)?;
        same_named(&root, id, &directory)
    };
    for name in [STAGE, CURRENT] {
        verify()?;
        let file = match fs::openat(&directory, name, OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty()) {
            Ok(file) => File::from(file), Err(Errno::NOENT) => continue, Err(_) => return Err(StoreError::Storage),
        };
        check_file(&file)?;
        let held: OwnedFd = file.into();
        same_named(&directory, name, &held)?;
        storage(fs::unlinkat(&directory, name, AtFlags::empty()))?;
    }
    verify()?;
    storage(fs::fsync(&directory))?;
    storage(fs::unlinkat(&root, id, AtFlags::REMOVEDIR))?;
    storage(fs::fsync(&root))
}
