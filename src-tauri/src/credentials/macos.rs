use super::*;
use crate::macos_keychain::{
    Backend, Error as VaultError, HostService, NativeKeychain, Owner, SecretBytes, Vault,
};
use crate::public_plugins::HostCredentialMetadata;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tauri::{Manager, WebviewWindow};

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    revision: u64,
    rows: BTreeMap<Service, Row>,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Row {
    name: String,
    enabled: bool,
    saved: Option<u64>,
    pending: bool,
}
impl Document {
    fn inventory(&self) -> Inventory {
        Inventory {
            revision: self.revision.to_string(),
            items: self
                .rows
                .iter()
                .map(|(service, row)| Entry {
                    service: *service,
                    name: row.name.clone(),
                    enabled: row.enabled,
                    configured: !row.pending && row.saved.is_some(),
                    needs_review: row.pending,
                })
                .collect(),
        }
    }
    fn row(&self, service: Service) -> Result<&Row, Error> {
        self.rows.get(&service).ok_or_else(Error::missing)
    }
    fn check(&self, expected: &str) -> Result<(), Error> {
        if self.revision.to_string() == expected {
            Ok(())
        } else {
            Err(Error::stale())
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SecretRecord {
    version: u64,
    record: Record,
}

struct State {
    file: Option<HostCredentialMetadata>,
    writing: bool,
}
pub(crate) type Retire = Arc<dyn Fn() + Send + Sync>;
pub(crate) struct Store<B: Backend> {
    uses: Mutex<BTreeMap<Service, Vec<std::sync::Weak<dyn Fn() + Send + Sync>>>>,
    path: PathBuf,
    vault: Vault<B>,
    state: Mutex<State>,
}
type NativeStore = Arc<Store<NativeKeychain>>;
fn owner(service: Service) -> Owner {
    Owner::Host(match service {
        Service::YoudaoTranslation => HostService::YoudaoTranslation,
        Service::BaiduTranslation => HostService::BaiduTranslation,
        Service::BaiduOcr => HostService::BaiduOcr,
        Service::Deepseek => HostService::Deepseek,
    })
}
fn vault_error(error: VaultError) -> Error {
    let code = match error {
        VaultError::InteractionRequired => "keychainLocked",
        VaultError::MissingEntitlement => "keychainMissingEntitlement",
        VaultError::MutationUnconfirmed => "credentialWriteUnconfirmed",
        _ => "keychainUnavailable",
    };
    Error {
        code,
        message: "The saved credential could not be confirmed",
    }
}
impl<B: Backend> Store<B> {
    pub(crate) fn new(path: PathBuf, backend: B) -> Self {
        Self {
            path,
            uses: Mutex::default(),
            vault: Vault::new(backend),
            state: Mutex::new(State {
                file: None,
                writing: false,
            }),
        }
    }
    fn access<T>(
        &self,
        action: impl FnOnce(&mut Document, &mut bool) -> Result<(T, bool), Error>,
    ) -> Result<T, Error> {
        let mut guard = self.state.lock().map_err(|_| Error::storage())?;
        let State { file, writing } = &mut *guard;
        if file.is_none() {
            *file = Some(HostCredentialMetadata::open(&self.path).map_err(|_| Error::storage())?);
        }
        let file = file.as_mut().ok_or_else(Error::storage)?;
        let old = file.read().map_err(|_| Error::storage())?;
        let mut doc: Document = match &old {
            Some(bytes) => serde_json::from_slice(bytes).map_err(|_| Error::storage())?,
            None => Document::default(),
        };
        if doc.rows.values().any(|r| {
            !valid_name(&r.name)
                || r.saved.is_some_and(|v| v == 0 || v > doc.revision)
                || r.enabled && (r.saved.is_none() || r.pending)
        }) {
            return Err(Error::storage());
        }
        let mut next_writing = *writing;
        let (result, changed) = action(&mut doc, &mut next_writing)?;
        if changed {
            let bytes = serde_json::to_vec(&doc).map_err(|_| Error::storage())?;
            file.commit(old.as_deref(), &bytes)
                .map_err(|_| Error::storage())?;
        }
        *writing = next_writing;
        Ok(result)
    }
    fn retire(&self, service: Service) -> Result<(), Error> {
        let users = self
            .uses
            .lock()
            .map_err(|_| Error::storage())?
            .remove(&service);
        for user in users.into_iter().flatten().filter_map(|r| r.upgrade()) {
            user();
        }
        Ok(())
    }

    /// Only the signed provider request leaves this boundary. A verified saved
    /// record is read outside the inventory lock, then compared and subscribed
    /// before the host can send or publish anything derived from the credential.
    pub(crate) fn prepare_youdao(
        &self,
        input: &crate::public_plugins::host_services::YoudaoInput,
        retire: &Retire,
    ) -> Result<crate::public_plugins::network::PluginNetworkRequest, &'static str> {
        self.prepare_service(Service::YoudaoTranslation, retire, |values| {
            let mut entropy = [0u8; 16];
            if unsafe { libc::getentropy(entropy.as_mut_ptr().cast(), entropy.len()) } != 0 {
                return Err("credentialUnavailable");
            }
            let salt = entropy
                .iter()
                .map(|v| format!("{v:02x}"))
                .collect::<String>();
            input.request(values, &salt, &chrono::Utc::now().timestamp().to_string())
        })
    }

    pub(crate) fn prepare_baidu_ocr(
        &self,
        retire: &Retire,
    ) -> Result<crate::public_plugins::network::PluginNetworkRequest, &'static str> {
        self.prepare_service(
            Service::BaiduOcr,
            retire,
            crate::public_plugins::baidu_ocr::authentication,
        )
    }

    fn prepare_service(
        &self,
        service: Service,
        retire: &Retire,
        prepare: impl FnOnce(
            &BTreeMap<String, String>,
        ) -> Result<
            crate::public_plugins::network::PluginNetworkRequest,
            &'static str,
        >,
    ) -> Result<crate::public_plugins::network::PluginNetworkRequest, &'static str> {
        let version = |doc: &Document| -> Result<u64, Error> {
            let unavailable = |code| Error {
                code,
                message: "Service credential is unavailable",
            };
            let row = doc
                .rows
                .get(&service)
                .ok_or_else(|| unavailable("credentialNotConfigured"))?;
            if row.pending {
                return Err(unavailable("credentialUnavailable"));
            }
            let saved = row
                .saved
                .ok_or_else(|| unavailable("credentialNotConfigured"))?;
            if !row.enabled {
                return Err(unavailable("credentialDisabled"));
            }
            Ok(saved)
        };
        let (revision, saved) = self
            .access(|doc, _| Ok(((doc.revision, version(doc)?), false)))
            .map_err(|e| match e.code {
                "credentialNotConfigured" | "credentialDisabled" => e.code,
                _ => "credentialUnavailable",
            })?;
        let token = self
            .vault
            .authorize(owner(service))
            .map_err(|_| "credentialUnavailable")?;
        let bytes = self
            .vault
            .read(&token, "record")
            .map_err(|_| "credentialUnavailable")?
            .ok_or("credentialUnavailable")?;
        let stored: SecretRecord =
            serde_json::from_slice(bytes.as_bytes()).map_err(|_| "credentialUnavailable")?;
        if stored.version != saved
            || stored.record.service != service
            || !stored.record.configured()
            || !valid_values(service, &stored.record.values)
        {
            return Err("credentialUnavailable");
        }
        let request = prepare(&stored.record.values)?;
        self.access(|doc, _| {
            if doc.revision != revision || version(doc)? != saved {
                return Err(Error::stale());
            }
            let mut uses = self.uses.lock().map_err(|_| Error::storage())?;
            let users = uses.entry(service).or_default();
            let weak = Arc::downgrade(retire);
            users.retain(|r| r.strong_count() > 0 && !r.ptr_eq(&weak));
            users.push(weak);
            Ok(((), false))
        })
        .map_err(|_| "expiredRequest")?;
        Ok(request)
    }
    pub(crate) fn baidu_ocr_disabled_reason(&self) -> Option<&'static str> {
        self.access(|doc, _| {
            let status = match doc.rows.get(&Service::BaiduOcr) {
                Some(row) if row.pending => Some("无法确认百度 OCR 配置，请在设置中检查"),
                Some(row) if row.saved.is_some() && !row.enabled => Some("请在设置中启用百度 OCR 配置"),
                Some(row) if row.saved.is_some() => None,
                _ => Some("请在设置中配置百度 OCR"),
            };
            Ok((status, false))
        }).unwrap_or(Some("无法确认百度 OCR 配置，请在设置中检查"))
    }

    fn list(&self) -> Result<Inventory, Error> {
        self.access(|doc, _| Ok((doc.inventory(), false)))
    }
    fn mutate(
        &self,
        expected: &str,
        change: impl FnOnce(&mut Document) -> Result<(), Error>,
    ) -> Result<Inventory, Error> {
        self.access(|doc, writing| {
            doc.check(expected)?;
            if *writing {
                return Err(Error::stale());
            }
            doc.revision = doc.revision.checked_add(1).ok_or_else(Error::storage)?;
            change(doc)?;
            Ok((doc.inventory(), true))
        })
    }
    fn add(&self, input: MutationInput) -> Result<Inventory, Error> {
        self.mutate(&input.expected_revision, |doc| {
            if doc.rows.contains_key(&input.service) {
                return Err(Error::invalid_input());
            }
            doc.rows.insert(
                input.service,
                Row {
                    name: input.service.default_name().into(),
                    enabled: false,
                    saved: None,
                    pending: false,
                },
            );
            Ok(())
        })
    }
    fn enabled(&self, input: EnabledInput) -> Result<Inventory, Error> {
        self.mutate(&input.expected_revision, |doc| {
            let row = doc
                .rows
                .get_mut(&input.service)
                .ok_or_else(Error::missing)?;
            if input.enabled && (row.pending || row.saved.is_none()) {
                return Err(Error::not_configured());
            }
            if row.enabled != input.enabled {
                self.retire(input.service)?;
            }
            row.enabled = input.enabled;
            Ok(())
        })
    }
    fn snapshot(&self, expected: &str, service: Service) -> Result<Row, Error> {
        self.access(|doc, _| {
            doc.check(expected)?;
            Ok((doc.row(service)?.clone(), false))
        })
    }
    fn change_secret(
        &self,
        expected: &str,
        service: Service,
        candidate: Option<Record>,
    ) -> Result<Inventory, Error> {
        // Commit a disabled pending marker before any Keychain call. An interrupted change
        // remains visible for explicit repair. The store mutex never covers a native call.
        let (pending, previous) = self.access(|doc, writing| {
            doc.check(expected)?;
            if *writing {
                return Err(Error::stale());
            }
            let row = doc.rows.get_mut(&service).ok_or_else(Error::missing)?;
            let previous = row.clone();
            self.retire(service)?;
            row.enabled = false;
            row.pending = true;
            doc.revision = doc.revision.checked_add(1).ok_or_else(Error::storage)?;
            *writing = true;
            Ok(((doc.revision, previous), true))
        })?;
        let result = (|| {
            let token = self.vault.authorize(owner(service)).map_err(vault_error)?;
            let saving = candidate.is_some();
            let mutation = if let Some(record) = candidate {
                let row = Row {
                    name: record.name.clone(),
                    enabled: record.enabled,
                    saved: Some(pending),
                    pending: false,
                };
                let bytes = SecretBytes::new(
                    serde_json::to_vec(&SecretRecord {
                        version: pending,
                        record,
                    })
                    .map_err(|_| Error::storage())?,
                );
                self.vault
                    .write(&token, "record", &bytes)
                    .map(|()| Some(row))
            } else {
                self.vault.delete(&token, "record").map(|_| None)
            };
            // A missing entitlement is returned directly from the mutation call.
            // Its rejection leaves the old item intact. Every ambiguous failure
            // keeps the durable pending marker and the service disabled.
            let (row, denied) = match mutation {
                Ok(row) => (row, false),
                Err(VaultError::MissingEntitlement) => (Some(previous), true),
                Err(error) => return Err(vault_error(error)),
            };
            let inventory = self.access(|doc, _| {
                if doc.revision != pending || !doc.row(service)?.pending {
                    return Err(Error::stale());
                }
                if let Some(row) = row {
                    doc.rows.insert(service, row);
                } else {
                    doc.rows.remove(&service);
                }
                doc.revision = doc.revision.checked_add(1).ok_or_else(Error::storage)?;
                Ok((doc.inventory(), true))
            })?;
            if denied {
                return Err(if saving {
                    Error {
                        code: "validatedCredentialMissingEntitlement",
                        message: "Validation succeeded but Keychain denied the write",
                    }
                } else {
                    vault_error(VaultError::MissingEntitlement)
                });
            }
            Ok(inventory)
        })();
        self.state.lock().map_err(|_| Error::storage())?.writing = false;
        result
    }
    fn prepare(&self, input: &SaveInput) -> Result<Record, Error> {
        if !valid_name(&input.name) || !valid_values(input.service, &input.values) {
            return Err(Error::invalid_input());
        }
        let row = self.snapshot(&input.expected_revision, input.service)?;
        let mut candidate = Record {
            service: input.service,
            name: input.name.trim().into(),
            enabled: row.enabled,
            values: BTreeMap::new(),
        };
        if !row.pending
            && row.saved.is_some()
            && input
                .service
                .fields()
                .iter()
                .any(|k| input.values.get(*k).is_none_or(String::is_empty))
        {
            let token = self
                .vault
                .authorize(owner(input.service))
                .map_err(vault_error)?;
            let bytes = self
                .vault
                .read(&token, "record")
                .map_err(vault_error)?
                .ok_or_else(Error::missing)?;
            let mut old: SecretRecord =
                serde_json::from_slice(bytes.as_bytes()).map_err(|_| Error::missing())?;
            if Some(old.version) != row.saved
                || old.record.service != input.service
                || !old.record.configured()
                || !valid_values(input.service, &old.record.values)
            {
                return Err(Error::missing());
            }
            candidate.values = std::mem::take(&mut old.record.values);
        }
        for (key, value) in &input.values {
            if !value.is_empty() {
                candidate.values.insert(key.clone(), value.clone());
            }
        }
        if !candidate.configured() {
            return Err(Error::invalid_input());
        }
        self.snapshot(&input.expected_revision, input.service)?;
        Ok(candidate)
    }
}

fn trusted(window: &WebviewWindow) -> Result<NativeStore, Error> {
    crate::host_capabilities::require_main(window).map_err(|_| Error {
        code: "invalidCaller",
        message: "Only the main window can manage credentials",
    })?;
    Ok(window.state::<NativeStore>().inner().clone())
}
async fn work<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|_| Error::storage())?
}
#[tauri::command]
pub(crate) async fn list_credentials(window: WebviewWindow) -> Result<Inventory, Error> {
    let store = trusted(&window)?;
    work(move || store.list()).await
}
#[tauri::command]
pub(crate) async fn add_credential(
    window: WebviewWindow,
    input: serde_json::Value,
) -> Result<Inventory, Error> {
    let store = trusted(&window)?;
    let input = parse_input(input)?;
    work(move || store.add(input)).await
}
#[tauri::command]
pub(crate) async fn set_credential_enabled(
    window: WebviewWindow,
    input: serde_json::Value,
) -> Result<Inventory, Error> {
    let store = trusted(&window)?;
    let input = parse_input(input)?;
    work(move || store.enabled(input)).await
}
#[tauri::command]
pub(crate) async fn delete_credential(
    window: WebviewWindow,
    input: serde_json::Value,
) -> Result<Inventory, Error> {
    let store = trusted(&window)?;
    let input: MutationInput = parse_input(input)?;
    work(move || store.change_secret(&input.expected_revision, input.service, None)).await
}
#[tauri::command]
pub(crate) async fn save_credential(
    window: WebviewWindow,
    input: serde_json::Value,
) -> Result<Inventory, Error> {
    let store = trusted(&window)?;
    let input: SaveInput = parse_input(input)?;
    let service = input.service;
    let expected = input.expected_revision.clone();
    let candidate = work(move || store.prepare(&input)).await?;
    trusted(&window)?;
    providers::verify(candidate.clone()).await?;
    let store = trusted(&window)?;
    work(move || store.change_secret(&expected, service, Some(candidate))).await
}

#[cfg(test)]
#[path = "macos_tests.rs"]
mod tests;

#[cfg(test)]
pub(crate) use tests::{synthetic_baidu, synthetic_youdao};
