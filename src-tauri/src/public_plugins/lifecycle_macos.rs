//! Internal installed-package lifecycle. No production loader, RPC or OS grants.
//! One atomic inventory is authoritative for code, settings and consent.
use super::{
    manifest::{PublicPermission, PublicPlatform, PublicPluginHost},
    official_origin::InstallOrigin,
    package_macos::{restore_snapshot, VerifiedPackage},
    private_file_macos::{FileError, FileKind, PrivateFile, PrivateRoot},
    request_contract::PluginRequestContext,
    runtime_data_macos::{DataReply, DataRuntimeError, NetworkAccess, RuntimeDataBinding, RuntimeDataHost},
    settings_values::{reconcile_settings, validate_updates},
    storage_document::{validate_mac_json, STORAGE_QUOTA_BYTES},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const OWNER: &str = "com.uipilot.inventory";
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LifecycleError {
    InvalidPackage,
    CleanupPending,
    InvalidState,
    Stale,
    ConsentRequired,
    NotInstalled,
    Disabled,
    InvalidSetting,
    InvalidCommand,
    CommandConflict,
    Capacity,
    Storage,
    FavoriteNotSaved,
    CommitUncertain,
    Runtime,
    Busy,
}
pub(crate) type Retirement = Box<dyn FnOnce() -> std::result::Result<(), DataRuntimeError> + Send>;
type Result<T> = std::result::Result<T, LifecycleError>;
/// Host preferences are keyed by immutable command ID, never display name.
#[derive(Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CommandPreference {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) hotkey: Option<String>,
    pub(crate) name_override: Option<String>,
    pub(crate) favorite: bool,
}
impl CommandPreference {
    pub(crate) fn name<'a>(&'a self, default: &'a str) -> &'a str {
        self.name_override.as_deref().unwrap_or(default)
    }
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
enum CredentialGrant {
    Tuples(Vec<super::manifest::PluginNetworkCredential>),
    Invalid(Value),
}
impl Default for CredentialGrant {
    fn default() -> Self { Self::Tuples(Vec::new()) }
}
impl CredentialGrant {
    fn approved(package: &VerifiedPackage, grants: &BTreeSet<PublicPermission>) -> Self {
        Self::Tuples(if grants.contains(&PublicPermission::NetworkHttps) {
            package.manifest().network.as_ref().and_then(|n| n.credentials.clone()).unwrap_or_default()
        } else { Vec::new() })
    }
    fn tuples(&self) -> &[super::manifest::PluginNetworkCredential] {
        match self { Self::Tuples(values) => values, Self::Invalid(_) => &[] }
    }
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InstalledDocument {
    #[serde(default, skip_serializing_if = "InstallOrigin::legacy")]
    origin: InstallOrigin,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cleanup_pending: bool,
    package: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fault: Option<super::PublicPluginFault>,
    enabled: bool,
    grants: BTreeSet<PublicPermission>,
    #[serde(default)]
    network_credentials_grant: CredentialGrant,
    generation: u64,
    settings: BTreeMap<String, Value>,
    #[serde(default)]
    commands: BTreeMap<String, CommandPreference>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Inventory {
    schema: u32,
    revision: u64,
    next_generation: u64,
    plugins: BTreeMap<String, InstalledDocument>,
    // Exact addresses only, never secret values. Retained after a manifest
    // removes a field or the user removes an installation while retaining data.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    secret_keys: BTreeMap<String, BTreeSet<String>>,
}
impl Default for Inventory {
    fn default() -> Self {
        Self {
            schema: 1,
            revision: 0,
            next_generation: 0,
            plugins: BTreeMap::new(),
            secret_keys: BTreeMap::new(),
        }
    }
}
/// Host-issued, single-consumption consent token. Never deserialized from RPC.
pub(crate) struct PreparedInstall {
    pub(super) origin: InstallOrigin,
    owner: Arc<()>,
    revision: u64,
    expires: Instant,
    package: VerifiedPackage,
    required: BTreeSet<PublicPermission>,
}
impl PreparedInstall {
    pub(crate) fn required_permissions(&self) -> &BTreeSet<PublicPermission> {
        &self.required
    }
    pub(crate) fn package(&self) -> &VerifiedPackage {
        &self.package
    }
}
#[derive(Clone)]
pub(crate) struct InstalledRequest {
    binding: RuntimeDataBinding,
    package: VerifiedPackage,
    command_id: String,
    outcome_taken: Arc<std::sync::atomic::AtomicBool>,
    grants: BTreeSet<PublicPermission>,
}
impl InstalledRequest {
    pub(super) fn granted(&self, permission:PublicPermission) -> bool { self.grants.contains(&permission) }
    pub(crate) fn binding(&self) -> &RuntimeDataBinding {
        &self.binding
    }
    pub(crate) fn package(&self) -> &VerifiedPackage {
        &self.package
    }
    pub(crate) fn command_id(&self) -> &str {
        &self.command_id
    }
    pub(crate) fn clipboard_write_allowed(&self) -> bool {
        self.grants.contains(&PublicPermission::ClipboardWrite)
            && self
                .package
                .manifest()
                .permissions
                .contains(&PublicPermission::ClipboardWrite)
    }
    /// Internal Host admission only. The trusted effect is never supplied by a
    /// child. This does not implement a clipboard service or enable copy rows.
    pub(crate) fn permission_call(
        &self,
        context: &PluginRequestContext,
        call_id: u64,
        permission: PublicPermission,
        effect: impl FnOnce() -> std::result::Result<Value, DataRuntimeError>,
    ) -> std::result::Result<DataReply, DataRuntimeError> {
        let call = self
            .binding
            .session()
            .begin_call(self.binding.endpoint(), context, call_id)
            .map_err(|_| DataRuntimeError::InvalidContext)?;
        let result = if self.grants.contains(&permission)
            && permission == PublicPermission::ClipboardWrite
        {
            effect()
        } else {
            Err(DataRuntimeError::InvalidOperation)
        };
        let permit = self
            .binding
            .session()
            .begin_reply(self.binding.endpoint(), call)
            .map_err(|_| DataRuntimeError::InvalidContext)?;
        Ok(DataReply { result, permit })
    }
}

pub(crate) struct InstalledView {
    pub(super) generation:u64,
    pub(super) fault: Option<super::PublicPluginFault>,
    pub(crate) icon_url: Option<String>,
    pub(crate) cleanup_pending: bool,
    pub(crate) manifest: super::manifest::PublicManifestV1,
    pub(crate) enabled: bool,
    pub(crate) grants: BTreeSet<PublicPermission>,
    pub(crate) settings: BTreeMap<String, Value>,
    pub(crate) commands: BTreeMap<String, CommandPreference>,
}

#[derive(Clone)]
pub(super) enum IndependentRequest {
    Inventory(Arc<()>),
    ConfirmedWindow(Arc<()>, u64),
}
impl IndependentRequest {
    fn owner(&self) -> &Arc<()> {
        match self { Self::Inventory(owner) | Self::ConfirmedWindow(owner, _) => owner }
    }
}

pub(crate) struct MacPluginLifecycle {
    authority_revision: u64,
    #[cfg(test)]
    fixture_packages: BTreeMap<String, VerifiedPackage>,
    root: PrivateRoot,
    file: PrivateFile,
    raw: Option<Vec<u8>>,
    document: Inventory,
    packages: BTreeMap<String, VerifiedPackage>,
    owner: Arc<()>,
    runtime: Option<RuntimeDataHost>,
    runtime_faults: BTreeMap<String, std::collections::VecDeque<Instant>>,
    window_documents: BTreeMap<String, std::sync::Weak<super::window_document_macos::WindowDocument>>,
    window_lanes: BTreeMap<String,(IndependentRequest,RuntimeDataHost,Retirement)>,
    retirement: Option<Retirement>,
    window_storage: BTreeMap<String,Vec<std::sync::Weak<super::storage::WindowStorage>>>,
}
impl MacPluginLifecycle {
    pub(crate) fn load(inventory: &Path, storage: &Path, settings: &Path) -> Result<Self> {
        let root = PrivateRoot::open(inventory).map_err(file_error)?;
        let mut file = PrivateFile::open_kind(&root, OWNER, true, FileKind::Lifecycle)
            .map_err(file_error)?
            .ok_or(LifecycleError::Storage)?;
        let mut raw = file.read(&root).map_err(file_error)?;
        let mut document = match &raw {
            None => Inventory::default(),
            Some(bytes) => {
                if bytes.len() > STORAGE_QUOTA_BYTES {
                    return Err(LifecycleError::Capacity);
                }
                validate_mac_json(bytes).ok_or(LifecycleError::InvalidState)?;
                serde_json::from_slice(bytes).map_err(|_| LifecycleError::InvalidState)?
            }
        };
        let packages = validate(&document)?;
        // Only publish a recovered inventory after revocation is durable. Old
        // host-only grants carry an empty tuple set and remain valid for plain HTTPS.
        let mut repaired = false;
        for (id, entry) in &mut document.plugins {
            if entry.network_credentials_grant != CredentialGrant::approved(&packages[id], &entry.grants) {
                entry.grants.remove(&PublicPermission::NetworkHttps);
                entry.network_credentials_grant = CredentialGrant::default();
                document.revision = document.revision.checked_add(1).ok_or(LifecycleError::Capacity)?;
                document.next_generation = document.revision;
                entry.generation = document.revision;
                repaired = true;
            }
        }
        if repaired {
            let bytes = serde_json::to_vec(&document).map_err(|_| LifecycleError::Capacity)?;
            if bytes.len() > STORAGE_QUOTA_BYTES { return Err(LifecycleError::Capacity); }
            file.commit(&root, raw.as_deref(), &bytes).map_err(file_error)?;
            raw = Some(bytes);
        }
        let runtime =
            RuntimeDataHost::load(storage, settings).map_err(|_| LifecycleError::Runtime)?;
        Ok(Self {
            root,
            file,
            raw,
            authority_revision: document.revision,
            document,
            packages,
            owner: Arc::new(()),
            runtime: Some(runtime),
            #[cfg(test)]
            fixture_packages: Default::default(),
            runtime_faults: Default::default(), window_documents: Default::default(), window_lanes:Default::default(),
            retirement: None, window_storage:Default::default(),
        })
    }
    pub(super) fn set_notifications(&mut self, host:Arc<super::notifications_macos::Notifications>) {
        if let Some(runtime)=self.runtime.as_mut(){runtime.notifications=Some(host);}
    }
    pub(super) fn set_baidu(&mut self, prepare: super::runtime_data_macos::PrepareBaidu) {
        if let Some(runtime) = &mut self.runtime { runtime.prepare_baidu = Some(prepare); }
    }
    pub(super) fn set_youdao(&mut self, prepare: super::runtime_data_macos::PrepareYoudao) {
        if let Some(runtime) = &mut self.runtime { runtime.prepare_youdao = Some(prepare); }
    }
    pub(super) fn set_read_bearer(&mut self, reader: super::network::macos::ReadBearer) {
        if let Some(runtime) = &mut self.runtime { runtime.read_bearer = Some(reader); }
    }
    pub(super) fn set_secret_presence(&mut self, presence: super::runtime_data_macos::SecretPresence) {
        if let Some(runtime) = &mut self.runtime { runtime.secret_presence = Some(presence); }
    }
    fn current(&mut self) -> Result<()> {
        if self.runtime.is_none() {
            return Err(LifecycleError::InvalidState);
        }
        match self.file.read(&self.root) {
            Ok(raw) if raw == self.raw => Ok(()),
            _ => {
                // Retire the captured owner and cancel the captured transport,
                // including read-only management failures. No stale authority.
                if let Some(host)=self.runtime.as_ref().and_then(|r|r.notifications.as_ref()){
                    for id in self.packages.keys(){host.revoke(id);}
                }
                let _ = self.close_windows();
                let _ = self.close();
                self.runtime.take();
                Err(LifecycleError::InvalidState)
            }
        }
    }
    pub(super) fn window_content(&mut self,id:&str,generation:u64,revision:u64,session:u64)->Result<(super::package_macos::WindowContent,Arc<super::storage::WindowStorage>)> {
        self.current()?;
        let row=self.document.plugins.get(id).ok_or(LifecycleError::NotInstalled)?;
        if row.generation!=generation || self.authority_revision()!=revision {return Err(LifecycleError::Stale);}
        if row.cleanup_pending || !row.enabled {return Err(LifecycleError::Disabled);}
        let package=self.packages.get(id).ok_or(LifecycleError::InvalidState)?;
        if package.manifest().plugin_id!=id || row.package.get("digest").and_then(Value::as_str)!=Some(package.digest()) {return Err(LifecycleError::InvalidState);}
        if !row.grants.contains(&PublicPermission::UiWindow) || !package.manifest().permissions.contains(&PublicPermission::UiWindow) {return Err(LifecycleError::ConsentRequired);}
        let files=row.grants.contains(&PublicPermission::FilesOpenText) && package.manifest().permissions.contains(&PublicPermission::FilesOpenText);
        let timer=[PublicPermission::TimerControl,PublicPermission::NotificationsPublish,PublicPermission::UiWindow].iter()
            .all(|p|row.grants.contains(p)&&package.manifest().permissions.contains(p));
        let content=super::package_macos::WindowContent::from_installed(package,files,timer,generation).map_err(|_|LifecycleError::InvalidPackage)?;
        let storage=self.document_storage(id,generation,session)?;
        Ok((content,storage))
    }
    pub(super) fn track_window(&mut self, doc: &Arc<super::window_document_macos::WindowDocument>) {
        self.window_documents.insert(doc.context.plugin_id.clone(), Arc::downgrade(doc));
    }
    fn document_storage(&mut self,id:&str,generation:u64,session:u64)->Result<Arc<super::storage::WindowStorage>> {
        let storage=self.runtime.as_ref().ok_or(LifecycleError::Runtime)?.window_storage(id,generation,session).map_err(|_|LifecycleError::Runtime)?;
        let windows=self.window_storage.entry(id.to_owned()).or_default();
        windows.retain(|w|w.strong_count()>0);
        windows.push(Arc::downgrade(&storage));
        Ok(storage)
    }
    pub(super) fn panel_content(&mut self, appdata: &Path, history: Option<&Arc<crate::clipboard_history::MacHistory>>, id: &str, generation: u64, revision: u64, session: u64) -> Result<super::package_macos::PanelContent> {
        self.current()?;
        let row = self.document.plugins.get(id).ok_or(LifecycleError::NotInstalled)?;
        if row.generation != generation || self.authority_revision() != revision { return Err(LifecycleError::Stale); }
        if row.cleanup_pending || !row.enabled { return Err(LifecycleError::Disabled); }
        let pkg = self.packages.get(id).ok_or(LifecycleError::InvalidState)?;
        if pkg.manifest().plugin_id != id || row.package.get("digest").and_then(Value::as_str) != Some(pkg.digest()) {
            return Err(LifecycleError::InvalidState);
        }
        if !row.grants.contains(&PublicPermission::UiPanel) || !pkg.manifest().permissions.contains(&PublicPermission::UiPanel) {
            return Err(LifecycleError::ConsentRequired);
        }
        let mut content = super::package_macos::PanelContent::from_installed(pkg).map_err(|_| LifecycleError::InvalidPackage)?;
        content.speech_granted = content.speech_declared && row.grants.contains(&PublicPermission::SpeechSpeak);
        content.clipboard_granted = content.clipboard_declared && row.grants.contains(&PublicPermission::ClipboardWrite);
        if row.grants.contains(&PublicPermission::ClipboardHistoryRead) && pkg.manifest().permissions.contains(&PublicPermission::ClipboardHistoryRead) {
            content.history_paste = row.grants.contains(&PublicPermission::ClipboardHistoryPaste) && pkg.manifest().permissions.contains(&PublicPermission::ClipboardHistoryPaste);
            let copy = row.grants.contains(&PublicPermission::ClipboardHistoryCopy) && pkg.manifest().permissions.contains(&PublicPermission::ClipboardHistoryCopy);
            content.history = history.and_then(|service| crate::clipboard_history::PanelHistory::bind(service, appdata, id, copy)).map(Arc::new);
        }
        content.storage = Some(self.document_storage(id, generation, session)?);
        Ok(content)
    }
    pub(super) fn selection_panel_revision(&mut self)->Result<u64>{
        self.current()?;
        let id="com.uipilot.translate";
        let row=self.document.plugins.get(id).ok_or(LifecycleError::NotInstalled)?;
        let manifest=self.packages.get(id).ok_or(LifecycleError::Stale)?.manifest();
        if !row.enabled || row.cleanup_pending || !manifest.translation_panel_compatible()
            || ![PublicPermission::SelectionRead,PublicPermission::UiPanel].iter().all(|p|row.grants.contains(p)&&manifest.permissions.contains(p)){
            return Err(LifecycleError::ConsentRequired);
        }
        Ok(self.authority_revision())
    }
    pub(super) fn paste_capture_needed(&self, signed_roles: Option<u8>) -> bool {
        self.runtime.is_some() && self.document.plugins.iter().any(|(id,row)| {
            let Some(package)=self.packages.get(id) else { return false };
            let manifest=package.manifest();
            let granted = |p: &PublicPermission| row.grants.contains(p) && manifest.permissions.contains(p);
            row.enabled && !row.cleanup_pending && ((manifest.runtime.result_actions &&
                (signed_roles.is_none() || manifest.signed_main_result_package()) &&
                [PublicPermission::ClipboardWrite,PublicPermission::ClipboardPaste].iter().all(granted)) ||
                ([PublicPermission::UiPanel,PublicPermission::ClipboardHistoryRead,PublicPermission::ClipboardHistoryPaste].iter().all(granted)
                    && signed_roles.is_none_or(|roles| super::package_macos::signed_package_surface(manifest, roles) == Some(super::manifest::PublicOutputMode::Panel))))
        })
    }
    pub(super) fn result_owner(&mut self,route:&super::PublicPluginRoute,rights:super::result_action::ResultActionRequirements)->Result<()> {
        self.current()?;
        let row=self.document.plugins.get(&route.plugin_id).ok_or(LifecycleError::Stale)?;
        let manifest=self.packages.get(&route.plugin_id).ok_or(LifecycleError::Stale)?.manifest();
        if self.authority_revision().to_string()!=route.revision || row.generation!=route.generation || !row.enabled || row.cleanup_pending
            || !manifest.runtime.result_actions || manifest.command_by_id(&route.command_id).is_none_or(|c|c.output_mode!=super::manifest::PublicOutputMode::MainResult){return Err(LifecycleError::Stale);}
        let granted=|p|row.grants.contains(&p)&&manifest.permissions.contains(&p);
        if (rights.terminate && !(granted(PublicPermission::ProcessList) && granted(PublicPermission::ProcessTerminate))) || (rights.copy && !granted(PublicPermission::ClipboardWrite)) || (rights.url && !granted(PublicPermission::UrlOpen)) ||
            (rights.paste && !granted(PublicPermission::ClipboardPaste)){return Err(LifecycleError::ConsentRequired);}
        Ok(())
    }
    pub(crate) fn clipboard_write_current(&mut self, id: &str, generation: u64) -> Result<bool> {
        self.current()?;
        Ok(self.document.plugins.get(id).is_some_and(|entry| {
            entry.enabled
                && entry.generation == generation
                && entry.grants.contains(&PublicPermission::ClipboardWrite)
                && self.packages[id]
                    .manifest()
                    .permissions
                    .contains(&PublicPermission::ClipboardWrite)
        }))
    }
    #[cfg(test)]
    pub(crate) fn inject_commit_failure(&mut self, failure: super::private_file_macos::Failure) {
        self.file.failure = Some(failure);
    }
    /// Management reads validate the current durable file just like mutations.
    pub(crate) fn revision(&self) -> u64 { self.document.revision }
    /// Changes to runnable packages, permissions and command routing advance this
    /// watermark. A favorite only changes the management snapshot revision.
    pub(super) fn authority_revision(&self) -> u64 { self.authority_revision }
    pub(super) fn diagnostic_state(&mut self, id: &str) -> Option<super::diagnostics::DiagnosticState> {
        self.current().ok()?;
        let inventory_revision = self.revision().to_string();
        Some(match self.document.plugins.get(id) {
            None => super::diagnostics::DiagnosticState::NotInstalled { inventory_revision },
            Some(row) => super::diagnostics::DiagnosticState::Installed {
                package_version: self.packages.get(id)?.manifest().version.clone(),
                generation: row.generation.to_string(), inventory_revision, enabled: row.enabled, fault: row.fault,
            },
        })
    }
    pub(super) fn installed_icon(&mut self, id: &str, generation: u64) -> Result<Option<Vec<u8>>> {
        self.current()?;
        Ok(self.document.plugins.get(id)
            .filter(|entry| entry.generation == generation)
            .and_then(|_| self.packages.get(id))
            .and_then(|package| package.resource(super::icon::ICON_PATH))
            .map(<[u8]>::to_vec))
    }
    pub(super) fn history_grants(&self, signed_roles: Option<u8>) -> crate::clipboard_history::macos_owner::Grants {
        self.document.plugins.iter().filter_map(|(id, row)| {
            let manifest = self.packages.get(id)?.manifest();
            if signed_roles.is_some_and(|roles| super::package_macos::signed_package_surface(manifest, roles) != Some(super::manifest::PublicOutputMode::Panel)) {
                return None;
            }
            let granted = |p| row.grants.contains(&p) && manifest.permissions.contains(&p);
            (row.enabled && !row.cleanup_pending && granted(PublicPermission::UiPanel) && granted(PublicPermission::ClipboardHistoryRead))
                .then(|| (id.clone(), (row.generation, granted(PublicPermission::ClipboardHistoryCopy))))
        }).collect()
    }
    pub(super) fn official_targets(&mut self) -> Result<Vec<crate::updates::OfficialTarget>> {
        self.current()?;
        Ok(self.document.plugins.iter().filter_map(|(id, entry)| {
            if entry.cleanup_pending { return None; }
            let package = self.packages.get(id)?;
            entry.origin.target(id, &package.manifest().version, entry.generation, package.digest())
        }).collect())
    }

    pub(super) fn source_only(&self, prepared: &PreparedInstall) -> bool {
        let id = &prepared.package.manifest().plugin_id;
        matches!(prepared.origin, InstallOrigin::Official { .. })
            && prepared.required.is_empty()
            && self.document.plugins.get(id).is_some_and(|old| old.enabled
                && !old.cleanup_pending && old.fault.is_none()
                && self.packages.get(id).is_some_and(|package| {
                    package.digest() == prepared.package.digest()
                        && old.origin.target(id, &package.manifest().version, old.generation, package.digest())
                            .is_some_and(|current| !current.bound)
                }))
    }

    pub(super) fn active_for_update(&self, id: Option<&str>) -> bool {
        // An inventory change would also retire any shared request or
        // not-yet-confirmed window, regardless of the plugin being replaced.
        self.retirement.is_some() || self.window_lanes.iter().any(|(plugin, (lane, _, _))|
            id.is_none_or(|id| id == plugin) || matches!(lane, IndependentRequest::Inventory(_)))
    }

    pub(crate) fn management_snapshot(&mut self) -> Result<(u64, Vec<InstalledView>)> {
        self.current()?;
        let rows = self
            .document
            .plugins
            .iter()
            .map(|(id, entry)| InstalledView {
                generation:entry.generation,
                fault: entry.fault,
                icon_url: self.packages[id].resource(super::icon::ICON_PATH).map(|_| super::icon::installed_url(id, entry.generation)),
                cleanup_pending: entry.cleanup_pending,
                manifest: self.packages[id].manifest().clone(),
                enabled: entry.enabled,
                grants: entry.grants.clone(),
                settings: entry.settings.clone(),
                commands: entry.commands.clone(),
            })
            .collect();
        Ok((self.document.revision, rows))
    }
    pub(super) fn begin_purge(&mut self, id: &str, expected: u64) -> Result<(u64, BTreeSet<String>)> {
        self.current()?;
        if self.document.revision != expected { return Err(LifecycleError::Stale); }
        let mut candidate = self.document.clone();
        let entry = candidate.plugins.get_mut(id).ok_or(LifecycleError::NotInstalled)?;
        if !entry.cleanup_pending {
            entry.cleanup_pending = true;
            entry.enabled = false;
            entry.grants.clear();
            entry.network_credentials_grant = CredentialGrant::default();
            self.commit_changed(candidate, id)?;
        }
        let mut keys = self.document.secret_keys.get(id).cloned().unwrap_or_default();
        keys.extend(self.packages[id].manifest().settings.iter().filter(|s| s.is_secret()).map(|s| s.key().to_owned()));
        Ok((self.document.plugins[id].generation, keys))
    }
    pub(super) fn finish_purge(&mut self, appdata: &Path, id: &str, receipt: u64) -> Result<()> {
        self.current()?;
        if !self.document.plugins.get(id).is_some_and(|entry| entry.cleanup_pending && entry.generation == receipt) {
            return Err(LifecycleError::Stale);
        }
        crate::clipboard_history::purge_plugin_history(appdata, id).map_err(|_| LifecycleError::CleanupPending)?;
        self.retire_plugin_window(id)?;
        self.close()?;
        self.runtime.as_ref().ok_or(LifecycleError::Runtime)?.purge_retired_owner(id)
            .map_err(|_| LifecycleError::CleanupPending)?;
        let mut candidate = self.document.clone();
        candidate.plugins.remove(id);
        candidate.secret_keys.remove(id);
        self.commit_changed(candidate, id).map(|_| ())
    }
    pub(crate) fn remove_expected(&mut self, id: &str, revision: u64) -> Result<bool> {
        self.current()?;
        if revision != self.document.revision {
            return Err(LifecycleError::Stale);
        }
        let mut candidate = self.document.clone();
        if candidate.plugins.remove(id).is_none() {
            return Err(LifecycleError::NotInstalled);
        }
        // Retain plugin private storage; ordinary configuration belongs to the
        // removed inventory entry. No filesystem traversal or directory delete.
        self.commit(candidate, id)
    }
    #[cfg(test)]
    pub(super) fn seed_candidate_panel(&mut self, package:VerifiedPackage) {
        // Isolated service tests load an immutable Windows release without changing Mac admission or its on-disk inventory.
        let id = package.manifest().plugin_id.clone();
        assert!(!self.document.plugins.contains_key(&id));
        let grants = declarations(&package);
        self.document.next_generation += 1;
        self.document.revision += 1;
        self.authority_revision = self.document.revision;
        self.document.plugins.insert(id.clone(), InstalledDocument {
            origin: InstallOrigin::Legacy,
            cleanup_pending:false, fault:None, package:serde_json::from_slice(package.encode_snapshot()).unwrap(),
            enabled:true, network_credentials_grant:CredentialGrant::approved(&package,&grants), grants, generation:self.document.next_generation,
            settings:Default::default(),commands:Default::default(),
        });
        self.fixture_packages.insert(id.clone(),package.clone());
        self.packages.insert(id,package);
    }
    pub(crate) fn prepare_install(&mut self, package: VerifiedPackage) -> Result<PreparedInstall> {
        self.current()?;
        policy(&package)?;
        if self.document.plugins.get(&package.manifest().plugin_id).is_some_and(|entry| entry.cleanup_pending) {
            return Err(LifecycleError::CleanupPending);
        }
        let declared = declarations(&package);
        let previous = self
            .packages
            .get(&package.manifest().plugin_id)
            .map(declarations)
            .unwrap_or_default();
        let mut required: BTreeSet<_> = declared.difference(&previous).copied().collect();
        // Host credential services require a separate user grant after installation.
        required.retain(|permission| !permission.is_host_service());
        if let Some(new) = &package.manifest().network {
            if self.packages.get(&package.manifest().plugin_id).and_then(|p| p.manifest().network.as_ref())
                .is_some_and(|old| new.https_hosts.iter().any(|h| !old.https_hosts.contains(h))
                    || new.credentials.iter().flatten().any(|binding| !old.credentials.as_deref().unwrap_or_default().contains(binding))) {
                required.insert(PublicPermission::NetworkHttps);
            }
        }
        Ok(PreparedInstall {
            origin: InstallOrigin::Legacy,
            owner: self.owner.clone(),
            revision: self.document.revision,
            expires: Instant::now() + Duration::from_secs(300),
            required,
            package,
        })
    }
    pub(crate) fn commit_install(
        &mut self,
        prepared: PreparedInstall,
        approved: &BTreeSet<PublicPermission>,
    ) -> Result<bool> {
        self.commit_prepared(prepared, approved, false)
    }
    pub(super) fn commit_prepared(&mut self, prepared: PreparedInstall, approved: &BTreeSet<PublicPermission>, reload: bool) -> Result<bool> {
        self.current()?;
        if !Arc::ptr_eq(&self.owner, &prepared.owner)
            || prepared.revision != self.document.revision
            || Instant::now() >= prepared.expires
        {
            return Err(LifecycleError::Stale);
        }
        if approved != &prepared.required {
            return Err(LifecycleError::ConsentRequired);
        }
        let id = prepared.package.manifest().plugin_id.clone();
        // Binding changes inventory metadata only. Keep the generation, runtime
        // leases and permissions alive, including a running Pomodoro timer.
        if self.source_only(&prepared) {
            let mut candidate = self.document.clone();
            candidate.plugins.get_mut(&id).ok_or(LifecycleError::Stale)?.origin = prepared.origin;
            return self.commit_document(candidate, None);
        }
        let declared = declarations(&prepared.package);
        let old = self.document.plugins.get(&id);
        let grants = old
            .map(|p| {
                p.grants
                    .intersection(&declared)
                    .copied()
                    .collect::<BTreeSet<_>>()
            })
            .unwrap_or_default()
            .union(approved)
            .copied()
            .collect();
        let settings = reconcile_settings(
            old.map(|p| &p.settings),
            &prepared.package.manifest().settings,
        );
        let mut candidate = self.document.clone();
        candidate.plugins.insert(
            id.clone(),
            InstalledDocument {
                origin: prepared.origin,
                cleanup_pending: false,
                package: serde_json::from_slice(prepared.package.encode_snapshot())
                    .map_err(|_| LifecycleError::InvalidPackage)?,
                fault: old.and_then(|p| p.fault),
                enabled: old.map_or(true, |p| p.enabled),
                network_credentials_grant: CredentialGrant::approved(&prepared.package, &grants),
                grants,
                generation: old.map_or(0, |p| p.generation),
                settings,
                commands: prepared
                    .package
                    .manifest()
                    .normalized_commands()
                    .filter_map(|(key, _)| {
                        old.and_then(|p| p.commands.get(key))
                            .map(|p| (key.into(), p.clone()))
                    })
                    .collect(),
            },
        );
        if reload { self.commit_changed(candidate, &id) } else { self.commit(candidate, &id) }
    }
    pub(super) fn package_manifest(&self, id: &str) -> Option<&super::manifest::PublicManifestV1> {
        self.packages.get(id).map(VerifiedPackage::manifest)
    }
    pub(super) fn disabled_package(&mut self, id: &str, signed: bool) -> Result<Option<VerifiedPackage>> {
        self.current()?;
        Ok(self.document.plugins.get(id).filter(|row| !row.enabled && !row.cleanup_pending && (signed || row.fault.is_some()))
            .and_then(|_| self.packages.get(id).cloned()))
    }
    pub(super) fn independent_owner(&self, id: &str, owner: &Arc<()>) -> bool {
        self.window_lanes.get(id).is_some_and(|(lane, _, _)| Arc::ptr_eq(lane.owner(), owner))
    }
    pub(super) fn record_execution(&mut self, request: &InstalledRequest, success: bool, now: Instant) -> Result<bool> {
        self.current()?;
        let context = request.binding.context();
        let id = &context.plugin_id;
        if !self.document.plugins.get(id).is_some_and(|row| row.enabled && row.generation == context.plugin_generation)
            || request.outcome_taken.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return Ok(false);
        }
        if success {
            self.runtime_faults.remove(id);
            return Ok(false);
        }
        let recent = self.runtime_faults.entry(id.clone()).or_default();
        recent.retain(|t| now.checked_duration_since(*t).is_some_and(|d| d <= std::time::Duration::from_secs(300)));
        if recent.len() == 3 { recent.pop_front(); }
        recent.push_back(now);
        if recent.len() < 3 { return Ok(false); }
        let mut candidate = self.document.clone();
        let row = candidate.plugins.get_mut(id).ok_or(LifecycleError::Stale)?;
        row.enabled = false;
        row.fault = Some(super::PublicPluginFault::RuntimeUnavailable);
        self.commit(candidate, id)
    }
    pub(crate) fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<bool> {
        self.current()?;
        let mut candidate = self.document.clone();
        let row = candidate.plugins.get_mut(id).ok_or(LifecycleError::NotInstalled)?;
        if enabled && row.fault.is_some() { return Err(LifecycleError::Runtime); }
        row.enabled = enabled;
        self.commit(candidate, id)
    }
    pub(super) fn recover_enabled(&mut self, id: &str) -> Result<bool> {
        self.current()?;
        let mut candidate = self.document.clone();
        let row = candidate.plugins.get_mut(id).ok_or(LifecycleError::NotInstalled)?;
        if row.enabled || row.cleanup_pending { return Err(LifecycleError::Stale); }
        row.enabled = true;
        row.fault = None;
        self.commit(candidate, id)
    }
    pub(crate) fn set_permission(
        &mut self,
        id: &str,
        permission: PublicPermission,
        granted: bool,
    ) -> Result<bool> {
        self.current()?;
        let package = self.packages.get(id).ok_or(LifecycleError::NotInstalled)?;
        if !management_permission(package, permission) || !declarations(package).contains(&permission)
        {
            return Err(LifecycleError::ConsentRequired);
        }
        let mut candidate = self.document.clone();
        let entry = candidate
            .plugins
            .get_mut(id)
            .ok_or(LifecycleError::NotInstalled)?;
        if granted {
            entry.grants.insert(permission);
        } else {
            entry.grants.remove(&permission);
        }
        if permission == PublicPermission::NetworkHttps {
            entry.network_credentials_grant = CredentialGrant::approved(package, &entry.grants);
        }
        self.commit(candidate, id)
    }
    pub(crate) fn save_settings(
        &mut self,
        id: &str,
        updates: &BTreeMap<String, Value>,
    ) -> Result<bool> {
        self.current()?;
        let package = self.packages.get(id).ok_or(LifecycleError::NotInstalled)?;
        validate_updates(&package.manifest().settings, updates)
            .map_err(|_| LifecycleError::InvalidSetting)?;
        let mut candidate = self.document.clone();
        let entry = candidate.plugins.get_mut(id).ok_or(LifecycleError::NotInstalled)?;
        for (key, value) in updates {
            // The manifest uses f64 defaults while JavaScript serializes integral numbers as integers.
            if let Some(previous) = entry.settings.get(key) {
                let same_js_integer = previous.is_f64() != value.is_f64()
                    && previous.as_f64().is_some_and(|number| {
                        number.abs() <= 9_007_199_254_740_991.0 && Some(number) == value.as_f64()
                    });
                if previous == value || same_js_integer {
                    continue;
                }
            }
            entry.settings.insert(key.clone(), value.clone());
        }
        self.commit(candidate, id)
    }
    pub(crate) fn set_command_preference(
        &mut self,
        id: &str,
        command_id: &str,
        preference: CommandPreference,
    ) -> Result<bool> {
        self.current()?;
        let package = self.packages.get(id).ok_or(LifecycleError::NotInstalled)?;
        if !package
            .manifest()
            .normalized_commands()
            .any(|(key, _)| key == command_id)
            || preference
                .name_override
                .as_deref()
                .is_some_and(|name| !super::manifest::valid_command_name(name))
        {
            return Err(LifecycleError::InvalidCommand);
        }
        let mut candidate = self.document.clone();
        let entry = candidate
            .plugins
            .get_mut(id)
            .ok_or(LifecycleError::NotInstalled)?;
        if entry.cleanup_pending { return Err(LifecycleError::CleanupPending); }
        let previous = entry.commands.get(command_id).cloned().unwrap_or_default();
        if previous == preference { return Ok(false); }
        let only_favorite = previous.name_override == preference.name_override && previous.hotkey == preference.hotkey;
        if preference == CommandPreference::default() {
            entry.commands.remove(command_id);
        } else {
            entry.commands.insert(command_id.into(), preference);
        }
        self.commit_document(candidate, (!only_favorite).then_some(id))
    }
    pub(super) fn begin_secret_change(&mut self, id: &str, key: &str) -> Result<()> {
        self.current()?;
        let entry = self.document.plugins.get(id).ok_or(LifecycleError::NotInstalled)?;
        if entry.cleanup_pending { return Err(LifecycleError::CleanupPending); }
        let mut candidate = self.document.clone();
        candidate.secret_keys.entry(id.to_owned()).or_default().insert(key.to_owned());
        self.commit_changed(candidate, id).map(|_| ())
    }
    fn commit(&mut self, candidate: Inventory, id: &str) -> Result<bool> {
        if self.document.plugins.get(id).is_some_and(|entry| entry.cleanup_pending) {
            return Err(LifecycleError::CleanupPending);
        }
        if candidate == self.document {
            return Ok(false);
        }
        self.commit_changed(candidate, id)
    }
    fn commit_changed(&mut self, candidate: Inventory, id: &str) -> Result<bool> {
        self.commit_document(candidate, Some(id))
    }
    fn commit_document(&mut self, mut candidate: Inventory, changed_authority: Option<&str>) -> Result<bool> {
        candidate.revision = candidate
            .revision
            .checked_add(1)
            .ok_or(LifecycleError::Capacity)?;
        candidate.next_generation = candidate.revision;
        if let Some(id) = changed_authority {
            if let Some(entry) = candidate.plugins.get_mut(id) {
                entry.generation = candidate.next_generation;
            }
        }
        #[cfg(test)]
        let packages = validate_inventory(&candidate, Some(&self.fixture_packages))?;
        #[cfg(not(test))]
        let packages = validate(&candidate)?;
        let bytes = serde_json::to_vec(&candidate).map_err(|_| LifecycleError::Capacity)?;
        if bytes.len() > STORAGE_QUOTA_BYTES {
            return Err(LifecycleError::Capacity);
        }
        if let Some(id) = changed_authority {
            // Validate everything before retiring the old epoch. The callback must
            // retire any actual ResultRegistry owner and cancel/reap its transport.
            if let Some(host)=self.runtime.as_ref().and_then(|r|r.notifications.as_ref()){host.revoke(id);}
            self.retire_plugin_window(id)?;
            // Main-result actions and unconfirmed Window initialization retain their
            // global inventory revision. Only a confirmed Window owns an independent lane.
            let retire: Vec<_> = self.window_lanes.values().filter_map(|(lane, _, _)| match lane {
                IndependentRequest::Inventory(owner) => Some(owner.clone()),
                IndependentRequest::ConfirmedWindow(..) => None,
            }).collect();
            for owner in retire { self.close_window_owner(&owner)?; }
            self.close()?;
        }
        if let Err(error) = self.file.commit(&self.root, self.raw.as_deref(), &bytes) {
            // A failed favorite write may retain its owners only when the same
            // pinned private file still contains the entire previous inventory.
            if changed_authority.is_none() && error != FileError::CommitUncertain
                && self.file.read(&self.root).is_ok_and(|bytes| bytes == self.raw) {
                return Err(LifecycleError::FavoriteNotSaved);
            }
            if error == FileError::CommitUncertain || changed_authority.is_none() {
                if let Some(host)=self.runtime.as_ref().and_then(|r|r.notifications.as_ref()){
                    for plugin in self.packages.keys(){host.revoke(plugin);}
                }
                let _ = self.close_windows();
                let _ = self.close();
                self.runtime.take();
            }
            return Err(file_error(error));
        }
        if let Some(id) = changed_authority {
            self.runtime_faults.remove(id);
            self.authority_revision = candidate.revision;
        }
        self.raw = Some(bytes);
        self.document = candidate;
        self.packages = packages;
        Ok(true)
    }
    /// Trusted attachment must use RAII to clean up partially constructed result
    /// owners and transports on Err. No retirement handle exists on that path.
    /// On success, the lifecycle owns the returned cleanup even if the deadline
    /// expired while attachment was running; cleanup must not wait on our drains.
    pub(crate) fn open_request(
        &mut self,
        id: &str,
        command_id: &str,
        request_id: &str,
        deadline: Instant,
        attach: impl FnOnce(&InstalledRequest) -> Result<Retirement>,
    ) -> Result<InstalledRequest> {
        self.open_lane(None,id,command_id,request_id,deadline,attach)
    }
    pub(super) fn open_lane(
        &mut self,
        window_owner: Option<IndependentRequest>,
        id: &str,
        command_id: &str,
        request_id: &str,
        deadline: Instant,
        attach: impl FnOnce(&InstalledRequest) -> Result<Retirement>,
    ) -> Result<InstalledRequest> {
        self.current()?;
        let entry = self
            .document
            .plugins
            .get(id)
            .ok_or(LifecycleError::NotInstalled)?;
        if let Some(IndependentRequest::ConfirmedWindow(_, generation)) = &window_owner {
            if entry.generation != *generation || entry.cleanup_pending { return Err(LifecycleError::Stale); }
        }
        if !entry.enabled {
            return Err(LifecycleError::Disabled);
        }
        let package = self
            .packages
            .get(id)
            .ok_or(LifecycleError::InvalidState)?
            .clone();
        if !package
            .manifest()
            .normalized_commands()
            .any(|(key, _)| key == command_id)
        {
            return Err(LifecycleError::InvalidPackage);
        }
        let context = PluginRequestContext {
            plugin_id: id.into(),
            plugin_generation: entry.generation,
            request_id: request_id.into(),
        };
        if !context.valid_shape() || Instant::now() >= deadline {
            return Err(LifecycleError::Runtime);
        }
        let settings = entry.settings.clone();
        let grants = entry.grants.clone();
        let bindings = entry.network_credentials_grant.tuples().to_vec();
        let mut independent = if window_owner.is_some() {
            if self.window_lanes.contains_key(id) { return Err(LifecycleError::Busy); }
            Some(self.runtime.as_mut().ok_or(LifecycleError::InvalidState)?
                .window_lane(grants.contains(&PublicPermission::NetworkHttps)).map_err(|_| LifecycleError::Runtime)?)
        } else { self.close()?; None };
        let lane = independent.as_mut().or(self.runtime.as_mut()).ok_or(LifecycleError::InvalidState)?;
        let notification_name = grants.contains(&PublicPermission::NotificationsPublish).then(||package.manifest().name.clone());
        if let (Some(host),Some(name))=(&lane.notifications,&notification_name) {host.authorize(id,context.plugin_generation,name);}
        let binding = lane.open_installed_request(
                context,
                &package.manifest().settings,
                &settings,
                match &package.manifest().network {
                    Some(n) if grants.contains(&PublicPermission::NetworkHttps) => NetworkAccess::Granted(&n.https_hosts, &bindings),
                    Some(_) => NetworkAccess::Denied,
                    None => NetworkAccess::Undeclared,
                },
                super::runtime_data_macos::ServiceAccess {
                    process_list: grants.contains(&PublicPermission::ProcessList) && package.manifest().permissions.contains(&PublicPermission::ProcessList),
                    notification_name,
                    baidu_granted: grants.contains(&PublicPermission::CredentialsBaiduOcr) && package.manifest().permissions.contains(&PublicPermission::CredentialsBaiduOcr),
                    ocr_command: package.manifest().command_by_id(command_id).is_some_and(|c| c.input_capabilities.contains(&super::manifest::PublicInputCapability::ImageOcr)),

                    granted: grants.contains(&PublicPermission::CredentialsYoudaoTranslation) && package.manifest().permissions.contains(&PublicPermission::CredentialsYoudaoTranslation),
                    legacy: super::manifest::mac_provider_panel(package.manifest()) || package.manifest().legacy_command().is_some_and(|c| c.output_mode == super::manifest::PublicOutputMode::MainResult) && !package.manifest().runtime.result_actions,
                    extended: super::manifest::parse_canonical_version(&package.manifest().minimum_host_version).is_some_and(|v| v >= [0,18,0]),
                    multilingual: super::manifest::parse_canonical_version(&package.manifest().minimum_host_version).is_some_and(|v| v >= [0,19,0]),
                },
                deadline,
                || Ok(()),
            )
            .map_err(|_| LifecycleError::Runtime)?;
        let request = InstalledRequest {
            binding,
            package,
            command_id: command_id.into(),
            outcome_taken: Default::default(),
            grants,
        };
        match attach(&request) {
            Ok(retirement) => {
                if let (Some(owner),Some(runtime)) = (window_owner.as_ref(),independent.take()) {
                    self.window_lanes.insert(id.into(),(owner.clone(),runtime,retirement));
                } else { self.retirement = Some(retirement); }
                if Instant::now() >= deadline {
                    if let Some(owner)=window_owner { let _=self.close_window_owner(owner.owner()); } else { let _=self.close(); }
                    return Err(LifecycleError::Runtime);
                }
                Ok(request)
            }
            Err(error) => {
                if let Some(mut runtime)=independent { let _=runtime.close(||Ok(())); } else { let _=self.close(); }
                Err(error)
            }
        }
    }
    pub(super) fn close_window_owner(&mut self, owner:&Arc<()>) -> Result<()> {
        let Some(id)=self.window_lanes.iter().find(|(_, (current,_,_))|Arc::ptr_eq(current.owner(),owner)).map(|(id,_)|id.clone()) else { return Ok(()); };
        let (_,mut runtime,retire)=self.window_lanes.remove(&id).unwrap();
        runtime.close(retire).map_err(|_|LifecycleError::Runtime)
    }
    fn retire_plugin_window(&mut self, id: &str) -> Result<()> {
        if let Some(doc) = self.window_documents.remove(id).and_then(|doc| doc.upgrade()) {
            doc.close();
        }
        let mut failed = false;
        if let Some(storage) = self.window_storage.remove(id) {
            for handle in storage.into_iter().filter_map(|handle| handle.upgrade()) {
                if handle.drain().is_err() { failed = true; }
            }
        }
        if let Some((_, mut lane, retire)) = self.window_lanes.remove(id) {
            if lane.close(retire).is_err() { failed = true; }
        }
        if failed { Err(LifecycleError::Runtime) } else { Ok(()) }
    }
    fn close_windows(&mut self) -> Result<()> {
        for (_, doc) in std::mem::take(&mut self.window_documents) {
            if let Some(doc) = doc.upgrade() { doc.close(); }
        }
        let mut failed=false;
        for (_, handles) in std::mem::take(&mut self.window_storage) {
            for handle in handles.into_iter().filter_map(|handle| handle.upgrade()) {
                if handle.drain().is_err() { failed=true; }
            }
        }
        for (_,(_,mut runtime,retire)) in std::mem::take(&mut self.window_lanes) {
            if runtime.close(retire).is_err() { failed=true; }
        }
        if failed { Err(LifecycleError::Runtime) } else { Ok(()) }
    }
    /// Captured cleanup retires the actual result owner and cancels/reaps the
    /// transport before waiting. It must not wait for this host's drains.
    pub(crate) fn close(&mut self) -> Result<()> {
        let retirement = self.retirement.take();
        self.runtime
            .as_mut()
            .ok_or(LifecycleError::InvalidState)?
            .close(|| {
                if let Some(retire) = retirement {
                    retire()?;
                }
                Ok(())
            })
            .map_err(|_| LifecycleError::Runtime)
    }
}
impl Drop for MacPluginLifecycle {
    fn drop(&mut self) {
        // Drop closes authority and invokes owned cancellation, but does not
        // claim a permit drain. Explicit close is the verified drain boundary.
        if let Some(host)=self.runtime.as_ref().and_then(|r|r.notifications.as_ref()){
            for id in self.packages.keys(){host.revoke(id);}
        }
        let _ = self.close_windows();
        self.runtime.take();
        if let Some(retire) = self.retirement.take() {
            let _ = retire();
        }
    }
}
fn declarations(package: &VerifiedPackage) -> BTreeSet<PublicPermission> {
    package.manifest().permissions.iter().copied().collect()
}
fn management_permission(package: &VerifiedPackage, permission: PublicPermission) -> bool {
    if super::manifest::basic_mac_surface(package.manifest()).is_some() {
        return package.manifest().permissions.contains(&permission);
    }
    match permission {
        PublicPermission::ProcessList | PublicPermission::ProcessTerminate => super::manifest::process_main_result(package.manifest()),
        PublicPermission::NotificationsPublish => super::manifest::is_notification_main_result(package.manifest()),
        PublicPermission::CredentialsBaiduOcr => super::manifest::is_desktop_image_main_result(package.manifest()),
        PublicPermission::UiWindow | PublicPermission::FilesOpenText => {
            super::manifest::is_mac_file_window(package.manifest())
        }
        PublicPermission::UiPanel | PublicPermission::ClipboardHistoryRead | PublicPermission::ClipboardHistoryCopy | PublicPermission::ClipboardHistoryPaste => {
            super::manifest::is_mac_history_panel(package.manifest())
        }
        PublicPermission::ClipboardWrite | PublicPermission::ClipboardPaste | PublicPermission::UrlOpen | PublicPermission::NetworkHttps
        | PublicPermission::CredentialsYoudaoTranslation => true,
        _ => false,
    }
}

fn policy(package: &VerifiedPackage) -> Result<()> {
    if declarations(package).iter().any(|p| !management_permission(package, *p)) {
        return Err(LifecycleError::ConsentRequired);
    }
    Ok(())
}
fn validate(document: &Inventory) -> Result<BTreeMap<String, VerifiedPackage>> {
    validate_inventory(document, #[cfg(test)] None)
}
fn validate_inventory(document: &Inventory, #[cfg(test)] fixtures: Option<&BTreeMap<String,VerifiedPackage>>) -> Result<BTreeMap<String, VerifiedPackage>> {
    if document.secret_keys.iter().any(|(id, keys)| {
        !super::manifest::valid_plugin_id(id) || keys.is_empty()
            || keys.iter().any(|key| !super::manifest::valid_setting_key(key))
    }) { return Err(LifecycleError::InvalidState); }
    if document.schema != 1
        || document.revision != document.next_generation
        || (document.revision == 0 && !document.plugins.is_empty())
    {
        return Err(LifecycleError::InvalidState);
    }
    let mut names = BTreeSet::new();
    let mut chords = BTreeSet::new();
    let mut generations = BTreeSet::new();
    if document.plugins.values().any(|entry| entry.cleanup_pending && (entry.enabled || !entry.grants.is_empty())) {
        return Err(LifecycleError::InvalidState);
    }
    let mut packages = BTreeMap::new();
    for (id, entry) in &document.plugins {
        if entry.fault.is_some_and(|fault| entry.enabled || fault != super::PublicPluginFault::RuntimeUnavailable) {
            return Err(LifecycleError::InvalidState);
        }
        let restore = || {
            let bytes = serde_json::to_vec(&entry.package).map_err(|_| LifecycleError::InvalidState)?;
            let package = restore_snapshot(&bytes, &PublicPluginHost::current(PublicPlatform::Macos))
                .map_err(|_| LifecycleError::InvalidPackage)?;
            policy(&package)?;
            Ok::<_, LifecycleError>(package)
        };
        #[cfg(not(test))]
        let package = restore()?;
        #[cfg(test)]
        let package = match fixtures.and_then(|registered| registered.get(id)) {
            Some(exact) if serde_json::from_slice::<Value>(exact.encode_snapshot()).ok().as_ref() == Some(&entry.package) => exact.clone(),
            _ => restore()?,
        };
        if id != &package.manifest().plugin_id
            || entry.generation == 0
            || entry.generation > document.next_generation
            || !generations.insert(entry.generation)
            || !entry.grants.is_subset(&declarations(&package))
            || reconcile_settings(Some(&entry.settings), &package.manifest().settings)
                != entry.settings
        {
            return Err(LifecycleError::InvalidState);
        }
        if entry.commands.iter().any(|(id, preference)| {
            preference.hotkey.as_deref().is_some_and(|hotkey| crate::macos_host::hotkey::chord_id(hotkey).is_none_or(|key| !chords.insert(key))) || !package
                .manifest()
                .normalized_commands()
                .any(|(key, _)| key == id)
                || preference
                    .name_override
                    .as_deref()
                    .is_some_and(|name| !super::manifest::valid_command_name(name))
        }) {
            return Err(LifecycleError::InvalidCommand);
        }
        for (key, command) in package.manifest().normalized_commands() {
            let name = entry
                .commands
                .get(key)
                .and_then(|p| p.name_override.as_deref())
                .unwrap_or(&command.default_name);
            // Existing inventories may contain commands assigned before these names
            // became built-ins. New installs and renames are checked by management.
            if (!matches!(name, "ocr" | "translate")
                && super::host_command_names::host_command_names().any(|reserved| reserved == name))
                || !names.insert(name.to_lowercase())
            {
                return Err(LifecycleError::CommandConflict);
            }
        }
        packages.insert(id.clone(), package);
    }
    Ok(packages)
}
fn file_error(error: FileError) -> LifecycleError {
    match error {
        FileError::CommitUncertain => LifecycleError::CommitUncertain,
        _ => LifecycleError::Storage,
    }
}
#[cfg(test)]
#[path = "lifecycle_macos_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
impl MacPluginLifecycle {
    pub(super) fn use_test_network(&mut self, broker: Arc<super::network::broker::PluginHttpsBroker>) {
        self.runtime.as_mut().unwrap().use_test_network(broker);
    }
}
