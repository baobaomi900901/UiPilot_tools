//! Host scheduling/data/publication wiring, not a production execution engine.
//! A signed acceptance build can explicitly select its native adapter. The default is closed and
//! never discovers inventory, launches a process, or evaluates plugin source.
use super::host_command_names::host_command_names;
pub(crate) use super::request_contract::PluginInvocationTheme as InvocationTheme;
use super::{
    lifecycle_macos::LifecycleError,
    main_result_macos::{MainResultOwner, MainResultPublisher},
    management_macos::{ManagementEpoch, ManagementState, RuntimeInvalidation},
    manifest::PublicActivationMode,
    package_macos::VerifiedPackage,
    request_contract::{PluginInvocation, PluginInvocationEnvironment, PluginInvocationPlatform},
    runtime_data_macos::RuntimeDataBinding,
    runtime_result_macos::MainCompletionError,
};
use crate::{
    clipboard_history::{HostCopyError, HostCopyOutcome},
    model::{
        search_response, MainResultCommandContext, ResultItem,
        SearchResponse,
    },
    result_registry::{
        MainActionCompletionOwner, MainActionKind, QueryDomain, ResultAction, ResultRegistry,
    },
};
use std::{
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Condvar, Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum CompletionPhase {
    Preview,
    Commit,
}

#[derive(Debug, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CompletionOrigin {
    phase: CompletionPhase,
    plugin_id: String,
    command_id: Option<String>,
}

#[derive(Debug)]
pub(crate) enum Route {
    NotHandled,
    Published(SearchResponse),
    Window(panel::WindowLaunch),
    Stale,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    PluginExecution,
    PluginTimeout,
    Unavailable,
    Storage,
    InvalidResult,
    UnsupportedAction,
    PermissionDenied,
}
impl Error {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Unavailable | Self::PluginExecution | Self::PluginTimeout => "pluginRuntimeUnavailable",
            Self::Storage => "pluginRuntimeStorage",
            Self::InvalidResult => "pluginRuntimeInvalidResult",
            Self::UnsupportedAction => "pluginRuntimeUnsupportedAction",
            Self::PermissionDenied => "pluginPermissionDenied",
        }
    }
}

// No production constructor, public pipe configuration, OS handle, source path
// or arbitrary callback from IPC. A future trusted adapter must verify normal
// transport termination before constructing this result; raw JSON is not proof.
struct TerminalResult {
    raw: Vec<u8>,
}
struct RuntimeInput<I = PluginInvocation> {
    invocation: I,
    package: VerifiedPackage,
    modules: super::runtime_modules::RuntimeModuleGraph,
    binding: RuntimeDataBinding,
    deadline: Instant,
}
trait RuntimeTransport: Send + Sync {
    fn signed_surfaces(&self) -> Option<u8> { None }
    fn supports_presentation_services(&self) -> bool { true }
    fn timeout_proof(&self) -> bool { false }
    fn readiness(&self, _: &[u8], _: &AtomicBool) -> Option<Vec<u8>> { None }
    fn action(&self, _:RuntimeInput<super::request_contract::PluginResultActionInvocation>,_:Cancellation)->Result<TerminalResult,Error>{Err(Error::Unavailable)}
    fn window(&self, _: RuntimeInput<super::request_contract::PluginPanelActionInvocation>, _: Cancellation) -> Result<TerminalResult, Error> { Err(Error::Unavailable) }
    fn panel(&self, _: RuntimeInput<super::request_contract::PluginPanelActionInvocation>, _: Cancellation) -> Result<TerminalResult, Error> { Err(Error::Unavailable) }
    fn run(&self, input: RuntimeInput, cancel: Cancellation) -> Result<TerminalResult, Error>;
}
#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[path = "xpc_runtime_macos.rs"]
mod xpc;
#[cfg(all(feature = "macos-plugin-signed-mainresult", not(feature = "macos-plugin-local-qa")))]
#[path = "signed_mainresult_macos.rs"]
mod signed_mainresult;
#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[path = "signed_smoke_macos.rs"]
pub(crate) mod signed_smoke;
#[derive(Clone)]
struct Cancellation(Arc<Control>);
impl Cancellation {
    fn is_cancelled(&self) -> bool {
        self.0.cancelled.load(Ordering::Acquire) || self.0.source.as_ref().is_some_and(|lease|!lease.live())
    }
    #[cfg(test)]
    fn wait(&self, timeout: Duration) -> bool {
        let state = self.0.state.lock().unwrap();
        let _ = self
            .0
            .changed
            .wait_timeout_while(state, timeout, |_| !self.is_cancelled())
            .unwrap();
        self.is_cancelled()
    }
}
#[derive(Default)]
struct RunLife {
    started: bool,
    finished: bool,
}
#[derive(Default)]
struct Control {
    cancelled: AtomicBool,
    source:Option<super::result_action::ResultActionLease>,
    state: Mutex<RunLife>,
    changed: Condvar,
}
#[path="launcher_actions_macos.rs"]
mod actions;
struct ActiveRun {
    identity: Arc<()>,
    management_epoch: ManagementEpoch,
    binding: RuntimeDataBinding,
    publisher: Arc<MainResultPublisher>,
    publication_owner: Arc<MainResultOwner>,
    control: Arc<Control>,
}
impl ActiveRun {
    fn signal(&self) {
        {
            let _state = self.control.state.lock().unwrap();
            self.binding.revoke_admission();
            self.control.cancelled.store(true, Ordering::Release);
        }
        self.publisher.retire(&self.publication_owner);
        self.control.changed.notify_all();
    }
    fn start(&self, deadline: Instant) -> bool {
        let mut state = self.control.state.lock().unwrap();
        if self.control.cancelled.load(Ordering::Acquire)
            || state.started
            || Instant::now() >= deadline
        {
            return false;
        }
        state.started = true;
        true
    }
    fn wait_finished(&self) {
        let mut state = self.control.state.lock().unwrap();
        while state.started && !state.finished {
            state = self.control.changed.wait(state).unwrap();
        }
    }
}
struct Running(Arc<ActiveRun>);
impl Drop for Running {
    fn drop(&mut self) {
        let mut state = self.0.control.state.lock().unwrap();
        state.finished = true;
        self.0.control.changed.notify_all();
    }
}
struct Lane {
    invocation: Option<u64>,
    last_invocation: Option<u64>,
    sequence: u64,
    admission: Arc<()>,
    admission_epoch: Option<ManagementEpoch>,
    active: Option<Arc<ActiveRun>>,
    window: Option<std::sync::Weak<panel::Permit>>,
}
impl Lane {
    fn replace_admission(&mut self) {
        if let Some(permit) = self.window.take().and_then(|weak| weak.upgrade()) { permit.cancel(); }
        self.admission = Arc::new(());
    }
}
impl Default for Lane {
    fn default() -> Self {
        Self {
            invocation: None,
            last_invocation: None,
            sequence: 0,
            admission: Arc::new(()),
            admission_epoch: None,
            active: None,
            window: None,
        }
    }
}
pub(crate) struct LauncherRuntime {
    management: Arc<ManagementState>,
    registry: ResultRegistry,
    publisher: Arc<MainResultPublisher>,
    transport: Option<Arc<dyn RuntimeTransport>>,
    registered: AtomicBool,
    lane: Mutex<Lane>,
    selection:Mutex<Arc<()>>,
    timeout: Duration,
    #[cfg(test)]
    before_open: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
#[path = "panel_runtime_macos.rs"]
pub(crate) mod panel;
#[path="selection_macos.rs"]
pub(crate) mod selection;
static NEXT_REQUEST: AtomicU64 = AtomicU64::new(0);
impl LauncherRuntime {
    pub(crate) fn closed(management: Arc<ManagementState>, registry: ResultRegistry) -> Arc<Self> {
        Self::construct(management, registry, None, PublicActivationMode::Submit.request_timeout())
    }
    pub(crate) fn for_host(management: Arc<ManagementState>, registry: ResultRegistry) -> Arc<Self> {
        #[cfg(feature = "macos-plugin-local-qa")]
        if (std::env::args_os().count() == 1 || crate::local_launcher_smoke::active() || crate::local_window_timing::manual())
            && crate::plugin_runtime_local_qa_preflight() {
            management.enable_signed_network_candidate();
            return Self::construct(management, registry, Some(Arc::new(xpc::SignedAcceptance)),
                                   PublicActivationMode::Submit.request_timeout());
        }
        #[cfg(all(feature = "macos-plugin-signed-mainresult", not(feature = "macos-plugin-local-qa")))]
        if signed_mainresult::normal_startup(std::env::args_os().count(), crate::plugin_runtime_preflight) {
            management.enable_signed_network_candidate();
            #[cfg(feature="macos-plugin-signed-presentation")]
            let transport: Arc<dyn RuntimeTransport> = Arc::new(signed_mainresult::SignedPresentation::new(&management));
            #[cfg(not(feature="macos-plugin-signed-presentation"))]
            let transport: Arc<dyn RuntimeTransport> = Arc::new(signed_mainresult::SignedMainResult);
            return Self::construct(management, registry, Some(transport),
                                   PublicActivationMode::Submit.request_timeout());
        }
        #[cfg(all(feature = "macos-plugin-runtime-acceptance", not(any(feature = "macos-plugin-local-qa", feature = "macos-plugin-signed-mainresult"))))]
        if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--plugin-runtime-acceptance"))
            && std::env::args_os().count() == 2 && crate::plugin_runtime_preflight() {
            management.enable_signed_network_candidate();
            return Self::construct(management, registry, Some(Arc::new(xpc::SignedAcceptance)),
                                   PublicActivationMode::Submit.request_timeout());
        }
        Self::closed(management, registry)
    }
    fn construct(
        management: Arc<ManagementState>,
        registry: ResultRegistry,
        transport: Option<Arc<dyn RuntimeTransport>>,
        timeout: Duration,
    ) -> Arc<Self> {
        let runtime = Arc::new(Self {
            management: management.clone(),
            publisher: Arc::new(MainResultPublisher::new(registry.clone())),
            registry,
            transport,
            registered: AtomicBool::new(false),
            lane: Mutex::new(Lane::default()),
            selection:Default::default(),
            timeout,
            #[cfg(test)]
            before_open: Mutex::new(None),
        });
        let hook: Arc<dyn RuntimeInvalidation> = runtime.clone();
        runtime.registered.store(
            management.register_runtime(Arc::downgrade(&hook)),
            Ordering::Release,
        );
        if runtime.available() { let _ = management.panel_runtime.set(Arc::downgrade(&runtime)); }
        runtime
    }
    #[cfg(test)]
    fn with_transport(
        management: Arc<ManagementState>,
        registry: ResultRegistry,
        transport: Arc<dyn RuntimeTransport>,
        timeout: Duration,
    ) -> Arc<Self> {
        Self::construct(management, registry, Some(transport), timeout)
    }
    #[cfg(all(test,feature="macos-plugin-runtime-acceptance"))]
    pub(super) fn local_service(management:Arc<ManagementState>) -> Arc<Self> {
        Self::local_service_with_budget(management, Duration::from_secs(30))
    }
    #[cfg(all(test,feature="macos-plugin-runtime-acceptance"))]
    fn local_service_with_budget(management:Arc<ManagementState>, budget: Duration) -> Arc<Self> {
        Self::local_service_with_registry(management, crate::result_registry::ResultRegistries::default().main().clone(), budget)
    }
    #[cfg(all(test,feature="macos-plugin-runtime-acceptance"))]
    pub(crate) fn local_service_with_registry(management: Arc<ManagementState>, registry: ResultRegistry, budget: Duration) -> Arc<Self> {
        Self::local_service_with_roles(management, registry, budget, None)
    }
    #[cfg(all(test, feature="macos-plugin-runtime-acceptance"))]
    pub(super) fn local_service_with_roles(management: Arc<ManagementState>, registry: ResultRegistry, budget: Duration,
        roles: Option<Arc<std::sync::atomic::AtomicU8>>) -> Arc<Self> {
        struct Local(Option<Arc<std::sync::atomic::AtomicU8>>);
        impl RuntimeTransport for Local {
            fn signed_surfaces(&self) -> Option<u8> { self.0.as_ref().map(|roles| roles.load(Ordering::Acquire)) }
            fn timeout_proof(&self) -> bool { true }
            fn readiness(&self, frame: &[u8], active: &AtomicBool) -> Option<Vec<u8>> { xpc::readiness_local(frame, active) }
            fn run(&self,i:RuntimeInput,c:Cancellation)->Result<TerminalResult,Error>{xpc::test_engine_port(i,c)}
            fn action(&self,i:RuntimeInput<super::request_contract::PluginResultActionInvocation>,c:Cancellation)->Result<TerminalResult,Error>{
                xpc::test_engine_action(i,c).map(|(r,_)|r)
            }
            fn window(&self,i:RuntimeInput<super::request_contract::PluginPanelActionInvocation>,c:Cancellation)->Result<TerminalResult,Error>{
                xpc::test_engine_marked(i,c,true).map(|(response,_)|response)
            }
            fn panel(&self,i:RuntimeInput<super::request_contract::PluginPanelActionInvocation>,c:Cancellation)->Result<TerminalResult,Error>{
                xpc::test_engine_port_measured(i,c).map(|(response,_)|response)
            }
        }
        Self::with_transport(management,registry,Arc::new(Local(roles)),budget)
    }
    pub(super) fn check_staged(&self, token: &str, graph: &super::runtime_modules::RuntimeModuleGraph, profile: (bool,bool,bool), active: &AtomicBool) -> bool {
        let Some(transport) = self.transport.as_ref().filter(|_| self.available() && active.load(Ordering::Acquire)) else { return false };
        let signed_profile = !transport.supports_presentation_services() || transport.signed_surfaces().is_some();
        let signed_actions = transport.signed_surfaces().is_some_and(|roles| {
            use super::package_macos::{SIGNED_PANEL_ROLE, SIGNED_WINDOW_ROLE};
            match profile {
                (true, false, false) => roles & SIGNED_PANEL_ROLE != 0,
                (false, true, false) => roles & SIGNED_WINDOW_ROLE != 0,
                _ => false,
            }
        });
        if signed_profile && !signed_actions && (profile.0 || profile.1) {
            return false;
        }
        let Ok(frame) = serde_json::to_vec(&serde_json::json!({"version":1,"readiness":token,"graph":graph,"panelActions":profile.0,"windowActions":profile.1,"resultActions":profile.2,"remainingMs":5000})) else { return false };
        let deadline = Instant::now() + Duration::from_secs(5);
        frame.len() <= super::runtime_modules::MAX_MODULE_INIT_BYTES && transport.readiness(&frame, active)
            .is_some_and(|bytes| bytes == serde_json::json!({"ready":token}).to_string().as_bytes()) && active.load(Ordering::Acquire) && Instant::now() < deadline
    }
    pub(crate) fn signed_surfaces(&self) -> Option<u8> {
        self.transport.as_ref().and_then(|transport| transport.signed_surfaces())
    }
    pub(crate) fn main_results_only(&self) -> bool {
        self.transport.as_ref().is_some_and(|transport| !transport.supports_presentation_services())
    }
    pub(crate) fn presentation_services_available(&self) -> bool {
        self.available() && !self.main_results_only()
    }
    pub(crate) fn available(&self) -> bool {
        self.transport.is_some() && self.registered.load(Ordering::Acquire)
    }
    pub(crate) fn begin_invocation(&self, id: u64) {
        let old = {
            let mut lane = self.lane.lock().unwrap();
            if lane.last_invocation.is_some_and(|last| id <= last) {
                return;
            }
            self.expire_selection();
            lane.last_invocation = Some(id);
            lane.invocation = Some(id);
            lane.sequence = 0;
            lane.replace_admission();
            lane.admission_epoch = None;
            lane.active.take()
        };
        self.retire(old);
    }
    /// Trusted host hide/exit only. Admission closes before return; asynchronous
    /// draining is not an acknowledgement that an immediately exiting OS process
    /// has already finished its cleanup.
    pub(crate) fn invalidate_current(&self) {
        self.invalidate(true);
    }
    fn invalidate(&self, hide: bool) {
        let old = {
            let mut lane = self.lane.lock().unwrap();
            if hide {
                lane.invocation = None;
            }
            lane.replace_admission();
            lane.admission_epoch = None;
            lane.active.take()
        };
        self.retire(old);
    }
    fn retire(&self, old: Option<Arc<ActiveRun>>) {
        if let Some(old) = old {
            old.signal();
            close_later(self.management.clone(), old.identity.clone());
        }
    }
    fn admit_query(
        &self,
        invocation: u64,
        sequence: u64,
        epoch: &ManagementEpoch,
    ) -> Option<Arc<()>> {
        let (admission, old) = {
            let mut lane = self.lane.lock().ok()?;
            if lane.invocation != Some(invocation)
                || !self.management.runtime_epoch_current(epoch)
                || sequence <= lane.sequence
                || !self.registry.can_begin_query(
                    QueryDomain::Plugin,
                    &invocation.to_string(),
                    sequence,
                )
            {
                return None;
            }
            lane.sequence = sequence;
            lane.replace_admission();
            self.expire_selection();
            lane.admission_epoch = Some(epoch.clone());
            (lane.admission.clone(), lane.active.take())
        };
        self.retire(old);
        Some(admission)
    }
    fn current(&self, admission: &Arc<()>, epoch: &ManagementEpoch) -> bool {
        let lane = self.lane.lock().unwrap();
        Arc::ptr_eq(&lane.admission, admission) && self.management.runtime_epoch_current(epoch)
    }

    pub(crate) fn copy_result(
        &self,
        appdata: &Path,
        request_id: &str,
        result_id: &str,
        copy: impl FnOnce(&str, &mut dyn FnMut() -> bool) -> Result<HostCopyOutcome, HostCopyError>,
    ) -> Result<MainActionCompletionOwner, HostCopyError> {
        let denied = HostCopyError::PermissionDenied;
        if !self.available() {
            return Err(denied);
        }
        let (action, ticket) = self
            .registry
            .resolve_with_ticket(request_id, result_id)
            .map_err(|_| denied)?;
        let ResultAction::CopyText {
            authority: None,
            command_id: Some(_),
            plugin_id,
            generation,
            text,
        } = action
        else {
            return Err(denied);
        };
        let run = self
            .lane
            .lock()
            .map_err(|_| denied)?
            .active
            .clone()
            .ok_or(denied)?;
        let context = run.binding.context();
        if context.plugin_id != plugin_id || context.plugin_generation != generation {
            return Err(denied);
        }

        let mut completion = None;
        let mut admit = || {
            if completion.is_some() {
                return false;
            }
            completion = self
                .management
                .admit_clipboard_write(
                    appdata,
                    run.management_epoch.clone(),
                    &run.identity,
                    &plugin_id,
                    generation,
                    || {
                        let lane = self.lane.lock().ok()?;
                        let _control = run.control.state.lock().ok()?;
                        if run.control.cancelled.load(Ordering::Acquire)
                            || !lane
                                .active
                                .as_ref()
                                .is_some_and(|active| Arc::ptr_eq(active, &run))
                        {
                            return None;
                        }
                        self.registry
                            .consume_main_action(&ticket, MainActionKind::PluginCopyText)
                            .ok()
                    },
                )
                .ok();
            completion.is_some()
        };
        copy(&text, &mut admit)?;
        completion.ok_or(denied)
    }

    /// Blocking worker only. No management lock is held while transport.run or
    /// callbacks execute. Non-plugin queries still retire an old active run,
    /// without consuming the registry sequence needed by normal app search.
    pub(crate) fn route(
        &self,
        appdata: &Path,
        invocation: u64,
        sequence: u64,
        query: &str,
        theme: InvocationTheme,
        submit: bool,
        origin: Option<CompletionOrigin>,
    ) -> Result<Route, Error> {
        self.route_bound(appdata, invocation, sequence, query, theme, submit, origin, None, |_| false)
    }
    pub(crate) fn route_bound(
        &self,
        appdata: &Path,
        invocation: u64,
        sequence: u64,
        query: &str,
        theme: InvocationTheme,
        submit: bool,
        origin: Option<CompletionOrigin>,
        target: Option<&crate::macos_host::command_hotkeys::Entry>,
        current_binding: impl FnOnce(&crate::macos_host::command_hotkeys::Entry) -> bool,
    ) -> Result<Route, Error> {
        if !self.available() {
            return Ok(Route::NotHandled);
        }
        let epoch = self.management.epoch().map_err(|_| Error::Unavailable)?;
        let Some(admission) = self.admit_query(invocation, sequence, &epoch) else {
            #[cfg(feature="macos-plugin-local-qa")]
            if crate::local_launcher_smoke::active() && query=="/demo-return QaReturn" {
                let lane=self.lane.lock().unwrap();
                println!("{{\"returnStale\":\"admit\",\"invocation\":{},\"newSequence\":{},\"registry\":{},\"epoch\":{}}}",lane.invocation==Some(invocation),sequence>lane.sequence,self.registry.can_begin_query(QueryDomain::Plugin,&invocation.to_string(),sequence),self.management.runtime_epoch_current(&epoch));
            }
            return Ok(Route::Stale);
        };
        let Some((name, input)) = split_query(query) else {
            return Ok(if origin.is_some() || target.is_some() {
                Route::Stale
            } else {
                Route::NotHandled
            });
        };

        let command = match self.management.exact_runtime_command(appdata, &epoch, name) {
            Ok(command) => command,
            Err(super::management_macos::Error::Stale) => return Ok(Route::Stale),
            Err(_) => return Err(Error::Storage),
        };
        // Discovery must be published with Quicklinks and other launcher entries.
        let Some(command) = command else {
            if submit && !self.main_results_only() {
                if let Some((plugin, id, revision, required, binding_revision, window_flags)) = self.management
                    .launcher_window_command(appdata, &epoch, name).map_err(|_| Error::Storage)? {
                    if target.is_some_and(|entry|entry.plugin_id!=plugin || entry.command_id!=id || entry.binding_revision!=binding_revision || !current_binding(entry)) {
                        return Ok(Route::Stale);
                    }
                    if required && input.is_empty() || origin.as_ref().is_some_and(|o|
                        o.phase != CompletionPhase::Commit || o.plugin_id != plugin ||
                        o.command_id.as_deref().unwrap_or("default") != id) || !self.current(&admission, &epoch) {
                        return Ok(Route::Stale);
                    }
                    return Ok(Route::Window(panel::WindowLaunch::new(epoch, admission, plugin, id, revision, input, theme, window_flags)));
                }
            }
            return Ok(if origin.is_some() || target.is_some() {
                Route::Stale
            } else {
                Route::NotHandled
            });
        };
        if target.is_some_and(|entry| entry.plugin_id != command.plugin_id || entry.command_id != command.command_id ||
            entry.binding_revision != command.revision || name != command.name || !current_binding(entry)) {
            return Ok(Route::Stale);
        }
        if let Some(origin) = &origin {
            if origin.plugin_id != command.plugin_id
                || origin.command_id.as_deref().unwrap_or("default") != command.command_id
                || (origin.phase == CompletionPhase::Commit) != submit
            {
                return Ok(Route::Stale);
            }
        }
        if origin
            .as_ref()
            .is_some_and(|origin| origin.phase == CompletionPhase::Preview)
            || (command.input_required && input.is_empty())
            || (command.mode == PublicActivationMode::Submit
                && !submit
                && command.input_placeholder.is_some())
        {
            return Ok(self.publish_catalog(
                &admission,
                &epoch,
                invocation,
                sequence,
                Vec::new(),
                command.input_placeholder,
            ));
        }
        if command.mode == PublicActivationMode::Submit && !submit {
            return Ok(Route::NotHandled);
        }
        if !self.current(&admission, &epoch) {
            return Ok(Route::Stale);
        }
        self.run_command(appdata, &epoch, admission, invocation, sequence, command, input, submit, theme, None)
    }

    pub(crate) fn route_image(&self, appdata: &Path, invocation: u64, sequence: u64, theme: InvocationTheme,
        images: &crate::macos_launcher_image_session::Images, display: &str, plugin_id: &str, command_id: &str,
    ) -> Result<Route, Error> {
        if !self.available() { return Ok(Route::NotHandled); }
        let epoch = self.management.epoch().map_err(|_| Error::Unavailable)?;
        let Some(admission) = self.admit_query(invocation, sequence, &epoch) else { return Ok(Route::Stale); };
        let command = match self.management.image_runtime_command(appdata, &epoch, plugin_id, command_id) {
            Ok(command) => command,
            Err(super::management_macos::Error::Stale | super::management_macos::Error::Unsupported) => return Ok(Route::Stale),
            Err(_) => return Err(Error::Storage),
        };
        self.run_command(appdata, &epoch, admission, invocation, sequence, command, "", true, theme, Some((images, display)))
    }

    fn run_command(&self, appdata: &Path, epoch: &ManagementEpoch, admission: Arc<()>, invocation: u64, sequence: u64,
        command: super::management_macos::RuntimeCommand, input: &str, submit: bool, theme: InvocationTheme,
        image: Option<(&crate::macos_launcher_image_session::Images, &str)>,
    ) -> Result<Route, Error> {
        let number = NEXT_REQUEST
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Unavailable)?
            + 1;
        #[cfg(feature="macos-plugin-local-qa")]
        let trace=|point:&str|{if crate::local_launcher_smoke::active() && input=="QaReturn" {println!("{{\"returnRun\":\"{point}\"}}");}};
        #[cfg(not(feature="macos-plugin-local-qa"))]
        let trace=|_:&str|{};
        #[cfg(feature="macos-plugin-local-qa")]
        let wire_input_is_smoke = input == "QaReturn";
        trace("opening");
        let request_id = format!("public-request-{number:016x}");
        let deadline = Instant::now() + self.timeout.min(command.mode.request_timeout());
        let identity = Arc::new(());
        let mut active = None;
        #[cfg(test)]
        {
            let hook = self.before_open.lock().unwrap().take();
            if let Some(hook) = hook {
                hook();
            }
        }
        let opened = self.management.open_runtime(
            appdata,
            &epoch,
            &command,
            identity.clone(),
            &request_id,
            deadline,
            || self.current(&admission, &epoch),
            |installed| {
                let mut lane = self.lane.lock().map_err(|_| LifecycleError::Runtime)?;
                if !Arc::ptr_eq(&lane.admission, &admission)
                    || !self.management.runtime_epoch_current(&epoch)
                {
                    return Err(LifecycleError::Stale);
                }
                let mut owner = self
                    .publisher
                    .begin(
                        installed.binding().clone(),
                        &invocation.to_string(),
                        sequence,
                        installed
                            .clipboard_write_allowed()
                            .then_some(installed.command_id()),
                    )
                    .ok_or(LifecycleError::Stale)?;
                owner.icon_url = command.icon_url.clone();
                let run = Arc::new(ActiveRun {
                    identity: identity.clone(),
                    management_epoch: epoch.clone(),
                    binding: installed.binding().clone(),
                    publisher: self.publisher.clone(),
                    publication_owner: Arc::new(owner),
                    control: Arc::new(Control::default()),
                });
                let weak = Arc::downgrade(&run);
                if !run.binding.attach_service_retirement(Arc::new(move || {
                    if let Some(run) = weak.upgrade() { run.signal(); }
                })) { return Err(LifecycleError::Runtime); }
                lane.active = Some(run.clone());
                active = Some(run.clone());
                Ok(Box::new(move || {
                    run.signal();
                    run.wait_finished();
                    Ok(())
                }))
            },
        );
        let installed = match opened {
            Ok(value) => value,
            Err(error) => {
                if let Some(run) = active {
                    run.signal();
                    close_later(self.management.clone(), run.identity.clone());
                }
                return if matches!(error, super::management_macos::Error::Stale) {
                    trace("openStale");Ok(Route::Stale)
                } else {
                    Err(Error::Storage)
                };
            }
        };
        let run = active.ok_or(Error::Unavailable)?;
        if !self.current(&admission, &epoch) || !run.start(deadline) {
            trace("startStale");
            run.signal();
            close_later(self.management.clone(), identity);
            return Ok(Route::Stale);
        }
        let running = Running(run.clone());
        if !watch_deadline(run.clone(), self.management.clone(), deadline, self.transport.as_ref().is_some_and(|t| t.timeout_proof())) {
            drop(running);
            run.signal();
            close_later(self.management.clone(), identity);
            return Err(Error::Unavailable);
        }
        let command_context = (image.is_none() && (submit || installed.package().manifest().runtime.result_actions)).then(|| MainResultCommandContext {
            plugin_id: command.plugin_id.clone(),
            command_id: command.command_id.clone(),
            command_label: command.name.clone(),
            argument: input.into(),
        });
        let image = if let Some((images, id)) = image {
            match run.binding.attach_image(images, &invocation.to_string(), id) {
                Ok(descriptor) => Some(descriptor),
                Err(_) => {
                    drop(running);
                    run.signal();
                    close_later(self.management.clone(), identity);
                    return Ok(Route::Stale);
                }
            }
        } else { None };
        let wire = PluginInvocation {
            image,
            api_version: 1,
            command_id: (command.multi || installed.package().manifest().runtime.result_actions).then_some(command.command_id.clone()),
            request_id,
            input: input.into(),
            context: PluginInvocationEnvironment {
                platform: PluginInvocationPlatform::Macos,
                theme,
                invoked_at: crate::public_plugins::invoked_at_rfc3339(),
            },
        };
        let modules = match installed.package().runtime_modules() {
            Ok(modules) => modules,
            Err(_) => {
                drop(running);
                run.signal();
                close_later(self.management.clone(), identity);
                return Err(Error::Unavailable);
            }
        };
        let input = RuntimeInput {
            invocation: wire,
            modules,
            package: installed.package().clone(),
            binding: installed.binding().clone(),
            deadline,
        };
        trace("transport");
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.transport
                .as_ref()
                .unwrap()
                .run(input, Cancellation(run.control.clone()))
        }))
        .unwrap_or(Err(Error::Unavailable));
        // Lifecycle retirement may now drain, without waiting for publication or
        // requiring this worker to reacquire the management IO mutex.
        drop(running);
        if !self.current(&admission, &epoch) || run.control.cancelled.load(Ordering::Acquire) {
            #[cfg(feature="macos-plugin-local-qa")]
            if crate::local_launcher_smoke::active() && wire_input_is_smoke {
                let lane = self.lane.lock().unwrap();
                println!("{{\"returnRetirement\":true,\"sameInvocation\":{},\"sameSequence\":{},\"sameLane\":{},\"sameEpoch\":{},\"cancelled\":{}}}",
                    lane.invocation == Some(invocation), lane.sequence == sequence, Arc::ptr_eq(&lane.admission, &admission),
                    self.management.runtime_epoch_current(epoch), run.control.cancelled.load(Ordering::Acquire));
            }
            trace("retired");return Ok(Route::Stale);
        }
        if matches!(result, Err(Error::PluginTimeout)) {
            let _ = self.management.record_execution(&identity, &installed, false, || {
                !run.control.cancelled.load(Ordering::Acquire) && self.current(&admission, epoch) && timeout_proof_current(deadline)
            });
            run.signal();
            close_later(self.management.clone(), identity);
            return Err(Error::PluginTimeout);
        }
        if Instant::now() >= deadline {
            trace("deadline");run.signal();
            close_later(self.management.clone(), identity);
            return Ok(Route::Stale);
        }
        let record = |success| self.management.record_execution(&identity, &installed, success, || {
            !run.control.cancelled.load(Ordering::Acquire) && self.current(&admission, epoch) && Instant::now() < deadline
        });
        let terminal = match result {
            Ok(value) => value,
            Err(error) => {
                if error == Error::PluginExecution { let _ = record(false); }
                run.signal();
                close_later(self.management.clone(), identity);
                return Err(error);
            }
        };
        if installed.package().manifest().runtime.result_actions {
            let context=command_context.ok_or(Error::InvalidResult)?;
            let route=super::PublicPluginRoute{result_publication:None,plugin_id:context.plugin_id,command_id:context.command_id,
                command_label:context.command_label,input:context.argument,generation:installed.binding().context().plugin_generation,
                revision:command.revision,theme,icon_url:command.icon_url};
            let result=self.publish_actions(&run,&installed,route,&terminal.raw);
            match &result {
                Ok(Route::Published(_)) => { let _ = record(true); }
                Err(Error::InvalidResult) => { let _ = record(false); }
                _ => {}
            }
            if result.is_err(){run.signal();close_later(self.management.clone(),identity);}
            return result;
        }
        let prepared = match self
            .publisher
            .prepare(&run.publication_owner, &terminal.raw)
        {
            Ok(value) => value,
            Err(error) => {
                if error == MainCompletionError::InvalidResult { let _ = record(false); }
                run.signal();
                close_later(self.management.clone(), identity);
                if error == MainCompletionError::UnsupportedAction
                    && installed.package().manifest().permissions.contains(
                        &super::manifest::PublicPermission::ClipboardWrite,
                    )
                    && !installed.clipboard_write_allowed()
                {
                    return Err(Error::PermissionDenied);
                }
                return completion_error(error);
            }
        };
        match self.publisher.publish(&run.publication_owner, prepared) {
            Ok(Some(mut response)) => {
                let _ = record(true);
                response.replace_local_results = true;
                response.main_result_command = command_context;
                Ok(Route::Published(response))
            }
            Ok(None) => {trace("publicationStale");Ok(Route::Stale)},
            Err(error) => completion_error(error),
        }
    }

    fn publish_catalog(
        &self,
        admission: &Arc<()>,
        epoch: &ManagementEpoch,
        invocation: u64,
        sequence: u64,
        items: Vec<ResultItem>,
        hint: Option<String>,
    ) -> Route {
        let Ok(lane) = self.lane.lock() else {
            return Route::Stale;
        };
        if !Arc::ptr_eq(&lane.admission, admission) || !self.management.runtime_epoch_current(epoch)
        {
            return Route::Stale;
        }
        let Some(query) =
            self.registry
                .begin_query(QueryDomain::Plugin, &invocation.to_string(), sequence)
        else {
            return Route::Stale;
        };
        self.registry
            .publish_if_latest(
                query,
                items
                    .into_iter()
                    .map(|item| (item, None::<ResultAction>))
                    .collect(),
                || true,
                |id, items| {
                    let mut response = search_response(id, items);
                    response.replace_local_results = true;
                    response.command_hint = hint;
                    response
                },
            )
            .map_or(Route::Stale, Route::Published)
    }
}
impl RuntimeInvalidation for LauncherRuntime {
    fn invalidate_runtime(&self, retired: &ManagementEpoch) {
        self.expire_selection();
        let old = {
            let mut lane = self.lane.lock().unwrap();
            if lane
                .admission_epoch
                .as_ref()
                .is_some_and(|e| e.matches(retired))
            {
                lane.replace_admission();
                lane.admission_epoch = None;
            }
            if lane
                .active
                .as_ref()
                .is_some_and(|r| r.management_epoch.matches(retired))
            {
                lane.active.take()
            } else {
                None
            }
        };
        self.retire(old);
    }
}
impl Drop for LauncherRuntime {
    fn drop(&mut self) {
        self.invalidate_current();
    }
}
fn completion_error(error: MainCompletionError) -> Result<Route, Error> {
    match error {
        MainCompletionError::Expired => Ok(Route::Stale),
        MainCompletionError::UnsupportedAction => Err(Error::UnsupportedAction),
        MainCompletionError::InvalidResult => Err(Error::InvalidResult),
        _ => Err(Error::Unavailable),
    }
}
fn close_later(management: Arc<ManagementState>, owner: Arc<()>) {
    // Failure to create a cleanup thread never reopens admission. A subsequent
    // lifecycle operation still closes/drains the retained original request.
    let _ = std::thread::Builder::new()
        .name("plugin-runtime-retire".into())
        .spawn(move || {
            let _ = management.close_runtime(&owner);
        });
}
fn timeout_proof_current(deadline: Instant) -> bool {
    let now = Instant::now();
    now >= deadline && now < deadline + super::request_contract::TIMEOUT_PROOF_GRACE
}

fn watch_deadline(
    run: Arc<ActiveRun>,
    management: Arc<ManagementState>,
    deadline: Instant,
    proof: bool,
) -> bool {
    std::thread::Builder::new()
        .name("plugin-runtime-deadline".into())
        .spawn(move || {
            let mut state = run.control.state.lock().unwrap();
            loop {
                if state.finished || run.control.cancelled.load(Ordering::Acquire) {
                    return;
                }
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                let (next, wait) = run.control.changed.wait_timeout(state, remaining).unwrap();
                state = next;
                if wait.timed_out() {
                    break;
                }
            }
            drop(state);
            if proof {
                run.binding.revoke_admission();
                run.publisher.retire(&run.publication_owner);
                let end = deadline + super::request_contract::TIMEOUT_PROOF_GRACE;
                let state = run.control.state.lock().unwrap();
                let (state, _) = run.control.changed.wait_timeout_while(state,
                    end.saturating_duration_since(Instant::now()), |s| !s.finished && !run.control.cancelled.load(Ordering::Acquire)).unwrap();
                if state.finished || run.control.cancelled.load(Ordering::Acquire) { return; }
            }
            run.signal();
            close_later(management, run.identity.clone());
        })
        .is_ok()
}

fn split_query(query: &str) -> Option<(&str, &str)> {
    let command = query.trim().strip_prefix('/')?;
    let (name, input) = command
        .split_once(' ')
        .map_or((command, ""), |(name, input)| (name, input.trim()));
    // Host-owned names always retain priority, including currently gated panels.
    if input.len() > 64 * 1024
        || query.contains('\0')
        || name.is_empty()
        || host_command_names().any(|command| command == name)
    {
        return None;
    }
    Some((name, input))
}
#[cfg(test)]
#[path = "launcher_runtime_macos_tests.rs"]
mod tests;
