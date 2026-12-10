//! Internal runtime data wiring. No production plugin loader or OS sandbox.
use super::{
    call_session::{CallEndpoint, CallSession, ReplyPermit},
    data_call_gate::{PluginDataCallGate, PluginDataCallIdentity},
    manifest::PublicSettingV1,
    request_contract::PluginRequestContext,
    settings_macos::{MacSettingsStore, SettingsError, SettingsHandle},
    settings_values,
    storage::{PluginStorageError, PluginStorageStore},
    PluginDataScope,
};
use super::network::{broker::{PluginHttpsBroker, PluginNetworkErrorCode}, macos::NetworkBinding};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path, sync::Arc, time::Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DataRuntimeError {
    InvalidContext,
    InvalidOperation,
    Storage,
    #[serde(untagged)]
    Network(PluginNetworkErrorCode),
    #[serde(untagged)]
    Service(&'static str),
}
type Result<T> = std::result::Result<T, DataRuntimeError>;

#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum DataOperation {
    ProcessList {},
    NotificationPublish {input:Value},
    NotificationSchedule {input:Value},
    BaiduOcr { input: super::baidu_ocr::BaiduInput },
    YoudaoTranslate { input: super::host_services::YoudaoInput },
    NetworkRequest { request: super::network::PluginNetworkRequest },
    StorageGet { key: String },
    StorageSet { key: String, value: Value },
    StorageRemove { key: String },
    SettingGet { key: String },
    SecretConfigured { key: String },
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DataCall {
    pub(crate) context: PluginRequestContext,
    pub(crate) call_id: u64,
    pub(crate) request: DataOperation,
}

/// Host-assigned service. The plugin owner always comes from the admitted call.
pub(crate) type SecretPresence = Arc<dyn Fn(&str, &str) -> std::result::Result<bool, DataRuntimeError> + Send + Sync>;

// Fields and constructor are private. A transport receives a captured binding,
// never authority reconstructed from a child's JSON.
pub(crate) type PrepareYoudao = Arc<dyn Fn(&super::host_services::YoudaoInput, &crate::credentials::macos::Retire) -> std::result::Result<super::network::PluginNetworkRequest, &'static str> + Send + Sync>;

pub(crate) type PrepareBaidu = Arc<dyn Fn(&crate::credentials::macos::Retire) -> std::result::Result<super::network::PluginNetworkRequest, &'static str> + Send + Sync>;

#[derive(Default, Clone)]
pub(crate) struct ServiceAccess {
    pub(crate) process_list: bool,
    pub(crate) notification_name: Option<String>,
    pub(crate) baidu_granted: bool,
    pub(crate) ocr_command: bool,
    pub(crate) granted: bool,
    pub(crate) legacy: bool,
    pub(crate) extended: bool,
    pub(crate) multilingual: bool,
}
#[derive(Clone, Copy)]
pub(crate) enum NetworkAccess<'a> {
    Undeclared,
    Denied,
    Granted(&'a [String], &'a [super::manifest::PluginNetworkCredential]),
}

#[derive(Clone)]
pub(crate) struct RuntimeDataBinding {
    notifications: Option<Arc<super::notifications_macos::Notifications>>,
    notification_used: Arc<std::sync::Mutex<bool>>,
    gate: Arc<PluginDataCallGate>,
    session: Arc<CallSession>,
    endpoint: CallEndpoint,
    context: PluginRequestContext,
    identity: PluginDataCallIdentity,
    scope: PluginDataScope,
    services: ServiceAccess,
    prepare_youdao: Option<PrepareYoudao>,
    prepare_baidu: Option<PrepareBaidu>,
    image: Arc<std::sync::OnceLock<crate::macos_launcher_image_session::OcrImage>>,
    retirement: Arc<std::sync::OnceLock<crate::credentials::macos::Retire>>,
    network_declared: bool,
    network: Option<Arc<NetworkBinding>>,
    secret_presence: Option<SecretPresence>,
    settings: BoundSettings,
    storage: Arc<PluginStorageStore>,
}

// A binding owns one immutable source. Installed requests never consult the
// independently persisted settings cache used by the legacy internal entry.
#[derive(Clone)]
enum BoundSettings {
    Persisted {
        store: Arc<MacSettingsStore>,
        handle: SettingsHandle,
    },
    Snapshot {
        definitions: Arc<[PublicSettingV1]>,
        values: Arc<BTreeMap<String, Value>>,
    },
}

pub(crate) struct DataReply {
    pub(crate) result: Result<Value>,
    pub(crate) permit: ReplyPermit,
}

impl RuntimeDataBinding {
    /// Main-thread-safe admission retirement only. Native transport cancellation
    /// and the host's actual close/drain happen separately on a worker.
    pub(crate) fn attach_service_retirement(&self, callback: crate::credentials::macos::Retire) -> bool {
        self.retirement.set(callback).is_ok()
    }
    pub(crate) fn attach_image(&self, images: &crate::macos_launcher_image_session::Images, owner: &str, id: &str) -> std::result::Result<super::PluginImageInput, &'static str> {
        if !self.services.ocr_command { return Err("invalidServiceRequest"); }
        let retire = self.retirement.get().ok_or("expiredRequest")?;
        let image = images.bind_ocr(owner, id, &self.context, retire)?;
        let descriptor = image.descriptor.clone();
        self.image.set(image).map_err(|_| "expiredRequest")?;
        Ok(descriptor)
    }

    fn notify(&self,installed:bool,delay:bool,input:&Value)->Result<Value>{
        if !installed || self.services.notification_name.is_none() {return Err(DataRuntimeError::Service("permissionDenied"));}
        let mut used=self.notification_used.lock().map_err(|_|DataRuntimeError::Storage)?;
        self.notifications.as_ref().ok_or(DataRuntimeError::Service("messageStoreUnavailable"))?.submit(&self.context,delay,input,&mut used).map_err(DataRuntimeError::Service)?;
        Ok(Value::Null)
    }
    fn recognize(&self, input: super::baidu_ocr::BaiduInput) -> std::result::Result<Value, &'static str> {
        if !self.services.baidu_granted { return Err("servicePermissionDenied"); }
        let image = self.image.get().ok_or("expiredRequest")?;
        let network = self.network.as_ref().ok_or("permissionDenied")?;
        let prepare = self.prepare_baidu.as_ref().ok_or("credentialUnavailable")?;
        let retire = self.retirement.get().ok_or("expiredRequest")?;
        tauri::async_runtime::block_on(network.recognize_image(image, &input.image_id, || prepare(retire)))
            .and_then(|response| serde_json::to_value(response).map_err(|_| "networkResponseInvalid"))
    }
    fn translate(&self, input: super::host_services::YoudaoInput) -> std::result::Result<Value, &'static str> {
        use super::host_services::{parse_response, network_code};
        input.validate()?;
        if !self.services.granted { return Err("servicePermissionDenied"); }
        if !self.services.legacy || input.extended_input() && !self.services.extended || input.multilingual_input() && !self.services.multilingual {
            return Err("invalidServiceRequest");
        }
        let network = self.network.as_ref().ok_or("permissionDenied")?;
        network.require_host("openapi.youdao.com").map_err(network_code)?;
        let request = self.prepare_youdao.as_ref().ok_or("credentialUnavailable")?(&input,self.retirement.get().ok_or("expiredRequest")?)?;
        let response = if let Some(response) = input.unchanged_response() {
            tauri::async_runtime::block_on(network.prepare(request)).map_err(network_code)?;
            response
        } else {
            let raw = tauri::async_runtime::block_on(network.execute(request,true)).map_err(network_code)?;
            parse_response(raw.status,&raw.body,&input)?
        };
        serde_json::to_value(response).map_err(|_| "networkResponseInvalid")
    }
    pub(crate) fn network_enabled(&self) -> bool { self.network_declared }
    pub(crate) fn revoke_admission(&self) {
        if let Some(image) = self.image.get() { image.retire(); }
        if let Some(network) = &self.network { network.retire(); }
        let _ = self.gate.close(&self.identity);
        let _ = self.session.revoke_admission(&self.endpoint);
    }

    pub(crate) fn session(&self) -> &Arc<CallSession> {
        &self.session
    }
    pub(crate) fn endpoint(&self) -> &CallEndpoint {
        &self.endpoint
    }
    pub(crate) fn context(&self) -> &PluginRequestContext {
        &self.context
    }

    pub(crate) fn call(&self, request: DataCall) -> Result<DataReply> {
        self.call_with(request, false)
    }
    pub(crate) fn installed_call(&self, request: DataCall) -> Result<DataReply> {
        self.call_with(request, true)
    }
    fn call_with(&self, request: DataCall, installed: bool) -> Result<DataReply> {
        let call = if installed {
            self.session.begin_installed_call(&self.endpoint, &request.context, request.call_id)
        } else {
            self.session.begin_call(&self.endpoint, &request.context, request.call_id)
        }.map_err(|_| DataRuntimeError::InvalidContext)?;
        let identity = call.identity();
        let id = identity.plugin_id();
        let result = match request.request {
            DataOperation::ProcessList {} if installed && self.services.process_list =>
                crate::process_launcher::plugin::list(&self.context).map_err(DataRuntimeError::Service),
            DataOperation::ProcessList {} => Err(DataRuntimeError::Service("permissionDenied")),
            DataOperation::NotificationPublish{input} => self.notify(installed,false,&input),
            DataOperation::NotificationSchedule{input} => self.notify(installed,true,&input),
            DataOperation::BaiduOcr { input } if installed => self.recognize(input).map_err(DataRuntimeError::Service),
            DataOperation::BaiduOcr { .. } => Err(DataRuntimeError::InvalidOperation),
            DataOperation::YoudaoTranslate { input } if installed => self.translate(input).map_err(DataRuntimeError::Service),
            DataOperation::YoudaoTranslate { .. } => Err(DataRuntimeError::InvalidOperation),
            DataOperation::NetworkRequest { request } => match self.network.as_ref().filter(|_| installed) {
                Some(network) => tauri::async_runtime::block_on(network.request(request))
                    .map_err(DataRuntimeError::Network).and_then(|response| serde_json::to_value(response).map_err(|_| DataRuntimeError::Network(PluginNetworkErrorCode::NetworkResponseInvalid))),
                None => Err(DataRuntimeError::Network(PluginNetworkErrorCode::PermissionDenied)),
            },
            DataOperation::StorageGet { key } => self
                .storage
                .get_under(&self.gate, &self.scope, identity, id, &key)
                .map(|value| value.unwrap_or(Value::Null))
                .map_err(storage_error),
            DataOperation::StorageSet { key, value } => self
                .storage
                .set_under(&self.gate, &self.scope, identity, id, &key, value)
                .map(|()| Value::Null)
                .map_err(storage_error),
            DataOperation::StorageRemove { key } => self
                .storage
                .remove_under(&self.gate, &self.scope, identity, id, &key)
                .map(|()| Value::Null)
                .map_err(storage_error),
            DataOperation::SecretConfigured { key } => match &self.settings {
                BoundSettings::Snapshot { definitions, .. } if definitions.iter().any(|d| d.is_secret() && d.key() == key) => self.secret_presence
                    .as_ref().ok_or(DataRuntimeError::Storage).and_then(|presence| presence(id, &key)).map(Value::Bool),
                _ => Err(DataRuntimeError::InvalidOperation),
            },
            DataOperation::SettingGet { key } => match &self.settings {
                BoundSettings::Persisted { store, handle } => store
                    .setting(&self.scope, identity, handle, &key)
                    .map(|value| value.unwrap_or(Value::Null))
                    .map_err(settings_error),
                BoundSettings::Snapshot {
                    definitions,
                    values,
                } => settings_values::public_definition(definitions, &key)
                    .map(|_| values.get(&key).cloned().unwrap_or(Value::Null))
                    .map_err(|_| DataRuntimeError::InvalidOperation),
            },
        };
        let permit = self
            .session
            .begin_reply(&self.endpoint, call)
            .map_err(|_| DataRuntimeError::InvalidContext)?;
        Ok(DataReply { result, permit })
    }
}

/// Trusted-host controller for ONE active request. &mut transitions serialize
/// configuration; bindings can execute on workers without borrowing the host.
pub(crate) struct RuntimeDataHost {
    pub(super) notifications: Option<Arc<super::notifications_macos::Notifications>>,
    gate: Arc<PluginDataCallGate>,
    session: Arc<CallSession>,
    settings: Arc<MacSettingsStore>,
    storage: Arc<PluginStorageStore>,
    network_broker: Option<Arc<PluginHttpsBroker>>,
    pub(super) prepare_youdao: Option<PrepareYoudao>,
    pub(super) prepare_baidu: Option<PrepareBaidu>,
    pub(super) secret_presence: Option<SecretPresence>,
    pub(super) read_bearer: Option<super::network::macos::ReadBearer>,
    active: Option<RuntimeDataBinding>,
    next_epoch: u64,
    failed: bool,
}
impl RuntimeDataHost {
    pub(crate) fn load(storage_root: &Path, settings_root: &Path) -> Result<Self> {
        let gate = Arc::new(PluginDataCallGate::default());
        Ok(Self {
            session: Arc::new(CallSession::new(gate.clone())),
            settings: Arc::new(
                MacSettingsStore::load(settings_root, gate.clone()).map_err(settings_error)?,
            ),
            storage: Arc::new(
                PluginStorageStore::load(storage_root, gate.clone()).map_err(storage_error)?,
            ),
            gate,
            active: None,
            network_broker: None,
            notifications: None,
            prepare_youdao: None,
            prepare_baidu: None,
            secret_presence: None,
            read_bearer: None,
            next_epoch: 0,
            failed: false,
        })
    }

    /// Installed window calls have an independent identity/retirement gate.
    /// Values and quotas still belong to the same plugin storage owner.
    pub(super) fn window_lane(&mut self, network:bool) -> Result<Self> {
        if network && self.network_broker.is_none() {
            self.network_broker=Some(NetworkBinding::native_broker().map_err(DataRuntimeError::Network)?);
        }
        let gate=Arc::new(PluginDataCallGate::default());
        Ok(Self { session:Arc::new(CallSession::new(gate.clone())), gate, settings:self.settings.clone(), storage:self.storage.clone(),
            network_broker:self.network_broker.clone(), notifications:self.notifications.clone(), prepare_youdao:self.prepare_youdao.clone(), prepare_baidu:self.prepare_baidu.clone(),
            secret_presence:self.secret_presence.clone(), read_bearer:self.read_bearer.clone(), active:None, next_epoch:0, failed:false })
    }
    pub(super) fn window_storage(&self,plugin:&str,generation:u64,session:u64)->Result<Arc<super::storage::WindowStorage>> {
        super::storage::WindowStorage::new(self.storage.clone(),plugin,generation,session).map_err(storage_error)
    }
    pub(super) fn purge_retired_owner(&self, id: &str) -> Result<()> {
        if self.active.is_some() || self.failed { return Err(DataRuntimeError::InvalidContext); }
        self.storage.purge_retired_owner(id).map_err(|_| DataRuntimeError::Storage)?;
        self.settings.purge_retired_owner(id).map_err(|_| DataRuntimeError::Storage)
    }
    /// Cancel the old transport before waiting for reply/backend permits. The
    /// callback must return only once cancellation is effective, and must not
    /// wait for this host's drains. Failure permanently prevents reopening.
    pub(crate) fn close(&mut self, cancel: impl FnOnce() -> Result<()>) -> Result<()> {
        let Some(old) = self.active.take() else {
            return if self.failed {
                Err(DataRuntimeError::InvalidContext)
            } else {
                Ok(())
            };
        };
        self.failed = true;
        if let Some(network) = &old.network { network.retire(); }
        let gate_drain = self.gate.close(&old.identity);
        let session_drain = self.session.close(&old.endpoint);
        cancel()?;
        session_drain
            .map_err(|_| DataRuntimeError::InvalidContext)?
            .wait()
            .map_err(|_| DataRuntimeError::InvalidContext)?;
        gate_drain
            .map_err(|_| DataRuntimeError::InvalidContext)?
            .wait()
            .map_err(|_| DataRuntimeError::InvalidContext)?;
        self.failed = false;
        Ok(())
    }

    /// Explicitly starts a NEW request. This is not the settings UI's no-op save
    /// path. Definitions and updates come only from the trusted host, not RPC.
    pub(crate) fn open_request(
        &mut self,
        context: PluginRequestContext,
        definitions: &[PublicSettingV1],
        updates: &BTreeMap<String, Value>,
        deadline: Instant,
        cancel_previous: impl FnOnce() -> Result<()>,
    ) -> Result<RuntimeDataBinding> {
        self.open_with_settings(
            context,
            deadline,
            NetworkAccess::Undeclared,
            ServiceAccess::default(),
            cancel_previous,
            |host, scope, identity| {
                let handle = host
                    .settings
                    .configure_with_updates(scope, identity, definitions, updates)
                    .map_err(settings_error)?;
                Ok(BoundSettings::Persisted {
                    store: host.settings.clone(),
                    handle,
                })
            },
        )
    }

    /// Trusted inventory entry. Values must already be the complete canonical
    /// ordinary-setting snapshot. No settings file is read or written here.
    pub(crate) fn open_installed_request(
        &mut self,
        context: PluginRequestContext,
        definitions: &[PublicSettingV1],
        values: &BTreeMap<String, Value>,
        network_access: NetworkAccess<'_>,
        services: ServiceAccess,
        deadline: Instant,
        cancel_previous: impl FnOnce() -> Result<()>,
    ) -> Result<RuntimeDataBinding> {
        // Reject invalid snapshots before retiring an existing request.
        let mut keys = std::collections::BTreeSet::new();
        if definitions
            .iter()
            .any(|definition| !definition.validate() || !keys.insert(definition.key()))
            || settings_values::validate_updates(definitions, values).is_err()
            || settings_values::reconcile_settings(Some(values), definitions) != *values
        {
            return Err(DataRuntimeError::InvalidOperation);
        }
        let settings = BoundSettings::Snapshot {
            definitions: Arc::from(definitions),
            values: Arc::new(values.clone()),
        };
        self.open_with_settings(context, deadline, network_access, services, cancel_previous, |_, _, _| Ok(settings))
    }

    fn open_with_settings(
        &mut self,
        context: PluginRequestContext,
        deadline: Instant,
        network_access: NetworkAccess<'_>,
        services: ServiceAccess,
        cancel_previous: impl FnOnce() -> Result<()>,
        prepare: impl FnOnce(&Self, &PluginDataScope, &PluginDataCallIdentity) -> Result<BoundSettings>,
    ) -> Result<RuntimeDataBinding> {
        if self.failed || !context.valid_shape() || Instant::now() >= deadline {
            return Err(DataRuntimeError::InvalidContext);
        }
        self.close(cancel_previous)?;
        if Instant::now() >= deadline {
            return Err(DataRuntimeError::InvalidContext);
        }
        self.next_epoch = self
            .next_epoch
            .checked_add(1)
            .ok_or(DataRuntimeError::InvalidContext)?;
        let epoch = self.next_epoch;
        let network = if let NetworkAccess::Granted(hosts, bindings) = network_access {
            if self.network_broker.is_none() {
                self.network_broker = Some(NetworkBinding::native_broker().map_err(DataRuntimeError::Network)?);
            }
            Some(NetworkBinding::bind(self.network_broker.as_ref().unwrap().clone(), &context, epoch, hosts, deadline, bindings, self.read_bearer.clone()).map_err(DataRuntimeError::Network)?)
        } else { None };
        let identity = PluginDataCallIdentity::new(
            &context.plugin_id,
            context.plugin_generation,
            epoch,
            epoch,
        )
        .map_err(|_| DataRuntimeError::InvalidContext)?;
        let scope = PluginDataScope::new(&context.plugin_id)
            .map_err(|_| DataRuntimeError::InvalidContext)?;
        self.gate
            .activate(identity.clone())
            .map_err(|_| DataRuntimeError::InvalidContext)?;
        let prepared = (|| {
            let settings = prepare(self, &scope, &identity)?;
            let (endpoint, _) = self
                .session
                .open(context.clone(), epoch, epoch, deadline)
                .map_err(|_| DataRuntimeError::InvalidContext)?;
            Ok(RuntimeDataBinding {
                notifications:self.notifications.clone(), notification_used:Default::default(),
                gate: self.gate.clone(),
                session: self.session.clone(),
                endpoint,
                context,
                identity: identity.clone(),
                scope,
                services,
                prepare_youdao:self.prepare_youdao.clone(),
                prepare_baidu: self.prepare_baidu.clone(),
                image: Arc::default(),
                retirement:Arc::default(),
                network_declared: !matches!(network_access, NetworkAccess::Undeclared),
                network,
                secret_presence: self.secret_presence.clone(),
                settings,
                storage: self.storage.clone(),
            })
        })();
        match prepared {
            Ok(binding) => {
                self.active = Some(binding.clone());
                Ok(binding)
            }
            Err(error) => {
                // No endpoint was published. Never reopen the previous epoch.
                if let Ok(drain) = self.gate.close(&identity) {
                    let _ = drain.wait();
                }
                Err(error)
            }
        }
    }
}
impl Drop for RuntimeDataHost {
    fn drop(&mut self) {
        // Drop cannot cancel a transport owned elsewhere or wait on its worker.
        // Fail closed now; adapters must explicitly close/cancel/drain first.
        if let Some(old) = self.active.take() {
            if let Some(network) = &old.network { network.retire(); }
            let _ = self.gate.close(&old.identity);
            let _ = self.session.close(&old.endpoint);
        }
    }
}
fn storage_error(error: PluginStorageError) -> DataRuntimeError {
    match error {
        PluginStorageError::InvalidKey | PluginStorageError::InvalidValue => {
            DataRuntimeError::InvalidOperation
        }
        PluginStorageError::Storage | PluginStorageError::QuotaExceeded => {
            DataRuntimeError::Storage
        }
        PluginStorageError::InvalidPlugin | PluginStorageError::InvalidScope => {
            DataRuntimeError::InvalidContext
        }
    }
}
fn settings_error(error: SettingsError) -> DataRuntimeError {
    match error {
        SettingsError::InvalidScope => DataRuntimeError::InvalidContext,
        SettingsError::InvalidDefinition | SettingsError::InvalidSetting => {
            DataRuntimeError::InvalidOperation
        }
        SettingsError::QuotaExceeded | SettingsError::Storage => DataRuntimeError::Storage,
    }
}

#[cfg(test)]
#[path = "runtime_data_macos_tests.rs"]
mod tests;

#[cfg(test)]
impl RuntimeDataHost {
    pub(crate) fn use_test_network(&mut self, broker: Arc<PluginHttpsBroker>) { self.network_broker = Some(broker); }
}
