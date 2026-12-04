use super::*;
use crate::macos_keychain::{Address, Result as KeyResult};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Clone, Default)]
struct Fake(Arc<Objects>);
#[derive(Default)]
struct Objects {
    items: Mutex<BTreeMap<Address, Vec<u8>>>,
    locked: AtomicBool,
    missing_entitlement: AtomicBool,
    put_unconfirmed: AtomicBool,
    calls: AtomicUsize,
}
impl Fake {
    fn check(&self) -> KeyResult<()> {
        self.0.calls.fetch_add(1, Ordering::Relaxed);
        if self.0.missing_entitlement.load(Ordering::Relaxed) {
            return Err(VaultError::MissingEntitlement);
        }
        if self.0.locked.load(Ordering::Relaxed) {
            Err(VaultError::InteractionRequired)
        } else {
            Ok(())
        }
    }
}
impl Backend for Fake {
    fn contains(&self, _: &Address) -> KeyResult<bool> {
        panic!("inventory must use host metadata")
    }
    fn get(&self, key: &Address, _: usize) -> KeyResult<Option<SecretBytes>> {
        self.check()?;
        Ok(self
            .0
            .items
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .map(SecretBytes::new))
    }
    fn put(&self, key: &Address, value: &SecretBytes) -> KeyResult<()> {
        self.check()?;
        self.0
            .items
            .lock()
            .unwrap()
            .insert(key.clone(), value.as_bytes().to_vec());
        if self.0.put_unconfirmed.load(Ordering::Relaxed) {
            return Err(VaultError::MutationUnconfirmed);
        }
        Ok(())
    }
    fn delete(&self, key: &Address) -> KeyResult<bool> {
        self.check()?;
        Ok(self.0.items.lock().unwrap().remove(key).is_some())
    }
}
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "uipilot-test-credentials-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}
const SERVICE: Service = Service::Deepseek;
fn save_input(revision: &str, value: &str) -> SaveInput {
    SaveInput {
        service: SERVICE,
        expected_revision: revision.into(),
        name: "Example".into(),
        values: BTreeMap::from([("apiKey".into(), value.into())]),
    }
}
#[test]
fn metadata_is_secret_free_and_pending_deletion_is_repairable_after_restart() {
    let dir = Temp::new();
    let fake = Fake::default();
    let store = Store::new(dir.0.clone(), fake.clone());
    assert!(store.list().unwrap().items.is_empty());
    let added = store
        .add(MutationInput {
            service: SERVICE,
            expected_revision: "0".into(),
        })
        .unwrap();
    assert_eq!(fake.0.calls.load(Ordering::Relaxed), 0);
    let input = save_input(&added.revision, "synthetic-test-secret");
    let candidate = store.prepare(&input).unwrap();
    let saved = store
        .change_secret(&added.revision, SERVICE, Some(candidate))
        .unwrap();
    assert!(saved.items[0].configured);
    assert_eq!(
        store
            .prepare(&save_input(&saved.revision, ""))
            .unwrap()
            .values["apiKey"],
        "synthetic-test-secret"
    );
    let bytes = fs::read(dir.0.join("host-credentials-v1/inventory/services.json")).unwrap();
    assert!(!String::from_utf8(bytes)
        .unwrap()
        .contains("synthetic-test-secret"));
    fake.0.locked.store(true, Ordering::Relaxed);
    assert_eq!(
        store
            .prepare(&save_input(&saved.revision, ""))
            .err()
            .unwrap()
            .code,
        "keychainLocked"
    );
    assert_eq!(
        store
            .change_secret(&saved.revision, SERVICE, None)
            .unwrap_err()
            .code,
        "keychainLocked"
    );
    drop(store);
    let store = Store::new(dir.0.clone(), fake.clone());
    let pending = store.list().unwrap();
    assert!(pending.items[0].needs_review);
    assert!(!pending.items[0].configured && !pending.items[0].enabled);
    assert_eq!(
        store
            .enabled(EnabledInput {
                service: SERVICE,
                enabled: true,
                expected_revision: pending.revision.clone()
            })
            .unwrap_err()
            .code,
        "notConfigured"
    );
    fake.0.locked.store(false, Ordering::Relaxed);
    assert!(store
        .change_secret(&pending.revision, SERVICE, None)
        .unwrap()
        .items
        .is_empty());
    assert!(fake.0.items.lock().unwrap().is_empty());
}
fn youdao_input(revision: &str, key: &str) -> SaveInput {
    SaveInput {
        service: Service::YoudaoTranslation,
        name: "Synthetic Youdao".into(),
        values: BTreeMap::from([
            ("appId".into(), "synthetic-id".into()),
            ("appKey".into(), key.into()),
        ]),
        expected_revision: revision.into(),
    }
}

#[test]
fn youdao_entitlement_denial_preserves_the_last_confirmed_item_and_separates_save_from_read() {
    let dir = Temp::new();
    let fake = Fake::default();
    let store = Store::new(dir.0.clone(), fake.clone());
    let service = Service::YoudaoTranslation;
    let added = store
        .add(MutationInput {
            service,
            expected_revision: "0".into(),
        })
        .unwrap();
    let candidate = store
        .prepare(&youdao_input(&added.revision, "old-synthetic"))
        .unwrap();
    fake.0.missing_entitlement.store(true, Ordering::Relaxed);
    let error = store
        .change_secret(&added.revision, service, Some(candidate))
        .unwrap_err();
    assert_eq!(error.code, "validatedCredentialMissingEntitlement");
    let rejected = store.list().unwrap();
    assert!(!rejected.items[0].configured && !rejected.items[0].needs_review);
    assert_ne!(added.revision, rejected.revision);
    fake.0.missing_entitlement.store(false, Ordering::Relaxed);
    let candidate = store
        .prepare(&youdao_input(&rejected.revision, "old-synthetic"))
        .unwrap();
    let saved = store
        .change_secret(&rejected.revision, service, Some(candidate))
        .unwrap();
    let enabled = store
        .enabled(EnabledInput {
            service,
            expected_revision: saved.revision,
            enabled: true,
        })
        .unwrap();
    let candidate = store
        .prepare(&youdao_input(&enabled.revision, "new-synthetic"))
        .unwrap();
    fake.0.missing_entitlement.store(true, Ordering::Relaxed);
    assert_eq!(
        store
            .prepare(&youdao_input(&enabled.revision, ""))
            .err()
            .unwrap()
            .code,
        "keychainMissingEntitlement"
    );
    assert_eq!(
        store
            .change_secret(&enabled.revision, service, Some(candidate))
            .unwrap_err()
            .code,
        "validatedCredentialMissingEntitlement"
    );
    let current = store.list().unwrap();
    assert_eq!(
        store
            .change_secret(&current.revision, service, None)
            .unwrap_err()
            .code,
        "keychainMissingEntitlement"
    );
    drop(store);
    let store = Store::new(dir.0.clone(), fake.clone());
    let restored = store.list().unwrap();
    assert!(
        restored.items[0].configured
            && restored.items[0].enabled
            && !restored.items[0].needs_review
    );
    fake.0.missing_entitlement.store(false, Ordering::Relaxed);
    assert_eq!(
        store
            .prepare(&youdao_input(&restored.revision, ""))
            .unwrap()
            .values["appKey"],
        "old-synthetic"
    );
}

#[test]
fn denied_retry_of_an_interrupted_first_youdao_save_preserves_the_pending_row() {
    let dir = Temp::new();
    let fake = Fake::default();
    let store = Store::new(dir.0.clone(), fake.clone());
    let service = Service::YoudaoTranslation;
    let added = store
        .add(MutationInput {
            service,
            expected_revision: "0".into(),
        })
        .unwrap();
    let first = store
        .prepare(&youdao_input(&added.revision, "uncertain-synthetic"))
        .unwrap();
    fake.0.put_unconfirmed.store(true, Ordering::Relaxed);
    assert_eq!(
        store
            .change_secret(&added.revision, service, Some(first))
            .unwrap_err()
            .code,
        "credentialWriteUnconfirmed"
    );
    drop(store);

    let store = Store::new(dir.0.clone(), fake.clone());
    let pending = store.list().unwrap();
    let old = store.snapshot(&pending.revision, service).unwrap();
    assert!(old.pending && !old.enabled && old.saved.is_none());
    let repair = store
        .prepare(&youdao_input(&pending.revision, "repair-synthetic"))
        .unwrap();
    fake.0.missing_entitlement.store(true, Ordering::Relaxed);
    assert_eq!(
        store
            .change_secret(&pending.revision, service, Some(repair))
            .unwrap_err()
            .code,
        "validatedCredentialMissingEntitlement"
    );
    let rejected = store.list().unwrap();
    assert!(
        rejected.items[0].needs_review
            && !rejected.items[0].configured
            && !rejected.items[0].enabled
    );
    assert!(store
        .snapshot(&rejected.revision, service)
        .unwrap()
        .saved
        .is_none());
}
#[test]
fn validated_candidate_cannot_overwrite_a_replacement_service_configuration() {
    let dir = Temp::new();
    let fake = Fake::default();
    let store = Store::new(dir.0.clone(), fake.clone());
    let added = store
        .add(MutationInput {
            service: SERVICE,
            expected_revision: "0".into(),
        })
        .unwrap();
    let old = store
        .prepare(&save_input(&added.revision, "first-synthetic"))
        .unwrap();
    let replacement = store
        .prepare(&save_input(&added.revision, "replacement-synthetic"))
        .unwrap();
    let saved = store
        .change_secret(&added.revision, SERVICE, Some(replacement))
        .unwrap();
    let calls = fake.0.calls.load(Ordering::Relaxed);
    assert_eq!(
        store
            .change_secret(&added.revision, SERVICE, Some(old))
            .unwrap_err()
            .code,
        "staleInventory"
    );
    assert_eq!(fake.0.calls.load(Ordering::Relaxed), calls);
    assert_eq!(
        store
            .prepare(&save_input(&saved.revision, ""))
            .unwrap()
            .values["apiKey"],
        "replacement-synthetic"
    );
}

pub(crate) fn synthetic_youdao(
    root: &std::path::Path,
) -> (
    crate::public_plugins::runtime_data_macos::PrepareYoudao,
    impl Fn(),
) {
    let (store, disable) = synthetic_service(
        root,
        Service::YoudaoTranslation,
        BTreeMap::from([
            ("appId".into(), "synthetic-id".into()),
            ("appKey".into(), "synthetic-secret".into()),
        ]),
    );
    (
        Arc::new(move |input, retire| store.prepare_youdao(input, retire)),
        disable,
    )
}
pub(crate) fn synthetic_baidu(
    root: &std::path::Path,
) -> (
    impl Fn(&Retire) -> Result<crate::public_plugins::network::PluginNetworkRequest, &'static str>,
    impl Fn(),
) {
    let (store, disable) = synthetic_service(
        root,
        Service::BaiduOcr,
        BTreeMap::from([
            ("appId".into(), "fixture-app".into()),
            ("apiKey".into(), "fixture-api".into()),
            ("secretKey".into(), "fixture-secret".into()),
        ]),
    );
    (move |retire| store.prepare_baidu_ocr(retire), disable)
}
fn synthetic_service(
    root: &std::path::Path,
    service: Service,
    values: BTreeMap<String, String>,
) -> (Arc<Store<Fake>>, impl Fn()) {
    let store = Arc::new(Store::new(root.to_owned(), Fake::default()));
    let added = store
        .add(MutationInput {
            service,
            expected_revision: "0".into(),
        })
        .unwrap();
    let input = SaveInput {
        service,
        expected_revision: added.revision.clone(),
        name: "Offline QA".into(),
        values,
    };
    let candidate = store.prepare(&input).unwrap();
    let saved = store
        .change_secret(&added.revision, service, Some(candidate))
        .unwrap();
    store
        .enabled(EnabledInput {
            service,
            expected_revision: saved.revision,
            enabled: true,
        })
        .unwrap();
    (store.clone(), move || {
        let revision = store.list().unwrap().revision;
        store
            .enabled(EnabledInput {
                service,
                expected_revision: revision,
                enabled: false,
            })
            .unwrap();
    })
}

#[test]
fn credential_retirement_reaches_active_users_before_a_secret_edit_is_written() {
    let dir = Temp::new();
    let (provider, disable) = synthetic_youdao(&dir.0);
    let retired = Arc::new(AtomicBool::new(false));
    let flag = retired.clone();
    let callback: Retire = Arc::new(move || flag.store(true, Ordering::SeqCst));
    let request =
        serde_json::from_value(serde_json::json!({"text":"test","from":"en","to":"zh-CHS"}))
            .unwrap();
    provider(&request, &callback).unwrap();
    assert!(!retired.load(Ordering::SeqCst));
    disable();
    assert!(retired.load(Ordering::SeqCst));
    assert!(matches!(
        provider(&request, &callback),
        Err("credentialDisabled")
    ));
}

#[test]
fn ocr_discovery_reads_only_metadata_and_distinguishes_absent_disabled_and_uncertain() {
    let dir = Temp::new();
    let vault = Fake::default();
    let store = Store::new(dir.0.clone(), vault.clone());
    assert_eq!(store.baidu_ocr_disabled_reason(), Some("请在设置中配置百度 OCR"));
    let added = store.add(MutationInput { service: Service::BaiduOcr, expected_revision: "0".into() }).unwrap();
    let saved = store.change_secret(&added.revision, Service::BaiduOcr, Some(Record {
        service: Service::BaiduOcr, name: "Synthetic".into(), enabled: false,
        values: BTreeMap::from([("appId".into(),"fixture-app".into()),("apiKey".into(),"fixture-api".into()),("secretKey".into(),"fixture-secret".into())]),
    })).unwrap();
    let reads = vault.0.calls.load(Ordering::Relaxed);
    assert_eq!(store.baidu_ocr_disabled_reason(),Some("请在设置中启用百度 OCR 配置"));
    store.enabled(EnabledInput {service: Service::BaiduOcr, expected_revision:saved.revision, enabled:true}).unwrap();
    assert_eq!(store.baidu_ocr_disabled_reason(),None);
    store.access(|doc,_| { let r=doc.rows.get_mut(&Service::BaiduOcr).unwrap(); r.pending=true; r.enabled=false; Ok(((),true)) }).unwrap();
    assert_eq!(store.baidu_ocr_disabled_reason(),Some("无法确认百度 OCR 配置，请在设置中检查"));
    assert_eq!(vault.0.calls.load(Ordering::Relaxed), reads);
}
