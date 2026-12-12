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
    refuse_read: AtomicUsize,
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
        if self.0.refuse_read.load(Ordering::Relaxed) == self.0.calls.load(Ordering::Relaxed) {
            return Err(VaultError::InteractionRequired);
        }
        Ok(self
            .0
            .items
            .lock()
            .unwrap()
            .get(key)
            .cloned()
            .map(SecretBytes::new))
    }
    fn create(&self, key: &Address, value: &SecretBytes) -> KeyResult<()> {
        self.check()?;
        let mut items = self.0.items.lock().unwrap();
        if items.contains_key(key) { return Err(VaultError::Conflict); }
        items.insert(key.clone(), value.as_bytes().to_vec());
        Ok(())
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
        storage: None,
    }
}

#[test]
fn switching_to_local_credentials_survives_restart_without_accessing_keychain() {
    let dir = Temp::new();
    let keychain = Fake::default();
    let mut store = Store::new(dir.0.clone(), keychain.clone());
    for service in [Service::YoudaoTranslation, Service::BaiduOcr, Service::Deepseek] {
        let added = store.add(MutationInput {
            service,
            expected_revision: store.list().unwrap().revision,
        }).unwrap();
        let mut input = SaveInput {
            service,
            name: "Synthetic".into(),
            values: service.fields().iter().map(|field| ((*field).into(), "old-keychain-value".into())).collect(),
            expected_revision: added.revision,
            storage: None,
        };
        let old = store.prepare(&input).unwrap();
        let saved = store.change_secret(&input.expected_revision, service, Some(old), None).unwrap();
        let enabled = store.enabled(EnabledInput { service, expected_revision: saved.revision, enabled: true }).unwrap();
        input.expected_revision = enabled.revision;
        input.storage = Some(CredentialStorage::LocalFile);
        let calls = keychain.0.calls.load(Ordering::Relaxed);
        keychain.0.locked.store(true, Ordering::Relaxed);
        for value in input.values.values_mut() { *value = "local-fixture-value".into(); }
        let field = service.fields()[0];
        input.values.remove(field);
        assert_eq!(store.prepare(&input).err(), Some(Error::invalid_input()));
        input.values.insert(field.into(), "local-fixture-value".into());
        let candidate = store.prepare(&input).unwrap();
        let saved = store.change_secret(&input.expected_revision, service, Some(candidate), input.storage).unwrap();
        let entry = saved.items.iter().find(|entry| entry.service == service).unwrap();
        assert!(entry.configured && entry.enabled);
        assert_eq!(entry.storage, CredentialStorage::LocalFile);

        drop(store);
        let local = Store::unified(dir.0.clone(), keychain.clone());
        local.startup_unlock().unwrap();
        assert!(local.read_secret(service, CredentialStorage::LocalFile, false).unwrap().is_some());
        drop(local);
        store = Store::new(dir.0.clone(), keychain.clone());
        let retire: Retire = Arc::new(|| {});
        let request = store.prepare_service(service, &retire, |values| {
            assert!(values.values().all(|value| value == "local-fixture-value"));
            Ok(crate::public_plugins::baidu_ocr::form_request("https://example.com", BTreeMap::new()))
        });
        assert!(request.is_ok());
        let host_dir = dir.0.join("host-credentials-v1");
        let file_dir = host_dir.join(host_service(service).name().to_ascii_lowercase());
        let file = file_dir.join("credential.json");
        assert_eq!(fs::metadata(&file_dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        let metadata = fs::read_to_string(host_dir.join("inventory/services.json")).unwrap();
        assert!(!metadata.contains("local-fixture-value") && !metadata.contains("old-keychain-value"));

        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(store.prepare_service(service, &retire, |_| panic!("unsafe file was read")).err(), Some("credentialUnavailable"));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
        let revision = store.list().unwrap().revision;
        assert!(store.change_secret(&revision, service, None, None).unwrap().items.is_empty());
        assert!(!file.exists());
        assert_eq!(keychain.0.calls.load(Ordering::Relaxed), calls);
        keychain.0.locked.store(false, Ordering::Relaxed);
    }
}

#[test]
#[ignore = "writes and deletes a uniquely named synthetic item in the unlocked login keychain"]
fn login_keychain_survives_process_restart() {
    let child_root = std::env::var_os("UIPILOT_LOGIN_KEYCHAIN_TEST_ROOT").map(PathBuf::from);
    let parent_root = child_root.is_none().then(Temp::new);
    let root = child_root
        .as_deref()
        .unwrap_or_else(|| &parent_root.as_ref().unwrap().0);
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let identifier = format!(
        "com.uipilot.keychain-smoke.{}",
        root.file_name().unwrap().to_str().unwrap()
    );
    let mut store = Store::for_host(root.to_owned(), &home, &identifier);
    assert!(
        store.login_keychain,
        "test executable must have a valid ad-hoc signature"
    );
    let service = Service::YoudaoTranslation;
    let secret = "uipilot-synthetic-persistence-fixture";
    if child_root.is_some() {
        let inventory = store.unlock().unwrap();
        assert!(inventory.items[0].configured && inventory.items[0].enabled);
        assert_eq!(
            store
                .prepare(&youdao_input(&inventory.revision, ""))
                .unwrap()
                .values["appKey"],
            secret
        );
        let input = serde_json::from_value(serde_json::json!({
            "text": "Offline QA", "from": "auto", "to": "zh-CHS"
        }))
        .unwrap();
        let retire: Retire = Arc::new(|| {});
        assert!(store.prepare_youdao(&input, &retire).is_ok());
        return;
    }

    // Write the fixture through the legacy backend, then reopen as an upgraded host.
    store.master = None;
    let added = store
        .add(MutationInput {
            service,
            expected_revision: "0".into(),
        })
        .unwrap();
    let candidate = store
        .prepare(&youdao_input(
            &added.revision,
            "superseded-synthetic-fixture",
        ))
        .unwrap();
    let saved = store
        .change_secret(&added.revision, service, Some(candidate), None)
        .unwrap();
    let candidate = store
        .prepare(&youdao_input(&saved.revision, secret))
        .unwrap();
    let saved = store
        .change_secret(&saved.revision, service, Some(candidate), None)
        .unwrap();
    store
        .enabled(EnabledInput {
            service,
            enabled: true,
            expected_revision: saved.revision,
        })
        .unwrap();
    drop(store);
    let store = Store::for_host(root.to_owned(), &home, &identifier);
    let enabled = store.unlock().unwrap();
    let token = store.vault.authorize(owner(service)).unwrap();
    assert!(!store.vault.contains(&token, "record").unwrap());
    let metadata =
        fs::read(root.join("host-credentials-login-v1/inventory/services.json")).unwrap();
    drop(store);
    let (_, module) = module_path!().split_once("::").unwrap();
    let test_name = format!("{module}::login_keychain_survives_process_restart");
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", &test_name])
        .env("UIPILOT_LOGIN_KEYCHAIN_TEST_ROOT", root)
        .output();
    // Clear the fixture even when the child fails.
    let store = Store::for_host(root.to_owned(), &home, &identifier);
    store.unlock().unwrap();
    let removed = store
        .change_secret(&enabled.revision, service, None, None)
        .unwrap();
    assert!(store.vault.remove_test_master().unwrap());
    assert!(removed.items.is_empty());
    assert!(!String::from_utf8(metadata).unwrap().contains(secret));
    let child = child.unwrap();
    assert!(
        child.status.success(),
        "{}",
        String::from_utf8_lossy(&child.stdout)
    );
    assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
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
        .change_secret(&added.revision, SERVICE, Some(candidate), None)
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
            .change_secret(&saved.revision, SERVICE, None, None)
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
        .change_secret(&pending.revision, SERVICE, None, None)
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
        storage: None,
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
        .change_secret(&added.revision, service, Some(candidate), None)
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
        .change_secret(&rejected.revision, service, Some(candidate), None)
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
            .change_secret(&enabled.revision, service, Some(candidate), None)
            .unwrap_err()
            .code,
        "validatedCredentialMissingEntitlement"
    );
    let current = store.list().unwrap();
    assert_eq!(
        store
            .change_secret(&current.revision, service, None, None)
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
            .change_secret(&added.revision, service, Some(first), None)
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
            .change_secret(&pending.revision, service, Some(repair), None)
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
        .change_secret(&added.revision, SERVICE, Some(replacement), None)
        .unwrap();
    let calls = fake.0.calls.load(Ordering::Relaxed);
    assert_eq!(
        store
            .change_secret(&added.revision, SERVICE, Some(old), None)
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
        storage: None,
    };
    let candidate = store.prepare(&input).unwrap();
    let saved = store
        .change_secret(&added.revision, service, Some(candidate), None)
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
    }), None).unwrap();
    let reads = vault.0.calls.load(Ordering::Relaxed);
    assert_eq!(store.baidu_ocr_disabled_reason(),Some("请在设置中启用百度 OCR 配置"));
    store.enabled(EnabledInput {service: Service::BaiduOcr, expected_revision:saved.revision, enabled:true}).unwrap();
    assert_eq!(store.baidu_ocr_disabled_reason(),None);
    store.access(|doc,_| { let r=doc.rows.get_mut(&Service::BaiduOcr).unwrap(); r.pending=true; r.enabled=false; Ok(((),true)) }).unwrap();
    assert_eq!(store.baidu_ocr_disabled_reason(),Some("无法确认百度 OCR 配置，请在设置中检查"));
    assert_eq!(vault.0.calls.load(Ordering::Relaxed), reads);
}

const FIXTURE: &str = "private-credential-migration-fixture";
fn seed(store: &Store<Fake>, service: Service) {
    let added = store.add(MutationInput { service, expected_revision: store.list().unwrap().revision }).unwrap();
    let input = SaveInput {
        service, name: "Synthetic".into(), expected_revision: added.revision, storage: None,
        values: service.fields().iter().map(|key| ((*key).into(), FIXTURE.into())).collect(),
    };
    let saved = store.change_secret(&input.expected_revision, service, Some(store.prepare(&input).unwrap()), None).unwrap();
    store.enabled(EnabledInput { service, expected_revision: saved.revision, enabled: true }).unwrap();
}

fn use_fixture(store: &Store<Fake>, service: Service) -> Result<(), &'static str> {
    let retire: Retire = Arc::new(|| {});
    store.prepare_service(service, &retire, |values| {
        assert!(values.values().all(|value| value == FIXTURE));
        Ok(crate::public_plugins::baidu_ocr::form_request("https://example.com", BTreeMap::new()))
    }).map(|_| ())
}

#[test]
fn unified_migrates_once_then_restarts_with_one_read_and_no_provider_prompts() {
    let dir = Temp::new();
    let fake = Fake::default();
    let services = [Service::YoudaoTranslation, Service::BaiduOcr, Service::Deepseek];
    let legacy = Store::new(dir.0.clone(), fake.clone());
    for service in services { seed(&legacy, service); }
    drop(legacy);
    let store = Store::unified(dir.0.clone(), fake.clone());
    assert!(use_fixture(&store, SERVICE).is_err());
    store.startup_unlock().unwrap();
    let inventory = store.list().unwrap();
    assert_eq!(inventory.items.len(), 3);
    assert!(inventory.items.iter().all(|e| e.enabled && e.configured));
    assert_eq!(fake.0.items.lock().unwrap().len(), 1);
    drop(store);
    let before = fake.0.calls.load(Ordering::Relaxed);
    let store = Store::unified(dir.0.clone(), fake.clone());
    store.unlock().unwrap();
    fake.0.locked.store(true, Ordering::Relaxed);
    store.unlock().unwrap();
    for service in services {
        use_fixture(&store, service).unwrap();
        use_fixture(&store, service).unwrap();
    }
    seed(&store, Service::BaiduTranslation);
    use_fixture(&store, Service::BaiduTranslation).unwrap();
    assert_eq!(fake.0.calls.load(Ordering::Relaxed), before + 1);
    let file = dir.0.join("host-credentials-v1/sealed-deepseek/credential.json");
    let mut data = fs::read(&file).unwrap();
    assert!(!data.windows(FIXTURE.len()).any(|b| b == FIXTURE.as_bytes()));
    data[15] ^= 1;
    fs::write(file, data).unwrap();
    assert!(use_fixture(&store, SERVICE).is_err());
}

#[test]
fn unified_refusal_never_causes_lazy_reads_or_replaces_a_missing_master() {
    let dir = Temp::new();
    let fake = Fake::default();
    let legacy = Store::new(dir.0.clone(), fake.clone());
    seed(&legacy, SERVICE);
    let old = legacy.list().unwrap();
    drop(legacy);
    let store = Store::unified(dir.0.clone(), fake.clone());
    fake.0.locked.store(true, Ordering::Relaxed);
    assert!(store.unlock().is_err());
    let calls = fake.0.calls.load(Ordering::Relaxed);
    assert_eq!(store.list().unwrap(), old);
    assert!(use_fixture(&store, SERVICE).is_err());
    assert!(store.prepare(&save_input(&old.revision, "")).is_err());
    assert!(store.prepare(&save_input(&old.revision, "full-replacement")).is_err());
    assert!(store.change_secret(&old.revision, SERVICE, None, None).is_err());
    assert_eq!(store.list().unwrap(), old);
    assert_eq!(calls, fake.0.calls.load(Ordering::Relaxed));
    fake.0.locked.store(false, Ordering::Relaxed);
    store.unlock().unwrap();
    use_fixture(&store, SERVICE).unwrap();
    drop(store);
    fake.0.items.lock().unwrap().clear();
    let store = Store::unified(dir.0.clone(), fake.clone());
    assert!(store.unlock().is_err());
    assert!(fake.0.items.lock().unwrap().is_empty());
}

#[test]
fn unified_interrupted_migration_preserves_original_and_resumes_remaining_items() {
    let dir = Temp::new();
    let fake = Fake::default();
    let legacy = Store::new(dir.0.clone(), fake.clone());
    seed(&legacy, Service::YoudaoTranslation);
    seed(&legacy, SERVICE);
    drop(legacy);
    let store = Store::unified(dir.0.clone(), fake.clone());
    // First migration creates, verifies, then migrates one entry before the next read is denied.
    fake.0.refuse_read.store(fake.0.calls.load(Ordering::Relaxed) + 6, Ordering::Relaxed);
    assert_eq!(store.unlock().unwrap_err().code, "keychainLocked");
    let before = fake.0.calls.load(Ordering::Relaxed);
    use_fixture(&store, Service::YoudaoTranslation).unwrap();
    assert!(use_fixture(&store, SERVICE).is_err());
    assert_eq!(fake.0.calls.load(Ordering::Relaxed), before);
    assert_eq!(fake.0.items.lock().unwrap().len(), 2);
    store.unlock().unwrap();
    assert_eq!(fake.0.calls.load(Ordering::Relaxed), before + 2);
    assert_eq!(fake.0.items.lock().unwrap().len(), 1);
    use_fixture(&store, SERVICE).unwrap();
}

#[test]
fn unified_failed_local_write_keeps_the_legacy_credential_recoverable() {
    let dir = Temp::new();
    let fake = Fake::default();
    let legacy = Store::new(dir.0.clone(), fake.clone());
    seed(&legacy, SERVICE);
    let inventory = legacy.list().unwrap();
    drop(legacy);
    let store = Store::unified(dir.0.clone(), fake.clone());
    let blocked = dir.0.join("host-credentials-v1/sealed-deepseek");
    fs::write(&blocked, "not a directory").unwrap();
    assert!(store.unlock().is_err());
    assert_eq!(store.list().unwrap(), inventory);
    assert_eq!(fake.0.items.lock().unwrap().len(), 2);
    fs::remove_file(&blocked).unwrap();
    store.unlock().unwrap();
    use_fixture(&store, SERVICE).unwrap();
}
