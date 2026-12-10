//! Public rows receive host-generated IDs. Raw action payloads, URLs and the
//! original text stay in the shared registry and are never accepted from IPC.
use super::super::lifecycle_macos::InstalledRequest;
use super::*;
use crate::public_plugins::{
    manifest::PublicPermission, result_action as action, PublicPluginRoute,
};

fn prepared(
    registry: &ResultRegistry,
    installed: &InstalledRequest,
    route: PublicPluginRoute,
    raw: &[u8],
) -> Result<crate::result_registry::PreparedResultActionSet, Error> {
    if raw.len() > 64 * 1024 || super::super::storage_document::validate_mac_json(raw).is_none() {
        return Err(Error::InvalidResult);
    }
    let value = serde_json::from_slice(raw).map_err(|_| Error::InvalidResult)?;
    let rows =
        action::parse(installed.binding().context(), value).map_err(|_| Error::InvalidResult)?;
    let required = action::ResultActionRequirements::rows(&rows);
    let granted = |permission| {
        installed.granted(permission)
            && installed
                .package()
                .manifest()
                .permissions
                .contains(&permission)
    };
    if required.terminate && !(granted(PublicPermission::ProcessList) && granted(PublicPermission::ProcessTerminate))
        || required.copy && !granted(PublicPermission::ClipboardWrite)
        || required.url && !granted(PublicPermission::UrlOpen)
        || required.paste && !granted(PublicPermission::ClipboardPaste)
    {
        return Err(Error::PermissionDenied);
    }
    registry
        .prepare_result_actions(route, rows)
        .ok_or(Error::Unavailable)
}
impl LauncherRuntime {
    pub(super) fn publish_actions(
        &self,
        run: &ActiveRun,
        installed: &InstalledRequest,
        route: PublicPluginRoute,
        raw: &[u8],
    ) -> Result<Route, Error> {
        let prepared = prepared(&self.registry, installed, route, raw)?;
        let binding = installed.binding();
        let ticket = binding
            .session()
            .prepare_completion(
                binding.endpoint(),
                binding.context(),
                &binding.context().request_id,
            )
            .map_err(|_| Error::Unavailable)?;
        let result = binding
            .session()
            .submit_completion(binding.endpoint(), ticket, || {
                self.publisher
                    .publish_actions(&run.publication_owner, prepared)
            })
            .map_err(|_| Error::Unavailable)?;
        Ok(match result {
            Some(mut response) => {
                response.replace_local_results = true;
                Route::Published(response)
            }
            None => Route::Stale,
        })
    }
}

use action::{
    PublicResultAction, ResultActionErrorCode as Code, ResultActionOrigin,
    ResultActionOutcome as Outcome,
};
type ActionResult<T> = std::result::Result<T, Code>;

impl LauncherRuntime {
    pub(crate) fn retire_actions(&self, id: &str) {
        self.registry.retire_result_actions(id);
    }

    pub(crate) fn paste_invocation(&self,request:&action::ExecuteResultActionRequest)->Option<u64> {
        let origin=self.registry.resolve_result_action(request).ok()?;
        matches!(origin.action,PublicResultAction::PasteText{..}).then(||origin.ticket.invocation_id().parse().ok()).flatten()
    }
    pub(crate) fn execute_action(
        &self, root: &Path, request: &action::ExecuteResultActionRequest,
        copy: impl FnOnce(&str, &mut dyn FnMut() -> bool) -> bool,
        open: impl FnOnce(&str, &mut dyn FnMut() -> bool) -> bool,
    ) -> Outcome {
        self.execute_with_paste(root,request,copy,open,|_,_,_|Err(Code::PasteTargetUnavailable))
    }
    pub(crate) fn execute_with_paste(
        &self,
        root: &Path,
        request: &action::ExecuteResultActionRequest,
        copy: impl FnOnce(&str, &mut dyn FnMut() -> bool) -> bool,
        open: impl FnOnce(&str, &mut dyn FnMut() -> bool) -> bool,
        paste: impl FnOnce(&str, &mut dyn FnMut() -> bool, &std::cell::OnceCell<crate::panel_effects::EffectLease>) -> ActionResult<()>,
    ) -> Outcome {
        if !self.available() {
            return Outcome::failed(Code::ActionUnavailable, false);
        }
        let origin = match self.registry.resolve_result_action(request) {
            Ok(value) => value,
            Err(e) => return Outcome::failed(e, false),
        };
        let Some(run) = self.lane.lock().ok().and_then(|lane| lane.active.clone()) else {
            return Outcome::failed(Code::StaleRequest, false);
        };
        if run.binding.context().plugin_id != origin.route.plugin_id
            || run.binding.context().plugin_generation != origin.route.generation
        {
            return Outcome::failed(Code::StaleRequest, false);
        }
        if matches!(origin.action, PublicResultAction::Runtime { .. }) {
            return self.runtime_action(root, &run, &origin);
        }
        if let Err(error) = self.management.result_action_owner(
            root,
            &run.management_epoch,
            &run.identity,
            &origin,
            |_| Ok(()),
        ) {
            return Outcome::failed(management_code(error), false);
        }
        let paste_lease = std::cell::OnceCell::new();
        let mut source_claimed = false;
        let mut admitted = None;
        let mut admit = || {
            if admitted.is_some() {
                return false;
            }
            admitted = Some(
                self.management
                    .result_action_owner(
                        root,
                        &run.management_epoch,
                        &run.identity,
                        &origin,
                        |_host| {
                            #[cfg(feature="macos-plugin-runtime-acceptance")]
                            let lease = if matches!(origin.action, PublicResultAction::PasteText { .. }) {
                                Some(self.management.paste_authority_at(_host.authority_revision())?)
                            } else { None };
                            #[cfg(not(feature="macos-plugin-runtime-acceptance"))]
                            let lease = None;
                            let claim = self.registry.claim_result_action(&origin, None);
                            source_claimed = claim.is_ok();
                            Ok(claim.map(|_| lease))
                        },
                    )
                    .map_err(management_code)
                    .and_then(|a| a)
                    .map(|lease| { if let Some(lease) = lease { let _ = paste_lease.set(lease); } }),
            );
            matches!(admitted, Some(Ok(())))
        };
        let (success, ok, error) = match &origin.action {
            PublicResultAction::TerminateProcess { target, force, .. } => {
                let result = crate::process_launcher::plugin::stop(target, *force, &mut admit);
                return match admitted {
                    Some(Err(code)) => Outcome::failed(code, source_claimed),
                    _ => crate::process_launcher::plugin::outcome(result, source_claimed),
                };
            }
            PublicResultAction::CopyText { text, .. } => (
                copy(text, &mut admit),
                Outcome::Copied,
                Code::ClipboardWriteFailed,
            ),
            PublicResultAction::OpenUrl { url, .. } => {
                let Ok(url) = action::validate_open_url(url) else {
                    return Outcome::failed(Code::UrlOpenFailed, false);
                };
                (
                    open(url.as_str(), &mut admit),
                    Outcome::UrlOpened,
                    Code::UrlOpenFailed,
                )
            }
            PublicResultAction::PasteText { text, .. } => {
                let result=paste(text,&mut admit,&paste_lease);
                (result.is_ok(),Outcome::PasteSent,result.err().unwrap_or(Code::PasteFailed))
            }
            _ => return Outcome::failed(Code::UnknownResult, false),
        };
        match admitted {
            Some(Ok(())) if success => ok,
            Some(Ok(())) => Outcome::failed(error, true),
            Some(Err(code)) => Outcome::failed(
                code,
                source_claimed || matches!(code, Code::ActionAlreadyExecuted | Code::ActionInProgress),
            ),
            None => Outcome::failed(error, false),
        }
    }

    fn runtime_action(
        &self,
        root: &Path,
        source: &ActiveRun,
        origin: &ResultActionOrigin,
    ) -> Outcome {
        let mut claimed = false;
        match self.run_selected_action(root, source, origin, &mut claimed) {
            Ok(response) => Outcome::ResultsUpdated { response },
            Err(code) => {
                if claimed {
                    self.registry.consume_result_action(origin);
                }
                Outcome::failed(code, claimed)
            }
        }
    }

    fn run_selected_action(
        &self,
        root: &Path,
        source: &ActiveRun,
        origin: &ResultActionOrigin,
        claimed: &mut bool,
    ) -> ActionResult<SearchResponse> {
        let PublicResultAction::Runtime {
            id: action_id,
            payload,
            ..
        } = &origin.action
        else {
            return Err(Code::UnknownResult);
        };
        let route = &origin.route;
        let serial = NEXT_REQUEST
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Code::ActionUnavailable)?
            + 1;
        let request_id = format!("public-request-{serial:016x}");
        let owner = Arc::new(());
        let control = Arc::new(Control {
            source: Some(origin.lease.clone()),
            ..Default::default()
        });
        let deadline = Instant::now() + self.timeout.min(Duration::from_secs(30));
        let mut claim_error = None;
        let installed = self
            .management
            .result_action_owner(
                root,
                &source.management_epoch,
                &source.identity,
                origin,
                |host| {
                    host.open_lane(
                        Some(super::super::lifecycle_macos::IndependentRequest::Inventory(owner.clone())),
                        &route.plugin_id,
                        &route.command_id,
                        &request_id,
                        deadline,
                        |installed| {
                            if let Err(error) = self.registry.claim_result_action(
                                origin,
                                Some(installed.binding().context().clone()),
                            ) {
                                claim_error = Some(error);
                                return Err(LifecycleError::Stale);
                            }
                            *claimed = true;
                            let stop = control.clone();
                            let binding = installed.binding().clone();
                            Ok(Box::new(move || {
                                stop.cancelled.store(true, Ordering::Release);
                                binding.revoke_admission();
                                let mut state = stop.state.lock().unwrap();
                                while state.started && !state.finished {
                                    state = stop.changed.wait(state).unwrap();
                                }
                                Ok(())
                            }))
                        },
                    )
                    .map_err(Into::into)
                },
            )
            .map_err(|e| claim_error.unwrap_or_else(|| management_code(e)))?;
        // Close by exact lane owner on every return, including a cancelled or late service reply.
        struct Close<'a>(&'a ManagementState, Arc<()>);
        impl Drop for Close<'_> {
            fn drop(&mut self) {
                let _ = self.0.close_runtime(&self.1);
            }
        }
        let _cleanup = Close(&self.management, owner.clone());
        let cancel = Cancellation(control.clone());
        {
            let mut state = control.state.lock().unwrap();
            if cancel.is_cancelled() {
                return Err(Code::ActionCancelled);
            }
            state.started = true;
        }
        struct Physical(Arc<Control>);
        impl Drop for Physical {
            fn drop(&mut self) {
                self.0.state.lock().unwrap().finished = true;
                self.0.changed.notify_all();
            }
        }
        let physical = Physical(control);
        let invocation = super::super::request_contract::PluginResultActionInvocation {
            api_version: 1,
            request_id,
            command_id: route.command_id.clone(),
            result_id: origin.business_result_id.clone(),
            action_id: action_id.clone(),
            payload: payload.clone(),
            input: route.input.clone(),
            context: PluginInvocationEnvironment {
                platform: PluginInvocationPlatform::Macos,
                theme: route.theme,
                invoked_at: crate::public_plugins::invoked_at_rfc3339(),
            },
        };
        let input = RuntimeInput {
            invocation,
            modules: installed
                .package()
                .runtime_modules()
                .map_err(|_| Code::ActionUnavailable)?,
            package: installed.package().clone(),
            binding: installed.binding().clone(),
            deadline,
        };
        let reply = self
            .transport
            .as_ref()
            .ok_or(Code::ActionUnavailable)?
            .action(input, cancel.clone());
        drop(physical);
        if cancel.is_cancelled() {
            return Err(Code::ActionCancelled);
        }
        if matches!(reply, Err(Error::PluginTimeout)) {
            let _ = self.management.record_execution(&owner, &installed, false, ||
                !cancel.is_cancelled() && self.management.runtime_epoch_current(&source.management_epoch) && timeout_proof_current(deadline));
        }
        if Instant::now() >= deadline {
            return Err(Code::ActionTimedOut);
        }
        let record = |success| self.management.record_execution(&owner, &installed, success, ||
            !cancel.is_cancelled() && Instant::now() < deadline && self.management.runtime_epoch_current(&source.management_epoch));
        let raw = reply.map_err(|error| {
            if error == Error::PluginExecution { let _ = record(false); }
            Code::ActionFailed
        })?.raw;
        let next = prepared(&self.registry, &installed, route.clone(), &raw)
            .map_err(|err| { if err == Error::InvalidResult { let _ = record(false); } Code::ActionInvalidResponse })?;
        let binding = installed.binding();
        let ticket = binding
            .session()
            .prepare_completion(
                binding.endpoint(),
                binding.context(),
                &binding.context().request_id,
            )
            .map_err(|_| Code::ActionCancelled)?;
        let published = self.management
            .result_action_owner(
                root,
                &source.management_epoch,
                &source.identity,
                origin,
                |host| {
                    let published = binding.session()
                        .submit_completion(binding.endpoint(), ticket, || {
                            self.registry.replace_result_actions(origin, next)
                        })
                        .ok().flatten();
                    if published.is_some() {
                        // Publication legitimately retires the old action source.
                        // Settle this exact completed request under the same inventory owner.
                        let _ = host.record_execution(&installed, true, Instant::now());
                    }
                    Ok(published)
                },
            )
            .map_err(management_code)?
            .ok_or(Code::ActionCancelled)?;
        Ok(published)
    }
}

fn management_code(error: super::super::management_macos::Error) -> Code {
    use super::super::management_macos::Error as E;
    match error {
        E::Busy => Code::ActionBusy,
        E::Stale => Code::StaleRequest,
        E::ConsentRequired => Code::PluginPermissionDenied,
        _ => Code::ActionUnavailable,
    }
}
