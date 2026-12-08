//! Host-owned pasteboard observation. Additional types require the signed candidate profile.
//! No NSPasteboard object crosses threads. Consumers must act inside with_current.
use std::{
    cell::RefCell,
    sync::{mpsc, Arc, Condvar, Mutex, MutexGuard},
    thread::{self, JoinHandle},
    time::Duration,
};

use objc2::rc::{autoreleasepool, Retained};
use objc2_app_kit::{NSImage, NSPasteboard, NSPasteboardItem};
use objc2_foundation::{NSString, NSUTF8StringEncoding};

const POLL_INTERVAL: Duration = Duration::from_millis(250);
const MAX_TEXT_BYTES: usize = 1024 * 1024;
const MAX_TYPES: usize = 32;
const MAX_TYPE_BYTES: usize = 256;
const TEXT_TYPE: &str = "public.utf8-plain-text";

/// Native NSInteger, opaque and compared only for equality. Zero is valid.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ChangeCount(pub(super) isize);

#[derive(Eq, PartialEq)]
pub(super) enum ReadOutcome {
    Text { change_count: ChangeCount, text: String },
    #[cfg(any(test, feature = "macos-plugin-runtime-acceptance"))]
    Png(super::macos_history_image::HistoryImage),
    #[cfg(feature="macos-plugin-runtime-acceptance")] Files(Vec<String>),
    Unsupported,
    Unavailable,
    TooLarge,
    ChangedDuringRead,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StartError { Unavailable, WorkerFailed }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum StopOutcome {
    /// The worker has joined and all previously admitted consumers have returned.
    Stopped,
    /// Admission is retired, but this thread cannot wait on its own callback.
    RequestedFromCallback,
    /// Admission is retired and drained; the worker panicked.
    WorkerFailed,
}

/// Holds the payload privately so a queued message must re-enter admission.
pub(super) struct ClipboardEvent {
    session: Arc<Session>,
    outcome: ReadOutcome,
}

impl ClipboardEvent {
    #[cfg(test)]
    pub(super) fn synthetic_text(text: &str) -> Self {
        Self { session: Arc::new(Session::new()), outcome: ReadOutcome::Text {
            change_count: ChangeCount(0), text: text.into() } }
    }

    /// The closure runs synchronously. Do not queue side effects outside it.
    pub(super) fn with_current<T>(&self, action: impl FnOnce(&ReadOutcome) -> T) -> Option<T> {
        let _admission = self.session.admit()?;
        Some(action(&self.outcome))
    }

    pub(super) fn request_stop(&self) { self.session.request_stop(); }
}

/// Opaque authorization-set identity, never a wrapping integer counter.
#[derive(Clone)]
pub(super) struct AuthorizationRevision(Arc<()>);
impl AuthorizationRevision {
    pub(super) fn new() -> Self { Self(Arc::new(())) }
    fn same(&self, other: &Self) -> bool { Arc::ptr_eq(&self.0, &other.0) }
}

pub(super) struct ReadBinding<C, P> {
    revision: AuthorizationRevision,
    #[cfg(feature="macos-plugin-runtime-acceptance")] pub(super) file_leases:Vec<crate::panel_effects::EffectLease>,
    context: Option<(C, P)>,
}
impl<C, P> ReadBinding<C, P> {
    #[cfg(all(test, feature="macos-plugin-runtime-acceptance"))]
    pub(super) fn test_context(self)->Option<C>{self.context.map(|(ctx,_)|ctx)}
    pub(super) fn new(revision: AuthorizationRevision, context: Option<(C, P)>) -> Self {
        Self { revision, context, #[cfg(feature="macos-plugin-runtime-acceptance")] file_leases:Vec::new() }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum CaptureFailure { BindingUnavailable, ClockUnavailable }

/// Only the worker can construct a production envelope. Its context, observation
/// time, payload and observer session cannot be replaced or recombined by callers.
pub(super) struct CapturedEvent<C> {
    event: ClipboardEvent,
    context: C,
    captured_at: String,
}
impl<C> CapturedEvent<C> {
    pub(super) fn with_current<T>(self, action: impl FnOnce(&ReadOutcome, C, &str) -> T) -> Option<T> {
        let Self { event, context, captured_at } = self;
        event.with_current(|outcome| action(outcome, context, &captured_at))
    }
}

fn observation_time() -> Result<String, ()> {
    time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).map_err(|_| ())
}

#[derive(Clone)]
pub(super) struct ObservationLease(Arc<Session>);
impl ObservationLease {
    /// Retires admission immediately; does not wait for native reads or consumers.
    pub(super) fn request_stop(&self) { self.0.request_stop(); }
    pub(super) fn is_active(&self) -> bool { lock(&self.0.state).active }
}

struct SessionState { active: bool, in_flight: usize }
struct Session { state: Mutex<SessionState>, wake: Condvar }
thread_local! { static ADMITTED: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) }; }

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Session {
    fn new() -> Self {
        Self { state: Mutex::new(SessionState { active: true, in_flight: 0 }), wake: Condvar::new() }
    }
    fn key(&self) -> usize { self as *const Self as usize }
    fn on_admitted_thread(&self) -> bool {
        ADMITTED.with(|sessions| sessions.borrow().contains(&self.key()))
    }
    fn admit(&self) -> Option<Admission<'_>> {
        let mut state = lock(&self.state);
        if !state.active { return None; }
        state.in_flight += 1;
        drop(state);
        ADMITTED.with(|sessions| sessions.borrow_mut().push(self.key()));
        Some(Admission(self))
    }
    fn request_stop(&self) {
        lock(&self.state).active = false;
        self.wake.notify_all();
    }
    fn wait_tick(&self, interval: Duration) -> bool {
        let state = lock(&self.state);
        if !state.active { return false; }
        let (state, _) = self.wake.wait_timeout(state, interval)
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.active
    }
    fn wait_drained(&self) {
        let mut state = lock(&self.state);
        while state.in_flight != 0 {
            state = self.wake.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
    }
}

struct Admission<'a>(&'a Session);
impl Drop for Admission<'_> {
    fn drop(&mut self) {
        ADMITTED.with(|sessions| {
            let key = sessions.borrow_mut().pop();
            debug_assert_eq!(key, Some(self.0.key()));
        });
        lock(&self.0.state).in_flight -= 1;
        self.0.wake.notify_all();
    }
}

struct WorkerLifetime(Arc<Session>);
impl Drop for WorkerLifetime {
    fn drop(&mut self) { self.0.request_stop(); }
}
struct JoinState { handle: Option<JoinHandle<()>>, outcome: Option<StopOutcome> }

pub(super) struct MacClipboardObserver {
    session: Arc<Session>,
    worker_id: thread::ThreadId,
    join: Mutex<JoinState>,
    joined: Condvar,
}

impl MacClipboardObserver {
    /// Explicit internal construction only; no production host call site exists.
    pub(super) fn start_bound<C: Send + 'static, P: Send + 'static>(
        before_read: impl FnMut() -> Result<ReadBinding<C, P>, ()> + Send + 'static,
        callback: impl FnMut(Result<CapturedEvent<C>, CaptureFailure>) + Send + 'static,
    ) -> Result<Self, StartError> {
        Self::start_with_binding(|| Ok(NativeSource(NSPasteboard::generalPasteboard())),
            POLL_INTERVAL, before_read, observation_time, callback)
    }

    #[cfg(test)]
    fn start_with<S: Source + 'static>(
        factory: impl FnOnce() -> Result<S, StartError> + Send + 'static,
        interval: Duration,
        mut callback: impl FnMut(ClipboardEvent) + Send + 'static,
    ) -> Result<Self, StartError> {
        let revision = AuthorizationRevision::new();
        Self::start_with_binding(factory, interval,
            move || Ok(ReadBinding::new(revision.clone(), Some(((), ())))), observation_time,
            move |delivery| { if let Ok(event) = delivery { callback(event.event); } })
    }

    pub(super) fn start_with_binding<S: Source + 'static, C: Send + 'static, P: Send + 'static>(
        factory: impl FnOnce() -> Result<S, StartError> + Send + 'static,
        interval: Duration,
        mut before_read: impl FnMut() -> Result<ReadBinding<C, P>, ()> + Send + 'static,
        mut clock: impl FnMut() -> Result<String, ()> + Send + 'static,
        mut callback: impl FnMut(Result<CapturedEvent<C>, CaptureFailure>) + Send + 'static,
    ) -> Result<Self, StartError> {
        let session = Arc::new(Session::new());
        let worker_session = Arc::clone(&session);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let handle = thread::Builder::new().name("uipilot-macos-clipboard".into()).spawn(move || autoreleasepool(|_| {
            let _lifetime = WorkerLifetime(Arc::clone(&worker_session));
            // Factory and baseline run on the owning worker, never on the caller.
            let initialized = autoreleasepool(|_| {
                let source = factory()?;
                let binding = before_read().map_err(|_| StartError::Unavailable)?;
                let baseline = source.change_count().map_err(|_| StartError::Unavailable)?;
                let revision = binding.revision.clone();
                drop(binding); // Baseline never reads a body or retains read permission.
                Ok::<_, StartError>((source, baseline, revision))
            });
            let (mut source, mut last_count, mut last_revision) = match initialized {
                Ok(value) => value,
                Err(error) => { let _ = ready_tx.send(Err(error)); return; }
            };
            if ready_tx.send(Ok(())).is_err() { return; }
            while worker_session.wait_tick(interval) {
                autoreleasepool(|_| {
                    let Some(reading) = worker_session.admit() else { return; };
                    let binding = match before_read() {
                        Ok(binding) => binding,
                        Err(()) => {
                            drop(reading);
                            if let Some(_admission) = worker_session.admit() {
                                callback(Err(CaptureFailure::BindingUnavailable));
                            }
                            worker_session.request_stop();
                            return;
                        }
                    };
                    let Ok(count) = source.change_count() else { return; };
                    if !last_revision.same(&binding.revision) {
                        last_revision = binding.revision.clone();
                        last_count = count;
                        #[cfg(test)] source.baseline_changed();
                        return; // Never backfill content across an authorization change.
                    }
                    if count == last_count { return; }
                    last_count = count;
                    let Some((context, permit)) = binding.context else { return; };
                    // Observation time is sampled AFTER read admission, BEFORE body read.
                    let captured_at = match clock() {
                        Ok(value) => value,
                        Err(()) => {
                            drop(permit);
                            drop(reading);
                            if let Some(_admission) = worker_session.admit() {
                                callback(Err(CaptureFailure::ClockUnavailable));
                            }
                            return;
                        }
                    };
                    #[cfg(feature="macos-plugin-runtime-acceptance")]
                    let outcome = sample_with(&mut source,count,|s|s.read_bound_content(count,&binding.file_leases));
                    #[cfg(not(feature="macos-plugin-runtime-acceptance"))]
                    let outcome = sample(&mut source,count);
                    drop(permit); // Revoke may drain read permissions before ingest.
                    drop(reading);
                    if let Some(_admission) = worker_session.admit() {
                        callback(Ok(CapturedEvent { event: ClipboardEvent {
                            session: Arc::clone(&worker_session), outcome }, context, captured_at }));
                    }
                });
            }
        })).map_err(|_| StartError::Unavailable)?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                session,
                worker_id: handle.thread().id(),
                join: Mutex::new(JoinState { handle: Some(handle), outcome: None }),
                joined: Condvar::new(),
            }),
            result => {
                session.request_stop();
                let joined = handle.join();
                Err(if joined.is_err() { StartError::WorkerFailed }
                    else { result.ok().and_then(Result::err).unwrap_or(StartError::WorkerFailed) })
            }
        }
    }

    pub(super) fn lease(&self) -> ObservationLease { ObservationLease(Arc::clone(&self.session)) }
    pub(super) fn request_stop(&self) { self.session.request_stop(); }

    /// Call without host/state locks. Native providers may block; no time bound is promised.
    pub(super) fn stop(&self) -> StopOutcome {
        self.request_stop();
        if thread::current().id() == self.worker_id || self.session.on_admitted_thread() {
            return StopOutcome::RequestedFromCallback;
        }
        let mut state = lock(&self.join);
        if let Some(handle) = state.handle.take() {
            drop(state);
            let result = handle.join();
            self.session.wait_drained();
            let outcome = if result.is_ok() { StopOutcome::Stopped } else { StopOutcome::WorkerFailed };
            lock(&self.join).outcome = Some(outcome);
            self.joined.notify_all();
            outcome
        } else {
            loop {
                if let Some(outcome) = state.outcome { return outcome; }
                state = self.joined.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        }
    }
}
impl Drop for MacClipboardObserver {
    fn drop(&mut self) { let _ = self.stop(); }
}

pub(super) trait Source {
    #[cfg(test)] fn baseline_changed(&self){}
    fn change_count(&self) -> Result<ChangeCount, ()>;
    fn read_content(&mut self) -> Content;
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    fn read_bound_content(&mut self,_expected:ChangeCount,_leases:&[crate::panel_effects::EffectLease])->Content{self.read_content()}
}
#[derive(Eq, PartialEq)]
pub(super) enum Content {
    Text(String),
    #[cfg(any(test, feature = "macos-plugin-runtime-acceptance"))]
    Png(super::macos_history_image::HistoryImage),
    #[cfg(feature="macos-plugin-runtime-acceptance")] Files(Vec<String>),
    Unsupported,
    Unavailable,
    TooLarge,
}

pub(super) fn sample(source: &mut impl Source, expected: ChangeCount) -> ReadOutcome {
    sample_with(source,expected,|s|s.read_content())
}
fn sample_with<S:Source>(source:&mut S,expected:ChangeCount,read:impl FnOnce(&mut S)->Content)->ReadOutcome{
    match source.change_count() {
        Ok(count) if count == expected => {},
        Ok(_) => return ReadOutcome::ChangedDuringRead,
        Err(()) => return ReadOutcome::Unavailable,
    }
    let content = read(source);
    match source.change_count() {
        Ok(count) if count == expected => {},
        Ok(_) => return ReadOutcome::ChangedDuringRead,
        Err(()) => return ReadOutcome::Unavailable,
    }
    match content {
        Content::Text(text) => ReadOutcome::Text { change_count: expected, text },
        #[cfg(any(test, feature = "macos-plugin-runtime-acceptance"))]
        Content::Png(image) => ReadOutcome::Png(image),
        #[cfg(feature="macos-plugin-runtime-acceptance")] Content::Files(files)=>ReadOutcome::Files(files),
        Content::Unsupported => ReadOutcome::Unsupported,
        Content::Unavailable => ReadOutcome::Unavailable,
        Content::TooLarge => ReadOutcome::TooLarge,
    }
}

// Intentionally neither Send nor Sync. Created and released on its worker.
pub(super) struct NativeSource(pub(super) Retained<NSPasteboard>);
impl Source for NativeSource {
    fn change_count(&self) -> Result<ChangeCount, ()> { Ok(ChangeCount(self.0.changeCount())) }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    fn read_bound_content(&mut self,expected:ChangeCount,leases:&[crate::panel_effects::EffectLease])->Content{
        if leases.is_empty() {
            return self.read_content();
        }
        let file_url = NSString::from_str("public.file-url");
        let file_offer = self.0.pasteboardItems().is_some_and(|items| {
            !items.is_empty() && items.len() <= super::macos_file_list::MAX_FILES
                && items.objectAtIndex(0).types().iter().take(MAX_TYPES).any(|kind| kind == file_url)
        });
        if file_offer {
            for lease in leases {
                if let Some(result)=lease.with_current(||super::macos_file_list::read_offer(&self.0,expected.0)) {
                    return result.map(Content::Files).unwrap_or(Content::Unsupported);
                }
            }
            return Content::Unsupported;
        }
        self.read_content()
    }
    fn read_content(&mut self) -> Content {
        let Some(items) = self.0.pasteboardItems() else { return Content::Unavailable; };
        #[cfg(feature = "macos-plugin-runtime-acceptance")]
        if items.len() == 1 {
            let item = items.objectAtIndex(0);
            let types = item.types();
            let png = NSString::from_str("public.png");
            let tiff = NSString::from_str("public.tiff");
            let preferred_png = (1..=2).contains(&types.len())
                && types.iter().any(|t| t == png)
                && types.iter().all(|t| t == png || t == tiff);
            let tiff_only = types.len() == 1 && types.objectAtIndex(0) == tiff;
            if preferred_png || tiff_only {
                let kind = if preferred_png { &png } else { &tiff };
                let Some(data) = item.dataForType(kind) else {
                    return Content::Unavailable;
                };
                if data.len() > crate::macos_launcher_image::INPUT {
                    return Content::TooLarge;
                }
                let bytes = data.to_vec();
                return if preferred_png {
                    super::macos_history_image::candidate(&bytes)
                } else {
                    super::macos_history_image::from_decoded(super::macos_history_tiff::decode(&bytes))
                };
            }
        }
        let classification = classify_offer(items.len(), || {
            offer_types(&items.objectAtIndex(0))
        });
        if let Err(outcome) = classification { return outcome; }
        let item = items.objectAtIndex(0);
        let text_type = NSString::from_str(TEXT_TYPE);
        let data = item.dataForType(&text_type);
        if data.as_ref().is_some_and(|data| data.len() > MAX_TEXT_BYTES) { return Content::TooLarge; }
        // Native IPC may allocate NSData before this check; only Rust copies are bounded.
        let bytes = data.map(|data| data.to_vec());
        decode_text(bytes.as_deref())
    }
}

pub(super) fn offer_types(item: &NSPasteboardItem) -> Result<Vec<String>, Content> {
    let types = item.types();
    if types.len() > MAX_TYPES { return Err(Content::TooLarge); }
    types.iter().map(|kind| {
        if kind.length() > MAX_TYPE_BYTES || kind.lengthOfBytesUsingEncoding(NSUTF8StringEncoding) > MAX_TYPE_BYTES {
            return Err(Content::TooLarge);
        }
        Ok(kind.to_string())
    }).collect()
}

// Marker presence is sufficient. Never fetch a marker's data or source identifier.
pub(super) fn suppress_history(kind: &str) -> bool {
    matches!(kind, "com.uipilot.history-copy" | "org.uipilot.explicit-paste-receipt"
        | "org.nspasteboard.ConcealedType" | "org.nspasteboard.TransientType"
        | "org.nspasteboard.AutoGeneratedType" | "org.nspasteboard.RestoredType"
        | "de.petermaurer.TransientPasteboardType" | "com.typeit4me.clipping"
        | "Pasteboard generator type" | "com.agilebits.onepassword")
}

fn file_or_image_type(kind: &str) -> bool {
    use std::{collections::HashSet, sync::OnceLock};
    static IMAGE_TYPES: OnceLock<HashSet<String>> = OnceLock::new();
    matches!(kind, "public.file-url" | "NSFilenamesPboardType" | "NSFilesPromisePboardType"
        | "com.apple.pasteboard.promised-file-url" | "com.apple.pasteboard.promised-file-content-type"
        | "public.image" | "public.png" | "public.tiff")
        || IMAGE_TYPES.get_or_init(|| NSImage::imageTypes().iter().map(|t| t.to_string()).collect()).contains(kind)
}

pub(super) fn classify_offer(
    item_count: usize,
    types: impl FnOnce() -> Result<Vec<String>, Content>,
) -> Result<(), Content> {
    if item_count != 1 { return Err(Content::Unsupported); }
    let types = types()?;
    if types.len() > MAX_TYPES || types.iter().any(|kind| kind.len() > MAX_TYPE_BYTES) {
        return Err(Content::TooLarge);
    }
    // Only the exact UTF-8 representation is read. Alternate formats are opaque;
    // file or image offers must never fall through to a label or path as text.
    if !types.iter().any(|kind| kind == TEXT_TYPE)
        || types.iter().any(|kind| suppress_history(kind) || file_or_image_type(kind))
    {
        return Err(Content::Unsupported);
    }
    Ok(())
}

fn decode_text(bytes: Option<&[u8]>) -> Content {
    let Some(bytes) = bytes else { return Content::Unavailable; };
    if bytes.len() > MAX_TEXT_BYTES { return Content::TooLarge; }
    match std::str::from_utf8(bytes) {
        Ok(text) => Content::Text(text.to_owned()),
        Err(_) => Content::Unavailable,
    }
}

#[cfg(test)]
#[path = "macos_observer_tests.rs"]
mod tests;
