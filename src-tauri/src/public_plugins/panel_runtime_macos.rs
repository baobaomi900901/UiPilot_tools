//! One physical Panel action per document. Only the installed package's request
//! binding can service the sandboxed handler; content never submits a graph.
use super::*;
use crate::public_plugins::{
    content_json,
    request_contract::{valid_panel_action, PluginPanelActionInvocation},
    share_macos::Document,
};
use serde::Deserialize;
use serde_json::Value;

#[cfg(feature="macos-plugin-runtime-acceptance")]
#[path="launcher_panel_macos.rs"]
pub(crate) mod launcher;
fn outcome_current(fault: Option<Error>, deadline: Instant) -> bool {
    match fault {
        None | Some(Error::PluginExecution) => Instant::now() < deadline,
        Some(Error::PluginTimeout) => timeout_proof_current(deadline),
        Some(_) => false,
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::public_plugins) struct Action {
    request_id: String,
    action: String,
    payload: Value,
    #[serde(default)]
    image_id: Option<String>,
}
pub(in crate::public_plugins) struct Permit {
    control: Arc<Control>,
    binding: std::sync::OnceLock<RuntimeDataBinding>,
}
impl Permit {
    pub(in crate::public_plugins) fn cancel(&self) {
        self.control.cancelled.store(true, Ordering::Release);
        if let Some(binding) = self.binding.get() {
            binding.revoke_admission();
        }
        self.control.changed.notify_all();
    }
    fn drain(&self) {
        self.cancel();
        let mut state = self.control.state.lock().unwrap();
        while state.started && !state.finished {
            state = self.control.changed.wait(state).unwrap();
        }
    }
}
struct Physical(Arc<Control>);
impl Drop for Physical {
    fn drop(&mut self) {
        self.0.state.lock().unwrap().finished = true;
        self.0.changed.notify_all();
    }
}
pub(in crate::public_plugins) struct TargetInitialization {
    host: Arc<ManagementState>,
    root: std::path::PathBuf,
    epoch: ManagementEpoch,
    pub(in crate::public_plugins) opening: super::super::share_macos::Opening,
    pub(in crate::public_plugins) context: super::super::PluginRequestContext,
    pub(in crate::public_plugins) revision: u64,
    pub(in crate::public_plugins) theme: InvocationTheme,
    pub(in crate::public_plugins) invoked_at: String,
    pub(in crate::public_plugins) data: Value,
}
impl TargetInitialization {
    pub(in crate::public_plugins) fn attach(
        self,
        session: u64,
        authority: Arc<super::super::webview_audio_guard::WebViewGuardAuthority>,
        guard: super::super::webview_audio_guard::WebViewGuardHandle,
        history: Option<&Arc<crate::clipboard_history::MacHistory>>,
    ) -> Option<Document> {
        let doc = self
            .host
            .attach_guarded_panel(
                &self.root,
                &self.epoch,
                &self.context,
                self.revision,
                session,
                authority,
                guard,
                history,
                Some(&self.opening),
            )
            .ok()?;
        let mut panels = self.host.panels.lock().ok()?;
        if !panels.queue_update(
            &doc,
            &self.context,
            String::new(),
            self.theme,
            self.invoked_at.clone(),
            self.data.clone(),
        ) {
            panels.close_document(&doc);
            self.host.shares.lock().ok()?.document_closed(&doc);
            return None;
        }
        Some(doc)
    }
}
impl Drop for TargetInitialization {
    fn drop(&mut self) {
        if let Ok(mut shares) = self.host.shares.lock() {
            shares.abort_opening(&self.opening);
        }
    }
}
pub(super) enum CommandDocument<'a> {
    Selection(&'a Arc<()>,u64),
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    LauncherWindow(&'a WindowLaunch, &'a super::super::panel_native_macos::window::WindowDestination),
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    MountedPanel(&'a launcher::Submission),
    Share(&'a super::super::share_macos::Opening),
    Window { plugin: &'a str, command: &'a str, revision: u64 },
}
/// One explicit Window submission. The browser cannot construct or serialize this ticket.
pub(crate) struct WindowLaunch {
    window_flags: u8,
    #[cfg(feature="macos-plugin-local-qa")]
    pub(crate) hotkey_current:Option<Box<dyn Fn()->bool+Send+Sync>>,
    #[cfg(feature="macos-plugin-local-qa")]
    pub(super) timing: Option<(u64,u64)>,
    epoch: ManagementEpoch,
    admission: Arc<()>,
    plugin: String,
    command: String,
    revision: u64,
    input: String,
    theme: InvocationTheme,
}
impl std::fmt::Debug for WindowLaunch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("WindowLaunch") }
}
impl WindowLaunch {
    pub(super) fn new(epoch: ManagementEpoch, admission: Arc<()>, plugin: String, command: String,
        revision: u64, input: &str, theme: InvocationTheme, window_flags: u8) -> Self {
        Self { epoch, admission, plugin, command, revision, input: input.into(), theme, window_flags,
            #[cfg(feature="macos-plugin-local-qa")] hotkey_current:None,
            #[cfg(feature="macos-plugin-local-qa")] timing: None }
    }
    #[cfg(feature="macos-plugin-local-qa")]
    pub(crate) fn with_timing(mut self, received:Option<u64>, invocation:u64, sequence:u64) -> Self {
        if let Some(time)=received {
            crate::local_window_timing::at(time,"searchReceived",serde_json::json!({ "invocation":invocation,"sequence":sequence }));
            self.timing=Some((invocation,sequence));
        }
        self
    }

    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(in crate::public_plugins) fn initialize(self, runtime: &Arc<LauncherRuntime>, root: &Path,
        destination: &super::super::panel_native_macos::window::WindowDestination) -> Option<WindowInitialization> {
        #[cfg(feature="macos-plugin-local-qa")]
        if crate::local_launcher_smoke::active() {
            let lane = runtime.lane.lock().ok()?;
            println!("{{\"windowInit\":\"beforeCommand\",\"invocation\":{},\"admission\":{},\"epoch\":{},\"destination\":{}}}",
                lane.invocation.is_some(), Arc::ptr_eq(&lane.admission, &self.admission),
                runtime.management.runtime_epoch_current(&self.epoch), destination.current(&self.plugin));
        }
        #[cfg(feature="macos-plugin-local-qa")]
        if self.hotkey_current.as_ref().is_some_and(|current| !current()) {return None;}
        if !destination.current(&self.plugin) || !runtime.current(&self.admission, &self.epoch) { return None; }
        let (context, revision, invoked_at, data) = runtime.run_content_command(root, &self.epoch,
            CommandDocument::LauncherWindow(&self, destination), &self.input, self.theme)?;
        #[cfg(feature="macos-plugin-local-qa")]
        if crate::local_launcher_smoke::active() {
            let lane = runtime.lane.lock().ok()?;
            println!("{{\"windowInit\":\"afterCommand\",\"invocation\":{},\"admission\":{},\"epoch\":{},\"destination\":{}}}",
                lane.invocation.is_some(), Arc::ptr_eq(&lane.admission, &self.admission),
                runtime.management.runtime_epoch_current(&self.epoch), destination.current(&self.plugin));
        }
        if !destination.current(&self.plugin) || !runtime.current(&self.admission, &self.epoch) { return None; }
        let update = super::super::window_document_macos::WindowUpdate {
            request_id: context.request_id.clone(), input: self.input, platform:"macos",
            theme:self.theme, invoked_at, instance_number:1, data,
        };
        Some(WindowInitialization { host:runtime.management.clone(), root:root.into(),
            #[cfg(feature="macos-plugin-local-qa")] hotkey_current:self.hotkey_current,
            epoch:self.epoch, context, revision, update, origin: Some((Arc::downgrade(runtime),self.admission,destination.clone())) })
    }
}
pub(in crate::public_plugins) struct WindowInitialization {
    #[cfg(feature="macos-plugin-local-qa")]
    hotkey_current:Option<Box<dyn Fn()->bool+Send+Sync>>,
    host: Arc<ManagementState>,
    root: std::path::PathBuf,
    epoch: ManagementEpoch,
    context: super::super::PluginRequestContext,
    revision: u64,
    update: super::super::window_document_macos::WindowUpdate,
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    origin: Option<(std::sync::Weak<LauncherRuntime>,Arc<()>,super::super::panel_native_macos::window::WindowDestination)>,
}
impl WindowInitialization {
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    pub(in crate::public_plugins) fn shell_owner(&self) -> (&str,u64) {
        (&self.context.plugin_id,self.context.plugin_generation)
    }
    pub(in crate::public_plugins) fn attach(self, session:u64, authority:Arc<super::super::webview_audio_guard::WebViewGuardAuthority>,
        guard:super::super::webview_audio_guard::WebViewGuardHandle) -> Option<Arc<super::super::window_document_macos::WindowDocument>> {
        let commit = |swap: &mut dyn FnMut()| {
            #[cfg(feature="macos-plugin-runtime-acceptance")]
            if let Some((runtime, owner, destination)) = &self.origin {
                let Some(runtime) = runtime.upgrade() else { return false };
                let Ok(lane) = runtime.lane.lock() else { return false };
                #[cfg(feature="macos-plugin-local-qa")]
                if self.hotkey_current.as_ref().is_some_and(|current| !current()) {return false;}
                if !Arc::ptr_eq(&lane.admission, owner) || !runtime.management.runtime_epoch_current(&self.epoch)
                    || !destination.current(&self.context.plugin_id) || !destination.matches(session,&authority,&guard) { return false; }
                swap();
                return true;
            }
            swap();
            true
        };
        self.host.attach_guarded_window_if(&self.root,&self.epoch,&self.context,self.revision,
            session,authority.clone(),guard.clone(),self.update,commit).ok()
    }
}
#[derive(Clone, Copy)]
enum ActionDocument<'a> {
    Panel(&'a Document),
    Window(&'a super::super::window_document_macos::WindowDocument),
}
impl LauncherRuntime {
    /// Run the selected Panel command through the regular immutable package transport.
    /// Only the native owner can consume this initialization when attaching the target.
    pub(in crate::public_plugins) fn initialize_share_target(
        &self,
        root: &Path,
        epoch: &ManagementEpoch,
        opening: super::super::share_macos::Opening,
        theme: InvocationTheme,
    ) -> Option<TargetInitialization> {
        if let Some((context, revision, invoked_at, data)) = self.run_content_command(root,epoch,CommandDocument::Share(&opening),"",theme) {
            Some(TargetInitialization {
                host: self.management.clone(),
                root: root.to_owned(),
                epoch: epoch.clone(),
                opening,
                context,
                revision,
                theme,
                invoked_at,
                data,
            })
        } else {
            if let Ok(mut shares) = self.management.shares.lock() {
                shares.abort_opening(&opening);
            }
            None
        }
    }
    pub(super) fn run_content_command(&self, root:&Path, epoch:&ManagementEpoch, target:CommandDocument<'_>, input:&str, theme:InvocationTheme)
        -> Option<(super::super::PluginRequestContext,u64,String,Value)> {

            #[cfg(feature="macos-plugin-local-qa")]
            if matches!(target, CommandDocument::MountedPanel(_)) { crate::local_launcher_smoke::panel_timing("submit"); }
            #[cfg(feature="macos-plugin-local-qa")]
            let window_trace = matches!(target, CommandDocument::LauncherWindow(..)) && crate::local_launcher_smoke::active();
            #[cfg(feature="macos-plugin-local-qa")]
            let started = Instant::now();
            let transport = self.transport.as_ref().filter(|_| self.available())?;
            let number = NEXT_REQUEST
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .ok()?
                + 1;
            #[cfg(feature="macos-plugin-local-qa")]
            let _traced = match target {
                CommandDocument::LauncherWindow(ticket,_) => ticket.timing.map(|(invocation,sequence)| {
                    crate::local_window_timing::event("requestBound",serde_json::json!({ "invocation":invocation,"sequence":sequence,"request":number }));
                    crate::local_window_timing::Running::new(number)
                }),
                _ => None,
            };
            let id = format!("public-request-{number:016x}");
            let owner = Arc::new(());
            let permit = Arc::new(Permit {
                control: Arc::default(),
                binding: Default::default(),
            });
            let binding = |installed: &super::super::lifecycle_macos::InstalledRequest| -> Result<super::super::lifecycle_macos::Retirement,LifecycleError> {
                    permit
                        .binding
                        .set(installed.binding().clone())
                        .map_err(|_| LifecycleError::Runtime)?;
                    #[cfg(feature="macos-plugin-runtime-acceptance")]
                    if let CommandDocument::MountedPanel(submission)=target {
                        if !self.management.panels.lock().map_err(|_|LifecycleError::Runtime)?.bind_launcher_submission(submission,&permit) {
                            return Err(LifecycleError::Stale);
                        }
                    }
                    #[cfg(feature="macos-plugin-runtime-acceptance")]
                    if let CommandDocument::LauncherWindow(ticket, destination) = target {
                        let mut lane = self.lane.lock().map_err(|_| LifecycleError::Runtime)?;
                        if !Arc::ptr_eq(&lane.admission,&ticket.admission) || !destination.current(&ticket.plugin) { return Err(LifecycleError::Stale); }
                        lane.window = Some(Arc::downgrade(&permit));
                    }
                    let weak = Arc::downgrade(&permit);
                    if !installed
                        .binding()
                        .attach_service_retirement(Arc::new(move || {
                            if let Some(p) = weak.upgrade() {
                                p.cancel();
                            }
                        }))
                    {
                        return Err(LifecycleError::Runtime);
                    }
                    let weak = Arc::downgrade(&permit);
                    Ok(Box::new(move || {
                        if let Some(p) = weak.upgrade() {
                            p.drain();
                        }
                        Ok(())
                    }))
                };
            let (installed,revision,deadline) = match target {
                CommandDocument::Selection(owner_id,revision)=>self.management.open_selected_translation(root,epoch,revision,&id,owner.clone(),||self.selection_current(owner_id),binding),
                CommandDocument::Share(opening) => self.management.open_share_target(root,epoch,opening,&id,owner.clone(),binding),
                #[cfg(feature="macos-plugin-runtime-acceptance")]
                CommandDocument::MountedPanel(submission)=>self.management.open_launcher_panel_command(root,epoch,submission,&id,owner.clone(),binding),
                #[cfg(feature="macos-plugin-runtime-acceptance")]
                CommandDocument::LauncherWindow(ticket, _) => self.management.open_window_command(root,epoch,
                    &ticket.plugin,&ticket.command,ticket.revision,&id,owner.clone(),binding),
                CommandDocument::Window {plugin, command, revision} => self.management.open_window_command(root,epoch,plugin,command,revision,&id,owner.clone(),binding),
            }.inspect_err(|_e| {
                #[cfg(feature="macos-plugin-local-qa")]
                if window_trace { println!("{{\"windowInit\":\"bindingRejected\",\"reason\":\"{_e:?}\"}}"); }
            }).ok()?;
            #[cfg(feature="macos-plugin-local-qa")]
            if window_trace { println!("{{\"windowInit\":\"bindingReady\",\"elapsedUs\":{}}}", started.elapsed().as_micros()); }
            let invoked_at =
                crate::public_plugins::invoked_at_rfc3339();
            let fault = std::cell::Cell::new(None);
            let execute = || {
                #[cfg(feature="macos-plugin-runtime-acceptance")]
                if let CommandDocument::LauncherWindow(ticket, destination) = target {
                    #[cfg(feature="macos-plugin-local-qa")]
                    if ticket.hotkey_current.as_ref().is_some_and(|current| !current()) {return None;}
                    if !self.current(&ticket.admission, epoch) || !destination.current(&ticket.plugin) { return None; }
                }
                {
                    let mut state = permit.control.state.lock().ok()?;
                    if permit.control.cancelled.load(Ordering::Acquire)
                        || Instant::now() >= deadline
                    {
                        return None;
                    }
                    state.started = true;
                }
                let _physical = Physical(permit.control.clone());
                let package = installed.package().clone();
                let invocation = PluginInvocation {
                    api_version: 1,
                    request_id: id.clone(),
                    input: input.to_owned(),
                    image: None,
                    command_id: package
                        .manifest()
                        .legacy_command()
                        .is_none()
                        .then(|| match target { #[cfg(feature="macos-plugin-runtime-acceptance")] CommandDocument::MountedPanel(sub)=>sub.command.command.clone(), #[cfg(feature="macos-plugin-runtime-acceptance")] CommandDocument::LauncherWindow(ticket, _)=>ticket.command.clone(), CommandDocument::Selection(..)=>"default".into(), CommandDocument::Share(o) => o.command_id.clone(), CommandDocument::Window {command,..} => command.to_owned() }),
                    context: PluginInvocationEnvironment {
                        platform: PluginInvocationPlatform::Macos,
                        theme,
                        invoked_at: invoked_at.clone(),
                    },
                };
                let modules = package.runtime_modules().ok()?;
            #[cfg(feature="macos-plugin-local-qa")]
            if matches!(target, CommandDocument::MountedPanel(_)) { crate::local_launcher_smoke::panel_timing("transportStart"); }
                #[cfg(feature="macos-plugin-local-qa")]
                if window_trace { println!("{{\"windowInit\":\"transportStart\",\"elapsedUs\":{}}}", started.elapsed().as_micros()); }
                let reply = transport
                    .run(
                        RuntimeInput {
                            invocation,
                            package,
                            modules,
                            binding: installed.binding().clone(),
                            deadline,
                        },
                        Cancellation(permit.control.clone()),
                    )
                    .inspect_err(|error| fault.set(Some(*error)))
                    .ok()?;
            #[cfg(feature="macos-plugin-local-qa")]
            if matches!(target, CommandDocument::MountedPanel(_)) { crate::local_launcher_smoke::panel_timing("transportDone"); }
                // A proved terminal reply is now the plugin's output. Every
                // remaining rejection here is a response-contract violation.
                fault.set(Some(Error::PluginExecution));
                let response: Value = serde_json::from_slice(&reply.raw).ok()?;
                if !content_json::valid_json(&response)
                    || response.as_object()?.len() != 2
                    || response.get("requestId")?.as_str()? != id
                {
                    return None;
                }
                let data = response.get("data")?.clone();
                fault.set(None);
                Some(data)
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(execute))
                .ok()
                .flatten();
            let current = || !permit.control.cancelled.load(Ordering::Acquire)
                && self.management.runtime_epoch_current(epoch) && outcome_current(fault.get(), deadline);
            let recorded = current() && (result.is_some() || fault.get().is_some())
                && self.management.record_execution(&owner, &installed, result.is_some(), current).is_ok();
            let valid = recorded && current();
            #[cfg(feature="macos-plugin-local-qa")]
            if window_trace {
                println!("{{\"windowInit\":\"execution\",\"elapsedUs\":{},\"data\":{},\"fault\":\"{:?}\",\"recorded\":{},\"cancelled\":{},\"deadlineExpired\":{},\"epoch\":{}}}",
                    started.elapsed().as_micros(),result.is_some(),fault.get(),recorded,
                    permit.control.cancelled.load(Ordering::Acquire),Instant::now()>=deadline,self.management.runtime_epoch_current(epoch));
            }
            self.management.close_runtime(&owner).ok()?;
            if !valid || !self.management.runtime_epoch_current(epoch) {
                return None;
            }
            if let CommandDocument::Share(opening) = target {
                self.management.shares.lock().ok()?.opening_deadline(opening,revision,Instant::now())?;
            }
            #[cfg(feature="macos-plugin-local-qa")]
            if matches!(target, CommandDocument::MountedPanel(_)) { crate::local_launcher_smoke::panel_timing("commandDone"); }
            Some((
                installed.binding().context().clone(),
                revision,
                invoked_at,
                result?,
            ))
    }
    pub(in crate::public_plugins) fn initialize_window(&self, root:&Path, epoch:&ManagementEpoch, plugin:&str, command:&str, revision:u64, input:&str,
        theme:InvocationTheme, instance_number:u8) -> Option<WindowInitialization> {
        if input.len() > 65536 || instance_number != 1 { return None; }
        let (context, revision, invoked_at, data) = self.run_content_command(root,epoch,CommandDocument::Window {plugin,command,revision},input,theme)?;
        let update = super::super::window_document_macos::WindowUpdate {
            request_id:context.request_id.clone(), input:input.to_owned(), platform:"macos", theme, invoked_at, instance_number, data,
        };
        Some(WindowInitialization {host:self.management.clone(),root:root.to_owned(),epoch:epoch.clone(),context,revision,update, #[cfg(feature="macos-plugin-local-qa")] hotkey_current:None, #[cfg(feature="macos-plugin-runtime-acceptance")] origin:None})
    }
    pub(in crate::public_plugins) fn panel_action(
        &self,
        doc: &Document,
        input: Action,
    ) -> Result<Value, &'static str> {
        self.content_action(ActionDocument::Panel(doc), input)
    }
    pub(in crate::public_plugins) fn window_action(&self, doc: &super::super::window_document_macos::WindowDocument, input: Action) -> Result<Value, &'static str> {
        if input.image_id.is_some() { return Err("InvalidWindowRequestError"); }
        self.content_action(ActionDocument::Window(doc), input).map_err(|e| match e {
            "InvalidPanelRequestError" => "InvalidWindowRequestError",
            "PanelRequestCancelledError" => "WindowRequestCancelledError",
            "PanelRequestTimeoutError" => "WindowRequestTimeoutError",
            "InvalidPanelResponseError" => "InvalidWindowResponseError",
            "ExpiredPanelSession" => "ExpiredWindowSessionError",
            other => other,
        })
    }
    fn content_action(&self, doc: ActionDocument<'_>, input: Action) -> Result<Value, &'static str> {
        let transport = self
            .transport
            .as_ref()
            .filter(|_| self.available())
            .ok_or("ExpiredPanelSession")?;
        if !valid_panel_action(&input.action)
            || !content_json::valid_json(&input.payload)
            || input
                .image_id
                .as_ref()
                .is_some_and(|id| id.is_empty() || id.len() > 512 || id.contains('\0'))
        {
            return Err("InvalidPanelRequestError");
        }
        let permit = Arc::new(Permit {
            control: Arc::default(),
            binding: Default::default(),
        });
        let ((plugin, generation, revision, theme), images) = match doc {
          ActionDocument::Panel(doc) => {
            let mut panels = self
                .management
                .panels
                .lock()
                .map_err(|_| "ExpiredPanelSession")?;
            (
                panels.begin_action(doc, &input.request_id, &permit)?,
                panels.images(doc),
            )
          }
          ActionDocument::Window(doc) => {
              doc.begin_action(&input.request_id, &permit)?;
              ((doc.context.plugin_id.clone(),doc.context.plugin_generation,doc.revision,doc.theme),None)
          }
        };
        if input
            .image_id
            .as_ref()
            .is_some_and(|id| images.as_ref().is_none_or(|current| !current.matches(id)))
        {
            return Err("PanelRequestCancelledError");
        }
        let number = NEXT_REQUEST
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| "ExpiredPanelSession")?
            + 1;
        let request = format!("public-request-{number:016x}");
        let deadline = Instant::now() + Duration::from_secs(30);
        let owner = Arc::new(());
        let receipt = self
            .management
            .open_content_runtime(
                matches!(doc,ActionDocument::Window(_)),
                &plugin,
                generation,
                revision,
                owner.clone(),
                &request,
                deadline,
                || !permit.control.cancelled.load(Ordering::Acquire),
                |installed| {
                    if permit.control.cancelled.load(Ordering::Acquire) {
                        return Err(LifecycleError::Stale);
                    }
                    let binding = installed.binding();
                    permit
                        .binding
                        .set(binding.clone())
                        .map_err(|_| LifecycleError::Runtime)?;
                    let weak = Arc::downgrade(&permit);
                    if !binding.attach_service_retirement(Arc::new(move || {
                        if let Some(p) = weak.upgrade() {
                            p.cancel();
                        }
                    })) {
                        return Err(LifecycleError::Runtime);
                    }
                    let weak = Arc::downgrade(&permit);
                    Ok(Box::new(move || {
                        if let Some(p) = weak.upgrade() {
                            p.drain();
                        }
                        Ok(())
                    }))
                },
            )
            .map_err(|error| if matches!(error, super::super::management_macos::Error::Busy) { "WindowRequestBusyError" } else { "ExpiredPanelSession" })?;
        let fault = std::cell::Cell::new(None);
        let run = || {
            let binding = receipt.binding();
            let image = if let Some(id) = input.image_id.as_ref() {
                let images = images.as_ref().ok_or("InvalidPanelRequestError")?;
                Some(
                    binding
                        .attach_image(&images.images, &images.owner, id)
                        .map_err(|_| "PanelRequestCancelledError")?,
                )
            } else {
                None
            };
            {
                let mut state = permit.control.state.lock().unwrap();
                if permit.control.cancelled.load(Ordering::Acquire) {
                    return Err("PanelRequestCancelledError");
                }
                state.started = true;
            }
            let _physical = Physical(permit.control.clone());
            let invocation = PluginPanelActionInvocation {
                api_version: 1,
                request_id: request.clone(),
                action: input.action,
                payload: input.payload,
                image,
                context: PluginInvocationEnvironment {
                    platform: PluginInvocationPlatform::Macos,
                    theme,
                    invoked_at: crate::public_plugins::invoked_at_rfc3339(),
                },
            };
            let package = receipt.package().clone();
            let modules = package
                .runtime_modules()
                .map_err(|_| "InvalidPanelResponseError")?;
            let call = RuntimeInput {
                    invocation,
                    package,
                    modules,
                    binding: binding.clone(),
                    deadline,
                };
            let cancel = Cancellation(permit.control.clone());
            let result = match doc {
                ActionDocument::Panel(_) => transport.panel(call,cancel),
                ActionDocument::Window(_) => transport.window(call,cancel),
            };
            if permit.control.cancelled.load(Ordering::Acquire) {
                return Err("PanelRequestCancelledError");
            }
            if let Err(error) = &result { fault.set(Some(*error)); }
            if Instant::now() >= deadline {
                return Err("PanelRequestTimeoutError");
            }
            let envelope: Value =
                serde_json::from_slice(&result.map_err(|_| "InvalidPanelResponseError")?.raw)
                    .map_err(|_| "InvalidPanelResponseError")?;
            if !content_json::valid_json(&envelope)
                || envelope.as_object().is_none_or(|o| o.len() != 2)
                || envelope.get("requestId").and_then(Value::as_str) != Some(&request)
            {
                return Err("InvalidPanelResponseError");
            }
            envelope
                .get("data")
                .cloned()
                .ok_or("InvalidPanelResponseError")
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
            .unwrap_or(Err("InvalidPanelResponseError"));
        // Drain the service before releasing the physical slot. A late result cannot
        // be published into another update or after the document is gone.
        let current = || !permit.control.cancelled.load(Ordering::Acquire)
            && match doc {
                ActionDocument::Panel(doc) => self.management.panels.lock().is_ok_and(|p| p.settled(doc, &input.request_id)),
                ActionDocument::Window(doc) => doc.active() && doc.context.request_id == input.request_id,
            };
        let mut valid = current();
        if valid && (result.is_ok() || fault.get().is_some()) {
            let recorded = self.management.record_execution(&owner, &receipt, result.is_ok(), || current() && outcome_current(fault.get(), deadline));
            if result.is_ok() { valid = recorded.is_ok() && current(); }
        }
        self.management
            .close_runtime(&owner)
            .map_err(|_| "ExpiredPanelSession")?;
        if !valid {
            return Err("PanelRequestCancelledError");
        }
        result
    }
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[path = "launcher_window_transfer_macos.rs"]
pub(crate) mod transfer;
