use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::atomic_file::{
    commit_with_backup, quarantine_invalid, read_optional, AtomicFileError, AtomicPaths,
};

use super::{
    authorize_plugin_scope,
    manifest::{
        parse_canonical_version, valid_command_name, valid_https_host, valid_plugin_id,
        valid_setting_key, PluginNetworkCredential, PublicPermission, PublicSettingV1,
    },
    valid_json_value, PluginDataScope, PublicManifestV1,
};
use super::settings_values::{public_definition, reconcile_settings, stored_value, validate_updates};

pub(crate) use super::diagnostic_types::PublicPluginFault;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EffectivePluginConfig {
    pub(crate) plugin_id: String,
    pub(crate) version: String,
    pub(crate) commands: BTreeMap<String, EffectiveCommandConfig>,
    pub(crate) installed: bool,
    pub(crate) enabled: bool,
    pub(crate) fault: Option<PublicPluginFault>,
    pub(crate) permission_grants: BTreeSet<PublicPermission>,
    pub(crate) network_https_hosts_grant: BTreeSet<String>,
    pub(crate) network_credentials_grant: Vec<PluginNetworkCredential>,
    pub(crate) inventory_revision: u64,
    pub(crate) active_generation: u64,
    pub(crate) package_digest: Option<String>,
    pub(crate) origin: InstallOrigin,
    pub(crate) settings: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct EffectiveCommandConfig {
    pub(crate) default_name: String,
    pub(crate) effective_name: String,
    pub(crate) name_override: Option<String>,
    pub(crate) favorite: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct CommandState {
    default_name: String,
    name_override: Option<String>,
    favorite: bool,
}

impl CommandState {
    fn effective_name(&self) -> &str {
        self.name_override.as_deref().unwrap_or(&self.default_name)
    }
}

#[path = "state_codec.rs"]
mod codec;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PluginNetworkGrantSnapshot {
    pub(crate) plugin_id: String,
    pub(crate) generation: u64,
    pub(crate) https_hosts: BTreeSet<String>,
    pub(crate) credentials: Vec<PluginNetworkCredential>,
}

impl EffectivePluginConfig {
    pub(crate) fn command(&self, command_id: &str) -> Option<&EffectiveCommandConfig> {
        valid_command_name(command_id)
            .then(|| self.commands.get(command_id))
            .flatten()
    }

    pub(crate) fn network_grant_snapshot(
        &self,
        manifest: &PublicManifestV1,
    ) -> Option<PluginNetworkGrantSnapshot> {
        let declared_hosts = manifest
            .network
            .as_ref()?
            .https_hosts
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>();
        (self.installed
            && self.enabled
            && self.fault.is_none()
            && self.active_generation != 0
            && self.plugin_id == manifest.plugin_id
            && self.version == manifest.version
            && self
                .permission_grants
                .contains(&PublicPermission::NetworkHttps)
            && self.network_https_hosts_grant == declared_hosts
            && self.network_credentials_grant == manifest_credentials(manifest))
        .then(|| PluginNetworkGrantSnapshot {
            plugin_id: self.plugin_id.clone(),
            generation: self.active_generation,
            https_hosts: declared_hosts,
            credentials: self.network_credentials_grant.clone(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PluginStateError {
    Storage,
    InvalidPlugin,
    InvalidSetting,
    InvalidPermissions,
    RevisionExhausted,
    NameConflict { owner: Option<String> },
    InvalidScope,
}

impl fmt::Display for PluginStateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Storage => "public plugin state storage failed",
            Self::InvalidPlugin => "public plugin state is invalid",
            Self::InvalidSetting => "public plugin setting is invalid",
            Self::InvalidPermissions => "public plugin permission grants are invalid",
            Self::RevisionExhausted => "public plugin inventory revision is exhausted",
            Self::NameConflict { .. } => "public plugin effective name conflicts",
            Self::InvalidScope => "public plugin caller scope is invalid",
        })
    }
}

impl std::error::Error for PluginStateError {}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum InstallOrigin {
    #[default]
    Legacy,
    Development,
    Archive { instance: String },
    Official {
        instance: String,
        id: String,
        version: String,
        archive: String,
        snapshot: String,
    },
}

impl InstallOrigin {
    fn legacy(&self) -> bool {
        matches!(self, Self::Legacy)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PluginStateDocument {
    schema: u32,
    plugin_id: String,
    version: String,
    #[serde(deserialize_with = "codec::command_map")]
    commands: BTreeMap<String, CommandState>,
    installed: bool,
    enabled: bool,
    fault: Option<PublicPluginFault>,
    permission_grants: BTreeSet<PublicPermission>,
    #[serde(default)]
    network_https_hosts_grant: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    network_credentials_grant: Vec<PluginNetworkCredential>,
    inventory_revision: u64,
    #[serde(default)]
    active_generation: u64,
    #[serde(default)]
    package_digest: Option<String>,
    #[serde(default, skip_serializing_if = "InstallOrigin::legacy")]
    origin: InstallOrigin,
    settings: BTreeMap<String, Value>,
}

impl PluginStateDocument {
    fn view(&self) -> EffectivePluginConfig {
        EffectivePluginConfig {
            plugin_id: self.plugin_id.clone(),
            version: self.version.clone(),
            commands: self
                .commands
                .iter()
                .map(|(id, command)| {
                    (
                        id.clone(),
                        EffectiveCommandConfig {
                            default_name: command.default_name.clone(),
                            effective_name: command.effective_name().into(),
                            name_override: command.name_override.clone(),
                            favorite: command.favorite,
                        },
                    )
                })
                .collect(),
            installed: self.installed,
            enabled: self.enabled,
            fault: self.fault,
            permission_grants: self.permission_grants.clone(),
            network_https_hosts_grant: self.network_https_hosts_grant.clone(),
            network_credentials_grant: self.network_credentials_grant.clone(),
            inventory_revision: self.inventory_revision,
            active_generation: self.active_generation,
            package_digest: self.package_digest.clone(),
            origin: self.origin.clone(),
            settings: self.settings.clone(),
        }
    }
}

#[derive(Clone)]
struct StoredState {
    document: PluginStateDocument,
    raw: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DurableStateOutcome {
    NotCommitted,
    Committed,
    Unknown,
}

pub(crate) struct PreparedStateCommit {
    plugin_id: String,
    base_revision: u64,
    previous: Option<StoredState>,
    candidate: StoredState,
    remove_after_publish: bool,
}

impl PreparedStateCommit {
    pub(crate) fn plugin_id(&self) -> &str {
        &self.plugin_id
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InventoryRevisionDocument {
    schema: u32,
    revision: u64,
}

struct StateData {
    revision: u64,
    by_plugin: BTreeMap<String, StoredState>,
}

pub(crate) struct PluginStateStore {
    root: PathBuf,
    reserved_names: BTreeSet<String>,
    external_reserved_names: Mutex<BTreeSet<String>>,
    state: Mutex<StateData>,
}

impl PluginStateStore {
    pub(crate) fn load(
        root: &Path,
        reserved_names: impl IntoIterator<Item = String>,
    ) -> Result<Self, PluginStateError> {
        Self::load_before_name_migration(root, reserved_names, |_| false)
    }

    pub(crate) fn load_before_name_migration(
        root: &Path,
        reserved_names: impl IntoIterator<Item = String>,
        migrating_owner: impl Fn(&str) -> bool,
    ) -> Result<Self, PluginStateError> {
        fs::create_dir_all(root).map_err(|_| PluginStateError::Storage)?;
        if !ordinary_directory(root) {
            return Err(PluginStateError::Storage);
        }
        let reserved_names = reserved_names
            .into_iter()
            .map(|name| name.to_ascii_lowercase())
            .collect::<BTreeSet<_>>();
        let mut by_plugin = BTreeMap::new();
        for entry in fs::read_dir(root).map_err(|_| PluginStateError::Storage)? {
            let entry = entry.map_err(|_| PluginStateError::Storage)?;
            let plugin_id = entry.file_name().to_string_lossy().into_owned();
            if !valid_plugin_id(&plugin_id) || !ordinary_directory(&entry.path()) {
                continue;
            }
            if let Some(stored) = load_owner(&entry.path(), &plugin_id)? {
                by_plugin.insert(plugin_id, stored);
            }
        }

        let persisted_revision = load_inventory_revision(root)?;
        let owner_revision = by_plugin
            .values()
            .map(|stored| stored.document.inventory_revision)
            .max()
            .unwrap_or(0);
        let store = Self {
            root: root.to_path_buf(),
            reserved_names,
            external_reserved_names: Mutex::new(BTreeSet::new()),
            state: Mutex::new(StateData {
                revision: persisted_revision.max(owner_revision),
                by_plugin,
            }),
        };
        store.validate_loaded_names(migrating_owner)?;
        Ok(store)
    }

    pub(crate) fn replace_external_reserved_names(
        &self,
        names: impl IntoIterator<Item = String>,
    ) -> Result<(), PluginStateError> {
        let names = names
            .into_iter()
            .map(|name| name.to_ascii_lowercase())
            .collect::<BTreeSet<_>>();
        if names.iter().any(|name| !valid_command_name(name)) {
            return Err(PluginStateError::InvalidPlugin);
        }
        *self
            .external_reserved_names
            .lock()
            .map_err(|_| PluginStateError::Storage)? = names;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn install_or_upgrade(
        &self,
        manifest: &PublicManifestV1,
        permission_grants: BTreeSet<PublicPermission>,
    ) -> Result<EffectivePluginConfig, PluginStateError> {
        let generation = self
            .config(&manifest.plugin_id)?
            .map_or(Some(1), |config| config.active_generation.checked_add(1))
            .ok_or(PluginStateError::RevisionExhausted)?;
        self.activate(manifest, permission_grants, generation, None)
    }

    #[cfg(test)]
    pub(crate) fn activate(
        &self,
        manifest: &PublicManifestV1,
        permission_grants: BTreeSet<PublicPermission>,
        generation: u64,
        package_digest: Option<String>,
    ) -> Result<EffectivePluginConfig, PluginStateError> {
        let prepared =
            self.prepare_activation(manifest, permission_grants, generation, package_digest)?;
        if self.persist_prepared(&prepared) != DurableStateOutcome::Committed {
            return Err(PluginStateError::Storage);
        }
        self.publish_prepared(prepared)
    }

    pub(crate) fn prepare_activation(
        &self,
        manifest: &PublicManifestV1,
        permission_grants: BTreeSet<PublicPermission>,
        generation: u64,
        package_digest: Option<String>,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        self.prepare_activation_with_names(manifest, permission_grants, generation, package_digest, false)
    }

    pub(super) fn prepare_builtin_activation(
        &self,
        manifest: &PublicManifestV1,
        permission_grants: BTreeSet<PublicPermission>,
        generation: u64,
        digest: String,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        self.prepare_activation_with_names(manifest, permission_grants, generation, Some(digest), true)
    }

    fn prepare_activation_with_names(
        &self,
        manifest: &PublicManifestV1,
        permission_grants: BTreeSet<PublicPermission>,
        generation: u64,
        package_digest: Option<String>,
        resolve_builtin_conflicts: bool,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        if generation == 0
            || package_digest.as_deref().is_some_and(|digest| {
                digest.len() != 64
                    || !digest
                        .bytes()
                        .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            })
        {
            return Err(PluginStateError::InvalidPlugin);
        }
        let mut declared = manifest
            .permissions
            .iter()
            .copied()
            .collect::<BTreeSet<_>>();
        let mut non_network_grants = permission_grants.clone();
        let network_granted = non_network_grants.remove(&PublicPermission::NetworkHttps);
        declared.remove(&PublicPermission::NetworkHttps);
        if !non_network_grants.is_subset(&declared)
            || (network_granted && manifest.network.is_none())
        {
            return Err(PluginStateError::InvalidPermissions);
        }
        let network_https_hosts_grant = if network_granted {
            manifest
                .network
                .as_ref()
                .map(|network| network.https_hosts.iter().cloned().collect())
                .ok_or(PluginStateError::InvalidPermissions)?
        } else {
            BTreeSet::new()
        };
        let state = self.lock()?;
        let previous = state.by_plugin.get(&manifest.plugin_id);
        if previous.is_some_and(|stored| generation <= stored.document.active_generation) {
            return Err(PluginStateError::InvalidPlugin);
        }
        let mut commands = manifest
            .normalized_commands()
            .map(|(id, command)| {
                let retained = previous.and_then(|stored| stored.document.commands.get(id));
                (
                    id.to_owned(),
                    CommandState {
                        default_name: command.default_name.clone(),
                        name_override: retained.and_then(|entry| entry.name_override.clone()),
                        favorite: previous.is_some_and(|stored| stored.document.installed)
                            && retained.is_some_and(|entry| entry.favorite),
                    },
                )
            })
            .collect::<BTreeMap<_, _>>();
        let conflict = resolve_builtin_conflicts
            && self.resolve_builtin_name_conflict(&state, &manifest.plugin_id, &mut commands)?;
        self.ensure_commands_available(&state, &manifest.plugin_id, &commands)?;
        let revision = next_revision(state.revision)?;
        let settings = reconcile_settings(
            previous.map(|stored| &stored.document.settings),
            &manifest.settings,
        );
        let (enabled, fault) = previous
            .filter(|stored| stored.document.installed)
            .map_or((true, None), |stored| {
                (stored.document.enabled, stored.document.fault)
            });
        let document = PluginStateDocument {
            schema: 2,
            plugin_id: manifest.plugin_id.clone(),
            version: manifest.version.clone(),
            commands,
            installed: true,
            enabled: enabled && !conflict,
            fault: if conflict {
                Some(PublicPluginFault::CommandNameConflict)
            } else {
                fault
            },
            permission_grants,
            network_https_hosts_grant,
            network_credentials_grant: if network_granted {
                manifest_credentials(manifest)
            } else {
                Vec::new()
            },
            inventory_revision: revision,
            active_generation: generation,
            package_digest,
            origin: InstallOrigin::Legacy,
            settings,
        };
        let raw = serde_json::to_vec(&document).map_err(|_| PluginStateError::Storage)?;
        Ok(PreparedStateCommit {
            plugin_id: manifest.plugin_id.clone(),
            base_revision: state.revision,
            previous: previous.cloned(),
            candidate: StoredState { document, raw },
            remove_after_publish: false,
        })
    }

    #[cfg(test)]
    pub(crate) fn rename(
        &self,
        plugin_id: &str,
        name_override: Option<&str>,
    ) -> Result<EffectivePluginConfig, PluginStateError> {
        let Some(prepared) = self.prepare_rename(plugin_id, "default", name_override)? else {
            return self
                .config(plugin_id)?
                .ok_or(PluginStateError::InvalidPlugin);
        };
        if self.persist_prepared(&prepared) != DurableStateOutcome::Committed {
            return Err(PluginStateError::Storage);
        }
        self.publish_prepared(prepared)
    }

    pub(crate) fn prepare_rename(
        &self,
        plugin_id: &str,
        command_id: &str,
        name_override: Option<&str>,
    ) -> Result<Option<PreparedStateCommit>, PluginStateError> {
        if !valid_command_name(command_id)
            || name_override.is_some_and(|name| !valid_command_name(name))
        {
            return Err(PluginStateError::InvalidPlugin);
        }
        let state = self.lock()?;
        let previous = state
            .by_plugin
            .get(plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if !previous.document.installed {
            return Err(PluginStateError::InvalidPlugin);
        }
        let command = previous
            .document
            .commands
            .get(command_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if command.name_override.as_deref() == name_override {
            return Ok(None);
        }
        let mut document = previous.document.clone();
        document
            .commands
            .get_mut(command_id)
            .ok_or(PluginStateError::InvalidPlugin)?
            .name_override = name_override.map(str::to_owned);
        self.ensure_commands_available(&state, plugin_id, &document.commands)?;
        document.inventory_revision = next_revision(state.revision)?;
        self.prepare_document(&state, plugin_id, document, false)
            .map(Some)
    }

    #[cfg(test)]
    pub(crate) fn save_settings(
        &self,
        plugin_id: &str,
        definitions: &[PublicSettingV1],
        updates: &BTreeMap<String, Value>,
    ) -> Result<EffectivePluginConfig, PluginStateError> {
        validate_updates(definitions, updates).map_err(|_| PluginStateError::InvalidSetting)?;
        let mut state = self.lock()?;
        let previous = state
            .by_plugin
            .get(plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if !previous.document.installed {
            return Err(PluginStateError::InvalidPlugin);
        }
        let revision = next_revision(state.revision)?;
        let mut document = previous.document.clone();
        document.settings = reconcile_settings(Some(&document.settings), definitions);
        for (key, value) in updates {
            document.settings.insert(key.clone(), value.clone());
        }
        document.inventory_revision = revision;
        self.persist_revision(revision)?;
        let stored = self.persist(&document, Some(previous))?;
        let view = document.view();
        state.revision = revision;
        state.by_plugin.insert(plugin_id.into(), stored);
        Ok(view)
    }

    pub(crate) fn prepare_save_settings(
        &self,
        plugin_id: &str,
        definitions: &[PublicSettingV1],
        updates: &BTreeMap<String, Value>,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        validate_updates(definitions, updates).map_err(|_| PluginStateError::InvalidSetting)?;
        let state = self.lock()?;
        let previous = state
            .by_plugin
            .get(plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if !previous.document.installed {
            return Err(PluginStateError::InvalidPlugin);
        }
        let mut document = previous.document.clone();
        document.settings = reconcile_settings(Some(&document.settings), definitions);
        for (key, value) in updates {
            document.settings.insert(key.clone(), value.clone());
        }
        document.inventory_revision = next_revision(state.revision)?;
        self.prepare_document(&state, plugin_id, document, false)
    }

    pub(crate) fn setting(
        &self,
        scope: &PluginDataScope,
        plugin_id: &str,
        definitions: &[PublicSettingV1],
        key: &str,
    ) -> Result<Option<Value>, PluginStateError> {
        authorize_plugin_scope(scope, plugin_id).map_err(|_| PluginStateError::InvalidScope)?;
        let definition = public_definition(definitions, key)
            .map_err(|_| PluginStateError::InvalidSetting)?;
        let state = self.lock()?;
        let stored = state
            .by_plugin
            .get(plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        Ok(stored_value(&stored.document.settings, definition))
    }

    #[cfg(test)]
    pub(crate) fn set_enabled(
        &self,
        plugin_id: &str,
        enabled: bool,
    ) -> Result<EffectivePluginConfig, PluginStateError> {
        self.update_lifecycle(plugin_id, |document| {
            document.enabled = enabled;
            if enabled {
                document.fault = None;
            }
        })
    }

    pub(crate) fn prepare_set_enabled(
        &self,
        plugin_id: &str,
        enabled: bool,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        let state = self.lock()?;
        let previous = state
            .by_plugin
            .get(plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if !previous.document.installed {
            return Err(PluginStateError::InvalidPlugin);
        }
        let mut document = previous.document.clone();
        document.enabled = enabled;
        if enabled {
            document.fault = None;
        }
        document.inventory_revision = next_revision(state.revision)?;
        self.prepare_document(&state, plugin_id, document, false)
    }

    pub(super) fn prepare_origin(
        &self,
        plugin_id: &str,
        origin: InstallOrigin,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        let state = self.lock()?;
        let previous = state
            .by_plugin
            .get(plugin_id)
            .filter(|stored| stored.document.installed)
            .ok_or(PluginStateError::InvalidPlugin)?;
        let mut document = previous.document.clone();
        document.origin = origin;
        document.inventory_revision = next_revision(state.revision)?;
        self.prepare_document(&state, plugin_id, document, false)
    }

    pub(crate) fn prepare_set_favorite(
        &self,
        plugin_id: &str,
        command_id: &str,
        favorite: bool,
    ) -> Result<Option<PreparedStateCommit>, PluginStateError> {
        if !valid_command_name(command_id) {
            return Err(PluginStateError::InvalidPlugin);
        }
        let state = self.lock()?;
        let previous = state
            .by_plugin
            .get(plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if !previous.document.installed {
            return Err(PluginStateError::InvalidPlugin);
        }
        let command = previous
            .document
            .commands
            .get(command_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if command.favorite == favorite {
            return Ok(None);
        }
        let mut document = previous.document.clone();
        document
            .commands
            .get_mut(command_id)
            .ok_or(PluginStateError::InvalidPlugin)?
            .favorite = favorite;
        document.inventory_revision = next_revision(state.revision)?;
        self.prepare_document(&state, plugin_id, document, false)
            .map(Some)
    }

    #[cfg(test)]
    pub(crate) fn set_network_access(
        &self,
        plugin_id: &str,
        declared_hosts: BTreeSet<String>,
        granted: bool,
    ) -> Result<EffectivePluginConfig, PluginStateError> {
        let prepared = self.prepare_set_network_access(plugin_id, declared_hosts, granted)?;
        if self.persist_prepared(&prepared) != DurableStateOutcome::Committed {
            return Err(PluginStateError::Storage);
        }
        self.publish_prepared(prepared)
    }

    pub(crate) fn prepare_set_permission_access(
        &self,
        manifest: &PublicManifestV1,
        permission: PublicPermission,
        granted: bool,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        if permission == PublicPermission::NetworkHttps
            || !manifest.permissions.contains(&permission)
        {
            return Err(PluginStateError::InvalidPermissions);
        }
        let state = self.lock()?;
        let previous = state
            .by_plugin
            .get(&manifest.plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if !previous.document.installed {
            return Err(PluginStateError::InvalidPlugin);
        }
        let mut document = previous.document.clone();
        if granted {
            document.permission_grants.insert(permission);
        } else {
            document.permission_grants.remove(&permission);
        }
        document.inventory_revision = next_revision(state.revision)?;
        self.prepare_document(&state, &manifest.plugin_id, document, false)
    }

    pub(crate) fn prepare_set_network_access(
        &self,
        plugin_id: &str,
        declared_hosts: BTreeSet<String>,
        granted: bool,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        self.prepare_set_network_access_with_credentials(
            plugin_id,
            declared_hosts,
            Vec::new(),
            granted,
        )
    }

    pub(crate) fn prepare_set_network_access_with_credentials(
        &self,
        plugin_id: &str,
        declared_hosts: BTreeSet<String>,
        mut credentials: Vec<PluginNetworkCredential>,
        granted: bool,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        if !valid_credential_grants(&credentials, &declared_hosts) {
            return Err(PluginStateError::InvalidPermissions);
        }
        if declared_hosts.is_empty()
            || declared_hosts.len() > 8
            || declared_hosts.iter().any(|host| !valid_https_host(host))
        {
            return Err(PluginStateError::InvalidPermissions);
        }
        credentials.sort_by(|a, b| a.id.cmp(&b.id));
        let state = self.lock()?;
        let previous = state
            .by_plugin
            .get(plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if !previous.document.installed {
            return Err(PluginStateError::InvalidPlugin);
        }
        let mut document = previous.document.clone();
        if granted {
            document
                .permission_grants
                .insert(PublicPermission::NetworkHttps);
            document.network_https_hosts_grant = declared_hosts;
            document.network_credentials_grant = credentials;
        } else {
            document
                .permission_grants
                .remove(&PublicPermission::NetworkHttps);
            document.network_https_hosts_grant.clear();
            document.network_credentials_grant.clear();
        }
        document.inventory_revision = next_revision(state.revision)?;
        self.prepare_document(&state, plugin_id, document, false)
    }

    pub(crate) fn prepare_enable_with_generation(
        &self,
        plugin_id: &str,
        generation: u64,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        if generation == 0 {
            return Err(PluginStateError::InvalidPlugin);
        }
        let state = self.lock()?;
        let previous = state
            .by_plugin
            .get(plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if !previous.document.installed || generation <= previous.document.active_generation {
            return Err(PluginStateError::InvalidPlugin);
        }
        let mut document = previous.document.clone();
        document.enabled = true;
        document.fault = None;
        document.active_generation = generation;
        document.inventory_revision = next_revision(state.revision)?;
        self.prepare_document(&state, plugin_id, document, false)
    }

    pub(crate) fn disable_for_fault(
        &self,
        plugin_id: &str,
        fault: PublicPluginFault,
    ) -> Result<EffectivePluginConfig, PluginStateError> {
        self.update_lifecycle(plugin_id, |document| {
            document.enabled = false;
            document.fault = Some(fault);
        })
    }

    pub(crate) fn prepare_disable_for_fault(
        &self,
        plugin_id: &str,
        fault: PublicPluginFault,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        let state = self.lock()?;
        let previous = state
            .by_plugin
            .get(plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if !previous.document.installed {
            return Err(PluginStateError::InvalidPlugin);
        }
        let mut document = previous.document.clone();
        document.enabled = false;
        document.fault = Some(fault);
        document.inventory_revision = next_revision(state.revision)?;
        self.prepare_document(&state, plugin_id, document, false)
    }

    pub(crate) fn inventory_revision(&self) -> Result<u64, PluginStateError> {
        Ok(self.lock()?.revision)
    }

    /// Keep failed startup migrations off all admission and inventory paths for
    /// this process. The durable record remains available on the next launch.
    pub(super) fn defer_builtin_until_restart(&self, plugin_id: &str) -> Result<(), PluginStateError> {
        self.lock()?.by_plugin.remove(plugin_id);
        Ok(())
    }

    pub(crate) fn configs(&self) -> Result<Vec<EffectivePluginConfig>, PluginStateError> {
        Ok(self
            .lock()?
            .by_plugin
            .values()
            .map(|stored| stored.document.view())
            .collect())
    }

    pub(crate) fn config(
        &self,
        plugin_id: &str,
    ) -> Result<Option<EffectivePluginConfig>, PluginStateError> {
        Ok(self
            .lock()?
            .by_plugin
            .get(plugin_id)
            .map(|stored| stored.document.view()))
    }

    fn prepare_document(
        &self,
        state: &StateData,
        plugin_id: &str,
        document: PluginStateDocument,
        remove_after_publish: bool,
    ) -> Result<PreparedStateCommit, PluginStateError> {
        let previous = state.by_plugin.get(plugin_id).cloned();
        let raw = serde_json::to_vec(&document).map_err(|_| PluginStateError::Storage)?;
        Ok(PreparedStateCommit {
            plugin_id: plugin_id.to_owned(),
            base_revision: state.revision,
            previous,
            candidate: StoredState { document, raw },
            remove_after_publish,
        })
    }

    #[cfg(test)]
    pub(crate) fn uninstall(
        &self,
        plugin_id: &str,
        retain_data: bool,
    ) -> Result<(), PluginStateError> {
        let mut state = self.lock()?;
        let Some(previous) = state.by_plugin.get(plugin_id) else {
            return Ok(());
        };
        if retain_data {
            let revision = next_revision(state.revision)?;
            let mut document = previous.document.clone();
            document.installed = false;
            document.origin = InstallOrigin::Legacy;
            document.enabled = false;
            for command in document.commands.values_mut() {
                command.favorite = false;
            }
            document.fault = None;
            document
                .permission_grants
                .remove(&PublicPermission::NetworkHttps);
            document.network_https_hosts_grant.clear();
            document.network_credentials_grant.clear();
            document.inventory_revision = revision;
            self.persist_revision(revision)?;
            let stored = self.persist(&document, Some(previous))?;
            state.revision = revision;
            state.by_plugin.insert(plugin_id.into(), stored);
        } else {
            let owner = owner_root(&self.root, plugin_id)?;
            let revision = next_revision(state.revision)?;
            self.persist_revision(revision)?;
            fs::remove_dir_all(owner).map_err(|_| PluginStateError::Storage)?;
            state.by_plugin.remove(plugin_id);
            state.revision = revision;
        }
        Ok(())
    }

    pub(crate) fn prepare_uninstall(
        &self,
        plugin_id: &str,
        retain_data: bool,
    ) -> Result<Option<PreparedStateCommit>, PluginStateError> {
        let state = self.lock()?;
        let Some(previous) = state.by_plugin.get(plugin_id) else {
            return Ok(None);
        };
        let mut document = previous.document.clone();
        document.installed = false;
        document.origin = InstallOrigin::Legacy;
        document.enabled = false;
        for command in document.commands.values_mut() {
            command.favorite = false;
        }
        document.fault = None;
        document
            .permission_grants
            .remove(&PublicPermission::NetworkHttps);
        document.network_https_hosts_grant.clear();
        document.network_credentials_grant.clear();
        document.inventory_revision = next_revision(state.revision)?;
        self.prepare_document(&state, plugin_id, document, !retain_data)
            .map(Some)
    }

    pub(crate) fn cleanup_uninstalled_owner(
        &self,
        plugin_id: &str,
    ) -> Result<(), PluginStateError> {
        let owner = owner_root(&self.root, plugin_id)?;
        match fs::remove_dir_all(owner) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(PluginStateError::Storage),
        }
    }

    fn update_lifecycle(
        &self,
        plugin_id: &str,
        update: impl FnOnce(&mut PluginStateDocument),
    ) -> Result<EffectivePluginConfig, PluginStateError> {
        let mut state = self.lock()?;
        let previous = state
            .by_plugin
            .get(plugin_id)
            .ok_or(PluginStateError::InvalidPlugin)?;
        if !previous.document.installed {
            return Err(PluginStateError::InvalidPlugin);
        }
        let revision = next_revision(state.revision)?;
        let mut document = previous.document.clone();
        update(&mut document);
        document.inventory_revision = revision;
        self.persist_revision(revision)?;
        let stored = self.persist(&document, Some(previous))?;
        let view = document.view();
        state.revision = revision;
        state.by_plugin.insert(plugin_id.into(), stored);
        Ok(view)
    }

    fn validate_loaded_names(&self, migrating_owner: impl Fn(&str) -> bool) -> Result<(), PluginStateError> {
        let state = self.lock()?;
        for (plugin_id, stored) in &state.by_plugin {
            if stored.document.installed && !migrating_owner(plugin_id) {
                self.ensure_commands_available(&state, plugin_id, &stored.document.commands)?;
            }
        }
        Ok(())
    }

    fn resolve_builtin_name_conflict(
        &self,
        state: &StateData,
        plugin_id: &str,
        commands: &mut BTreeMap<String, CommandState>,
    ) -> Result<bool, PluginStateError> {
        let command = commands.get_mut("default").ok_or(PluginStateError::InvalidPlugin)?;
        let mut occupied = self.reserved_names.clone();
        let external = self.external_reserved_names.lock().map_err(|_| PluginStateError::Storage)?;
        occupied.extend(external.iter().cloned());
        for (owner, stored) in &state.by_plugin {
            if owner != plugin_id && stored.document.installed {
                occupied.extend(stored.document.commands.values()
                    .map(|command| command.effective_name().to_owned()));
            }
        }
        if !occupied.contains(command.effective_name()) {
            return Ok(false);
        }
        let base = format!("builtin-{}", command.default_name);
        command.name_override = std::iter::once(base.clone())
            .chain((2..=u64::MAX).map(|n| format!("{base}-{n}")))
            .find(|candidate| !occupied.contains(candidate));
        if command.name_override.is_none() {
            return Err(PluginStateError::RevisionExhausted);
        }
        Ok(true)
    }

    fn ensure_commands_available(
        &self,
        state: &StateData,
        plugin_id: &str,
        commands: &BTreeMap<String, CommandState>,
    ) -> Result<(), PluginStateError> {
        if commands.is_empty()
            || commands.len() > 16
            || commands.iter().any(|(id, command)| {
                !valid_command_name(id)
                    || !valid_command_name(&command.default_name)
                    || command
                        .name_override
                        .as_deref()
                        .is_some_and(|name| !valid_command_name(name))
            })
        {
            return Err(PluginStateError::InvalidPlugin);
        }
        for command in commands.values() {
            self.ensure_name_available(state, plugin_id, command.effective_name())?;
        }
        Ok(())
    }

    fn ensure_name_available(
        &self,
        _state: &StateData,
        _plugin_id: &str,
        name: &str,
    ) -> Result<(), PluginStateError> {
        let folded = name.to_ascii_lowercase();
        if self.reserved_names.contains(&folded)
            || self
                .external_reserved_names
                .lock()
                .map_err(|_| PluginStateError::Storage)?
                .contains(&folded)
        {
            return Err(PluginStateError::NameConflict { owner: None });
        }
        Ok(())
    }

    fn persist(
        &self,
        document: &PluginStateDocument,
        previous: Option<&StoredState>,
    ) -> Result<StoredState, PluginStateError> {
        let bytes = serde_json::to_vec(document).map_err(|_| PluginStateError::Storage)?;
        let owner = owner_root(&self.root, &document.plugin_id)?;
        fs::create_dir_all(&owner).map_err(|_| PluginStateError::Storage)?;
        if !ordinary_directory(&owner) {
            return Err(PluginStateError::Storage);
        }
        let paths = AtomicPaths::new(&owner, "state.json");
        commit_with_backup(
            &paths,
            previous.map(|previous| previous.raw.as_slice()),
            &bytes,
        )
        .map_err(|_| PluginStateError::Storage)?;
        Ok(StoredState {
            document: document.clone(),
            raw: bytes,
        })
    }

    pub(crate) fn persist_prepared(&self, prepared: &PreparedStateCommit) -> DurableStateOutcome {
        let owner = match owner_root(&self.root, &prepared.plugin_id) {
            Ok(owner) => owner,
            Err(_) => return DurableStateOutcome::NotCommitted,
        };
        if fs::create_dir_all(&owner).is_err() || !ordinary_directory(&owner) {
            return DurableStateOutcome::NotCommitted;
        }
        let paths = AtomicPaths::new(&owner, "state.json");
        let outcome = classify_durable_result(commit_with_backup(
            &paths,
            prepared
                .previous
                .as_ref()
                .map(|previous| previous.raw.as_slice()),
            &prepared.candidate.raw,
        ));
        if outcome == DurableStateOutcome::Committed {
            let _ = self.persist_revision(prepared.candidate.document.inventory_revision);
        }
        outcome
    }

    pub(crate) fn revalidate_previous(&self, prepared: &PreparedStateCommit) -> bool {
        let Ok(owner) = owner_root(&self.root, &prepared.plugin_id) else {
            return false;
        };
        let paths = AtomicPaths::new(&owner, "state.json");
        match (read_optional(paths.current()), prepared.previous.as_ref()) {
            (Ok(None), None) => true,
            (Ok(Some(actual)), Some(previous)) => actual == previous.raw,
            _ => false,
        }
    }

    pub(crate) fn publish_prepared(
        &self,
        prepared: PreparedStateCommit,
    ) -> Result<EffectivePluginConfig, PluginStateError> {
        let mut state = self.lock()?;
        let previous_matches = match (
            state.by_plugin.get(&prepared.plugin_id),
            prepared.previous.as_ref(),
        ) {
            (None, None) => true,
            (Some(current), Some(previous)) => current.raw == previous.raw,
            _ => false,
        };
        if state.revision != prepared.base_revision || !previous_matches {
            return Err(PluginStateError::Storage);
        }
        let view = prepared.candidate.document.view();
        state.revision = prepared.candidate.document.inventory_revision;
        if prepared.remove_after_publish {
            state.by_plugin.remove(&prepared.plugin_id);
        } else {
            state
                .by_plugin
                .insert(prepared.plugin_id, prepared.candidate);
        }
        Ok(view)
    }

    fn persist_revision(&self, revision: u64) -> Result<(), PluginStateError> {
        let bytes = serde_json::to_vec(&InventoryRevisionDocument {
            schema: 1,
            revision,
        })
        .map_err(|_| PluginStateError::Storage)?;
        let paths = AtomicPaths::new(&self.root, "inventory.json");
        let previous = read_optional(paths.current()).map_err(|_| PluginStateError::Storage)?;
        commit_with_backup(&paths, previous.as_deref(), &bytes)
            .map_err(|_| PluginStateError::Storage)
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, StateData>, PluginStateError> {
        self.state.lock().map_err(|_| PluginStateError::Storage)
    }
}

fn classify_durable_result(result: Result<(), AtomicFileError>) -> DurableStateOutcome {
    match result {
        Ok(()) => DurableStateOutcome::Committed,
        Err(
            AtomicFileError::CandidateWrite
            | AtomicFileError::BackupWrite
            | AtomicFileError::BackupReplace,
        ) => DurableStateOutcome::NotCommitted,
        Err(
            AtomicFileError::Read
            | AtomicFileError::CurrentReplace
            | AtomicFileError::InvalidQuarantine,
        ) => DurableStateOutcome::Unknown,
    }
}

#[cfg(test)]
mod durable_outcome_tests {
    use super::{classify_durable_result, AtomicFileError, DurableStateOutcome};

    #[test]
    fn durable_helper_exposes_only_the_three_frozen_outcomes() {
        let cases = [
            (Ok(()), DurableStateOutcome::Committed),
            (
                Err(AtomicFileError::CandidateWrite),
                DurableStateOutcome::NotCommitted,
            ),
            (
                Err(AtomicFileError::BackupWrite),
                DurableStateOutcome::NotCommitted,
            ),
            (
                Err(AtomicFileError::BackupReplace),
                DurableStateOutcome::NotCommitted,
            ),
            (
                Err(AtomicFileError::CurrentReplace),
                DurableStateOutcome::Unknown,
            ),
        ];

        for (input, expected) in cases {
            assert_eq!(classify_durable_result(input), expected);
        }
    }
}

fn load_inventory_revision(root: &Path) -> Result<u64, PluginStateError> {
    let paths = AtomicPaths::new(root, "inventory.json");
    for path in [paths.current(), paths.backup()] {
        let Some(bytes) = read_optional(path).map_err(|_| PluginStateError::Storage)? else {
            continue;
        };
        if let Ok(document) = serde_json::from_slice::<InventoryRevisionDocument>(&bytes) {
            if document.schema == 1 {
                return Ok(document.revision);
            }
        }
        quarantine_invalid(path).map_err(|_| PluginStateError::Storage)?;
    }
    Ok(0)
}

fn load_owner(owner: &Path, plugin_id: &str) -> Result<Option<StoredState>, PluginStateError> {
    load_owner_with_recovery(owner, plugin_id, |paths, raw| {
        commit_with_backup(paths, None, raw)
    })
}

impl PreparedStateCommit {
    pub(crate) fn with_origin(mut self, origin: InstallOrigin) -> Result<Self, PluginStateError> {
        self.candidate.document.origin = origin;
        self.candidate.raw = serde_json::to_vec(&self.candidate.document)
            .map_err(|_| PluginStateError::Storage)?;
        Ok(self)
    }
}

fn load_owner_with_recovery(
    owner: &Path,
    plugin_id: &str,
    persist: impl Fn(&AtomicPaths, &[u8]) -> Result<(), AtomicFileError>,
) -> Result<Option<StoredState>, PluginStateError> {
    let paths = AtomicPaths::new(owner, "state.json");
    for (index, path) in [paths.current(), paths.backup()].into_iter().enumerate() {
        let Some(bytes) = read_optional(path).map_err(|_| PluginStateError::Storage)? else {
            continue;
        };
        if let Some(mut document) = parse_document(&bytes, plugin_id) {
            // Backup data never carries authority across recovery. Semantic repair must
            // also become durable before the normalized configuration can be published.
            let original = codec::decode_document(&bytes).ok_or(PluginStateError::Storage)?;
            if index != 0 {
                // A backup predates the latest user revocations. Recover data
                // and preferences, but never recover stale capability authority.
                document.permission_grants.clear();
                document.origin = InstallOrigin::Legacy;
                document.network_https_hosts_grant.clear();
                document.network_credentials_grant.clear();
            }
            if index != 0 || document != original {
                let raw = serde_json::to_vec(&document).map_err(|_| PluginStateError::Storage)?;
                persist(&paths, &raw).map_err(|_| PluginStateError::Storage)?;
                return Ok(Some(StoredState { document, raw }));
            }
            return Ok(Some(StoredState {
                document,
                raw: bytes,
            }));
        }
        quarantine_invalid(path).map_err(|_| PluginStateError::Storage)?;
    }
    Ok(None)
}

pub(super) fn manifest_credentials(manifest: &PublicManifestV1) -> Vec<PluginNetworkCredential> {
    let mut credentials = manifest
        .network
        .as_ref()
        .and_then(|n| n.credentials.clone())
        .unwrap_or_default();
    credentials.sort_by(|a, b| a.id.cmp(&b.id));
    credentials
}

fn valid_credential_grants(
    credentials: &[PluginNetworkCredential],
    hosts: &BTreeSet<String>,
) -> bool {
    credentials.len() <= 8
        && credentials.iter().all(|c| {
            valid_setting_key(&c.id) && valid_setting_key(&c.setting_key) && hosts.contains(&c.host)
        })
        && credentials
            .iter()
            .map(|c| &c.id)
            .collect::<BTreeSet<_>>()
            .len()
            == credentials.len()
}

fn parse_document(bytes: &[u8], plugin_id: &str) -> Option<PluginStateDocument> {
    let mut document = codec::decode_document(bytes)?;
    let network_grant_valid = !document.network_https_hosts_grant.is_empty()
        && document.network_https_hosts_grant.len() <= 8
        && document
            .network_https_hosts_grant
            .iter()
            .all(|host| valid_https_host(host));
    if !(document
        .permission_grants
        .contains(&PublicPermission::NetworkHttps)
        && network_grant_valid
        && valid_credential_grants(
            &document.network_credentials_grant,
            &document.network_https_hosts_grant,
        ))
    {
        document
            .permission_grants
            .remove(&PublicPermission::NetworkHttps);
        document.network_https_hosts_grant.clear();
        document.network_credentials_grant.clear();
    }
    document
        .network_credentials_grant
        .sort_by(|a, b| a.id.cmp(&b.id));
    (document.schema == 2
        && document.plugin_id == plugin_id
        && valid_plugin_id(&document.plugin_id)
        && parse_canonical_version(&document.version).is_some()
        && !document.commands.is_empty()
        && document.commands.len() <= 16
        && document.commands.iter().all(|(id, command)| {
            valid_command_name(id)
                && valid_command_name(&command.default_name)
                && command
                    .name_override
                    .as_deref()
                    .is_none_or(valid_command_name)
        })
        && (document.package_digest.is_none()
            || (document.active_generation != 0
                && document.package_digest.as_deref().is_some_and(|digest| {
                    digest.len() == 64
                        && digest
                            .bytes()
                            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
                })))
        && document
            .settings
            .iter()
            .all(|(key, value)| valid_setting_key(key) && valid_json_value(value)))
    .then_some(document)
}

fn next_revision(revision: u64) -> Result<u64, PluginStateError> {
    revision
        .checked_add(1)
        .ok_or(PluginStateError::RevisionExhausted)
}

fn owner_root(root: &Path, plugin_id: &str) -> Result<PathBuf, PluginStateError> {
    valid_plugin_id(plugin_id)
        .then(|| root.join(plugin_id))
        .ok_or(PluginStateError::InvalidPlugin)
}

fn ordinary_directory(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|metadata| metadata.is_dir() && !is_reparse_point(&metadata))
}

#[cfg(windows)]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}

#[cfg(not(windows))]
fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}
#[cfg(test)]
#[path = "state_tests.rs"]
mod tests;
