//! Two-stage handoff of an admitted launcher Window. Only the native backend
//! can reserve a destination. The renderer never receives the transfer handle.
use super::{LauncherRuntime, WindowInitialization, WindowLaunch};
use crate::model::{search_response, SearchResponse};
use crate::public_plugins::panel_native_macos::window::WindowDestination;
use std::{path::Path, sync::{Arc, Mutex}, time::{Duration, Instant}};

#[cfg(feature = "macos-plugin-local-qa")]
fn smoke_timing(stage: &str, start: Instant) {
    if crate::local_launcher_smoke::active() {
        println!("{{\"windowTiming\":\"{stage}\",\"elapsedUs\":{}}}", start.elapsed().as_micros());
    }
}

pub(crate) const TRANSFER_LIFETIME: Duration = Duration::from_secs(5);

pub(in crate::public_plugins) trait ReservedWindow: Send {
    fn destination(&self) -> &WindowDestination;
    /// Attach with the original destination, then show only the confirmed document.
    /// Dropping an uncommitted reservation must release only its prepared view.
    fn present(self: Box<Self>, init: WindowInitialization) -> bool;
}

pub(in crate::public_plugins) trait WindowRenderer: Send + Sync {
    fn ready(&self) -> bool;
    fn reserve(&self, plugin: &str, window_flags: u8) -> Option<Box<dyn ReservedWindow>>;
}

struct Pending {
    invocation: u64,
    token: String,
    expires: Instant,
    initialization: WindowInitialization,
    view: Box<dyn ReservedWindow>,
}

pub(crate) struct WindowTransfers {
    renderer: Arc<dyn WindowRenderer>,
    pending: Mutex<Option<Pending>>,
}

impl WindowTransfers {
    pub(in crate::public_plugins) fn new(renderer: Arc<dyn WindowRenderer>) -> Self {
        Self { renderer, pending: Mutex::new(None) }
    }

    pub(crate) fn ready(&self) -> bool { self.renderer.ready() }

    pub(crate) fn prepare(&self, runtime: &Arc<LauncherRuntime>, root: &Path, invocation: u64,
        ticket: WindowLaunch) -> Option<SearchResponse> {
        if !self.ready() { return None; }
        #[cfg(feature = "macos-plugin-local-qa")]
        let start = Instant::now();
        #[cfg(feature="macos-plugin-local-qa")]
        let stage = |name| if let Some((invocation,sequence))=ticket.timing {
            crate::local_window_timing::event(name,serde_json::json!({"invocation":invocation,"sequence":sequence}));
        };
        #[cfg(feature="macos-plugin-local-qa")]
        stage("reserveStart");
        let view = self.renderer.reserve(&ticket.plugin, ticket.window_flags)?;
        #[cfg(feature = "macos-plugin-local-qa")]
        { stage("reserveReady"); smoke_timing("reserved", start); }
        let init = ticket.initialize(runtime, root, view.destination())?;
        #[cfg(feature = "macos-plugin-local-qa")]
        smoke_timing("runtimeReady", start);
        let request = init.context.request_id.clone();
        let token = format!("window-transfer-{request}");
        let (owner_runtime, owner, destination) = init.origin.as_ref()?;
        let owner_runtime = owner_runtime.upgrade()?;
        let lane = owner_runtime.lane.lock().ok()?;
        if lane.invocation != Some(invocation) || !Arc::ptr_eq(&lane.admission, owner) || !runtime.management.runtime_epoch_current(&init.epoch)
            || !destination.current(&init.context.plugin_id) { return None; }
        let previous = self.pending.lock().ok()?.replace(Pending {
            invocation, token: token.clone(), expires: Instant::now() + TRANSFER_LIFETIME,
            initialization: init, view,
        });
        drop(lane);
        drop(previous);
        let mut response = search_response(request, vec![]);
        response.window_transfer_token = Some(token);
        Some(response)
    }

    pub(crate) fn commit(&self, invocation: u64, token: &str) -> bool {
        let Some(pending) = self.take(token) else { return false };
        pending.invocation == invocation && Instant::now() < pending.expires && self.ready()
            && pending.view.present(pending.initialization)
    }

    fn take(&self, token: &str) -> Option<Pending> {
        let mut slot = self.pending.lock().ok()?;
        if slot.as_ref()?.token != token { return None; }
        slot.take()
    }
    pub(crate) fn discard(&self, token: &str) { drop(self.take(token)); }
}
