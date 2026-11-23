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
    calls: AtomicUsize,
}
impl Fake {
    fn check(&self) -> KeyResult<()> {
        self.0.calls.fetch_add(1, Ordering::Relaxed);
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
