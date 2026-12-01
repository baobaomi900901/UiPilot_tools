//! A single collector borrows only current, explicitly installed read grants.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, Weak, mpsc},
    time::{Duration, Instant},
    thread,
};
use super::{macos_collector::MacHistoryCollector, macos_history::MacHistory};

pub(crate) type Grants = BTreeMap<String, (u64, bool)>;
type Start = Box<dyn Fn(Arc<MacHistory>) -> Result<MacHistoryCollector, ()> + Send>;
#[derive(Default)]
struct State {
    closed: bool,
    wanted: Grants,
    root: Option<PathBuf>,
    generation: u64,
    history: Option<Arc<MacHistory>>,
    ready: bool,
    attempts: u8,
    failed_at: Option<Instant>,
    panels: Vec<Weak<PendingPanel>>,

}
enum Change { Apply(u64), Barrier(mpsc::Sender<()>), Stop }

pub(crate) struct PendingPanel {
    plugin: String,
    copy: bool,
    scope: Mutex<Option<Arc<super::PanelHistory>>>,
    ready: Condvar,
    watcher: Mutex<Option<Weak<dyn Fn() + Send + Sync>>>,
}
impl PendingPanel {
    fn bind(&self, root: &Path, history: &Arc<MacHistory>) {
        if let Some(scope) = super::PanelHistory::bind(history, root, &self.plugin, self.copy).map(Arc::new) {
            *self.scope.lock().unwrap() = Some(scope.clone());
            self.ready.notify_all();
            let watcher = self.watcher.lock().unwrap().as_ref().and_then(Weak::upgrade);
            if let Some(wake) = watcher {
                scope.watch(&wake);
                wake();
            }
        }
    }
    pub(crate) fn scope(&self) -> Option<Arc<super::PanelHistory>> { self.scope.lock().ok()?.clone() }
    pub(crate) fn wait(&self) {
        let lock = self.scope.lock().unwrap();
        let _wait = self.ready.wait_timeout_while(lock, Duration::from_millis(750), |s| s.is_none());
    }
    pub(crate) fn watch(&self, callback: &Arc<dyn Fn() + Send + Sync>) {
        *self.watcher.lock().unwrap() = Some(Arc::downgrade(callback));
        if let Some(scope) = self.scope() { scope.watch(callback); }
    }
}
/// A trusted host selection can only change the original plugin's still-active read epoch.
#[cfg(feature="macos-plugin-runtime-acceptance")]
pub(crate) struct FolderRequest {
    service: Weak<MacHistory>,
    token: super::macos_history::AccessToken,
    ticket: Arc<()>,
}
#[cfg(feature = "macos-plugin-runtime-acceptance")]
impl FolderRequest {
    pub(crate) fn complete_if(
        self,
        selection: Option<Arc<super::FileScope>>,
        admit: impl FnOnce(&mut dyn FnMut()) -> bool,
    ) -> bool {
        self.service.upgrade().is_some_and(|service| {
            service
                .bind_folder_if(&self.token, &self.ticket, selection, admit)
                .is_ok()
        })
    }
    #[cfg(test)]
    pub(crate) fn complete(self, selection: Option<Arc<super::FileScope>>) -> bool {
        self.service.upgrade().is_some_and(|service| {
            service
                .bind_selected_folder(&self.token, &self.ticket, selection)
                .is_ok()
        })
    }
}
pub(crate) struct HistoryOwner {
    state: Arc<Mutex<State>>,
    wake: mpsc::Sender<Change>,
}

impl HistoryOwner {
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(crate) fn selected_folder(
        &self,
        root: &Path,
        id: &str,
    ) -> Option<Option<Arc<super::FileScope>>> {
        let service = self.current(root)?;
        service
            .selected_folder(&service.existing_panel_access(root, id)?)
            .ok()
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(crate) fn folder_request(&self, root: &Path, plugin: &str) -> Option<FolderRequest> {
        let service = self.current(root)?;
        let token = service.existing_panel_access(root, plugin)?;
        let ticket = service.folder_ticket(&token).ok()?;
        Some(FolderRequest {
            service: Arc::downgrade(&service),
            token,
            ticket,
        })
    }
    pub(crate) fn native() -> Option<Self> {
        #[cfg(all(feature="macos-plugin-local-qa",not(test)))]
        if crate::local_launcher_smoke::history::selected() {
            return Self::private_launcher_smoke();
        }
        Self::with_profile(
            cfg!(feature = "macos-plugin-runtime-acceptance"),
            Box::new(|history| MacHistoryCollector::start(history, |_| {}).map_err(|_| ())),
        )
    }

    #[cfg(all(feature="macos-plugin-local-qa",not(test)))]
    fn private_launcher_smoke() -> Option<Self> {
        use super::macos_observer::{ChangeCount, Content, NativeSource, Source};
        use crate::local_launcher_smoke::history as fixture;
        use objc2_app_kit::NSPasteboard;
        use objc2_foundation::NSString;

        // This fixed archive requires only text in the self-test. Use the native
        // format classifier under the shared private board access lock.
        struct Reader(NativeSource);
        impl Source for Reader {
            fn change_count(&self) -> Result<ChangeCount, ()> {
                let _access = fixture::access();
                self.0.change_count()
            }
            fn read_content(&mut self) -> Content {
                let _access = fixture::access();
                self.0.read_content()
            }
        }
        let name = fixture::create_board()?;
        Self::with_profile(true, Box::new(move |history| {
            history.inject_copy_destination(super::macos_png_copy::Destination::from_smoke(name.clone()));
            let name = name.clone();
            MacHistoryCollector::start_with(history,
                move || Ok(Reader(NativeSource(NSPasteboard::pasteboardWithName(&NSString::from_str(&name))))),
                || Ok("2026-01-01T00:00:00Z".into()),
                |_| {},
            ).map_err(|_| ())
        }))
    }

    #[cfg(all(test, feature="macos-plugin-runtime-acceptance"))]
    pub(crate) fn candidate_on_private_board(
        board: &super::PrivatePngBoard,
    ) -> (Self, mpsc::Receiver<(isize, Vec<String>, usize)>) {
        use super::macos_observer::{ChangeCount, Content, NativeSource, Source};
        struct FixtureSource {
            native: NativeSource,
            lifetime: crate::panel_effects::EffectLease,
            baseline: Arc<(Mutex<u64>, std::sync::Condvar)>,
            publication: Arc<Mutex<()>>,
            sampled: Arc<Mutex<Option<(isize, Vec<String>)>>>,
        }
        impl Source for FixtureSource {
            fn baseline_changed(&self) {
                *self.baseline.0.lock().unwrap() += 1;
                self.baseline.1.notify_all();
            }
            fn change_count(&self) -> Result<ChangeCount, ()> {
                self.lifetime.with_current(|| {
                    let _publication = self.publication.lock().unwrap();
                    self.native.change_count()
                }).unwrap_or(Err(()))
            }
            fn read_content(&mut self) -> Content {
                self.lifetime.with_current(|| self.native.read_content())
                    .unwrap_or(Content::Unavailable)
            }
            fn read_bound_content(&mut self, expected: ChangeCount, leases: &[crate::panel_effects::EffectLease]) -> Content {
                self.lifetime.with_current(|| {
                    {
                        let _publication = self.publication.lock().unwrap();
                        let board = &self.native.0;
                        let mut types = Vec::new();
                        if let Some(items) = board.pasteboardItems() {
                            for item in items.iter() {
                                types.extend(item.types().iter().map(|kind| kind.to_string()));
                            }
                        }
                        types.sort();
                        *self.sampled.lock().unwrap() = Some((board.changeCount(), types));
                    }
                    // File reads may acquire their scope lock. Writers take it before publication.
                    self.native.read_bound_content(expected, leases)
                }).unwrap_or(Content::Unavailable)
            }
        }
        let baseline=board.baseline.clone();
        let destination=board.destination();
        let publication = board.publication.clone();
        let (name, lease) = board.destination_parts();
        let (send, receive) = mpsc::channel();
        let owner = Self::with_profile(
            true,
            Box::new(move |history| {
                history.inject_copy_destination(destination.clone());
                let name = name.clone();
                let lifetime = lease.clone();
                let report = send.clone();
                let sampled = Arc::new(Mutex::new(None));
                let captured = sampled.clone();
                let publication = publication.clone();
                let baseline=baseline.clone();
                MacHistoryCollector::start_with(
                    history,
                    move || {
                        let board = lifetime
                            .with_current(|| {
                                objc2_app_kit::NSPasteboard::pasteboardWithName(
                                    &objc2_foundation::NSString::from_str(&name),
                                )
                            })
                            .ok_or(super::macos_observer::StartError::Unavailable)?;
                        Ok(FixtureSource {
                            native: NativeSource(board),
                            baseline,
                            lifetime,
                            sampled,
                            publication,
                        })
                    },
                    || Ok("2026-11-24T00:00:00Z".into()),
                    move |outcome| {
                        if let (Ok(report_value), Some((count, types))) =
                            (outcome, captured.lock().unwrap().take())
                        {
                            let _ = report.send((count, types, report_value.accepted));
                        }
                    },
                )
                .map_err(|_| ())
            }),
        )
        .unwrap();
        (owner, receive)
    }
    #[cfg(test)]
    pub(crate) fn quiet_qa() -> Self {
        use super::macos_observer::{ChangeCount, Content, Source};
        struct Idle;
        impl Source for Idle {
            fn change_count(&self) -> Result<ChangeCount, ()> {
                Ok(ChangeCount(0))
            }
            fn read_content(&mut self) -> Content {
                panic!("unchanged QA source must never read a body")
            }
        }
        Self::with_start(Box::new(|history| {
            MacHistoryCollector::start_with(
                history,
                || Ok(Idle),
                || Ok("2026-11-24T00:00:00Z".into()),
                |_| {},
            )
            .map_err(|_| ())
        }))
        .unwrap()
    }

    #[cfg(test)]
    fn with_start(start: Start) -> Option<Self> {
        Self::with_profile(false, start)
    }
    fn with_profile(candidate:bool,start: Start) -> Option<Self> {
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        let (wake, changes) = mpsc::channel();
        thread::Builder::new().name("uipilot-history-grants".into()).spawn(move || {
            let mut active: Option<(Arc<MacHistory>, MacHistoryCollector)> = None;
            while let Ok(change) = changes.recv() {
                if let Change::Barrier(done) = change { let _ = done.send(()); continue; }
                if let Change::Apply(sequence) = change {
                    if shared.lock().unwrap().generation != sequence { continue; }
                }
                if let Some((history, collector)) = active.take() {
                    collector.request_stop();
                    let _ = collector.stop();
                    history.shutdown();
                }
                let Change::Apply(sequence) = change else { break };
                let (root, grants) = {
                    let state = shared.lock().unwrap();
                    if sequence != state.generation || state.wanted.is_empty() { continue; }
                    (state.root.clone().unwrap(), state.wanted.clone())
                };
                let failed = || {
                    let mut state = shared.lock().unwrap();
                    if sequence == state.generation { state.failed_at = Some(Instant::now()); }
                };
                let Ok(history) = MacHistory::open_profile(&root,candidate).map(Arc::new) else { failed(); continue; };
                let authorized = grants.iter().all(|(id, (_, copy))| {
                    history.authorize(id).is_ok_and(|read| !copy || history.authorize_copy(&read).is_ok())
                });
                if !authorized { failed(); continue; }
                {
                    let mut state = shared.lock().unwrap();
                    if sequence != state.generation { continue; }
                    // Make revocation possible before starting the native worker.
                    state.history = Some(history.clone());
                }
                let collector = start(history.clone());
                let mut state = shared.lock().unwrap();
                match collector {
                    Ok(collector) => {
                        if sequence == state.generation {
                            state.ready = true;
                            let panels = std::mem::take(&mut state.panels);
                            drop(state);
                            for panel in panels.into_iter().filter_map(|w| w.upgrade()) { panel.bind(&root, &history); }
                        }
                        active = Some((history, collector));
                    }
                    Err(()) if sequence == state.generation => { state.history.take(); state.failed_at = Some(Instant::now()); }
                    Err(()) => {}
                }
            }
        }).ok()?;
        Some(Self {state,wake})
    }

    pub(crate) fn update(&self, root: &Path, wanted: Grants) {
        let mut state = self.state.lock().unwrap();
        if state.closed {return;}
        if state.wanted == wanted && (wanted.is_empty() || state.root.as_deref() == Some(root)) {
            if state.attempts >= 3 || !state.failed_at.is_some_and(|at| at.elapsed() >= Duration::from_millis(250)) { return; }
        } else {
            state.attempts = 0;
            state.panels.clear();
        }
        state.attempts += 1;
        state.failed_at = None;
        if let Some(history) = state.history.take() { history.close_admission(); }
        state.ready = false;
        state.root = Some(root.to_owned());
        state.wanted = wanted;
        state.generation = state.generation.wrapping_add(1);
        let _ = self.wake.send(Change::Apply(state.generation));
    }

    pub(crate) fn panel(&self, root: &Path, plugin: &str) -> Option<Arc<PendingPanel>> {
        let mut state = self.state.lock().ok()?;
        if state.root.as_deref() != Some(root) { return None; }
        let (_, copy) = *state.wanted.get(plugin)?;
        let panel = Arc::new(PendingPanel {plugin:plugin.into(), copy, scope:Mutex::default(), ready:Condvar::new(), watcher:Mutex::default()});
        if state.ready {
            panel.bind(root, state.history.as_ref()?);
        } else {
            state.panels.retain(|p| p.strong_count() > 0);
            state.panels.push(Arc::downgrade(&panel));
        }
        Some(panel)
    }

    pub(crate) fn drained(&self) -> bool {
        let (send, receive) = mpsc::channel();
        self.wake.send(Change::Barrier(send)).is_ok() && receive.recv_timeout(Duration::from_secs(2)).is_ok()
    }
    pub(crate) fn current(&self, root: &Path) -> Option<Arc<MacHistory>> {
        let state = self.state.lock().ok()?;
        if state.ready && state.root.as_deref() == Some(root) { state.history.clone() } else { None }
    }
}
impl HistoryOwner {
    pub(crate) fn stop(&self) {
        let mut state = self.state.lock().unwrap();
        if state.closed { return; }
        state.closed = true;
        state.generation = state.generation.wrapping_add(1);
        state.ready = false;
        state.wanted.clear();
        state.panels.clear();
        if let Some(history) = state.history.take() { history.close_admission(); }
        let _ = self.wake.send(Change::Stop);
    }
}
impl Drop for HistoryOwner {
    fn drop(&mut self) { self.stop(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{
        macos_observer::{ChangeCount, Content, Source},
        macos_store::tests::Temp,
    };
    use std::{sync::atomic::{AtomicIsize, Ordering}, time::{Duration, Instant}};

    struct Device(Arc<AtomicIsize>);
    impl Source for Device {
        fn change_count(&self) -> Result<ChangeCount, ()> { Ok(ChangeCount(self.0.load(Ordering::Acquire))) }
        fn read_content(&mut self) -> Content { Content::Text("synthetic grant owner".into()) }
    }
    #[test]
    fn consent_starts_one_device_and_panel_reads_same_store_until_revocation() {
        let directory = Temp::new();
        let counter = Arc::new(AtomicIsize::new(0));
        let count = counter.clone();
        let (start, started) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let tries = attempts.clone();
        let (delivery, delivered) = mpsc::channel();
        let owner = HistoryOwner::with_start(Box::new(move |history| {
            if tries.fetch_add(1, Ordering::AcqRel) == 0 {
                let _ = start.send(());
                return Err(());
            }
            released.recv_timeout(Duration::from_secs(5)).unwrap();
            let device = Device(count.clone());
            let delivery = delivery.clone();
            let collector = MacHistoryCollector::start_with(history, move || Ok(device),
                || Ok("2026-11-07T01:02:03Z".into()), move |event| { let _ = delivery.send(event); }).map_err(|_| ())?;
            let _ = start.send(());
            Ok(collector)
        })).unwrap();
        let id = "com.example.history";
        let root = directory.0.as_path();
        owner.update(root, Grants::new());
        assert!(started.try_recv().is_err());
        owner.update(root, Grants::from([(id.into(), (1, true))]));
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let pending = owner.panel(root, id).unwrap();
        assert!(pending.scope().is_none());
        // Simulate expiry of the bounded retry delay without sleeping.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut state = owner.state.lock().unwrap();
            if let Some(at) = state.failed_at.as_mut() {
                *at -= Duration::from_secs(1);
                break;
            }
            assert!(Instant::now() < deadline);
            drop(state);
            thread::yield_now();
        }
        owner.update(root, Grants::from([(id.into(), (1,true))]));
        owner.update(root, Grants::from([(id.into(), (1,true))]));
        release.send(()).unwrap();
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        pending.wait();
        let panel = pending.scope().unwrap();
        let history = owner.current(root).unwrap();
        assert_eq!(attempts.load(Ordering::Acquire), 2);
        counter.store(1, Ordering::Release);
        assert_eq!(delivered.recv_timeout(Duration::from_secs(5)).unwrap().unwrap().accepted, 1);
        assert_eq!(panel.list("").unwrap().entries.len(), 1);
        owner.update(root, Grants::from([(id.into(), (1, true))]));
        assert!(Arc::ptr_eq(&history, &owner.current(root).unwrap()));
        owner.update(root, Grants::new());
        assert!(owner.current(root).is_none());
        assert!(panel.list("").is_err());
        assert!(history.prepare_read().is_err());
        owner.stop();
        owner.update(root, Grants::from([(id.into(), (2,true))]));
        assert!(owner.panel(root,id).is_none());
        assert_eq!(attempts.load(Ordering::Acquire),2);
    }
}
