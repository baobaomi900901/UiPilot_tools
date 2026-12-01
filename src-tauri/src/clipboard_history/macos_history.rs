//! Unassembled authorization coordinator. Bind a batch BEFORE native reading;
//! ingest never upgrades an old event to newly granted authority.
use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::{atomic::{AtomicBool, Ordering}, Arc, Condvar, Mutex, MutexGuard, Weak}};
use super::{macos_observer::{AuthorizationRevision, CapturedEvent, ClipboardEvent, ReadBinding, ReadOutcome}, macos_store::{valid_id, MacTextStore, RootIdentity, StoreError}, ClipboardHistorySnapshot};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum HistoryError { PermissionDenied, Stopped, Storage, InvalidQuery }
impl From<StoreError> for HistoryError { fn from(error: StoreError) -> Self { match error { StoreError::InvalidQuery => Self::InvalidQuery, _ => Self::Storage } } }
type Result<T> = std::result::Result<T, HistoryError>;
fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> { value.lock().unwrap_or_else(|error| error.into_inner()) }
struct CopyEpoch { active: AtomicBool, gate: Mutex<()> }
#[derive(Clone)]
pub(super) struct CopyToken { read: AccessToken, epoch: Arc<CopyEpoch> }

#[cfg(test)]
impl CopyToken {
    pub(super) fn active_for_test(&self) -> bool {
        self.epoch.active.load(Ordering::Acquire) && self.read.epoch.active.load(Ordering::Acquire)
    }
}

#[cfg(feature="macos-plugin-runtime-acceptance")]
#[derive(Clone)]
struct FileGrant {scope:Arc<super::macos_file_list::FileScope>, lease:crate::panel_effects::EffectLease}
struct Epoch {
    #[cfg(feature="macos-plugin-runtime-acceptance")] files:Mutex<Option<FileGrant>>,
    #[cfg(feature="macos-plugin-runtime-acceptance")] folder_intent:Mutex<Arc<()>>,
    #[cfg(test)] mixed: Mutex<Weak<super::macos_mixed_store::MixedHistory>>,
    active: AtomicBool, gate: Mutex<()>, read: Arc<ReadGate>, panel: Mutex<Option<Weak<dyn Fn() + Send + Sync>>> }
impl Epoch {
    fn drain(&self) {
        self.read.drain();
        let _gate = lock(&self.gate);
        #[cfg(feature="macos-plugin-runtime-acceptance")] if let Some(old)=lock(&self.files).take(){old.lease.revoke();}
        #[cfg(test)]
        if let Some(owner) = std::mem::take(&mut *lock(&self.mixed)).upgrade() {
            owner.retire()
        }
    }
}

struct ReadState { active: bool, in_flight: usize }
struct ReadGate { state: Mutex<ReadState>, drained: Condvar }
impl ReadGate {
    fn new() -> Self { Self { state: Mutex::new(ReadState { active: true, in_flight: 0 }), drained: Condvar::new() } }
    fn admit(self: &Arc<Self>) -> Option<ReadPermit> {
        let mut state = lock(&self.state);
        if !state.active { return None; }
        state.in_flight += 1;
        Some(ReadPermit(Arc::clone(self)))
    }
    fn close(&self) { lock(&self.state).active = false; }
    fn drain(&self) {
        let mut state = lock(&self.state);
        while state.in_flight != 0 { state = self.drained.wait(state).unwrap_or_else(|e| e.into_inner()); }
    }
}
struct ReadPermit(Arc<ReadGate>);
impl Drop for ReadPermit {
    fn drop(&mut self) {
        lock(&self.0.state).in_flight -= 1;
        self.0.drained.notify_all();
    }
}
/// Owns only read gates; never a history store, directory or observer.
pub(super) struct CaptureReadPermit(Vec<ReadPermit>);

/// Tokens contain no store or native descriptor and cannot keep flock alive.
#[derive(Clone)]
pub(super) struct AccessToken { owner: Weak<Inner>, id: String, epoch: Arc<Epoch> }
impl AccessToken {
    // All callers hold this epoch's read gate. The weak cache never keeps the service alive.
    #[cfg(test)]
    pub(super) fn mixed_owner(
        &self,
        open: impl FnOnce() -> std::result::Result<Arc<super::macos_mixed_store::MixedHistory>, StoreError>,
    ) -> std::result::Result<Arc<super::macos_mixed_store::MixedHistory>, StoreError> {
        let mut cache = lock(&self.epoch.mixed);
        if let Some(owner) = cache.upgrade() {
            return Ok(owner);
        }
        let owner = open()?;
        *cache = Arc::downgrade(&owner);
        Ok(owner)
    }

    #[cfg(test)]
    pub(super) fn same_epoch(&self, other:&Self) -> bool {
        Weak::ptr_eq(&self.owner,&other.owner) && self.id == other.id && Arc::ptr_eq(&self.epoch,&other.epoch)
    }
    pub(super) fn watch_panel(&self, handler: &Arc<dyn Fn() + Send + Sync>) {
        *lock(&self.epoch.panel) = Some(Arc::downgrade(handler));
    }
    pub(super) fn changed(&self) {
        let handler = lock(&self.epoch.panel).as_ref().and_then(Weak::upgrade);
        if self.current() { if let Some(handler) = handler { handler(); } }
    }
    pub(super) fn current(&self) -> bool { self.epoch.active.load(Ordering::Acquire) && self.owner.strong_count() > 0 }
}
/// Single-use by ownership. Obtain before reading, never in the post-read callback.
pub(super) struct CaptureBatch { owner: Weak<Inner>, targets: Vec<AccessToken>, #[cfg(feature="macos-plugin-runtime-acceptance")] files:BTreeMap<String,FileGrant> }
#[derive(Default, Debug, Eq, PartialEq)]
pub(super) struct IngestReport { pub(super) accepted: usize, pub(super) denied: usize, pub(super) failed: usize }
struct State {
    stopped: bool,
    revision: AuthorizationRevision,
    active: BTreeMap<String, Arc<Epoch>>,
    copies: BTreeMap<String, Arc<CopyEpoch>>,
    stores: BTreeMap<String, Arc<Mutex<MacTextStore>>>,
}
struct Inner {
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    destination: std::sync::OnceLock<super::macos_png_copy::Destination>,
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    candidate_root: std::sync::OnceLock<super::macos_store::CandidateRoot>,
    candidate:bool, location: PathBuf, root_identity: RootIdentity, lifecycle: Mutex<()>, state: Mutex<State> }
pub(crate) struct MacHistory { inner: Arc<Inner> }

impl MacHistory {
    pub(super) fn open(location: &Path) -> Result<Self> {
        Self::open_profile(location,false)
    }
    pub(super) fn open_profile(location: &Path, candidate: bool) -> Result<Self> {
        let root_identity = MacTextStore::prepare_root(location)?;
        Ok(Self {
            inner: Arc::new(Inner {
                #[cfg(feature = "macos-plugin-runtime-acceptance")]
                destination: Default::default(),
                #[cfg(feature = "macos-plugin-runtime-acceptance")]
                candidate_root: Default::default(),
                candidate,
                location: location.to_owned(),
                root_identity,
                lifecycle: Mutex::new(()),
                state: Mutex::new(State {
                    stopped: false,
                    revision: AuthorizationRevision::new(),
                    active: BTreeMap::new(),
                    copies: BTreeMap::new(),
                    stores: BTreeMap::new(),
                }),
            }),
        })
    }
    #[cfg(all(feature = "macos-plugin-runtime-acceptance",any(test,feature="macos-plugin-local-qa")))]
    pub(super) fn inject_copy_destination(&self, destination: super::macos_png_copy::Destination) {
        assert!(self.inner.candidate && self.inner.destination.set(destination).is_ok());
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(super) fn candidate_copy(&self) -> bool {
        self.inner.candidate
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn destination(&self)->Option<&super::macos_png_copy::Destination>{
        if !self.inner.candidate{return None;}
        #[cfg(test)] {self.inner.destination.get()}
        #[cfg(all(feature="macos-plugin-local-qa",not(test)))]
        if crate::local_launcher_smoke::history::selected() {
            return self.inner.destination.get();
        }
        #[cfg(not(test))] {Some(self.inner.destination.get_or_init(super::macos_png_copy::Destination::signed_host))}
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(super) fn copy_mixed(
        &self,
        token: &CopyToken,
        id: &str,
        doc: &crate::panel_effects::EffectLease,
    ) -> std::result::Result<(), super::macos_copy::CopyError> {
        use super::macos_copy::CopyError;
        if !self.inner.candidate || !doc.valid() {
            return Err(CopyError::PermissionDenied);
        }
        let destination=self.destination().ok_or(CopyError::Unavailable)?;
        destination.publish_record(self, token, None, id, doc, || {})
    }
    pub(super) fn existing_panel_access(&self, root: &Path, id: &str) -> Option<AccessToken> {
        if root != self.inner.location { return None; }
        let state = lock(&self.inner.state);
        let epoch = state.active.get(id)?;
        if state.stopped || !epoch.active.load(Ordering::Acquire) { return None; }
        Some(AccessToken { owner: Arc::downgrade(&self.inner), id: id.to_owned(), epoch: epoch.clone() })
    }
    pub(super) fn authorize(&self, id: &str) -> Result<AccessToken> {
        if !valid_id(id) { return Err(HistoryError::PermissionDenied); }
        let _lifecycle = lock(&self.inner.lifecycle);
        {
            let state = lock(&self.inner.state);
            if state.stopped { return Err(HistoryError::Stopped); }
            if let Some(epoch) = state.active.get(id) {
                return Ok(AccessToken { owner: Arc::downgrade(&self.inner), id: id.into(), epoch: Arc::clone(epoch) });
            }
        }
        let needs_store = !lock(&self.inner.state).stores.contains_key(id);
        if needs_store {
            let store = MacTextStore::open_bound(&self.inner.location, id, self.inner.root_identity)?;
            #[cfg(feature = "macos-plugin-runtime-acceptance")]
            let store = if self.inner.candidate {
                // Authorization is serialized by lifecycle. Pin before opening the first candidate row.
                let mut store = store;
                let root = &self.inner.candidate_root;
                if root.get().is_none() {
                    root.set(store.pin_candidate_root()?).map_err(|_| HistoryError::Storage)?;
                }
                store.enable_candidate(root.get().ok_or(HistoryError::Storage)?)?;
                store
            } else {
                store
            };
            lock(&self.inner.state).stores.insert(id.into(), Arc::new(Mutex::new(store)));
        }
        let epoch = Arc::new(Epoch { #[cfg(feature="macos-plugin-runtime-acceptance")] files:Default::default(), #[cfg(feature="macos-plugin-runtime-acceptance")] folder_intent:Default::default(), #[cfg(test)] mixed: Default::default(), active: AtomicBool::new(true), gate: Mutex::new(()), read: Arc::new(ReadGate::new()), panel: Default::default() });
        {
            let mut state = lock(&self.inner.state);
            state.active.insert(id.into(), Arc::clone(&epoch));
            state.revision = AuthorizationRevision::new();
        }
        Ok(AccessToken { owner: Arc::downgrade(&self.inner), id: id.into(), epoch })
    }
    pub(super) fn existing_panel_copy(&self, read: &AccessToken) -> Option<CopyToken> {
        let state = lock(&self.inner.state);
        if !Weak::ptr_eq(&read.owner, &Arc::downgrade(&self.inner)) || !read.current() || state.stopped
            || !state.active.get(&read.id).is_some_and(|epoch| Arc::ptr_eq(epoch, &read.epoch)) { return None; }
        let epoch = state.copies.get(&read.id)?;
        epoch.active.load(Ordering::Acquire).then(|| CopyToken {read:read.clone(),epoch:epoch.clone()})
    }
    /// Host-private explicit copy approval. Read access alone never creates it.
    pub(super) fn authorize_copy(&self, read: &AccessToken) -> std::result::Result<CopyToken, super::macos_copy::CopyError> {
        use super::macos_copy::CopyError;
        let _lifecycle = lock(&self.inner.lifecycle);
        let mut state = lock(&self.inner.state);
        if !Weak::ptr_eq(&read.owner, &Arc::downgrade(&self.inner)) || state.stopped
            || !read.epoch.active.load(Ordering::Acquire)
            || !state.active.get(&read.id).is_some_and(|epoch| Arc::ptr_eq(epoch, &read.epoch)) {
            return Err(CopyError::PermissionDenied);
        }
        let epoch = state.copies.entry(read.id.clone()).or_insert_with(||
            Arc::new(CopyEpoch { active: AtomicBool::new(true), gate: Mutex::new(()) }));
        Ok(CopyToken { read: read.clone(), epoch: Arc::clone(epoch) })
    }
    pub(super) fn revoke_copy(&self, token: &CopyToken) -> std::result::Result<(), super::macos_copy::CopyError> {
        use super::macos_copy::CopyError;
        let _lifecycle = lock(&self.inner.lifecycle);
        let retired = {
            let mut state = lock(&self.inner.state);
            if !Weak::ptr_eq(&token.read.owner, &Arc::downgrade(&self.inner))
                || !state.copies.get(&token.read.id).is_some_and(|epoch| Arc::ptr_eq(epoch, &token.epoch)) {
                return Err(CopyError::PermissionDenied);
            }
            let epoch = state.copies.remove(&token.read.id).unwrap();
            epoch.active.store(false, Ordering::Release);
            epoch
        };
        drop(lock(&retired.gate));
        Ok(())
    }
    /// Record lookup and final synchronous effect share the same authority. The
    /// store mutex is released BEFORE effect runs; revoke drains both gates.
    pub(super) fn with_copy_record<T>(&self, token: &CopyToken, id: &str,
        effect: impl FnOnce(&str) -> std::result::Result<T, super::macos_copy::CopyError>,
    ) -> std::result::Result<T, super::macos_copy::CopyError> {
        self.with_copy_access(token, |store| {
            use super::macos_copy::CopyError;
            let text = store.lock().map_err(|_| CopyError::RecordUnavailable)?
                .text_record(id).map_err(|_| CopyError::RecordUnavailable)?.ok_or(CopyError::RecordNotFound)?;
            effect(&text)
        })
    }
    pub(super) fn with_copy_access<T>(&self, token: &CopyToken,
        effect: impl FnOnce(Arc<Mutex<MacTextStore>>) -> std::result::Result<T, super::macos_copy::CopyError>,
    ) -> std::result::Result<T, super::macos_copy::CopyError> {
        use super::macos_copy::CopyError;
        if !Weak::ptr_eq(&token.read.owner, &Arc::downgrade(&self.inner))
            || !token.read.epoch.active.load(Ordering::Acquire) || !token.epoch.active.load(Ordering::Acquire) {
            return Err(CopyError::PermissionDenied);
        }
        let _read = lock(&token.read.epoch.gate);
        let _copy = lock(&token.epoch.gate);
        if !token.read.epoch.active.load(Ordering::Acquire) || !token.epoch.active.load(Ordering::Acquire) {
            return Err(CopyError::PermissionDenied);
        }
        let store = {
            let state = lock(&self.inner.state);
            if state.stopped || !state.active.get(&token.read.id).is_some_and(|epoch| Arc::ptr_eq(epoch, &token.read.epoch))
                || !state.copies.get(&token.read.id).is_some_and(|epoch| Arc::ptr_eq(epoch, &token.epoch)) {
                return Err(CopyError::PermissionDenied);
            }
            state.stores.get(&token.read.id).cloned().ok_or(CopyError::RecordUnavailable)?
        };
        effect(store)
    }
    pub(super) fn with_read_access<T>(
        &self,
        token: &AccessToken,
        effect: impl FnOnce(
            Arc<Mutex<MacTextStore>>,
        ) -> std::result::Result<T, super::macos_copy::CopyError>,
    ) -> std::result::Result<T, super::macos_copy::CopyError> {
        use super::macos_copy::CopyError;
        if !Weak::ptr_eq(&token.owner, &Arc::downgrade(&self.inner)) || !token.current() {
            return Err(CopyError::PermissionDenied);
        }
        let _read = lock(&token.epoch.gate);
        let store = {
            let state = lock(&self.inner.state);
            if state.stopped
                || !token.current()
                || !state
                    .active
                    .get(&token.id)
                    .is_some_and(|e| Arc::ptr_eq(e, &token.epoch))
            {
                return Err(CopyError::PermissionDenied);
            }
            state
                .stores
                .get(&token.id)
                .cloned()
                .ok_or(CopyError::RecordUnavailable)?
        };
        effect(store)
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn selected_folder(&self, token: &AccessToken) -> Result<Option<Arc<super::FileScope>>> {
        self.with_token(token, |_| {
            Ok(lock(&token.epoch.files)
                .as_ref()
                .map(|grant| grant.scope.clone()))
        })
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn folder_ticket(&self, token: &AccessToken) -> Result<Arc<()>> {
        if !self.inner.candidate {
            return Err(HistoryError::PermissionDenied);
        }
        let ticket = Arc::new(());
        self.with_token(token, |_| {
            *lock(&token.epoch.folder_intent) = ticket.clone();
            Ok(())
        })?;
        Ok(ticket)
    }
    #[cfg(all(test, feature = "macos-plugin-runtime-acceptance"))]
    pub(super) fn bind_selected_folder(
        &self,
        token: &AccessToken,
        ticket: &Arc<()>,
        scope: Option<Arc<super::macos_file_list::FileScope>>,
    ) -> Result<()> {
        self.bind_folder_if(token, ticket, scope, |publish| {
            publish();
            true
        })
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(super) fn bind_folder_if(
        &self,
        token: &AccessToken,
        ticket: &Arc<()>,
        scope: Option<Arc<super::FileScope>>,
        admit: impl FnOnce(&mut dyn FnMut()) -> bool,
    ) -> Result<()> {
        if !self.inner.candidate {
            return Err(HistoryError::PermissionDenied);
        }
        let result = self.with_token(token, |store| {
            if !Arc::ptr_eq(&lock(&token.epoch.folder_intent), ticket) {
                return Err(StoreError::InvalidInput);
            }
            if scope.as_ref().is_some_and(|scope| !scope.available_root()) {
                return Err(StoreError::InvalidInput);
            }
            let store = store.folder_store()?;
            let write = store.advance_folder_revision();
            if scope.is_some() {
                write?;
            }
            if scope.as_ref().is_some_and(|scope| !scope.available_root()) {
                return Err(StoreError::InvalidInput);
            }
            let mut next = scope.map(|scope| FileGrant {
                scope,
                lease: crate::panel_effects::EffectLease::new(),
            });
            let mut state = lock(&self.inner.state);
            if state.stopped || !token.current() {
                return Err(StoreError::InvalidInput);
            }
            // Page retirement shares only the final in-memory exchange. The durable revision
            // write above and draining any native read below happen outside the page lock.
            let mut retired = None;
            let accepted = admit(&mut || {
                let scope = next.as_ref().map(|g| g.scope.clone());
                let lease = next
                    .as_ref()
                    .map(|g| g.lease.clone())
                    .unwrap_or_else(crate::panel_effects::EffectLease::new);
                let old_lease = store.replace_folder(scope, lease);
                let old_grant = std::mem::replace(&mut *lock(&token.epoch.files), next.take());
                state.revision = AuthorizationRevision::new();
                retired = Some((old_lease, old_grant));
            });
            drop(state);
            if let Some((lease, _previous)) = retired {
                lease.revoke();
            }
            if !accepted {
                return Err(StoreError::InvalidInput);
            }
            write
        });
        token.changed();
        result
    }
    pub(super) fn prepare_read(&self) -> Result<ReadBinding<CaptureBatch, CaptureReadPermit>> {
        let state = lock(&self.inner.state);
        if state.stopped {
            return Err(HistoryError::Stopped);
        }
        let revision = state.revision.clone();
        if state.active.is_empty() {
            return Ok(ReadBinding::new(revision, None));
        }
        let mut targets = Vec::with_capacity(state.active.len());
        let mut permits = Vec::with_capacity(state.active.len());
        for (id, epoch) in &state.active {
            permits.push(epoch.read.admit().ok_or(HistoryError::PermissionDenied)?);
            targets.push(AccessToken {
                owner: Arc::downgrade(&self.inner),
                id: id.clone(),
                epoch: Arc::clone(epoch),
            });
        }
        #[cfg(feature = "macos-plugin-runtime-acceptance")]
        let files: BTreeMap<_, _> = targets
            .iter()
            .filter_map(|token| {
                lock(&token.epoch.files)
                    .clone()
                    .map(|grant| (token.id.clone(), grant))
            })
            .collect();
        #[cfg(feature = "macos-plugin-runtime-acceptance")]
        let leases = files.values().map(|g| g.lease.clone()).collect();
        let batch = CaptureBatch {
            owner: Arc::downgrade(&self.inner),
            targets,
            #[cfg(feature = "macos-plugin-runtime-acceptance")]
            files,
        };
        let binding = ReadBinding::new(revision, Some((batch, CaptureReadPermit(permits))));
        #[cfg(feature = "macos-plugin-runtime-acceptance")]
        let binding = {
            let mut binding = binding;
            binding.file_leases = leases;
            binding
        };
        Ok(binding)
    }
    #[cfg(test)]
    pub(super) fn bind_capture(&self) -> Result<CaptureBatch> {
        let state = lock(&self.inner.state);
        if state.stopped { return Err(HistoryError::Stopped); }
        if state.active.is_empty() { return Err(HistoryError::PermissionDenied); }
        Ok(CaptureBatch { #[cfg(feature="macos-plugin-runtime-acceptance")] files:Default::default(), owner: Arc::downgrade(&self.inner), targets: state.active.iter().map(|(id, epoch)|
            AccessToken { owner: Arc::downgrade(&self.inner), id: id.clone(), epoch: Arc::clone(epoch) }).collect() })
    }
    pub(super) fn with_token<T>(&self, token: &AccessToken, action: impl FnOnce(&mut MacTextStore) -> std::result::Result<T, StoreError>) -> Result<T> {
        if !Weak::ptr_eq(&token.owner, &Arc::downgrade(&self.inner)) || !token.epoch.active.load(Ordering::Acquire) {
            return Err(HistoryError::PermissionDenied);
        }
        let _admission = lock(&token.epoch.gate);
        if !token.epoch.active.load(Ordering::Acquire) { return Err(HistoryError::PermissionDenied); }
        let store = {
            let state = lock(&self.inner.state);
            if state.stopped { return Err(HistoryError::Stopped); }
            if !state.active.get(&token.id).is_some_and(|epoch| Arc::ptr_eq(epoch, &token.epoch)) {
                return Err(HistoryError::PermissionDenied);
            }
            state.stores.get(&token.id).cloned().ok_or(HistoryError::Storage)?
        };
        // Drop the store reference before releasing admission so drain also bounds FD lifetime.
        let result = {
            let mut store = store.lock().map_err(|_| HistoryError::Storage)?;
            action(&mut store).map_err(HistoryError::from)
        };
        drop(store);
        result
    }
    pub(super) fn complete_paste(&self, token: &AccessToken, id: &str) -> Result<()> {
        if self.with_token(token, |store| store.promote(id))? { token.changed(); }
        Ok(())
    }
    pub(super) fn paste_record(&self, token: &AccessToken, id: &str) -> std::result::Result<String, super::ClipboardHistoryPasteError> {
        use super::ClipboardHistoryPasteError as E;
        self.with_token(token, |store| store.text_record(id)).map_err(|error| match error {
            HistoryError::Stopped | HistoryError::PermissionDenied => E::PermissionDenied,
            _ => E::RecordUnavailable,
        })?.ok_or(E::RecordNotFound)
    }
    pub(super) fn snapshot(&self, token: &AccessToken, query: Option<&str>) -> Result<ClipboardHistorySnapshot> {
        self.with_token(token, |store| store.snapshot(query))
    }
    pub(super) fn mutate_panel(&self, token: &AccessToken, doc: &crate::panel_effects::EffectLease, id: Option<&str>) -> Result<Option<()>> {
        // Wait for the store first. Retiring a queued document never needs to
        // acquire the store or the authorization gate.
        let changed = self.with_token(token, |store| {
            doc.with_current(|| match id {
                Some(id) => store.remove(id),
                None => store.clear().map(|_| true),
            }).transpose()
        })?;
        if changed == Some(true) { token.changed(); }
        Ok(changed.map(|_| ()))
    }
    pub(super) fn remove(&self, token: &AccessToken, id: &str) -> Result<bool> {
        let removed = self.with_token(token, |store| store.remove(id))?;
        if removed { token.changed(); }
        Ok(removed)
    }
    pub(super) fn clear(&self, token: &AccessToken) -> Result<()> {
        self.with_token(token, MacTextStore::clear)?;
        token.changed();
        Ok(())
    }
    pub(super) fn ingest(&self, event: CapturedEvent<CaptureBatch>) -> Result<IngestReport> {
        event.with_current(|outcome, batch, captured_at| self.ingest_contents(outcome, batch, captured_at))
            .ok_or(HistoryError::PermissionDenied)?
    }
    #[cfg(test)]
    pub(super) fn ingest_unbound_for_test(&self, event: &ClipboardEvent, batch: CaptureBatch) -> Result<IngestReport> {
        self.ingest_at(event, batch, "2026-11-07T00:00:00Z")
    }
    #[cfg(test)]
    fn ingest_at(&self, event: &ClipboardEvent, batch: CaptureBatch, captured_at: &str) -> Result<IngestReport> {
        event.with_current(|outcome| self.ingest_contents(outcome, batch, captured_at))
            .ok_or(HistoryError::PermissionDenied)?
    }
    fn ingest_contents(
        &self,
        outcome: &ReadOutcome,
        batch: CaptureBatch,
        captured_at: &str,
    ) -> Result<IngestReport> {
        if !Weak::ptr_eq(&batch.owner, &Arc::downgrade(&self.inner)) {
            return Err(HistoryError::PermissionDenied);
        }
        if lock(&self.inner.state).stopped {
            return Err(HistoryError::Stopped);
        }
        match outcome {
            ReadOutcome::Text { text, .. } if text.len() > super::macos_store::MAX_TEXT => {
                return Err(HistoryError::Storage)
            }
            ReadOutcome::Text { .. } => {}
            #[cfg(feature = "macos-plugin-runtime-acceptance")]
            ReadOutcome::Png(_) | ReadOutcome::Files(_) if self.inner.candidate => {}
            _ => return Ok(IngestReport::default()),
        }
        let mut report = IngestReport::default();
        for token in batch.targets {
            #[cfg(feature="macos-plugin-runtime-acceptance")]
            if matches!(outcome,ReadOutcome::Files(_)) && !batch.files.contains_key(&token.id){continue;}
            match self.with_token(&token, |store| match outcome {
                ReadOutcome::Text { text, .. } => store.capture(text.clone(), captured_at.into()),
                #[cfg(feature = "macos-plugin-runtime-acceptance")]
                ReadOutcome::Png(image) => store.capture_image(image, captured_at),
                #[cfg(feature="macos-plugin-runtime-acceptance")]
                ReadOutcome::Files(urls)=>{
                    let grant=batch.files.get(&token.id).ok_or(StoreError::InvalidInput)?;
                    grant.lease.with_current(|| store.mixed_files()?.capture_bound_files(&grant.scope,urls,captured_at)).ok_or(StoreError::InvalidInput)?
                }
                _ => Err(StoreError::InvalidInput),
            }) {
                Ok(result) => {
                    report.accepted += 1;
                    if !matches!(result, super::CaptureOutcome::Unchanged { .. }) {
                        token.changed();
                    }
                }
                Err(HistoryError::PermissionDenied | HistoryError::Stopped) => report.denied += 1,
                Err(HistoryError::Storage | HistoryError::InvalidQuery) => report.failed += 1,
            }
        }
        Ok(report)
    }
    pub(super) fn revoke(&self, id: &str) -> Result<()> {
        if !valid_id(id) { return Err(HistoryError::PermissionDenied); }
        let _lifecycle = lock(&self.inner.lifecycle);
        let retired = {
            let mut state = lock(&self.inner.state);
            if state.stopped { return Err(HistoryError::Stopped); }
            let retired = state.active.remove(id);
            if let Some(copy) = state.copies.remove(id) { copy.active.store(false, Ordering::Release); }
            if let Some(epoch) = &retired {
                epoch.active.store(false, Ordering::Release);
                epoch.read.close();
                state.revision = AuthorizationRevision::new();
            }
            retired
        };
        if let Some(epoch) = retired { epoch.drain(); }
        let store = lock(&self.inner.state).stores.remove(id);
        drop(store);
        Ok(())
    }
    /// Close new payload reads immediately; the owning worker drains admitted reads.
    pub(super) fn close_admission(&self) {
        let mut state = lock(&self.inner.state);
        state.stopped = true;
        state.revision = AuthorizationRevision::new();
        for copy in state.copies.values() { copy.active.store(false, Ordering::Release); }
        for epoch in state.active.values() {
            epoch.active.store(false, Ordering::Release);
            epoch.read.close();
        }
    }
    pub(super) fn shutdown(&self) {
        let _lifecycle = lock(&self.inner.lifecycle);
        let epochs = {
            let mut state = lock(&self.inner.state);
            state.stopped = true;
            state.revision = AuthorizationRevision::new();
            for copy in state.copies.values() { copy.active.store(false, Ordering::Release); }
            state.copies.clear();
            let active = std::mem::take(&mut state.active);
            for epoch in active.values() { epoch.active.store(false, Ordering::Release); epoch.read.close(); }
            active.into_values().collect::<Vec<_>>()
        };
        for epoch in epochs { epoch.drain(); }
        lock(&self.inner.state).stores.clear();
    }
}
impl Drop for MacHistory { fn drop(&mut self) { self.shutdown(); } }

#[cfg(test)]
#[path = "macos_history_tests.rs"]
mod tests;
