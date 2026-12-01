//! Two-phase launcher Panel activation. Mounting binds an installed document;
//! onCommand is admitted only for an explicit submission to that exact document.
use super::*;
use crate::public_plugins::{
    manifest::PanelHostKeyDeclaration, panel_native_macos::PanelDestination,
};

#[derive(Clone)]
pub(in crate::public_plugins) struct PanelCommand {
    pub(in crate::public_plugins) plugin: String,
    pub(in crate::public_plugins) command: String,
    pub(in crate::public_plugins) public_revision: u64,
    pub(in crate::public_plugins) revision: u64,
    pub(in crate::public_plugins) generation: u64,
    pub(in crate::public_plugins) name: String,
    pub(in crate::public_plugins) placeholder: Option<String>,
    pub(in crate::public_plugins) keys: Vec<PanelHostKeyDeclaration>,
    pub(in crate::public_plugins) required: bool,
    pub(in crate::public_plugins) runtime_actions: bool,
    pub(in crate::public_plugins) clipboard: bool,
    pub(in crate::public_plugins) speech: bool,
    pub(in crate::public_plugins) images: bool,
    pub(in crate::public_plugins) share_source: bool,
    pub(in crate::public_plugins) share_receiver: bool,
}
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PanelIdentity {
    pub(crate) session_epoch: String,
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    #[serde(skip_serializing_if="Option::is_none")]
    pub(crate) selection_text: Option<String>,
    plugin_id: String,
    command_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_placeholder: Option<String>,
    host_keys: Vec<PanelHostKeyDeclaration>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_capabilities: Option<[&'static str; 1]>,
}
impl PanelCommand {
    pub(in crate::public_plugins) fn identity(&self, session: u64) -> PanelIdentity {
        PanelIdentity {
            session_epoch: session.to_string(),
            #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
            selection_text: None,
            plugin_id: self.plugin.clone(),
            command_label: self.name.clone(),
            input_placeholder: self.placeholder.clone(),
            host_keys: self.keys.clone(),
            input_capabilities: self.images.then_some(["image.ocr"]),
        }
    }
}
pub(crate) struct PanelLaunch {
    hotkey_current: Option<Box<dyn Fn()->bool + Send + Sync>>,
    pub(in crate::public_plugins) command: PanelCommand,
    admission: Arc<()>,
    epoch: ManagementEpoch,
    source: crate::result_registry::ExecutionTicket,
}
impl PanelLaunch {
    pub(crate) fn bind_hotkey(&mut self, entry:&crate::macos_host::command_hotkeys::Entry,current:impl Fn()->bool+Send+Sync+'static)->bool {
        if entry.plugin_id!=self.command.plugin || entry.command_id!=self.command.command ||
            entry.binding_revision!=self.command.revision.to_string() || !current() {return false}
        self.hotkey_current=Some(Box::new(current));
        true
    }
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    pub(crate) fn translation_revision(&self) -> Option<u64> {
        (self.command.plugin=="com.uipilot.translate" && self.command.command=="default").then_some(self.command.revision)
    }
    pub(crate) fn accepts_images(&self) -> bool { self.command.images }
}
impl LauncherRuntime {
    pub(crate) fn prepare_panel(
        &self,
        root: &Path,
        invocation: u64,
        sequence: u64,
        plugin: &str,
        command: &str,
        input: &str,
        request: &str,
        result: &str,
    ) -> Option<PanelLaunch> {
        if !self.available() || input.len() > 65536 || input.contains('\0') {
            return None;
        }
        let (action, source) = self.registry.resolve_with_ticket(request, result).ok()?;
        let crate::result_registry::ResultAction::MacPanelEntry {
            plugin: row_plugin,
            command: row_command,
            argument,
            revision,
        } = action
        else {
            return None;
        };
        if row_plugin != plugin
            || row_command != command
            || argument != input
            || source.invocation_id() != invocation.to_string()
        {
            return None;
        }
        let epoch = self.management.epoch().ok()?;
        let admission = {
            let lane = self.lane.lock().ok()?;
            if lane.invocation != Some(invocation)
                || lane.sequence != sequence
                || !lane
                    .admission_epoch
                    .as_ref()
                    .is_some_and(|e| e.matches(&epoch))
            {
                return None;
            }
            lane.admission.clone()
        };
        let command = self
            .management
            .launcher_panel_command(root, &epoch, plugin, command)
            .ok()??;
        if command.public_revision != revision
            || command.required && input.trim().is_empty()
            || !self.current(&admission, &epoch)
        {
            return None;
        }
        Some(PanelLaunch {
            hotkey_current:None,
            command,
            admission,
            epoch,
            source,
        })
    }
    pub(in crate::public_plugins) fn mount_panel(
        &self,
        root: &Path,
        ticket: PanelLaunch,
        destination: &PanelDestination,
    ) -> Option<(Document, PanelIdentity)> {
        let command = ticket.command;
        if !destination.current(&command.plugin) {
            return None;
        }
        let session = destination.session;
        let identity = command.identity(session);
        let (authority, guard) = destination.binding();
        let doc = self
            .management
            .mount_launcher_panel(
                root,
                &ticket.epoch,
                &command,
                session,
                authority,
                guard,
                |commit| {
                    let Ok(lane) = self.lane.lock() else {
                        return false;
                    };
                    if !Arc::ptr_eq(&lane.admission, &ticket.admission)
                        || !self.management.runtime_epoch_current(&ticket.epoch)
                        || !destination.current(&command.plugin) || ticket.hotkey_current.as_ref().is_some_and(|current|!current())
                    {
                        return false;
                    }
                    self.registry
                        .with_current_panel_entry(&ticket.source, commit)
                },
            )
            .ok()?;
        Some((doc, identity))
    }
    pub(crate) fn submit_mounted_panel(
        &self,
        root: &Path,
        session: u64,
        intent: u64,
        input: &str,
        theme: InvocationTheme,
    ) -> Option<(PanelIdentity, String)> {
        if !self.available() || input.len() > 65536 || input.contains('\0') {
            return None;
        }
        let epoch = self.management.epoch().ok()?;
        let submission = self
            .management
            .panels
            .lock()
            .ok()?
            .reserve_launcher_submission(session, intent, input)?;
        let (context, _, invoked_at, data) = self.run_content_command(
            root,
            &epoch,
            CommandDocument::MountedPanel(&submission),
            input,
            theme,
        )?;
        let mut panels = self.management.panels.lock().ok()?;
        if !panels.submission_current(&submission)
            || !panels.queue_update(
                &submission.doc,
                &context,
                input.into(),
                theme,
                invoked_at,
                data,
            )
        {
            return None;
        }
        #[cfg(feature="macos-plugin-local-qa")]
        crate::local_launcher_smoke::panel_timing("updateQueued");
        Some((submission.command.identity(session), context.request_id))
    }
}

pub(in crate::public_plugins) struct Submission {
    pub(in crate::public_plugins) doc: Document,
    pub(in crate::public_plugins) command: PanelCommand,
    pub(in crate::public_plugins) intent: u64,
}
