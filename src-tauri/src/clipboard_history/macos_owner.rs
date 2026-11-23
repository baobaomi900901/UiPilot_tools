//! A single collector borrows only current, explicitly installed read grants.
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
};
use super::{macos_collector::MacHistoryCollector, macos_history::MacHistory};

pub(crate) type Grants = BTreeMap<String, (u64, bool)>;
type Start = Box<dyn Fn(Arc<MacHistory>) -> Result<MacHistoryCollector, ()> + Send>;
#[derive(Default)]
struct State {
    wanted: Grants,
    root: Option<PathBuf>,
    generation: u64,
    history: Option<Arc<MacHistory>>,
    ready: bool,
}
enum Change { Apply(u64), Stop }

pub(crate) struct HistoryOwner {
    state: Arc<Mutex<State>>,
    wake: mpsc::Sender<Change>,
}

impl HistoryOwner {
    pub(crate) fn native() -> Option<Self> {
        Self::with_start(Box::new(|history| MacHistoryCollector::start(history, |_| {}).map_err(|_| ())))
    }

    fn with_start(start: Start) -> Option<Self> {
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        let (wake, changes) = mpsc::channel();
        thread::Builder::new().name("uipilot-history-grants".into()).spawn(move || {
            let mut active: Option<(Arc<MacHistory>, MacHistoryCollector)> = None;
            while let Ok(change) = changes.recv() {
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
                let Ok(history) = MacHistory::open(&root).map(Arc::new) else { continue; };
                let authorized = grants.iter().all(|(id, (_, copy))| {
                    history.authorize(id).is_ok_and(|read| !copy || history.authorize_copy(&read).is_ok())
                });
                if !authorized { continue; }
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
                        if sequence == state.generation { state.ready = true; }
                        active = Some((history, collector));
                    }
                    Err(()) if sequence == state.generation => { state.history.take(); }
                    Err(()) => {}
                }
            }
        }).ok()?;
        Some(Self {state,wake})
    }

    pub(crate) fn update(&self, root: &Path, wanted: Grants) {
        let mut state = self.state.lock().unwrap();
        if state.wanted == wanted && (wanted.is_empty() || state.root.as_deref() == Some(root)) { return; }
        if let Some(history) = state.history.take() { history.close_admission(); }
        state.ready = false;
        state.root = Some(root.to_owned());
        state.wanted = wanted;
        state.generation = state.generation.wrapping_add(1);
        let _ = self.wake.send(Change::Apply(state.generation));
    }

    pub(crate) fn current(&self, root: &Path) -> Option<Arc<MacHistory>> {
        let state = self.state.lock().ok()?;
        if state.ready && state.root.as_deref() == Some(root) { state.history.clone() } else { None }
    }
}
impl Drop for HistoryOwner {
    fn drop(&mut self) {
        if let Some(history) = self.state.lock().unwrap().history.take() { history.close_admission(); }
        let _ = self.wake.send(Change::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::{
        macos_observer::{ChangeCount, Content, Source},
        macos_panel::PanelHistory, macos_store::tests::Temp,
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
        let (delivery, delivered) = mpsc::channel();
        let owner = HistoryOwner::with_start(Box::new(move |history| {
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
        let deadline = Instant::now() + Duration::from_secs(5);
        let history = loop {
            if let Some(history) = owner.current(root) { break history; }
            assert!(Instant::now() < deadline);
            thread::yield_now();
        };
        let panel = PanelHistory::bind(&history, root, id, true).unwrap();
        counter.store(1, Ordering::Release);
        assert_eq!(delivered.recv_timeout(Duration::from_secs(5)).unwrap().unwrap().accepted, 1);
        assert_eq!(panel.list("").unwrap().entries.len(), 1);
        owner.update(root, Grants::from([(id.into(), (1, true))]));
        assert!(Arc::ptr_eq(&history, &owner.current(root).unwrap()));
        owner.update(root, Grants::new());
        assert!(owner.current(root).is_none());
        assert!(panel.list("").is_err());
        assert!(history.prepare_read().is_err());
    }
}
