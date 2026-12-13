//! Shared installed-inventory authority for trusted management and runtime binding.
//! No source evaluation or OS grant; transport execution occurs outside its lock.
#[path = "official_macos.rs"]
mod official;
pub(crate) use official::OfficialPlugins;
pub(crate) use super::lifecycle_macos::CommandPreference;
use super::{
    lifecycle_macos::{
        InstalledRequest, InstalledView, LifecycleError, MacPluginLifecycle, PreparedInstall,
        Retirement,
    },
    manifest::{
        PublicActivationMode, PublicManifestV1, PublicOutputMode, PublicPermission, PublicPlatform,
        PublicPluginHost, PublicSettingV1,
    },
    official_origin::InstallOrigin,
    package_macos::{read_directory_profile, signed_package_surface, VerifiedPackage},
    private_file_macos::{ensure_management_root, ensure_private_child},
    settings_values::reconcile_settings,
    share_macos::Source as ShareSource,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Storage,
    FavoriteNotSaved,
    Stale,
    InvalidPackage,
    Unsupported,
    IncompatiblePlatform,
    IncompatibleApi,
    UnsupportedPermission,
    ConsentRequired,
    InvalidSetting,
    SecretStatusUnavailable,
    SecretWriteUnavailable,
    SecretWriteMissingEntitlement,
    SecretWriteInteractionRequired,
    SecretWriteUncertain,
    CleanupPending,
    RefreshTargetMismatch,
    RefreshVersionMismatch,
    RuntimeNotReady,
    InvalidCommand,
    ShortcutUnavailable,
    ShortcutUncertain,
    Conflict,
    Capacity,
    CommitUncertain,
    PluginInUse,
    InstallNotCommitted,
    Busy,
}
impl Error {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::RefreshTargetMismatch => "refreshTargetMismatch",
            Self::RefreshVersionMismatch => "refreshVersionMismatch",
            Self::RuntimeNotReady => "runtimeNotReady",
            Self::CleanupPending => "pluginCleanupPending",
            Self::SecretWriteUnavailable => "pluginSecretWriteUnavailable",
            Self::SecretWriteMissingEntitlement => "pluginSecretWriteMissingEntitlement",
            Self::SecretWriteInteractionRequired => "pluginSecretWriteInteractionRequired",
            Self::SecretWriteUncertain => "pluginSecretWriteUncertain",
            Self::SecretStatusUnavailable => "pluginSecretStatusUnavailable",
            Self::Storage | Self::FavoriteNotSaved => "pluginManagementStorage",
            Self::Stale => "pluginManagementStale",
            Self::InvalidPackage => "pluginManagementInvalidPackage",
            Self::IncompatiblePlatform => "incompatiblePlatform",
            Self::IncompatibleApi => "incompatibleApi",
            Self::UnsupportedPermission => "unsupportedPermission",
            Self::Unsupported => "pluginManagementUnsupported",
            Self::ConsentRequired => "pluginManagementConsentRequired",
            Self::InvalidCommand => "pluginManagementInvalidCommand",
            Self::InvalidSetting => "pluginManagementInvalidSetting",
            Self::ShortcutUnavailable => "pluginShortcutUnavailable",
            Self::ShortcutUncertain => "pluginShortcutUncertain",
            Self::Conflict => "pluginManagementConflict",
            Self::Capacity => "pluginManagementCapacity",
            Self::CommitUncertain => "pluginManagementCommitUncertain",
            Self::Busy => "pluginManagementBusy",
            Self::PluginInUse => "pluginInUse",
            Self::InstallNotCommitted => "installNotCommitted",
        }
    }
}
impl From<LifecycleError> for Error {
    fn from(error: LifecycleError) -> Self {
        match error {
            LifecycleError::Stale | LifecycleError::NotInstalled => Self::Stale,
            LifecycleError::CleanupPending => Self::CleanupPending,
            LifecycleError::InvalidPackage => Self::InvalidPackage,
            LifecycleError::ConsentRequired => Self::ConsentRequired,
            LifecycleError::InvalidCommand => Self::InvalidCommand,
            LifecycleError::InvalidSetting => Self::InvalidSetting,
            LifecycleError::CommandConflict => Self::Conflict,
            LifecycleError::Capacity => Self::Capacity,
            LifecycleError::Busy => Self::Busy,
            LifecycleError::FavoriteNotSaved => Self::FavoriteNotSaved,
            LifecycleError::CommitUncertain => Self::CommitUncertain,
            _ => Self::Storage,
        }
    }
}
type Result<T> = std::result::Result<T, Error>;
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PermissionRow {
    pub(crate) permission: PublicPermission,
    pub(crate) granted: bool,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommandRow {
    #[serde(skip)]
    surface: Option<PublicOutputMode>,
    #[serde(skip)]
    summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) hotkey_active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) hotkey: Option<String>,
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) default_name: String,
    pub(crate) name_override: Option<String>,
    pub(crate) favorite: bool,
}
#[derive(Clone, Serialize)]
pub(crate) struct SecretField {
    pub(crate) key: String,
    pub(crate) label: String,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PluginRow {
    pub(crate) available_output: Option<PublicOutputMode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) fault: Option<super::PublicPluginFault>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) icon_url: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) cleanup_pending: bool,
    pub(crate) plugin_id: String,
    pub(crate) name: String,
    pub(crate) description: Option<String>,
    pub(crate) version: String,
    pub(crate) enabled: bool,
    pub(crate) permissions: Vec<PermissionRow>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) https_hosts: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) network_credentials: Vec<super::manifest::PluginNetworkCredential>,
    pub(crate) settings: Vec<PublicSettingV1>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) secret_fields: Vec<SecretField>,
    pub(crate) values: BTreeMap<String, Value>,
    pub(crate) commands: Vec<CommandRow>,
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    #[serde(skip)]
    pub(crate) authority_revision: String,
    pub(crate) revision: String,
    pub(crate) plugins: Vec<PluginRow>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    pub(crate) token: String,
    pub(crate) expected_revision: String,
    pub(crate) plugin: PluginRow,
    pub(crate) required_permissions: Vec<PublicPermission>,
}
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SourceKind {
    Archive,
    Directory,
}

pub(crate) fn revision(value: &str) -> Result<u64> {
    if value.is_empty()
        || !value.bytes().all(|b| b.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return Err(Error::Stale);
    }
    value.parse().map_err(|_| Error::Stale)
}
fn presented_surface(manifest:&PublicManifestV1,mode:PublicOutputMode)->bool {
    if !cfg!(feature="macos-plugin-local-qa"){return true;}
    if mode == PublicOutputMode::Panel && super::manifest::is_mac_history_panel(manifest) {
        return super::manifest::is_signed_history_panel(manifest);
    }
    if super::manifest::basic_mac_surface(manifest)!=Some(mode){return false;}
    matches!(mode, PublicOutputMode::Panel | PublicOutputMode::Window)
}

fn command_surface(manifest:&PublicManifestV1,mode:PublicOutputMode,activation:PublicActivationMode,grants:&BTreeSet<PublicPermission>)->Option<PublicOutputMode> {
    let permission=match mode {
        PublicOutputMode::Panel if manifest.panel.is_some() && !manifest.is_multi_command()=>PublicPermission::UiPanel,
        PublicOutputMode::Window if manifest.window.is_some()=>PublicPermission::UiWindow,
        _=>return None,
    };
    (activation==PublicActivationMode::Submit && grants.contains(&permission) && presented_surface(manifest,mode)).then_some(mode)
}

fn row(
    manifest: &PublicManifestV1,
    enabled: bool,
    grants: &BTreeSet<PublicPermission>,
    values: BTreeMap<String, Value>,
) -> PluginRow {
    PluginRow {
        available_output: None,
        icon_url: None,
        fault: None, cleanup_pending: false,
        plugin_id: manifest.plugin_id.clone(),
        name: manifest.name.clone(),
        description: manifest.description.clone(),
        version: manifest.version.clone(),
        enabled,
        network_credentials: manifest.network.as_ref().and_then(|n| n.credentials.clone()).unwrap_or_default(),
        https_hosts: manifest.network.as_ref().map(|n| n.https_hosts.clone()).unwrap_or_default(),
        permissions: manifest
            .permissions
            .iter()
            .map(|p| PermissionRow {
                permission: *p,
                granted: grants.contains(p),
            })
            .collect(),
        secret_fields: Vec::new(),
        settings: manifest
            .settings
            .iter()
            .filter(|s| !s.is_secret())
            .cloned()
            .collect(),
        values,
        commands: manifest
            .normalized_commands()
            .map(|(id, cmd)| CommandRow {
                surface: command_surface(manifest,cmd.output_mode,cmd.activation_mode,grants),
                summary: cmd.summary.clone(),
                hotkey_active: None,
                hotkey: None,
                id: id.into(),
                name: cmd.default_name.clone(),
                default_name: cmd.default_name.clone(),
                name_override: None,
                favorite: false,
            })
            .collect(),
    }
}
fn view(view: InstalledView) -> PluginRow {
    let mut row = row(&view.manifest, view.enabled, &view.grants, view.settings);
    row.fault = view.fault;
    row.icon_url = view.icon_url;
    row.cleanup_pending = view.cleanup_pending;
    row.secret_fields = view.manifest.settings.iter().filter_map(|setting| match setting {
        PublicSettingV1::Secret { key, label } => Some(SecretField { key: key.clone(), label: label.clone() }),
        _ => None,
    }).collect();
    for command in &mut row.commands {
        if let Some(preference) = view.commands.get(&command.id) {
            command.hotkey = preference.hotkey.clone();
            command.name = preference.name(&command.default_name).into();
            command.name_override = preference.name_override.clone();
            command.favorite = preference.favorite;
        }
    }
    row
}
struct PendingReadiness(Arc<AtomicBool>);
impl Drop for PendingReadiness {
    fn drop(&mut self) { self.0.store(false, Ordering::Release); }
}
// The resource URL carries only half of the random consent token.
fn preview_icon_token(token: &str) -> String {
    format!("public-prepare-{}-{}", &token[..16], &token[16..32])
}
struct Pending {
    official: bool,
    refresh: bool,
    readiness: Option<PendingReadiness>,
    token: String,
    expires: Instant,
    prepared: PreparedInstall,
}
pub(crate) const MAX_ARCHIVE_SELECTION: usize = 32;
#[derive(Serialize)]
pub(crate) struct RejectedArchive { file: String, reason: &'static str }
#[derive(Serialize)]
pub(crate) struct ArchiveBatch {
    pub(crate) previews: Vec<Preview>,
    rejected: Vec<RejectedArchive>,
}
#[derive(Default)]
struct BatchConsent {
    revision: String,
    items: BTreeMap<String, Pending>,
}

struct SelectionOwner {
    active: AtomicBool,
}
#[derive(Clone)]
pub(crate) struct Selection {
    refresh_target: Option<String>,
    owner: Arc<SelectionOwner>,
    epoch: Arc<()>,
    revision: u64,
    kind: SourceKind,
}
#[derive(Clone)]
pub(crate) struct RuntimeCommand {
    pub(crate) output_mode: PublicOutputMode,
    pub(crate) icon_url: Option<String>,
    pub(crate) plugin_id: String,
    pub(crate) command_id: String,
    pub(crate) name: String,
    pub(crate) input_placeholder: Option<String>,
    pub(crate) mode: PublicActivationMode,
    pub(crate) input_required: bool,
    pub(crate) multi: bool,
    pub(crate) favorite: bool,
    pub(crate) revision: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImageCommand {
    pub(crate) panel: bool,
    pub(crate) runnable: bool,
    pub(crate) disabled_reason: Option<&'static str>,
    pub(crate) display_name: String,
    #[serde(skip)]
    pub(crate) baidu: bool,
    #[serde(skip)]
    favorite: bool,
    pub(crate) plugin_id: String,
    pub(crate) command_id: String,
    pub(crate) name: String,
}

fn image_commands(rows: &[InstalledView]) -> Vec<ImageCommand> {
    let mut result = Vec::new();
    for row in rows {
        if !row.enabled || row.cleanup_pending {
            continue;
        }
        for (id, command) in row.manifest.normalized_commands() {
            if command.input_capabilities.contains(&super::manifest::PublicInputCapability::ImageOcr) {
                let baidu = row.manifest.permissions.contains(&PublicPermission::CredentialsBaiduOcr);
                let disabled_reason = if row.manifest.permissions.iter().any(|p| !row.grants.contains(p)) {
                    Some("请在设置中授予 OCR 所需权限")
                } else if baidu && !row.manifest.network.as_ref().is_some_and(|n| n.https_hosts.iter().any(|h| h == "aip.baidubce.com")) {
                    Some("请在设置中授权百度服务主机")
                } else { None };
                result.push(ImageCommand {
                    panel: command.output_mode == PublicOutputMode::Panel && presented_surface(&row.manifest,PublicOutputMode::Panel),
                    disabled_reason, baidu, display_name: row.manifest.name.clone(),
                    favorite: row.commands.get(id).is_some_and(|p| p.favorite),
                    runnable: false,
                    plugin_id: row.manifest.plugin_id.clone(), command_id: id.into(),
                    name: row.commands.get(id).and_then(|p| p.name_override.clone()).unwrap_or_else(|| command.default_name.clone()),
                });
            }
        }
    }
    result.sort_by(|a, b| b.favorite.cmp(&a.favorite).then_with(|| (&a.name, &a.plugin_id, &a.command_id).cmp(&(&b.name, &b.plugin_id, &b.command_id))));
    result
}

pub(crate) trait RuntimeInvalidation: Send + Sync {
    fn invalidate_runtime(&self, retired: &ManagementEpoch);
}

/// One authority belongs to the trusted main WebView. Its mutex serializes
/// inventory mutations and request binding, never transport execution or a chooser.
type RegisteredShortcut = Arc<dyn Fn(&str, &str, &str, &str) -> Option<bool> + Send + Sync>;
pub(crate) struct Management {
    registered_shortcut: Option<RegisteredShortcut>,
    observations: Arc<super::diagnostics::Observations>,
    network_candidate: bool,
    main_results_only: bool,
    signed_surfaces: Option<u8>,
    secret_write_pending: Arc<AtomicBool>,
    epoch: Arc<()>,
    host: MacPluginLifecycle,
    appdata: PathBuf,
    pub(crate) quicklinks: Arc<crate::quicklinks::QuicklinksStore>,
    runtime_catalog: Vec<RuntimeCommand>,
    shortcut_catalog: Vec<RuntimeCommand>,
    runtime_owner: Option<Arc<()>>,
    pending: Option<Pending>,
    batch: BatchConsent,
    selection: Option<Selection>,
}
fn record_persistence(mut attempt: Option<super::diagnostics::Attempt<'_>>, result: &std::result::Result<bool, LifecycleError>) {
    use super::diagnostics::{phase, CommitOutcome, Phase};
    let (stage, outcome) = match result {
        Ok(true) => (Phase::Complete, CommitOutcome::Committed),
        Ok(false) => (Phase::Complete, CommitOutcome::NotAttempted),
        Err(LifecycleError::CommitUncertain) => (Phase::Persistence, CommitOutcome::Unknown),
        Err(_) => (Phase::Persistence, CommitOutcome::NotCommitted),
    };
    phase(&mut attempt, stage, outcome);
    if let Some(attempt) = attempt {
        attempt.finish(&result.as_ref().map(|_| ()).map_err(|e| match e {
            LifecycleError::ConsentRequired => super::PublicPluginManagementError::PermissionDenied,
            LifecycleError::CommandConflict => super::PublicPluginManagementError::NameConflict,
            LifecycleError::Stale => super::PublicPluginManagementError::StaleInventory,
            _ => super::PublicPluginManagementError::Unavailable,
        }));
    }
}
impl Management {
    fn history_grants(&self) -> crate::clipboard_history::macos_owner::Grants {
        // A signed host without a live Panel transport must not collect for persisted QA grants.
        let roles = if self.main_results_only || cfg!(all(feature = "macos-plugin-signed-presentation", not(feature = "macos-plugin-local-qa"))) {
            Some(self.signed_surfaces.unwrap_or(0))
        } else {
            self.signed_surfaces
        };
        self.host.history_grants(roles)
    }
    fn load(appdata: &Path) -> Result<Self> {
        let base = ensure_management_root(appdata).map_err(|_| Error::Storage)?;
        let inventory = ensure_private_child(&base, "inventory").map_err(|_| Error::Storage)?;
        let storage = ensure_private_child(&base, "storage").map_err(|_| Error::Storage)?;
        let settings = ensure_private_child(&base, "settings").map_err(|_| Error::Storage)?;
        Ok(Self {
            epoch: Arc::new(()),
            secret_write_pending: Arc::default(),
            registered_shortcut: None,
            observations: Default::default(),
            network_candidate: false,
            main_results_only: false,
            signed_surfaces: None,
            host: MacPluginLifecycle::load(&inventory, &storage, &settings)?,
            appdata: appdata.to_owned(),
            quicklinks: Arc::new(crate::quicklinks::QuicklinksStore::new(appdata.to_owned())),
            runtime_catalog: Vec::new(),
            shortcut_catalog: Vec::new(),
            runtime_owner: None,
            pending: None,
            batch: BatchConsent::default(),
            selection: None,
        })
    }
    pub(crate) fn diagnostic(&mut self, id: &str) -> Result<super::diagnostics::DiagnosticReport> {
        if !super::manifest::valid_plugin_id(id) { return Err(Error::InvalidPackage); }
        Ok(super::diagnostics::DiagnosticReport {
            schema_version: 1, host_version: env!("UIPILOT_HOST_RELEASE").into(),
            platform: PublicPlatform::Macos, plugin_id: id.into(), state: self.host.diagnostic_state(id),
            last_operation: self.observations.latest(id),
        })
    }
    fn allows_surface(&self, manifest: &PublicManifestV1, mode: PublicOutputMode) -> bool {
        if self.main_results_only { return false; }
        match self.signed_surfaces {
            Some(roles) => signed_package_surface(manifest, roles) == Some(mode),
            None => presented_surface(manifest, mode),
        }
    }

    fn available_output(&self, manifest: &PublicManifestV1) -> Option<PublicOutputMode> {
        if !self.allows_installed_commands(manifest) { return None; }
        let mode = manifest.normalized_commands().next()?.1.output_mode;
        (mode == PublicOutputMode::MainResult || self.allows_surface(manifest, mode)).then_some(mode)
    }

    fn allows_installed_commands(&self, manifest: &PublicManifestV1) -> bool {
        if self.main_results_only { return manifest.signed_main_result_package(); }
        self.signed_surfaces.is_none_or(|roles| {
            manifest.signed_main_result_package() || signed_package_surface(manifest, roles).is_some()
        })
    }

    fn visible_inventory(&mut self) -> Result<(u64, Vec<InstalledView>)> {
        let (revision, mut rows) = self.host.management_snapshot()?;
        rows.retain(|row| crate::settings::ManagedBuiltinFeature::from_legacy_language_plugin(&row.manifest.plugin_id).is_none());
        Ok((revision, rows))
    }

    pub(crate) fn list(&mut self) -> Result<Snapshot> {
        if self
            .pending
            .as_ref()
            .is_some_and(|p| Instant::now() >= p.expires)
        {
            self.pending = None;
        }
        self.batch.items.retain(|_, item| Instant::now() < item.expires);
        let (revision, rows) = self.visible_inventory()?;
        let authority_revision = self.host.authority_revision().to_string();
        self.shortcut_catalog = rows
            .iter()
            .filter(|row| row.enabled && !row.cleanup_pending && row.fault.is_none())
            .filter(|row| self.allows_installed_commands(&row.manifest))
            .flat_map(|row| {
                row.manifest
                    .normalized_commands()
                    .filter(|(_, c)| c.output_mode==PublicOutputMode::MainResult ||
                        (cfg!(feature="macos-plugin-local-qa") || self.signed_surfaces.is_some())
                            && self.allows_surface(&row.manifest, c.output_mode)
                            && command_surface(&row.manifest,c.output_mode,c.activation_mode,&row.grants).is_some())
                    .map(|(id, c)| RuntimeCommand {
                        output_mode:c.output_mode,
                        icon_url: row.icon_url.clone(),
                        plugin_id: row.manifest.plugin_id.clone(),
                        command_id: id.into(),
                        name: row
                            .commands
                            .get(id)
                            .and_then(|p| p.name_override.clone())
                            .unwrap_or_else(|| c.default_name.clone()),
                        favorite: row.commands.get(id).is_some_and(|p| p.favorite),
                        input_placeholder: c.input_placeholder.clone(),
                        mode: c.activation_mode,
                        input_required: c.input_required,
                        multi: row.manifest.is_multi_command(),
                        revision: authority_revision.clone(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        self.runtime_catalog=self.shortcut_catalog.iter().filter(|c| c.output_mode==PublicOutputMode::MainResult).cloned().collect();
        Ok(Snapshot {
            authority_revision: authority_revision.clone(),
            revision: revision.to_string(),
            plugins: rows.into_iter().map(|installed|{
                let supported = self.signed_surfaces.is_none_or(|roles| signed_package_surface(&installed.manifest, roles).is_some());
                let available_output = self.available_output(&installed.manifest);
                let mut row = view(installed);
                row.available_output = available_output;
                if self.main_results_only || !supported {
                    for command in &mut row.commands { command.surface = None; }
                }
                if let Some(registered) = &self.registered_shortcut {
                    for command in &mut row.commands {
                        command.hotkey_active = command.hotkey.as_ref().and_then(|key|
                            registered(&row.plugin_id, &command.id, key, &authority_revision));
                    }
                }
                row
            }).collect(),
        })
    }
    pub(crate) fn hotkey_candidates(&mut self) -> Result<Vec<(crate::macos_host::command_hotkeys::Entry, RuntimeCommand)>> {
        let snapshot = self.list()?;
        let mut result = Vec::new();
        for plugin in snapshot.plugins.into_iter().filter(|p| p.enabled && !p.cleanup_pending) {
            for command in plugin.commands {
                let Some(hotkey) = command.hotkey else { continue };
                if let Some(target) = self.shortcut_catalog.iter().find(|c| c.plugin_id == plugin.plugin_id && c.command_id == command.id) {
                    result.push((crate::macos_host::command_hotkeys::Entry {
                        plugin_id: plugin.plugin_id.clone(), command_id: command.id, hotkey, binding_revision: target.revision.clone(),
                    }, target.clone()));
                }
            }
        }
        Ok(result)
    }
    fn available_for_change(&self) -> Result<()> {
        if self.secret_write_pending.load(Ordering::Acquire) { Err(Error::Busy) } else { Ok(()) }
    }
    fn secret_field(&mut self, id: &str, key: &str, revision: &str) -> Result<()> {
        let snapshot = self.expected(revision)?;
        let plugin = snapshot.plugins.iter().find(|p| p.plugin_id == id).ok_or(Error::Stale)?;
        if plugin.cleanup_pending { return Err(Error::CleanupPending); }
        if !plugin.secret_fields.iter().any(|f| f.key == key) { return Err(Error::InvalidSetting); }
        Ok(())
    }
    fn expected(&mut self, expected: &str) -> Result<Snapshot> {
        self.available_for_change()?;
        let expected = revision(expected)?;
        let snapshot = self.list()?;
        if revision(&snapshot.revision)? != expected {
            return Err(Error::Stale);
        }
        Ok(snapshot)
    }
    pub(crate) fn reserve(&mut self, kind: SourceKind, expected: &str) -> Result<Selection> {
        self.reserve_target(kind, expected, None)
    }
    pub(crate) fn reserve_target(&mut self, kind: SourceKind, expected: &str, refresh_target: Option<String>) -> Result<Selection> {
        let current = self.expected(expected)?;
        if let Some(id) = &refresh_target {
            if !matches!(kind, SourceKind::Directory) || !current.plugins.iter().any(|p| &p.plugin_id == id && !p.cleanup_pending) {
                return Err(Error::RefreshTargetMismatch)
            }
        }
        if self.selection.is_some() {
            return Err(Error::Busy);
        }
        self.pending = None;
        self.batch = BatchConsent::default();
        let selection = Selection {
            refresh_target,
            owner: Arc::new(SelectionOwner {
                active: AtomicBool::new(true),
            }),
            epoch: self.epoch.clone(),
            revision: revision(&current.revision)?,
            kind,
        };
        self.selection = Some(selection.clone());
        Ok(selection)
    }
    pub(crate) fn selected(
        &mut self,
        selection: Selection,
        path: Option<&Path>,
    ) -> Result<Option<Preview>> {
        if !self
            .selection
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(&s.owner, &selection.owner))
        {
            return Err(Error::Stale);
        }
        self.selection = None;
        selection.owner.active.store(false, Ordering::Release);
        let current = self.expected(&selection.revision.to_string())?;
        let Some(path) = path else {
            return Ok(None);
        };
        let host = PublicPluginHost::current(PublicPlatform::Macos);
        let (package, origin) = match selection.kind {
            SourceKind::Archive => {
                let bytes = super::package_macos::read_archive_bytes(path)
                    .map_err(|_| Error::InvalidPackage)?;
                let verified = crate::updates::verified_manual_entry(&bytes);
                self.archive(&bytes, verified.as_ref())?
            }
            SourceKind::Directory => {
                let package = match self.signed_surfaces.or(self.main_results_only.then_some(0)) {
                    Some(roles) => super::package_macos::read_signed_surface_source(path, &host, true, roles),
                    None => read_directory_profile(path, &host, self.network_candidate),
                }.map_err(official::package_error)?;
                (package, InstallOrigin::Development)
            }
        };
        self.preview_package(current, package, origin, selection.refresh_target.as_deref(), false).map(Some)
    }
    fn preview_package(
        &mut self, current: Snapshot, package: VerifiedPackage, origin: InstallOrigin,
        refresh_target: Option<&str>, official: bool,
    ) -> Result<Preview> {
        if crate::settings::ManagedBuiltinFeature::from_legacy_language_plugin(&package.manifest().plugin_id).is_some() {
            return Err(Error::IncompatiblePlatform);
        }
        let mut prepared = self.host.prepare_install(package)?;
        prepared.origin = origin;
        let manifest = prepared.package().manifest();
        let old = current
            .plugins
            .iter()
            .find(|p| p.plugin_id == manifest.plugin_id);
        if let Some(target) = refresh_target {
            use super::diagnostics::{Operation, Phase, CommitOutcome};
            let failure = if &manifest.plugin_id != target {
                Some((Error::RefreshTargetMismatch, super::PublicPluginManagementError::RefreshTargetMismatch))
            } else if old.is_none_or(|row| row.version != manifest.version) {
                Some((Error::RefreshVersionMismatch, super::PublicPluginManagementError::RefreshVersionMismatch))
            } else { None };
            if let Some((error, code)) = failure {
                let mut attempt = self.observations.start(target, Operation::DevelopmentRefresh);
                super::diagnostics::phase(&mut attempt, Phase::Validation, CommitOutcome::NotAttempted);
                if let Some(attempt) = attempt { attempt.finish(&Err::<(), _>(code)); }
                return Err(error);
            }
        }
        let grants = old
            .map(|p| {
                p.permissions
                    .iter()
                    .filter(|p| p.granted)
                    .map(|p| p.permission)
                    .collect()
            })
            .unwrap_or_default();
        let values = reconcile_settings(old.map(|p| &p.values), &manifest.settings);
        let mut plugin = row(manifest, old.is_none_or(|p| p.enabled), &grants, values);
        plugin.available_output = self.available_output(manifest);
        for command in &mut plugin.commands {
            if let Some(previous) = old.and_then(|p| p.commands.iter().find(|c| c.id == command.id))
            {
                command.name_override = previous.name_override.clone();
                command.name = command
                    .name_override
                    .clone()
                    .unwrap_or_else(|| command.default_name.clone());
                command.favorite = previous.favorite;
            }
        }
        self.check_quicklink_names(plugin.commands.iter().map(|c| c.name.as_str()))?;
        let mut random = [0u8; 32];
        // macOS public libc CSPRNG, no file path or user state access.
        if unsafe { libc::getentropy(random.as_mut_ptr().cast(), random.len()) } != 0 {
            return Err(Error::Storage);
        }
        let token = random
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        plugin.icon_url = prepared.package().resource(super::icon::ICON_PATH)
            .map(|_| super::icon::prepared_url(&preview_icon_token(&token)));
        let preview = Preview {
            token: token.clone(),
            expected_revision: current.revision,
            plugin,
            required_permissions: prepared.required_permissions().iter().copied().collect(),
        };
        self.pending = Some(Pending {
            official,
            refresh: refresh_target.is_some(),
            readiness: None,
            token,
            expires: Instant::now() + Duration::from_secs(300),
            prepared,
        });
        Ok(preview)
    }
    pub(crate) fn selected_archives(&mut self, selection: Selection, paths: &[PathBuf]) -> Result<ArchiveBatch> {
        let revision = selection.revision.to_string();
        self.selected(selection, None)?;
        if !(2..=MAX_ARCHIVE_SELECTION).contains(&paths.len()) { return Err(Error::Capacity); }
        let mut result = ArchiveBatch { previews: Vec::new(), rejected: Vec::new() };
        let mut batch = BatchConsent { revision: revision.clone(), items: BTreeMap::new() };
        let mut ids = BTreeSet::new();
        for path in paths {
            let ticket = self.reserve(SourceKind::Archive, &revision)?;
            let reason = match self.selected(ticket, Some(path)) {
                Ok(Some(preview)) => {
                    let pending = self.pending.take().ok_or(Error::Stale)?;
                    if ids.insert(preview.plugin.plugin_id.clone()) {
                        batch.items.insert(preview.token.clone(), pending);
                        result.previews.push(preview);
                        continue;
                    }
                    "duplicatePluginId"
                }
                Ok(None) => return Err(Error::Stale),
                Err(e @ (Error::InvalidPackage | Error::IncompatiblePlatform | Error::IncompatibleApi |
                    Error::UnsupportedPermission | Error::Conflict | Error::CleanupPending | Error::Unsupported)) => e.code(),
                Err(e) => return Err(e),
            };
            let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            result.rejected.push(RejectedArchive { file, reason });
        }
        self.batch = batch;
        Ok(result)
    }
    // Only our own successful commit advances this batch's revision. Re-stage from
    // the reviewed bytes so a changed file on disk cannot alter the consent.
    fn activate_batch_item(&mut self, token: &str, revision: &str) -> Result<()> {
        if !self.batch.items.contains_key(token) { return Ok(()); }
        if self.pending.is_some() { return Err(Error::Busy); }
        if self.batch.revision != revision { return Err(Error::Stale); }
        let mut item = self.batch.items.remove(token).ok_or(Error::Stale)?;
        if Instant::now() >= item.expires { return Err(Error::Stale); }
        let mut fresh = self.host.prepare_install(item.prepared.package().clone())?;
        fresh.origin = item.prepared.origin.clone();
        if fresh.required_permissions() != item.prepared.required_permissions() { return Err(Error::Stale); }
        item.prepared = fresh;
        self.pending = Some(item);
        Ok(())
    }
    pub(crate) fn cancel(&mut self, token: &str) -> Result<()> {
        if self.batch.items.remove(token).is_some() { return Ok(()); }
        if !self.pending.as_ref().is_some_and(|p| p.token == token) {
            return Err(Error::Stale);
        }
        self.pending = None;
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn commit(
        &mut self,
        token: &str,
        expected: &str,
        approved: Vec<PublicPermission>,
    ) -> Result<Snapshot> {
        self.finish_commit(token, expected, approved, None, || true)
    }
    fn finish_commit(&mut self, token: &str, expected: &str, approved: Vec<PublicPermission>,
        readiness: Option<(&Arc<AtomicBool>, bool)>, admit: impl FnOnce() -> bool) -> Result<Snapshot> {
        let pending = self.pending.as_ref().filter(|p| p.token == token).ok_or(Error::Stale)?;
        if !match (&pending.readiness, readiness) {
            (Some(lease),Some((active,_))) => Arc::ptr_eq(&lease.0,active) && active.load(Ordering::Acquire),
            (None,None) => true,
            _ => false,
        } { return Err(Error::Busy); }
        // Consume even a failed matching attempt. An unknown token cannot consume
        // a different pending installation.
        let pending = self.pending.take().unwrap();
        if Instant::now() >= pending.expires {
            return Err(Error::Stale);
        }
        let current = self.expected(expected)?;
        let manifest = pending.prepared.package().manifest();
        let old = current.plugins.iter().find(|p| p.plugin_id == manifest.plugin_id);
        self.check_quicklink_names(manifest.normalized_commands().map(|(id, command)| {
            old.and_then(|p| p.commands.iter().find(|c| c.id == id)).and_then(|c| c.name_override.as_deref()).unwrap_or(&command.default_name)
        }))?;
        let unique: BTreeSet<_> = approved.iter().copied().collect();
        if unique.len() != approved.len() {
            return Err(Error::ConsentRequired);
        }
        if unique != *pending.prepared.required_permissions() { return Err(Error::ConsentRequired); }
        use super::diagnostics::Operation;
        let operation = if pending.refresh {
            Operation::DevelopmentRefresh
        } else if old.is_some() {
            Operation::Replace
        } else {
            Operation::Prepare
        };
        if (pending.refresh || readiness.is_some()) && !readiness.is_some_and(|(_,ready)| ready) {
            use super::diagnostics::{Phase, CommitOutcome};
            let mut attempt = self.observations.start(&manifest.plugin_id, operation);
            super::diagnostics::phase(&mut attempt, Phase::Readiness, CommitOutcome::NotAttempted);
            if let Some(attempt) = attempt { attempt.finish(&Err::<(), _>(super::PublicPluginManagementError::RuntimeNotReady)); }
            return Err(Error::RuntimeNotReady);
        }
        if !admit() { return Err(Error::Stale); }
        let mut attempt = self.observations.start(&manifest.plugin_id, operation);
        let result = self.host.commit_prepared(pending.prepared, &unique, pending.refresh);
        record_persistence(attempt.take(), &result);
        // A proven pre-rename failure is local to this item. Keep sibling
        // consent, windows and active timers only if the pinned file is intact.
        if pending.official && matches!(result, Err(LifecycleError::Storage | LifecycleError::FavoriteNotSaved))
            && self.host.management_snapshot().is_ok() {
            return Err(Error::InstallNotCommitted);
        }
        result?;
        let snapshot = self.list()?;
        self.batch.revision = snapshot.revision.clone();
        Ok(snapshot)
    }
    pub(crate) fn enabled(&mut self, id: &str, enabled: bool, expected: &str) -> Result<Snapshot> {
        let observations = self.observations.clone();
        let attempt = observations.start(id, super::diagnostics::Operation::Enable);
        if let Err(error) = self.expected(expected) {
            if let Some(attempt) = attempt { attempt.finish(&Err::<(), _>(match error {
                Error::Stale => super::PublicPluginManagementError::StaleInventory,
                _ => super::PublicPluginManagementError::Unavailable,
            })); }
            return Err(error);
        }
        let result = self.host.set_enabled(id, enabled);
        record_persistence(attempt, &result);
        result?;
        self.list()
    }
    #[cfg(all(test,feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
    pub(super) fn use_signed_window_test_profile(&mut self) { self.signed_surfaces = Some(2); }

    pub(crate) fn permission(
        &mut self,
        id: &str,
        permission: PublicPermission,
        granted: bool,
        expected: &str,
    ) -> Result<Snapshot> {
        self.expected(expected)?;
        self.host.set_permission(id, permission, granted)?;
        self.list()
    }
    pub(crate) fn settings(
        &mut self,
        id: &str,
        updates: &BTreeMap<String, Value>,
        expected: &str,
    ) -> Result<Snapshot> {
        self.expected(expected)?;
        self.host.save_settings(id, updates)?;
        self.list()
    }
    pub(crate) fn command_preference(
        &mut self,
        id: &str,
        command_id: &str,
        mut preference: CommandPreference,
        expected: &str,
    ) -> Result<Snapshot> {
        let current = self.expected(expected)?;
        let command = current.plugins.iter().find(|p| p.plugin_id == id)
            .and_then(|p| p.commands.iter().find(|c| c.id == command_id)).ok_or(Error::InvalidCommand)?;
        preference.hotkey = command.hotkey.clone();
        self.check_quicklink_names(std::iter::once(preference.name_override.as_deref().unwrap_or(&command.default_name)))?;
        self.host
            .set_command_preference(id, command_id, preference)?;
        self.list()
    }
    pub(crate) fn shortcut_target(
        &mut self,
        id: &str,
        cmd: &str,
        hotkey: Option<&str>,
        expected: &str,
    ) -> Result<(CommandPreference, Option<PublicOutputMode>)> {
        let current = self.expected(expected)?;
        let row = current
            .plugins
            .iter()
            .find(|p| p.plugin_id == id && !p.cleanup_pending)
            .ok_or(Error::Stale)?;
        let command = row
            .commands
            .iter()
            .find(|c| c.id == cmd)
            .ok_or(Error::InvalidCommand)?;
        if let Some(text) = hotkey.as_deref() {
            let key = crate::macos_host::hotkey::chord_id(text).ok_or(Error::InvalidCommand)?;
            if current.plugins.iter().any(|p| {
                p.commands.iter().any(|c| {
                    (p.plugin_id != id || c.id != cmd)
                        && c.hotkey
                            .as_deref()
                            .and_then(crate::macos_host::hotkey::chord_id)
                            == Some(key)
                })
            }) {
                return Err(Error::Conflict);
            }
        }
        let runnable = self.shortcut_catalog.iter().find(|c| c.plugin_id == id && c.command_id == cmd).map(|c|c.output_mode);
        Ok((
            CommandPreference {
                hotkey: command.hotkey.clone(),
                name_override: command.name_override.clone(),
                favorite: command.favorite,
            },
            runnable,
        ))
    }
    #[cfg(test)]
    pub(crate) fn command_shortcut(
        &mut self,
        id: &str,
        cmd: &str,
        hotkey: Option<String>,
        expected: &str,
    ) -> Result<Snapshot> {
        self.commit_shortcut(id, cmd, hotkey, expected, || true)
    }
    pub(crate) fn commit_shortcut(
        &mut self,
        id: &str,
        cmd: &str,
        hotkey: Option<String>,
        expected: &str,
        admit: impl FnOnce() -> bool,
    ) -> Result<Snapshot> {
        let (mut preference, _) = self.shortcut_target(id, cmd, hotkey.as_deref(), expected)?;
        if !admit() {
            return Err(Error::Stale);
        }
        preference.hotkey = hotkey;
        self.host.set_command_preference(id, cmd, preference)?;
        self.list()
    }

    /// Shared launcher favorite IPC only changes the named stable command.
    pub(crate) fn favorite(&mut self, id: &str, command_id: &str, favorite: bool) -> Result<()> {
        let current = self.list()?;
        let command = current
            .plugins
            .iter()
            .find(|p| p.plugin_id == id)
            .and_then(|p| p.commands.iter().find(|c| c.id == command_id))
            .ok_or(Error::Stale)?;
        self.command_preference(
            id,
            command_id,
            CommandPreference {
                hotkey: None,
                name_override: command.name_override.clone(),
                favorite,
            },
            &current.revision,
        )?;
        Ok(())
    }
    pub(crate) fn remove(&mut self, id: &str, expected: &str) -> Result<Snapshot> {
        self.available_for_change()?;
        self.host.remove_expected(id, revision(expected)?)?;
        self.list()
    }
    fn check_quicklink_names<'a>(&self, names: impl Iterator<Item = &'a str>) -> Result<()> {
        let links = self.quicklinks.list();
        if links.load_error.is_some() { return Err(Error::Storage); }
        if names.into_iter().any(|name| matches!(name, "ocr" | "translate") || links.items.iter().any(|q| q.command == name)) { return Err(Error::Conflict); }
        Ok(())
    }
    pub(crate) fn save_quicklink(&mut self, input: crate::quicklinks::QuicklinkSaveInput)
        -> Result<std::result::Result<crate::quicklinks::QuicklinkView, crate::quicklinks::QuicklinkErrorCode>> {
        // Keep inherited aliases reserved even though their old plugin rows are hidden.
        let (_, rows) = self.host.management_snapshot()?;
        let mut names: Vec<_> = rows.iter().flat_map(|row| row.manifest.normalized_commands().map(|(id, command)| {
            row.commands.get(id).and_then(|p| p.name_override.clone()).unwrap_or_else(|| command.default_name.clone())
        })).collect();
        names.extend(super::host_command_names::host_command_names().map(str::to_owned));
        Ok(crate::macos_quicklinks::save_validated(&self.quicklinks, input, &names))
    }
    fn reset(&mut self) {
        if let Some(selection) = self.selection.take() {
            selection.owner.active.store(false, Ordering::Release);
        }
        self.pending = None;
        self.batch = BatchConsent::default();
    }
}
/// Default has no paths, files or startup side effects. Load failure is local to
/// the management command and can be retried; it never prevents application boot.
#[derive(Clone)]
pub(crate) struct ManagementEpoch(Arc<()>);
impl ManagementEpoch {
    pub(crate) fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
type SecretWrite = Arc<dyn Fn(&str, &str, Option<&crate::macos_keychain::SecretBytes>) -> Result<()> + Send + Sync>;
struct PendingSecretWrite(Arc<AtomicBool>);
impl Drop for PendingSecretWrite {
    fn drop(&mut self) { self.0.store(false, Ordering::Release); }
}
#[derive(Default)]
pub(crate) struct ManagementState {
    #[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
    pub(crate) signed_renderer_roles: std::sync::atomic::AtomicU8,
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(crate) folder_receipt: crate::macos_plugin_management::folder::Receipts,
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    paste_inventory:Mutex<Option<(u64, crate::panel_effects::EffectLease)>>,
    pub(crate) history_paste:std::sync::OnceLock<Arc<dyn super::panel_document_macos::HistoryPastePort>>,
    pub(crate) history_owner: std::sync::OnceLock<crate::clipboard_history::macos_owner::HistoryOwner>,
    pub(crate) registered_shortcut: std::sync::OnceLock<RegisteredShortcut>,
    pub(crate) hotkeys_changed: std::sync::OnceLock<Arc<dyn Fn() + Send + Sync>>,
    pub(crate) timers:std::sync::OnceLock<Arc<super::timer_macos::Timers>>,
    pub(crate) notifications:std::sync::OnceLock<Arc<super::notifications_macos::Notifications>>,
    observations: Arc<super::diagnostics::Observations>,
    pub(crate) panel_runtime: std::sync::OnceLock<Weak<super::launcher_runtime_macos::LauncherRuntime>>,
    network_candidate: AtomicBool,
    pub(super) panel_status: std::sync::OnceLock<Arc<dyn Fn(crate::panel_status::PanelStatusEvent) -> bool + Send + Sync>>,
    baidu: std::sync::OnceLock<super::runtime_data_macos::PrepareBaidu>,
    youdao: std::sync::OnceLock<super::runtime_data_macos::PrepareYoudao>,
    pub(super) windows: Mutex<super::window_document_macos::WindowDocuments>,
    pub(super) file_pickers: super::window_document_macos::FilePickers,
    pub(super) panels: Mutex<super::panel_document_macos::PanelDocuments>,
    pub(super) shares: Arc<Mutex<super::share_macos::Shares>>,
    inner: Mutex<Option<Management>>,
    updating: Arc<AtomicBool>,
    secret_presence: Option<super::runtime_data_macos::SecretPresence>,
    secret_write: Option<SecretWrite>,
    read_bearer: Option<super::network::macos::ReadBearer>,
    secret_write_pending: Arc<AtomicBool>,
    quicklinks: Mutex<Option<(PathBuf, Arc<crate::quicklinks::QuicklinksStore>)>>,
    // Short ownership lock, never held over the management mutex or any IO.
    epoch: Mutex<Arc<()>>,
    staged_probe: Mutex<Weak<AtomicBool>>,
    runtime_hook: Mutex<Option<Weak<dyn RuntimeInvalidation>>>,
    #[cfg(test)]
    pub(crate) before_reset_hook: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    // Rust drops struct fields in declaration order. Keep this last so the
    // receiver observes disconnection only after the inventory flock is released.
    #[cfg(test)]
    exit_notice: std::sync::OnceLock<std::sync::mpsc::Sender<()>>,
}
impl ManagementState {
    #[cfg(test)]
    pub(super) fn finish_test_host(self: Arc<Self>) {
        let (notice, released) = std::sync::mpsc::channel();
        self.exit_notice.set(notice).expect("one exit per test host");
        drop(self);
        assert_eq!(
            released.recv_timeout(Duration::from_secs(5)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected),
            "runtime retirement still owns the previous test host"
        );
    }

    pub(crate) fn register_panel_status(&self, publish: Arc<dyn Fn(crate::panel_status::PanelStatusEvent) -> bool + Send + Sync>) -> bool {
        self.panel_status.set(publish).is_ok()
    }
    pub(crate) fn register_baidu(&self, prepare: super::runtime_data_macos::PrepareBaidu) -> bool { self.baidu.set(prepare).is_ok() }
    pub(crate) fn register_youdao(&self, prepare: super::runtime_data_macos::PrepareYoudao) -> bool { self.youdao.set(prepare).is_ok() }
    pub(crate) fn enable_signed_network_candidate(&self) { self.network_candidate.store(true, Ordering::Release); }
    pub(crate) fn with_secret_presence(presence: super::runtime_data_macos::SecretPresence) -> Self {
        Self { secret_presence: Some(presence), ..Self::default() }
    }
    pub(crate) fn native() -> Self {
        use crate::macos_keychain::{NativeKeychain, Owner, Vault};
        let presence = |id: &str, key: &str| {
            let vault: Vault<NativeKeychain> = Vault::new(NativeKeychain::default());
            vault.authorize(Owner::Plugin(id.to_owned()))
                .and_then(|token| vault.contains(&token, key))
                .map_err(|_| super::runtime_data_macos::DataRuntimeError::Storage)
        };
        let write: SecretWrite = Arc::new(|id, key, value| {
            let vault: Vault<NativeKeychain> = Vault::new(NativeKeychain::default());
            let token = vault.authorize(Owner::Plugin(id.to_owned())).map_err(|_| Error::SecretWriteUnavailable)?;
            let result = match value {
                Some(bytes) => vault.write(&token, key, bytes),
                None => vault.delete(&token, key).map(|_| ()),
            };
            result.map_err(|error| match error {
                crate::macos_keychain::Error::MissingEntitlement => Error::SecretWriteMissingEntitlement,
                crate::macos_keychain::Error::InteractionRequired => Error::SecretWriteInteractionRequired,
                crate::macos_keychain::Error::MutationUnconfirmed => Error::SecretWriteUncertain,
                _ => Error::SecretWriteUnavailable,
            })
        });
        let read_bearer: super::network::macos::ReadBearer = Arc::new(|id, key| {
            let vault: Vault<NativeKeychain> = Vault::new(NativeKeychain::default());
            vault.authorize(Owner::Plugin(id.to_owned())).and_then(|token| vault.read(&token, key))
                .map_err(|_| super::network::PluginNetworkErrorCode::CredentialUnavailable)
        });
        Self { read_bearer: Some(read_bearer), secret_write: Some(write), ..Self::with_secret_presence(Arc::new(presence)) }
    }
    pub(crate) fn secret_status(
        &self, appdata: &Path, epoch: ManagementEpoch, id: &str, key: &str, revision: &str,
    ) -> Result<bool> {
        let validate = |m: &mut Management| m.secret_field(id, key, revision);
        self.with_epoch(appdata, epoch.clone(), validate)?;
        let probe = self.secret_presence.as_ref().ok_or(Error::SecretStatusUnavailable)?;
        // Keychain may block. Never hold the management or epoch mutex during SecItemCopyMatching.
        let result = probe(id, key).map_err(|_| Error::SecretStatusUnavailable);
        self.with_epoch(appdata, epoch, validate)?;
        result
    }
    pub(crate) fn change_secret(
        &self, appdata: &Path, epoch: ManagementEpoch, id: &str, key: &str,
        revision: &str, value: Option<&crate::macos_keychain::SecretBytes>,
    ) -> Result<Snapshot> {
        if value.is_some_and(|bytes| bytes.as_bytes().is_empty() || bytes.as_bytes().len() > 64 * 1024) {
            return Err(Error::InvalidSetting);
        }
        let write = self.secret_write.as_ref().ok_or(Error::SecretWriteUnavailable)?;
        let _reservation = self.with_epoch(appdata, epoch.clone(), |m| {
            m.secret_field(id, key, revision)?;
            // Only changed under the serial management lock. The guard remains
            // live across reset and native IO and releases on every exit path.
            m.secret_write_pending.store(true, Ordering::Release);
            let guard = PendingSecretWrite(m.secret_write_pending.clone());
            m.host.begin_secret_change(id, key)?;
            Ok(guard)
        })?;
        let outcome = write(id, key, value);
        // Generation retirement is durable even if the native operation fails.
        // A lost caller cannot interpret that failure as a confirmed rollback.
        let snapshot = self.with_epoch(appdata, epoch, |m| m.list()).map_err(|_| Error::SecretWriteUncertain)?;
        outcome?;
        Ok(snapshot)
    }
    pub(crate) fn purge(&self, appdata: &Path, epoch: ManagementEpoch, id: &str, revision_text: &str) -> Result<Snapshot> {
        let expected = revision(revision_text)?;
        let (_reservation, receipt, keys) = self.with_epoch(appdata, epoch.clone(), |m| {
            m.available_for_change()?;
            m.secret_write_pending.store(true, Ordering::Release);
            let guard = PendingSecretWrite(m.secret_write_pending.clone());
            let (receipt, keys) = m.host.begin_purge(id, expected)?;
            Ok((guard, receipt, keys))
        })?;
        for key in keys {
            if !self.current_epoch(&epoch.0) { return Err(Error::CleanupPending); }
            let delete = self.secret_write.as_ref().ok_or(Error::CleanupPending)?;
            delete(id, &key, None).map_err(|_| Error::CleanupPending)?;
        }
        if self.history_owner.get().is_some_and(|owner| !owner.drained()) { return Err(Error::CleanupPending); }
        self.with_epoch(appdata, epoch, |m| {
            m.host.finish_purge(appdata, id, receipt)?;
            m.list()
        })
    }
    pub(crate) fn quicklinks(&self, appdata: &Path) -> Result<Arc<crate::quicklinks::QuicklinksStore>> {
        let mut slot = self.quicklinks.lock().map_err(|_| Error::Storage)?;
        if let Some((root, store)) = slot.as_ref() {
            return if root == appdata { Ok(store.clone()) } else { Err(Error::Storage) };
        }
        let store = Arc::new(crate::quicklinks::QuicklinksStore::new(appdata.to_owned()));
        *slot = Some((appdata.to_owned(), store.clone()));
        Ok(store)
    }

    fn start_page_probe(&self, epoch: &ManagementEpoch) -> Result<Arc<AtomicBool>> {
        let page = self.epoch.lock().map_err(|_| Error::Storage)?;
        if !Arc::ptr_eq(&page, &epoch.0) { return Err(Error::Stale); }
        let mut slot = self.staged_probe.lock().map_err(|_| Error::Storage)?;
        if slot.upgrade().is_some_and(|a| a.load(Ordering::Acquire)) { return Err(Error::Busy); }
        let active = Arc::new(AtomicBool::new(true));
        *slot = Arc::downgrade(&active);
        Ok(active)
    }
    pub(super) fn record_execution(
        &self, owner: &Arc<()>, request: &InstalledRequest, success: bool, current: impl FnOnce() -> bool,
    ) -> Result<()> {
        let root = self.inner.lock().map_err(|_| Error::Storage)?.as_ref().ok_or(Error::Stale)?.appdata.clone();
        self.with(&root, |m| {
            let id = &request.binding().context().plugin_id;
            if !m.runtime_owner.as_ref().is_some_and(|o| Arc::ptr_eq(o, owner)) && !m.host.independent_owner(id, owner) {
                return Err(Error::Stale);
            }
            if !current() { return Err(Error::Stale); }
            m.host.record_execution(request, success, Instant::now())?;
            Ok(())
        })
    }
    pub(crate) fn set_enabled(
        &self, root: &Path, epoch: ManagementEpoch, id: &str, enabled: bool, revision: &str,
    ) -> Result<Snapshot> {
        enum Step { Done(Snapshot), Recover(super::package_macos::VerifiedPackage, Arc<AtomicBool>) }
        let step = self.with_epoch(root, epoch.clone(), |m| {
            m.expected(revision)?;
            if enabled {
                if let Some(package) = m.host.disabled_package(id, m.network_candidate || m.signed_surfaces.is_some())? {
                    if (m.main_results_only || m.signed_surfaces.is_some()) && !m.allows_installed_commands(package.manifest()) {
                        return Err(Error::RuntimeNotReady);
                    }
                    let active = self.start_page_probe(&epoch)?;
                    return Ok(Step::Recover(package, active));
                }
            }
            m.enabled(id, enabled, revision).map(Step::Done)
        })?;
        let (package, active) = match step {
            Step::Done(snapshot) => return Ok(snapshot),
            Step::Recover(package, active) => (package, active),
        };
        let runtime = self.panel_runtime.get().and_then(Weak::upgrade);
        let graph = package.runtime_modules().ok();
        let mut nonce = [0u8; 32];
        if unsafe { libc::getentropy(nonce.as_mut_ptr().cast(), nonce.len()) } != 0 { return Err(Error::Storage); }
        let token = nonce.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let ready = runtime.zip(graph).is_some_and(|(runtime, graph)| runtime.check_staged(&token, &graph, package.readiness_profile(), &active));
        self.with_epoch(root, epoch.clone(), |m| {
            m.expected(revision)?;
            if !self.epoch.lock().is_ok_and(|page| Arc::ptr_eq(&page, &epoch.0) && active.swap(false, Ordering::AcqRel)) { return Err(Error::Stale); }
            let mut attempt = m.observations.start(id, super::diagnostics::Operation::Enable);
            if !ready {
                use super::diagnostics::{phase, Phase, CommitOutcome};
                phase(&mut attempt, Phase::Readiness, CommitOutcome::NotAttempted);
                if let Some(a) = attempt { a.finish(&Err::<(), _>(super::PublicPluginManagementError::RuntimeNotReady)); }
                return Err(Error::RuntimeNotReady);
            }
            let result = m.host.recover_enabled(id);
            record_persistence(attempt, &result);
            result?;
            m.list()
        })
    }
    pub(crate) fn commit_install(&self, root: &Path, epoch: ManagementEpoch, token: &str, revision: &str, approved: Vec<PublicPermission>) -> Result<Snapshot> {
        enum Admission {
            Complete(Snapshot),
            Verify(Option<Arc<super::launcher_runtime_macos::LauncherRuntime>>, Option<super::runtime_modules::RuntimeModuleGraph>, (bool,bool,bool), Arc<AtomicBool>),
        }
        let admission = self.with_epoch(root, epoch.clone(), |m| {
            m.expected(revision)?;
            m.activate_batch_item(token, revision)?;
            let _hold = self.hold_replacement(m, token)?;
            if m.pending.as_ref().is_some_and(|p| p.token == token && m.host.source_only(&p.prepared)) {
                return m.finish_commit(token, revision, approved.clone(), None, || true).map(Admission::Complete);
            }
            let pending = m.pending.as_mut().filter(|p| p.token == token && Instant::now() < p.expires).ok_or(Error::Stale)?;
            let runtime = self.panel_runtime.get().and_then(Weak::upgrade).filter(|r| r.available());
            let manifest = pending.prepared.package().manifest();
            let signed_surface = m.signed_surfaces.and_then(|roles| signed_package_surface(manifest, roles));
            if (m.main_results_only || m.signed_surfaces.is_some()) && signed_surface.is_none() && !manifest.signed_main_result_package() {
                if pending.official { m.pending = None; }
                return Err(Error::RuntimeNotReady);
            }
            if pending.refresh || m.network_candidate || signed_surface.is_some() {
                if pending.readiness.is_some() { return Err(Error::Busy); }
                let grants: BTreeSet<_> = approved.iter().copied().collect();
                if grants.len() != approved.len() || &grants != pending.prepared.required_permissions() {
                    m.pending = None;
                    return Err(Error::ConsentRequired);
                }
                let graph = pending.prepared.package().runtime_modules().ok();
                let active = self.start_page_probe(&epoch)?;
                pending.readiness = Some(PendingReadiness(active.clone()));
                return Ok(Admission::Verify(runtime, graph, pending.prepared.package().readiness_profile(), active));
            }
            m.finish_commit(token, revision, approved.clone(), None, || true).map(Admission::Complete)
        })?;
        match admission {
            Admission::Complete(snapshot) => Ok(snapshot),
            Admission::Verify(runtime, graph, profile, active) => {
                let ready = runtime.zip(graph).is_some_and(|(runtime, graph)| {
                    runtime.check_staged(token, &graph, profile, &active)
                });
                self.with_epoch(root, epoch.clone(), |m| {
                    // A window or background task could have started during the unlocked probe.
                    let _hold = self.hold_replacement(m, token)?;
                    m.finish_commit(token, revision, approved, Some((&active,ready)), || {
                        // Admission linearizes with page close after all pre-commit checks.
                        self.epoch.lock().is_ok_and(|page| {
                            Arc::ptr_eq(&page, &epoch.0) && active.swap(false, Ordering::AcqRel)
                        })
                    })
                })
            }
        }
    }
    pub(crate) fn epoch(&self) -> Result<ManagementEpoch> {
        Ok(ManagementEpoch(
            self.epoch.lock().map_err(|_| Error::Storage)?.clone(),
        ))
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(crate) fn publish_folder_if_current(
        &self,
        page: &ManagementEpoch,
        ready: impl FnOnce() -> bool,
        publish: &mut dyn FnMut(),
    ) -> bool {
        self.epoch.lock().is_ok_and(|current| {
            if !Arc::ptr_eq(&current, &page.0) || !ready() {
                return false;
            }
            publish();
            true
        })
    }
    fn current_epoch(&self, epoch: &Arc<()>) -> bool {
        self.epoch
            .lock()
            .ok()
            .is_some_and(|e| Arc::ptr_eq(&e, epoch))
    }
    pub(crate) fn package_icon(&self, appdata: &Path, path: &str) -> Option<Vec<u8>> {
        let request = super::icon::parse_request_path(path)?;
        self.with(appdata, |manager| match request {
            super::icon::IconRequest::Installed { plugin_id, generation } =>
                Ok(manager.host.installed_icon(&plugin_id, generation)?),
            super::icon::IconRequest::Prepared { token } => {
                manager.list()?;
                Ok(manager.pending.iter().chain(manager.batch.items.values())
                    .find(|pending| Instant::now() < pending.expires && preview_icon_token(&pending.token) == token)
                    .and_then(|pending| pending.prepared.package().resource(super::icon::ICON_PATH))
                    .map(<[u8]>::to_vec))
            }
        }).ok().flatten()
    }
    pub(crate) fn register_notifications(&self, notifications: Arc<super::notifications_macos::Notifications>) -> bool {
        let Ok(mut inventory) = self.inner.lock() else { return false };
        if self.notifications.set(notifications.clone()).is_err() { return false; }
        if let Some(manager) = inventory.as_mut() {
            manager.host.set_notifications(notifications);
        }
        true
    }

    fn open_inventory(&self, appdata: &Path, state: &mut Option<Management>) -> Result<()> {
        if state.is_none() {
            let mut manager = Management::load(appdata)?;
            if let Some(host)=self.notifications.get(){manager.host.set_notifications(host.clone());}
            manager.observations = self.observations.clone();
            manager.quicklinks = self.quicklinks(appdata)?;
            manager.secret_write_pending = self.secret_write_pending.clone();
            if let Some(prepare) = self.baidu.get() { manager.host.set_baidu(prepare.clone()); }
            if let Some(prepare) = self.youdao.get() { manager.host.set_youdao(prepare.clone()); }
            if let Some(reader) = &self.read_bearer { manager.host.set_read_bearer(reader.clone()); }
            if let Some(presence) = &self.secret_presence {
                manager.host.set_secret_presence(presence.clone());
            }
            *state = Some(manager);
        }
        Ok(())
    }

    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(crate) fn warm_paste_inventory(&self, appdata: &Path) -> Result<()> {
        if !self.network_candidate.load(Ordering::Acquire)
            || !appdata.join("plugin-management-v1").try_exists().map_err(|_| Error::Storage)?
        {
            return Ok(());
        }
        let mut state = self.inner.try_lock().map_err(|_| Error::Busy)?;
        self.open_inventory(appdata, &mut state)
    }

    pub(crate) fn with<T>(
        &self,
        appdata: &Path,
        operation: impl FnOnce(&mut Management) -> Result<T>,
    ) -> Result<T> {
        self.with_epoch(appdata, self.epoch()?, operation)
    }
    pub(crate) fn with_epoch<T>(
        &self,
        appdata: &Path,
        epoch: ManagementEpoch,
        operation: impl FnOnce(&mut Management) -> Result<T>,
    ) -> Result<T> {
        let mut state = self.inner.lock().map_err(|_| Error::Storage)?;
        if self.updating.load(Ordering::Acquire) { return Err(Error::Busy); }
        if !self.current_epoch(&epoch.0) {
            return Err(Error::Stale);
        }
        self.open_inventory(appdata, &mut state)?;
        let manager = state.as_mut().unwrap();
        manager.registered_shortcut = self.registered_shortcut.get().cloned();
        manager.network_candidate = self.network_candidate.load(Ordering::Acquire);
        let runtime=self.panel_runtime.get().and_then(std::sync::Weak::upgrade);
        manager.signed_surfaces = runtime.as_ref().and_then(|runtime| runtime.signed_surfaces());
        manager.main_results_only = runtime
            .is_some_and(|runtime| runtime.main_results_only());
        if !Arc::ptr_eq(&manager.epoch, &epoch.0) {
            manager.reset();
            manager.epoch = epoch.0.clone();
        }
        if !self.current_epoch(&epoch.0) {
            manager.reset();
            return Err(Error::Stale);
        }
        // A close can retire ownership while an already-admitted disk operation
        // finishes. It never waits on this IO lock and never claims disk rollback.
        let previous_revision = manager.host.revision();
        let previous_authority = manager.host.authority_revision();
        let result = operation(manager);
        #[cfg(feature="macos-plugin-runtime-acceptance")]
        if manager.host.authority_revision()!=previous_authority || matches!(&result,Err(Error::Storage|Error::CommitUncertain)){
            self.retire_paste_authority();
        }
        if let Some(owner) = self.history_owner.get() {
            let grants = if matches!(&result, Err(Error::Storage | Error::CommitUncertain)) {
                Default::default()
            } else {
                manager.history_grants()
            };
            owner.update(appdata, grants);
        }
        if manager.host.authority_revision() != previous_authority || matches!(&result, Err(Error::CommitUncertain)) {
            if let Some(refresh) = self.hotkeys_changed.get() { refresh(); }
        }
        if manager.host.revision() != previous_revision && manager.pending.as_ref().is_some_and(|p| p.readiness.is_some()) {
            manager.pending = None;
        }
        self.panels.lock().map_err(|_| Error::Storage)?.inventory_changed(manager.host.authority_revision());
        self.windows.lock().map_err(|_|Error::Storage)?.inventory_changed(manager.host.authority_revision());
        self.shares.lock().map_err(|_| Error::Storage)?.inventory_changed(manager.host.authority_revision());
        let retired = !self.current_epoch(&epoch.0);
        if matches!(&result, Err(Error::Storage | Error::CommitUncertain)) {
            if let Ok(mut windows)=self.windows.lock(){windows.close();}
            self.reset_shares();
            // Never retry a mutation. Release the poisoned controller/locks and
            // discard consent; the next explicit command may strictly reload
            // the actual durable document, including a completed uncertain write.
            manager.reset();
            state.take();
            if let Ok(mut current) = self.epoch.lock() {
                if Arc::ptr_eq(&current, &epoch.0) {
                    *current = Arc::new(());
                }
            }
            // Preserve the material uncertainty even if a window close raced it.
            return result;
        }
        if retired {
            manager.reset();
            return Err(Error::Stale);
        }
        result
    }
    pub(crate) fn selection_current(&self, selection: &Selection) -> bool {
        self.current_epoch(&selection.epoch) && selection.owner.active.load(Ordering::Acquire)
    }
    pub(crate) fn register_timers(self:&Arc<Self>,timers:Arc<super::timer_macos::Timers>)->bool{
        let weak=Arc::downgrade(self);
        if timers.changed.set(Box::new(move |id|{
            if let Some(host)=weak.upgrade() {
                let doc=host.windows.lock().ok().and_then(|windows|windows.document(id));
                if let Some(doc)=doc{doc.signal_timer();}
            }
        })).is_err(){return false;}
        self.timers.set(timers).is_ok()
    }
    pub(crate) fn with_free_command_chord<T>(&self,root:&Path,key:u32,apply:impl FnOnce()->T)->Result<Option<T>> {
        // An uninitialized inventory cannot hold a reservation. Retain its lock
        // until the settings write finishes so a concurrent first import waits.
        {
            let inner=self.inner.lock().map_err(|_|Error::Storage)?;
            if inner.is_none() && !root.join("plugin-management-v1").try_exists().map_err(|_|Error::Storage)? {
                return Ok(Some(apply()));
            }
        }
        self.with(root,|m| {
            let held=m.list()?.plugins.iter().any(|p|p.commands.iter().any(|c|
                c.hotkey.as_deref().and_then(crate::macos_host::hotkey::chord_id)==Some(key)));
            Ok((!held).then(apply))
        })
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    fn retire_paste_authority(&self) {
        let previous = self
            .paste_inventory
            .lock()
            .ok()
            .and_then(|mut current| current.take());
        if let Some((_, lease)) = previous {
            lease.revoke();
        }
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(super) fn paste_authority_at(&self, revision: u64) -> Result<crate::panel_effects::EffectLease> {
        let mut current = self.paste_inventory.lock().map_err(|_| Error::Storage)?;
        let (stored, lease) =
            current.get_or_insert_with(|| (revision, crate::panel_effects::EffectLease::new()));
        if *stored != revision {
            return Err(Error::Stale);
        }
        Ok(lease.clone())
    }
    pub(crate) fn paste_capture_needed(&self) -> bool {
        let roles = self.panel_runtime.get().and_then(Weak::upgrade)
            .and_then(|runtime| runtime.signed_surfaces().or_else(|| runtime.main_results_only().then_some(0)));
        self.inner.try_lock().is_ok_and(|state| state.as_ref().is_some_and(|m| m.host.paste_capture_needed(roles)))
    }
    pub(crate) fn history_paste_role_available(&self) -> bool {
        self.panel_runtime.get().and_then(Weak::upgrade).is_some_and(|runtime| {
            runtime.available() && !runtime.main_results_only() && runtime.signed_surfaces().is_none_or(|roles|
                roles & super::package_macos::SIGNED_PANEL_ROLE != 0)
        })
    }
    pub(crate) fn reset_shares(&self) {
        if let Ok(mut panels) = self.panels.lock() { panels.close(); }
        if let Ok(mut shares) = self.shares.lock() { shares.reset(); }
    }
    pub(crate) fn reset(&self) {
        #[cfg(feature="macos-plugin-runtime-acceptance")] self.retire_paste_authority();
        if let Ok(mut windows)=self.windows.lock(){windows.close();}
        self.reset_page();
    }
    pub(crate) fn reset_page(&self) {
        self.reset_shares();
        let retired = match self.epoch.lock() {
            Ok(mut epoch) => {
                if let Some(active) = self.staged_probe.lock().ok().and_then(|slot| slot.upgrade()) {
                    active.store(false, Ordering::Release);
                }
                ManagementEpoch(std::mem::replace(&mut *epoch, Arc::new(())))
            },
            Err(_) => return,
        };
        #[cfg(feature="macos-plugin-runtime-acceptance")]
        self.folder_receipt.retire(&retired);
        #[cfg(test)]
        {
            let hook = self.before_reset_hook.lock().unwrap().take();
            if let Some(hook) = hook {
                hook();
            }
        }
        let hook = self
            .runtime_hook
            .lock()
            .ok()
            .and_then(|h| h.as_ref().and_then(Weak::upgrade));
        if let Some(hook) = hook {
            hook.invalidate_runtime(&retired);
        }
    }
    pub(crate) fn register_runtime(&self, hook: Weak<dyn RuntimeInvalidation>) -> bool {
        let Ok(mut current) = self.runtime_hook.lock() else {
            return false;
        };
        if current.as_ref().and_then(Weak::upgrade).is_some() {
            return false;
        }
        *current = Some(hook);
        true
    }
    pub(crate) fn runtime_epoch_current(&self, epoch: &ManagementEpoch) -> bool {
        self.current_epoch(&epoch.0)
    }
    /// Caller identities are supplied by a native Panel controller. No WebView IPC
    /// accepts an identity, generation, or inventory revision supplied by a package.
    pub(super) fn attach_guarded_window(&self,root:&Path,epoch:&ManagementEpoch,context:&super::request_contract::PluginRequestContext,
        revision:u64,session:u64,authority:Arc<super::webview_audio_guard::WebViewGuardAuthority>,guard:super::webview_audio_guard::WebViewGuardHandle,
        update:super::window_document_macos::WindowUpdate)->Result<Arc<super::window_document_macos::WindowDocument>>{
        self.attach_guarded_window_if(root,epoch,context,revision,session,authority,guard,update,|swap| {swap();true})
    }
    pub(super) fn attach_guarded_window_if(&self,root:&Path,epoch:&ManagementEpoch,context:&super::request_contract::PluginRequestContext,
        revision:u64,session:u64,authority:Arc<super::webview_audio_guard::WebViewGuardAuthority>,guard:super::webview_audio_guard::WebViewGuardHandle,
        update:super::window_document_macos::WindowUpdate, commit:impl FnOnce(&mut dyn FnMut()) -> bool)->Result<Arc<super::window_document_macos::WindowDocument>>{
        self.with_epoch(root,epoch.clone(),|m|{
            let (content,storage)=m.host.window_content(&context.plugin_id,context.plugin_generation,revision,session)?;
            let doc = self.windows.lock().map_err(|_|Error::Storage)?
                .attach_if(content,storage,context.clone(),revision,session,authority,guard,update,commit).ok_or(Error::Stale)?;
            m.host.track_window(&doc);
            Ok(doc)
        })
    }
    pub(super) fn attach_guarded_panel(&self, root: &Path, epoch: &ManagementEpoch,
        context: &super::request_contract::PluginRequestContext, revision: u64, session_epoch: u64,
        authority: Arc<super::webview_audio_guard::WebViewGuardAuthority>,
        guard: super::webview_audio_guard::WebViewGuardHandle,
        history: Option<&Arc<crate::clipboard_history::MacHistory>>,
        opening: Option<&super::share_macos::Opening>,
    ) -> Result<super::share_macos::Document> {
        if !context.valid_shape() || session_epoch == 0 { return Err(Error::Stale); }
        self.with_epoch(root, epoch.clone(), |m| {
            let content=self.panel_content_for(m,root,&context.plugin_id,context.plugin_generation,revision,session_epoch,history)?;
            let mut panels = self.panels.lock().map_err(|_| Error::Storage)?;
            let mut shares = self.shares.lock().map_err(|_|Error::Storage)?;
            if opening.is_some_and(|ticket| !shares.source_current(ticket, revision,
                |source| source.panel_current(&panels))) { return Err(Error::Stale); }
            let doc = panels.attach(content, session_epoch, context.plugin_generation, revision, authority, guard).ok_or(Error::Stale)?;
            if let Some(opening) = opening {
                if !shares.attach_target(opening, revision, &doc, &context.request_id, std::time::Instant::now()) {
                    panels.close_document(&doc);
                    return Err(Error::Stale);
                }
            }
            Ok(doc)
        })
    }

    fn panel_content_for(&self,m:&mut Management,root:&Path,plugin:&str,generation:u64,revision:u64,session_epoch:u64,
        history:Option<&Arc<crate::clipboard_history::MacHistory>>)->Result<super::package_macos::PanelContent> {
            if let Some(owner) = self.history_owner.get() { owner.update(root, m.history_grants()); }
            let owned_history = self.history_owner.get().and_then(|owner| owner.current(root));
            let mut content = m.host.panel_content(root, history.or(owned_history.as_ref()), plugin, generation, revision, session_epoch)?;
            #[cfg(feature="macos-plugin-runtime-acceptance")]
            if content.history_paste {content.paste_authority=Some(self.paste_authority_at(revision)?);}
            if content.history.is_none() {
                content.pending_history = self.history_owner.get().and_then(|owner| owner.panel(root, plugin));
            }
        Ok(content)
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn launcher_panel_command(&self,root:&Path,epoch:&ManagementEpoch,plugin:&str,id:&str)
        ->Result<Option<super::launcher_runtime_macos::panel::launcher::PanelCommand>> {
        self.with_epoch(root,epoch.clone(),|m|{
            let (public_revision,rows)=m.visible_inventory()?;
            for row in rows {
                if row.manifest.plugin_id!=plugin || row.cleanup_pending || !row.enabled || row.fault.is_some()
                    || !m.allows_surface(&row.manifest,PublicOutputMode::Panel)
                    || !row.grants.contains(&PublicPermission::UiPanel){continue;}
                let Some(panel)=&row.manifest.panel else {continue};
                // The installed macOS Panel profile accepts only the legacy default command.
                let Some(c)=row.manifest.legacy_command() else{continue};
                if id!="default" || c.output_mode!=PublicOutputMode::Panel || c.activation_mode!=PublicActivationMode::Submit {continue;}
                return Ok(Some(super::launcher_runtime_macos::panel::launcher::PanelCommand{
                    plugin:plugin.into(), command:id.into(), public_revision,revision:m.host.authority_revision(), generation:row.generation,
                    name:row.commands.get(id).map_or(c.default_name.as_str(),|p|p.name(&c.default_name)).into(),
                    placeholder:c.input_placeholder.clone(), keys:panel.canonical_host_keys(),required:c.input_required,
                    share_source:row.manifest.share.as_ref().is_some_and(|s|s.source == Some(true)),
                    share_receiver:row.manifest.share.as_ref().is_some_and(|s|s.receivers.as_ref().is_some_and(|r|!r.is_empty())),
                    runtime_actions:panel.runtime_actions,
                    clipboard:row.manifest.permissions.contains(&PublicPermission::ClipboardWrite),
                    speech:row.manifest.permissions.contains(&PublicPermission::SpeechSpeak),
                    images:panel.runtime_actions && c.input_capabilities.contains(&super::manifest::PublicInputCapability::ImageOcr),
                }));
            }
            Ok(None)
        })
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn renderer_entry(&self, root: &Path, plugin: &str, mode: PublicOutputMode) -> Result<String> {
        self.with(root, |manager| {
            let manifest = manager.host.package_manifest(plugin).ok_or(Error::Stale)?;
            if !manager.allows_surface(manifest, mode) { return Err(Error::Stale); }
            match mode {
                PublicOutputMode::Panel => manifest.panel.as_ref().map(|panel| panel.entry.clone()),
                PublicOutputMode::Window => manifest.window.as_ref().map(|window| window.entry.clone()),
                _ => None,
            }.ok_or(Error::Stale)
        })
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn mount_launcher_panel(&self,root:&Path,epoch:&ManagementEpoch,command:&super::launcher_runtime_macos::panel::launcher::PanelCommand,
        session:u64,authority:Arc<super::webview_audio_guard::WebViewGuardAuthority>,guard:super::webview_audio_guard::WebViewGuardHandle,
        commit:impl FnOnce(&mut dyn FnMut())->bool)->Result<super::share_macos::Document>{
        self.with_epoch(root,epoch.clone(),|m|{
            if m.host.revision()!=command.public_revision || session==0{return Err(Error::Stale);}
            if let Some(roles) = m.signed_surfaces {
                if m.host.package_manifest(&command.plugin).and_then(|manifest| signed_package_surface(manifest, roles)) != Some(PublicOutputMode::Panel) {
                    return Err(Error::Stale);
                }
            }
            let content=self.panel_content_for(m,root,&command.plugin,command.generation,command.revision,session,None)?;
            let mut panels=self.panels.lock().map_err(|_|Error::Storage)?;
            let mut prepared=Some((content,authority,guard));let mut result=None;
            if !commit(&mut ||{if let Some((content,authority,guard))=prepared.take(){
                result=panels.attach_launcher(command.clone(),content,session,authority,guard);
            }}){return Err(Error::Stale);}
            result.ok_or(Error::Stale)
        })
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn open_launcher_panel_command(&self,root:&Path,epoch:&ManagementEpoch,sub:&super::launcher_runtime_macos::panel::launcher::Submission,
        request:&str,owner:Arc<()>,attach:impl FnOnce(&InstalledRequest)->std::result::Result<Retirement,LifecycleError>)->Result<(InstalledRequest,u64,Instant)>{
        self.with_epoch(root,epoch.clone(),|m|{
            m.available_for_change()?;
            if m.host.authority_revision()!=sub.command.revision || !self.panels.lock().is_ok_and(|p|p.submission_current(sub)){return Err(Error::Stale);}
            let deadline=Instant::now()+Duration::from_secs(30);
            let installed=m.host.open_request(&sub.command.plugin,&sub.command.command,request,deadline,|installed|{
                if installed.binding().context().plugin_generation!=sub.command.generation || !installed.granted(PublicPermission::UiPanel){return Err(LifecycleError::Stale);}
                attach(installed)
            })?;
            m.runtime_owner=Some(owner);
            Ok((installed,sub.command.revision,deadline))
        })
    }
    pub(super) fn panel_clipboard_scope(&self, doc:&super::share_macos::Document)->std::result::Result<(bool,bool), &'static str>{
        let _management=self.inner.lock().map_err(|_|"ExpiredPanelSession")?;
        self.panels.lock().map_err(|_|"ExpiredPanelSession")?.clipboard(doc)
    }
    pub(super) fn history_scope(&self, caller: &super::share_macos::Document) -> std::result::Result<Arc<crate::clipboard_history::PanelHistory>, crate::clipboard_history::ClipboardHistoryBridgeError> {
        self.panels.lock().map_err(|_| crate::clipboard_history::ClipboardHistoryBridgeError::Unavailable)?.history(caller)
    }
    pub(super) fn panel_history(&self, caller: &super::share_macos::Document, query: &str) -> std::result::Result<crate::clipboard_history::ClipboardHistorySnapshot, crate::clipboard_history::ClipboardHistoryBridgeError> {
        let pending = self.panels.lock().ok().and_then(|panels| panels.pending_history(caller));
        if let Some(pending) = pending { pending.wait(); }
        let scope = self.history_scope(caller)?;
        let snapshot = scope.list(query)?;
        if !Arc::ptr_eq(&scope, &self.history_scope(caller)?) {
            return Err(crate::clipboard_history::ClipboardHistoryBridgeError::ExpiredPanelSession);
        }
        Ok(snapshot)
    }

    pub(crate) fn begin_share(
        &self, root: &Path, epoch: &ManagementEpoch, source: &ShareSource,
        payload: super::share_macos::Payload, translation_enabled: bool,
    ) -> Result<super::share_macos::Choice> {
        self.with_epoch(root, epoch.clone(), |m| {
            let (_, mut rows) = m.visible_inventory()?;
            if let Some(roles) = m.signed_surfaces {
                rows.retain(|row| signed_package_surface(&row.manifest, roles) == Some(PublicOutputMode::Panel));
            }
            let revision = m.host.authority_revision();
            let panels = self.panels.lock().map_err(|_| Error::Storage)?;
            if !source.panel_current(&panels) { return Err(Error::Stale); }
            self.shares.lock().map_err(|_| Error::Storage)?
                .begin(source, revision, &rows, payload, translation_enabled).ok_or(Error::Stale)
        })
    }
    pub(super) fn with_share_source<T>(
        &self, root: &Path, epoch: &ManagementEpoch, source: &ShareSource,
        operation: impl FnOnce(&mut super::share_macos::Shares, u64) -> Option<T>,
    ) -> Result<T> {
        self.with_epoch(root, epoch.clone(), |m| {
            m.host.management_snapshot()?;
            let revision = m.host.authority_revision();
            let panels = self.panels.lock().map_err(|_| Error::Storage)?;
            if !source.panel_current(&panels) { return Err(Error::Stale); }
            let mut shares = self.shares.lock().map_err(|_| Error::Storage)?;
            operation(&mut shares, revision).ok_or(Error::Stale)
        })
    }
    pub(crate) fn select_share_receiver(&self, root: &Path, epoch: &ManagementEpoch,
        id: u64, source: &ShareSource, plugin: &str, receiver: &str) -> Result<super::share_macos::Opening> {
        let now = std::time::Instant::now();
        let target = self.with_share_source(root, epoch, source, |shares, revision| {
            shares.select(id, revision, source, plugin, receiver, now)
        })?;
        let shares = Arc::downgrade(&self.shares);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep_until((now + std::time::Duration::from_secs(30)).into()).await;
            if let Some(shares) = shares.upgrade() {
                if let Ok(mut shares) = shares.lock() { shares.expire(std::time::Instant::now()); }
            }
        });
        Ok(target)
    }

    /// A metadata-only query from image mode. Empty installations stay empty on disk.
    pub(crate) fn image_runtime_command(&self, root: &Path, epoch: &ManagementEpoch, plugin: &str, command: &str) -> Result<RuntimeCommand> {
        self.with_epoch(root, epoch.clone(), |manager| {
            manager.list()?;
            let (_, rows) = manager.visible_inventory()?;
            if !image_commands(&rows).iter().any(|item| item.plugin_id == plugin && item.command_id == command && item.disabled_reason.is_none()) {
                return Err(Error::Stale);
            }
            manager.runtime_catalog.iter().find(|item| item.plugin_id == plugin && item.command_id == command).cloned().ok_or(Error::Unsupported)
        })
    }
    pub(crate) fn installed_image_commands(&self, root: &Path, runtime_available: bool) -> Result<Vec<ImageCommand>> {
        if !root.join("plugin-management-v1").try_exists().map_err(|_| Error::Storage)? {
            return Ok(Vec::new());
        }
        self.with(root, |manager| {
            manager.list()?;
            let mut commands = image_commands(&manager.visible_inventory()?.1);
            for item in &mut commands {
                item.runnable = item.disabled_reason.is_none() && runtime_available && (item.panel || manager.runtime_catalog.iter().any(|command| command.plugin_id == item.plugin_id && command.command_id == item.command_id));
            }
            Ok(commands)
        })
    }

    /// Only an available, explicitly routed command reaches this lazy inventory
    /// read. Revalidate persisted snapshots; never follow original source paths.
    pub(crate) fn exact_runtime_command(
        &self, appdata: &Path, epoch: &ManagementEpoch, name: &str,
    ) -> Result<Option<RuntimeCommand>> {
        self.with_epoch(appdata, epoch.clone(), |manager| {
            manager.list()?;
            Ok(manager.runtime_catalog.iter().find(|command| command.name == name).cloned())
        })
    }
    pub(super) fn launcher_window_command(
        &self, root: &Path, epoch: &ManagementEpoch, name: &str,
    ) -> Result<Option<(String, String, u64, bool, String, u8)>> {
        self.with_epoch(root, epoch.clone(), |manager| {
            let (revision, rows) = manager.visible_inventory()?;
            for row in rows {
                if !row.enabled || row.fault.is_some() || row.cleanup_pending || row.manifest.window.is_none()
                    || !manager.allows_surface(&row.manifest,PublicOutputMode::Window)
                    || !row.grants.contains(&PublicPermission::UiWindow) { continue; }
                for (id, command) in row.manifest.normalized_commands() {
                    let effective = row.commands.get(id).map_or(command.default_name.as_str(),
                        |preference| preference.name(&command.default_name));
                    if effective == name && command.output_mode == PublicOutputMode::Window
                        && command.activation_mode == PublicActivationMode::Submit {
                        let flags = u8::from(row.manifest.permissions.contains(&PublicPermission::FilesOpenText))
                            | (u8::from(row.manifest.window.as_ref().is_some_and(|w| w.runtime_actions)) << 1);
                        return Ok(Some((row.manifest.plugin_id.clone(), id.into(), revision, command.input_required, manager.host.authority_revision().to_string(), flags)));
                    }
                }
            }
            Ok(None)
        })
    }
    pub(crate) fn migrate_language_builtins(&self, root: &Path, settings: &crate::settings::SettingsStore) -> Result<()> {
        if settings.snapshot().language_builtins_migrated { return Ok(()); }
        if !root.join("plugin-management-v1").try_exists().map_err(|_| Error::Storage)? {
            return settings.migrate_language_builtins(Vec::new()).map_err(|_| Error::Storage);
        }
        let preferences = self.with(root, |manager| {
            let (_, rows) = manager.host.management_snapshot()?;
            Ok(rows.into_iter().filter(|row| !row.cleanup_pending).filter_map(|mut row| {
                let feature = crate::settings::ManagedBuiltinFeature::from_legacy_language_plugin(&row.manifest.plugin_id)?;
                Some((feature, row.enabled, row.commands.remove("default").unwrap_or_default()))
            }).collect())
        })?;
        settings.migrate_language_builtins(preferences).map_err(|_| Error::Storage)
    }

    /// Installed metadata only. An empty launcher must not create an installation store.
    pub(crate) fn launcher_entries(
        &self, appdata: &Path, query: &str, main_results: bool,
    ) -> Result<Vec<crate::model::ResultItem>> {
        self.launcher_catalog(appdata,query,main_results).map(|(_,items)|items)
    }
    pub(crate) fn launcher_catalog(&self,appdata:&Path,query:&str,main_results:bool)->Result<(u64,Vec<crate::model::ResultItem>)> {
        self.launcher_surface_catalog(appdata, query, main_results, false, false)
    }
    pub(crate) fn launcher_surface_catalog(&self,appdata:&Path,query:&str,main_results:bool,panels:bool,windows:bool)->Result<(u64,Vec<crate::model::ResultItem>)> {
        if !appdata.join("plugin-management-v1").try_exists().map_err(|_| Error::Storage)? {
            return Ok((0,Vec::new()));
        }
        self.with(appdata, |manager| {
            let snapshot = manager.list()?;
            Ok((revision(&snapshot.revision)?,surface_entries(&snapshot, query, if main_results { &manager.runtime_catalog } else { &[] }, panels, windows)))
        })
    }
    pub(super) fn with_selected_panel<T>(&self,root:&Path,epoch:&ManagementEpoch,context:&super::request_contract::PluginRequestContext,revision:u64,session:u64,
        commit:impl FnOnce(&mut super::panel_document_macos::PanelDocuments,super::package_macos::PanelContent)->Option<T>)->Result<T>{
        self.with_epoch(root,epoch.clone(),|m|{
            if m.host.selection_panel_revision()?!=revision || context.plugin_id!="com.uipilot.translate"{return Err(Error::Stale);}
            let content=m.host.panel_content(root,None,&context.plugin_id,context.plugin_generation,revision,session)?;
            commit(&mut *self.panels.lock().map_err(|_|Error::Storage)?,content).ok_or(Error::Stale)
        })
    }
    pub(super) fn selection_revision(&self,root:&Path,epoch:&ManagementEpoch)->Result<u64>{
        self.with_epoch(root,epoch.clone(),|m|Ok(m.host.selection_panel_revision()?))
    }
    pub(super) fn open_selected_translation(&self,root:&Path,epoch:&ManagementEpoch,revision:u64,request:&str,owner:Arc<()>,
        current:impl FnOnce()->bool,attach:impl FnOnce(&InstalledRequest)->std::result::Result<Retirement,LifecycleError>)->Result<(InstalledRequest,u64,Instant)>{
        self.with_epoch(root,epoch.clone(),|manager|{
            manager.available_for_change()?;
            if manager.host.selection_panel_revision()?!=revision || !current(){return Err(Error::Stale);}
            let deadline=Instant::now()+Duration::from_secs(30);
            let installed=manager.host.open_request("com.uipilot.translate","default",request,deadline,attach)?;
            manager.runtime_owner=Some(owner);
            Ok((installed,revision,deadline))
        })
    }
    pub(super) fn open_share_target(&self, root:&Path, epoch:&ManagementEpoch, opening:&super::share_macos::Opening,
        request:&str, owner:Arc<()>, attach:impl FnOnce(&InstalledRequest) -> std::result::Result<Retirement,LifecycleError>) -> Result<(InstalledRequest,u64,Instant)> {
        self.with_epoch(root,epoch.clone(),|manager| {
            manager.available_for_change()?;
            let revision = manager.host.authority_revision();
            let deadline = self.shares.lock().map_err(|_|Error::Storage)?.opening_deadline(opening,revision,Instant::now()).ok_or(Error::Stale)?;
            let signed_roles = manager.signed_surfaces;
            let installed = manager.host.open_request(&opening.plugin_id,&opening.command_id,request,deadline,|installed| {
                let manifest = installed.package().manifest();
                if !installed.granted(PublicPermission::UiPanel) || manifest.panel.is_none()
                    || signed_roles.is_some_and(|roles| signed_package_surface(manifest, roles) != Some(PublicOutputMode::Panel)) {
                    return Err(LifecycleError::Stale);
                }
                attach(installed)
            })?;
            manager.runtime_owner = Some(owner);
            Ok((installed,revision,deadline))
        })
    }
    pub(super) fn open_window_command(&self, root:&Path, epoch:&ManagementEpoch, plugin:&str, command:&str, expected_revision:u64,
        request:&str, owner:Arc<()>, attach:impl FnOnce(&InstalledRequest) -> std::result::Result<Retirement,LifecycleError>) -> Result<(InstalledRequest,u64,Instant)> {
        self.with_epoch(root,epoch.clone(),|manager| {
            manager.available_for_change()?;
            let revision = manager.host.authority_revision();
            if manager.host.revision() != expected_revision { return Err(Error::Stale); }
            let deadline = Instant::now() + Duration::from_secs(30);
            let roles = manager.signed_surfaces;
            let installed = manager.host.open_lane(Some(super::lifecycle_macos::IndependentRequest::Inventory(owner.clone())),plugin,command,request,deadline,|installed| {
                let manifest = installed.package().manifest();
                if roles.is_some_and(|roles| signed_package_surface(manifest, roles) != Some(PublicOutputMode::Window))
                    || !installed.granted(PublicPermission::UiWindow) || manifest.window.is_none()
                    || !manifest.normalized_commands().any(|(id,c)|id == command && c.output_mode==PublicOutputMode::Window && c.activation_mode==PublicActivationMode::Submit) {
                    return Err(LifecycleError::Stale);
                }
                attach(installed)
            })?;
            Ok((installed,revision,deadline))
        })
    }
    pub(super) fn open_content_runtime(&self, window:bool, plugin:&str, generation:u64, revision:u64, owner:Arc<()>, request:&str,
        deadline:Instant, current:impl FnOnce() -> bool, attach:impl FnOnce(&InstalledRequest) -> std::result::Result<Retirement, LifecycleError>) -> Result<InstalledRequest> {
        let epoch = self.epoch()?;
        let mut state = self.inner.lock().map_err(|_| Error::Storage)?;
        if self.updating.load(Ordering::Acquire) { return Err(Error::Busy); }
        let manager = state.as_mut().ok_or(Error::Stale)?;
        if !window && (!self.current_epoch(&epoch.0) || !Arc::ptr_eq(&manager.epoch,&epoch.0) || manager.host.authority_revision() != revision) { return Err(Error::Stale); }
        manager.available_for_change()?;
        if !current() { return Err(Error::Stale); }
        let installed = manager.host.open_lane(window.then(||super::lifecycle_macos::IndependentRequest::ConfirmedWindow(owner.clone(),generation)),plugin,"default",request,deadline, |installed| {
            let manifest = installed.package().manifest();
            let permitted = if window {
                manifest.window.as_ref().is_some_and(|w| w.runtime_actions) && installed.granted(PublicPermission::UiWindow)
            } else {
                manifest.panel.as_ref().is_some_and(|p| p.runtime_actions) && installed.granted(PublicPermission::UiPanel)
            };
            if installed.binding().context().plugin_generation != generation || !permitted { return Err(LifecycleError::Stale); }
            attach(installed)
        })?;
        if !window { manager.runtime_owner = Some(owner); }
        Ok(installed)
    }
    pub(super) fn result_action_owner<T>(&self,root:&Path,epoch:&ManagementEpoch,owner:&Arc<()>,origin:&super::result_action::ResultActionOrigin,
        operation:impl FnOnce(&mut MacPluginLifecycle)->Result<T>)->Result<T>{
        self.with_epoch(root,epoch.clone(),|manager|{
            manager.available_for_change()?;
            if !manager.runtime_owner.as_ref().is_some_and(|current|Arc::ptr_eq(current,owner)) {return Err(Error::Stale);}
            manager.host.result_owner(&origin.route,origin.requirements)?;
            operation(&mut manager.host)
        })
    }
    pub(crate) fn open_runtime(
        &self,
        appdata: &Path,
        epoch: &ManagementEpoch,
        command: &RuntimeCommand,
        owner: Arc<()>,
        request: &str,
        deadline: Instant,
        before_open: impl FnOnce() -> bool,
        attach: impl FnOnce(&InstalledRequest) -> std::result::Result<Retirement, LifecycleError>,
    ) -> Result<InstalledRequest> {
        self.with_epoch(appdata, epoch.clone(), |manager| {
            manager.available_for_change()?;
            if manager.appdata != appdata
                || !manager.runtime_catalog.iter().any(|c| {
                    c.plugin_id == command.plugin_id
                        && c.command_id == command.command_id
                        && c.revision == command.revision
                })
            {
                return Err(Error::Stale);
            }
            // An older query may have waited for this IO lock while a newer
            // request opened. Check BEFORE lifecycle.open_request closes anyone.
            if !before_open() {
                return Err(Error::Stale);
            }
            let installed = manager.host.open_request(
                &command.plugin_id,
                &command.command_id,
                request,
                deadline,
                attach,
            )?;
            manager.runtime_owner = Some(owner);
            Ok(installed)
        })
    }
    /// Background close touches only an already-loaded, captured request. A late
    /// cleanup cannot close a newer owner and never lazily creates a directory.
    pub(crate) fn close_runtime(&self, owner: &Arc<()>) -> Result<()> {
        let mut state = self.inner.lock().map_err(|_| Error::Storage)?;
        if let Some(manager) = state.as_mut() {
            manager.host.close_window_owner(owner)?;
            if manager
                .runtime_owner
                .as_ref()
                .is_some_and(|id| Arc::ptr_eq(id, owner))
            {
                manager.host.close()?;
                manager.runtime_owner = None;
            }
        }
        Ok(())
    }

    /// Final admission runs under the same authority as permission changes.
    /// The caller performs the actual clipboard write after this returns.
    pub(crate) fn admit_clipboard_write<T>(
        &self,
        appdata: &Path,
        epoch: ManagementEpoch,
        owner: &Arc<()>,
        plugin_id: &str,
        generation: u64,
        admit: impl FnOnce() -> Option<T>,
    ) -> Result<T> {
        self.with_epoch(appdata, epoch, |manager| {
            manager.available_for_change()?;
            if manager.appdata != appdata
                || !manager
                    .runtime_owner
                    .as_ref()
                    .is_some_and(|id| Arc::ptr_eq(id, owner))
                || !manager
                    .host
                    .clipboard_write_current(plugin_id, generation)?
            {
                return Err(Error::Stale);
            }
            admit().ok_or(Error::Stale)
        })
    }
}
#[cfg(test)]
#[path = "management_macos_tests.rs"]
mod tests;

#[cfg(test)]
fn command_entries(
    snapshot: &Snapshot,
    query: &str,
    runtime_catalog: &[RuntimeCommand],
) -> Vec<crate::model::ResultItem> {
    surface_entries(snapshot, query, runtime_catalog, false, false)
}
fn surface_entries(snapshot: &Snapshot, query: &str, runtime_catalog: &[RuntimeCommand], panels: bool, windows: bool) -> Vec<crate::model::ResultItem> {
    use crate::model::{LauncherResultActivation, ResultFavorite, ResultItem};
    let query = query.trim();
    if query.len() > 65_536 || query.contains('\0') {
        return Vec::new();
    }
    let slash = query.strip_prefix('/');
    let (needle, argument) = slash
        .unwrap_or(query)
        .split_once(char::is_whitespace)
        .unwrap_or((slash.unwrap_or(query), ""));
    let folded = query.to_lowercase();
    let folded_prefix = needle.to_lowercase();
    let mut rows = Vec::new();
    for plugin in snapshot
        .plugins
        .iter()
        .filter(|p| p.enabled && !p.cleanup_pending && p.fault.is_none())
    {
        for command in &plugin.commands {
            let matches = if slash.is_some() {
                if argument.is_empty() {
                    command.name.starts_with(needle)
                        || plugin.name.to_lowercase().contains(&folded_prefix)
                } else {
                    command.name == needle
                }
            } else {
                command.favorite || command.name.to_lowercase().contains(&folded)
            };
            if !matches {
                continue;
            }
            rows.push((plugin, command));
        }
    }
    rows.sort_by(|(lp, lc), (rp, rc)| {
        rc.favorite
            .cmp(&lc.favorite)
            .then_with(|| lc.name.cmp(&rc.name))
            .then_with(|| lp.plugin_id.cmp(&rp.plugin_id))
            .then_with(|| lc.id.cmp(&rc.id))
    });
    rows.into_iter()
        .take(100)
        .map(|(plugin, command)| {
            let activation = runtime_catalog
                .iter()
                .find(|r| r.plugin_id == plugin.plugin_id && r.command_id == command.id)
                .and_then(|r| {
                    LauncherResultActivation::main_result_activation(
                        r.plugin_id.clone(),
                        r.command_id.clone(),
                        r.name.clone(),
                        if slash.is_some() {
                            argument.trim().into()
                        } else {
                            String::new()
                        },
                        r.favorite,
                    )
                });
            let activation = activation.or_else(|| {
                let argument = if slash.is_some() { argument.trim() } else { "" }.to_owned();
                match command.surface {
                    Some(PublicOutputMode::Panel) if panels => LauncherResultActivation::panel_activation(
                        plugin.plugin_id.clone(), command.id.clone(), argument, command.favorite),
                    Some(PublicOutputMode::Window) if windows => LauncherResultActivation::window_activation(
                        plugin.plugin_id.clone(), command.id.clone(), command.name.clone(), argument, command.favorite),
                    _ => None,
                }
            });
            let mut subtitle = format!("{} · {}", plugin.name, command.id);
            if let Some(summary) = &command.summary {
                subtitle.push_str(" · ");
                subtitle.push_str(summary);
            }
            if activation.is_none() {
                subtitle.push_str(" · 当前 Mac 版本暂不可运行");
            }
            ResultItem {
                result_id: String::new(),
                result_actions: None,
                activation: activation.unwrap_or_else(|| {
                    LauncherResultActivation::UnavailablePlugin {
                        plugin_id: plugin.plugin_id.clone(),
                        command_id: command.id.clone(),
                        favorite: command.favorite,
                    }
                }),
                title: format!("/{}", command.name),
                subtitle: Some(subtitle),
                detail: None,
                icon: None,
                plugin_icon_url: plugin.icon_url.clone(),
                icon_kind: None,
                favorite: ResultFavorite::public_plugin(
                    plugin.plugin_id.clone(),
                    command.id.clone(),
                    command.favorite,
                ),
                has_default_action: false,
            }
        })
        .collect()
}

#[cfg(test)]
impl Management {
    pub(crate) fn seed_candidate_panel(&mut self, package:super::package_macos::VerifiedPackage) { self.host.seed_candidate_panel(package); }
    pub(crate) fn use_test_bearer(&mut self, reader: super::network::macos::ReadBearer) { self.host.set_read_bearer(reader); }
    pub(crate) fn use_test_network(&mut self, broker: Arc<super::network::broker::PluginHttpsBroker>) {
        self.host.use_test_network(broker);
    }
}
