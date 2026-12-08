use super::*;
#[test]
fn revision_is_canonical_and_never_accepts_signed_or_padded_values() {
    assert_eq!(revision("0"), Ok(0));
    for value in ["", "+1", "01", "-1", " 1", "18446744073709551616"] {
        assert!(revision(value).is_err());
    }
}
use serde_json::json;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "uipilot-management-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let package = root.join("package");
        fs::create_dir(&package).unwrap();
        fs::write(
            package.join("plugin.json"),
            include_bytes!(
                "../../../examples/public-plugins/com.uipilot.demo-settings/package/plugin.json"
            ),
        )
        .unwrap();
        fs::write(
            package.join("runtime.js"),
            include_bytes!(
                "../../../examples/public-plugins/com.uipilot.demo-settings/package/runtime.js"
            ),
        )
        .unwrap();
        Self(root)
    }
    fn set_test_secret(&self, declared: bool, version: &str) {
        let path = self.0.join("package/plugin.json");
        let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        manifest["version"] = json!(version);
        let settings = manifest["settings"].as_array_mut().unwrap();
        settings.retain(|setting| setting["key"] != "token");
        if declared { settings.push(json!({"type":"secret","key":"token","label":"Token"})); }
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    }
    fn add_permission(&self) {
        let path = self.0.join("package/plugin.json");
        let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["permissions"] = json!(["clipboard.write"]);
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    }
    fn preview(&self, m: &mut Management) -> Preview {
        let rev = m.list().unwrap().revision;
        let selection = m.reserve(SourceKind::Directory, &rev).unwrap();
        m.selected(selection, Some(&self.0.join("package")))
            .unwrap()
            .unwrap()
    }
    fn install(&self, m: &mut Management) -> Snapshot {
        let p = self.preview(m);
        m.commit(&p.token, &p.expected_revision, p.required_permissions)
            .unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const ID: &str = "com.uipilot.demo-settings";

#[test]
fn tracked_reference_packages_respect_the_current_management_boundary() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("examples/public-plugins");
    let temp = Temp::new();
    let mut manager = Management::load(&temp.0).unwrap();
    let mut previewed = BTreeSet::new();
    let mut rejected = BTreeSet::new();
    for entry in fs::read_dir(examples).unwrap() {
        let package = entry.unwrap().path().join("package");
        if !package.join("plugin.json").is_file() {
            continue;
        }
        let manifest: Value = serde_json::from_slice(&fs::read(package.join("plugin.json")).unwrap()).unwrap();
        let name = manifest["pluginId"].as_str().expect("tracked package must declare pluginId");
        let revision = manager.list().unwrap().revision;
        let selection = manager.reserve(SourceKind::Directory, &revision).unwrap();
        match manager.selected(selection, Some(&package)) {
            Ok(Some(preview)) => {
                assert_eq!(preview.plugin.plugin_id, name);
                manager.cancel(&preview.token).unwrap();
                previewed.insert(name.to_owned());
            }
            Err(Error::IncompatiblePlatform | Error::IncompatibleApi | Error::UnsupportedPermission) => {
                assert!(manager.pending.is_none());
                rejected.insert(name.to_owned());
            }
            other => panic!("unexpected preview for {name}: {:?}", other.err()),
        }
    }
    assert_eq!(
        previewed,
        BTreeSet::from([
            "com.uipilot.demo-multi".into(),
            "com.uipilot.demo-return".into(),
            "com.uipilot.demo-settings".into(),
        ])
    );
    assert_eq!(rejected.len(), 14);
    assert!(rejected.contains("com.uipilot.ocr"));
    assert!(rejected.contains("com.uipilot.demo-recovery"));
    let inventory = manager.list().unwrap();
    assert_eq!(inventory.revision, "0");
    assert!(inventory.plugins.is_empty());
}

#[test]
fn lazy_load_has_no_startup_io_and_private_roots_reject_links_and_permissions() {
    let temp = Temp::new();
    let state = ManagementState::default();
    assert!(!temp.0.join("plugin-management-v1").exists());
    state.reset();
    assert!(!temp.0.join("plugin-management-v1").exists());
    fs::set_permissions(&temp.0, fs::Permissions::from_mode(0o775)).unwrap();
    assert!(state.with(&temp.0, |m| m.list()).is_err());
    assert!(!temp.0.join("plugin-management-v1").exists());
    fs::set_permissions(&temp.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(state.with(&temp.0, |m| m.list()).unwrap().revision, "0");
    assert_eq!(
        fs::metadata(&temp.0).unwrap().permissions().mode() & 0o7777,
        0o755
    );
    assert_eq!(
        fs::metadata(temp.0.join("plugin-management-v1"))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777,
        0o700
    );
    let other = Temp::new();
    symlink(&temp.0, other.0.join("plugin-management-v1")).unwrap();
    assert!(Management::load(&other.0).is_err());
}
#[test]
fn opaque_pending_is_single_use_expiring_and_exact_grants_only() {
    let temp = Temp::new();
    temp.add_permission();
    let mut m = Management::load(&temp.0).unwrap();
    let p = temp.preview(&mut m);
    assert_eq!(
        p.required_permissions,
        vec![PublicPermission::ClipboardWrite]
    );
    assert!(m
        .commit(
            "forged",
            &p.expected_revision,
            p.required_permissions.clone()
        )
        .is_err());
    assert!(m.commit(&p.token, &p.expected_revision, vec![]).is_err());
    assert!(m
        .commit(&p.token, &p.expected_revision, p.required_permissions)
        .is_err());
    assert!(m.list().unwrap().plugins.is_empty());
    let p = temp.preview(&mut m);
    m.pending.as_mut().unwrap().expires = Instant::now();
    assert!(m
        .commit(&p.token, &p.expected_revision, p.required_permissions)
        .is_err());
    let p = temp.preview(&mut m);
    m.cancel(&p.token).unwrap();
    assert!(m
        .commit(&p.token, &p.expected_revision, p.required_permissions)
        .is_err());
    let p = temp.preview(&mut m);
    let other = Temp::new();
    let mut foreign = Management::load(&other.0).unwrap();
    assert!(foreign
        .commit(
            &p.token,
            &p.expected_revision,
            p.required_permissions.clone()
        )
        .is_err());
    let committed = m
        .commit(&p.token, &p.expected_revision, p.required_permissions)
        .unwrap();
    assert_eq!(committed.plugins.len(), 1);
    assert!(m.commit(&p.token, &committed.revision, vec![]).is_err());
}
#[test]
fn stale_revision_selection_and_reset_never_publish_an_old_choice() {
    let temp = Temp::new();
    let mut m = Management::load(&temp.0).unwrap();
    let installed = temp.install(&mut m);
    let selection = m
        .reserve(SourceKind::Directory, &installed.revision)
        .unwrap();
    let changed = m.enabled(ID, false, &installed.revision).unwrap();
    assert!(m
        .selected(selection, Some(&temp.0.join("package")))
        .is_err());
    assert!(m.enabled(ID, true, &installed.revision).is_err());
    let p = temp.preview(&mut m);
    assert!(!p.plugin.enabled);
    m.enabled(ID, true, &changed.revision).unwrap();
    assert!(m
        .commit(&p.token, &p.expected_revision, p.required_permissions)
        .is_err());
    let rev = m.list().unwrap().revision;
    let stale = m.reserve(SourceKind::Directory, &rev).unwrap();
    m.reset();
    let current = m.reserve(SourceKind::Directory, &rev).unwrap();
    assert!(m.selected(stale, Some(&temp.0.join("package"))).is_err());
    assert!(m.selected(current, None).unwrap().is_none());
}
#[test]
fn settings_save_is_atomic_and_reload_remove_reinstall_preserve_only_private_storage() {
    let temp = Temp::new();
    temp.add_permission();
    let mut m = Management::load(&temp.0).unwrap();
    let first = temp.install(&mut m);
    assert!(m
        .settings(
            ID,
            &BTreeMap::from([
                ("greeting".into(), json!("badpartial")),
                ("count".into(), json!(99))
            ]),
            &first.revision
        )
        .is_err());
    assert_eq!(
        m.list().unwrap().plugins[0].values["greeting"],
        json!("你好")
    );
    let saved = m
        .settings(
            ID,
            &BTreeMap::from([
                ("greeting".into(), json!("")),
                ("uppercase".into(), json!(false)),
            ]),
            &first.revision,
        )
        .unwrap();
    let denied = m
        .permission(ID, PublicPermission::ClipboardWrite, false, &saved.revision)
        .unwrap();
    drop(m);
    let mut m = Management::load(&temp.0).unwrap();
    let loaded = m.list().unwrap();
    assert_eq!(loaded.revision, denied.revision);
    assert_eq!(loaded.plugins[0].values["greeting"], json!(""));
    assert!(!loaded.plugins[0].permissions[0].granted);
    // An unrelated private-data marker is never traversed/deleted by removal.
    let marker = temp.0.join("plugin-management-v1/storage/private-marker");
    fs::write(&marker, b"retain").unwrap();
    assert!(m.remove(ID, &first.revision).is_err());
    let empty = m.remove(ID, &loaded.revision).unwrap();
    assert!(empty.plugins.is_empty());
    assert_ne!(empty.revision, "0");
    assert!(marker.exists());
    drop(m);
    let mut m = Management::load(&temp.0).unwrap();
    assert_eq!(m.list().unwrap().revision, empty.revision);
    let p = temp.preview(&mut m);
    assert_eq!(
        p.required_permissions,
        vec![PublicPermission::ClipboardWrite]
    );
    assert_eq!(p.plugin.values["greeting"], json!("你好"));
    m.commit(&p.token, &p.expected_revision, p.required_permissions)
        .unwrap();
    assert!(marker.exists());
}
#[test]
fn dialog_cancellation_and_secret_metadata_never_write_or_expose_secret_values() {
    let temp = Temp::new();
    let path = temp.0.join("package/plugin.json");
    let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    value["settings"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"secret","key":"token","label":"private"}));
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    let mut m = Management::load(&temp.0).unwrap();
    let s = m.reserve(SourceKind::Directory, "0").unwrap();
    assert!(m.selected(s, None).unwrap().is_none());
    assert_eq!(m.list().unwrap().revision, "0");
    let installed = temp.install(&mut m);
    assert!(installed.plugins[0].settings.iter().all(|s| !s.is_secret()));
    assert!(!installed.plugins[0].values.contains_key("token"));
    assert!(m
        .settings(
            ID,
            &BTreeMap::from([("token".into(), json!("never-write"))]),
            &installed.revision
        )
        .is_err());
}

#[test]
fn secret_status_checks_current_inventory_and_never_probes_an_ordinary_or_foreign_key() {
    let temp = Temp::new();
    let path = temp.0.join("package/plugin.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["settings"].as_array_mut().unwrap().push(json!({"type":"secret","key":"token","label":"Access token"}));
    fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = calls.clone();
    let state = ManagementState::with_secret_presence(Arc::new(move |id, key| {
        assert_eq!((id, key), (ID, "token"));
        seen.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    }));
    let installed = state.with(&temp.0, |m| Ok(temp.install(m))).unwrap();
    let rev = installed.revision.as_str();
    assert_eq!(installed.plugins[0].secret_fields[0].label, "Access token");
    let check = |id, key, rev| state.secret_status(&temp.0, state.epoch().unwrap(), id, key, rev);
    assert_eq!(check(ID, "greeting", rev), Err(Error::InvalidSetting));
    assert_eq!(check("com.test.other", "token", rev), Err(Error::Stale));
    assert_eq!(check(ID, "token", "0"), Err(Error::Stale));
    assert_eq!(check(ID, "token", rev), Ok(true));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn explicit_secret_write_clear_and_retain_uninstall_never_persist_value_in_inventory() {
    use crate::macos_keychain::SecretBytes;
    let temp = Temp::new();
    temp.set_test_secret(true, "1.0.0");
    let saved = Arc::new(Mutex::new(None));
    let presence = saved.clone();
    let write = saved.clone();
    let state = ManagementState {
        secret_write: Some(Arc::new(move |id, key, value| {
            assert_eq!((id, key), (ID, "token"));
            *write.lock().unwrap() = value.map(|v| v.as_bytes().to_vec());
            Ok(())
        })),
        ..ManagementState::with_secret_presence(Arc::new(move |id, key| {
            assert_eq!((id, key), (ID, "token"));
            Ok(presence.lock().unwrap().is_some())
        }))
    };
    let install = || state.with(&temp.0, |m| Ok(temp.install(m))).unwrap();
    let change = |key, rev, bytes| state.change_secret(&temp.0, state.epoch().unwrap(), ID, key, rev, bytes);
    let status = |rev| state.secret_status(&temp.0, state.epoch().unwrap(), ID, "token", rev);
    let initial = install();
    let value = SecretBytes::new(b"synthetic-private-value".to_vec());
    assert!(matches!(change("greeting", &initial.revision, Some(&value)), Err(Error::InvalidSetting)));
    let confirmed = change("token", &initial.revision, Some(&value)).unwrap();
    assert_ne!(confirmed.revision, initial.revision);
    assert!(matches!(change("token", &initial.revision, None), Err(Error::Stale)));
    assert!(status(&confirmed.revision).unwrap());
    temp.set_test_secret(false, "1.0.1");
    let upgraded = install();
    assert_eq!(status(&upgraded.revision), Err(Error::InvalidSetting));
    let path = temp.0.join("plugin-management-v1/inventory/com.uipilot.inventory/plugins.json");
    let inventory = fs::read_to_string(path).unwrap();
    assert!(!inventory.contains("synthetic-private-value"));
    assert_eq!(serde_json::from_str::<Value>(&inventory).unwrap()["secretKeys"][ID], json!(["token"]));
    state.with(&temp.0, |m| m.remove(ID, &upgraded.revision)).unwrap();
    temp.set_test_secret(true, "1.0.2");
    let reinstalled = install();
    assert!(status(&reinstalled.revision).unwrap());
    let cleared = change("token", &reinstalled.revision, None).unwrap();
    assert!(!status(&cleared.revision).unwrap());
}

#[test]
fn purge_receipt_survives_restart_and_cleans_historical_keys_and_exact_owner_files() {
    let temp = Temp::new();
    temp.set_test_secret(true, "1.0.0");
    let secret_value = crate::macos_keychain::SecretBytes::new(b"synthetic".to_vec());
    let stored = Arc::new(Mutex::new(BTreeSet::<String>::new()));
    let fail_delete = Arc::new(AtomicBool::new(true));
    let make_state = || {
        let stored = stored.clone();
        let fail = fail_delete.clone();
        ManagementState { secret_write: Some(Arc::new(move |id, key, value| {
            assert_eq!(id, ID);
            if value.is_some() { stored.lock().unwrap().insert(key.to_owned()); }
            else {
                if fail.swap(false, Ordering::SeqCst) { return Err(Error::SecretWriteUncertain); }
                stored.lock().unwrap().remove(key);
            }
            Ok(())
        })), ..ManagementState::default() }
    };
    let state = make_state();
    let rev = state.with(&temp.0, |m| Ok(temp.install(m).revision)).unwrap();
    state.change_secret(&temp.0, state.epoch().unwrap(), ID, "token", &rev, Some(&secret_value)).unwrap();
    temp.set_test_secret(false, "1.0.1");
    let rev = state.with(&temp.0, |m| Ok(temp.install(m).revision)).unwrap();
    let base = temp.0.join("plugin-management-v1");
    let private_document = |owner: &str, kind: &str| {
        let directory = base.join(kind).join(owner);
        fs::create_dir(&directory).unwrap();
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
        let path = directory.join(format!("{kind}.json"));
        fs::write(&path, b"private fixture").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        path
    };
    let storage = private_document(ID, "storage");
    let settings = private_document(ID, "settings");
    let other = private_document("com.test.other", "storage");
    assert!(matches!(state.purge(&temp.0, state.epoch().unwrap(), ID, &rev), Err(Error::CleanupPending)));
    drop(state);
    let state = make_state();
    let loaded = state.with(&temp.0, |m| m.list()).unwrap();
    let pending = &loaded.plugins[0];
    assert!(pending.cleanup_pending && !pending.enabled);
    assert!(matches!(state.with(&temp.0, |m| m.enabled(ID, true, &loaded.revision)), Err(Error::CleanupPending)));
    assert!(matches!(state.with(&temp.0, |m| m.remove(ID, &loaded.revision)), Err(Error::CleanupPending)));
    assert!(state.with(&temp.0, |m| {
        let selection = m.reserve(SourceKind::Directory, &loaded.revision)?;
        m.selected(selection, Some(&temp.0.join("package")))
    }).is_err());
    let cleaned = state.purge(&temp.0, state.epoch().unwrap(), ID, &loaded.revision).unwrap();
    assert!(cleaned.plugins.is_empty());
    assert!(!storage.exists() && !settings.exists() && other.exists());
    assert!(stored.lock().unwrap().is_empty());
    let ledger = fs::read_to_string(base.join("inventory/com.uipilot.inventory/plugins.json")).unwrap();
    assert!(!ledger.contains(ID));
}
#[test]
fn purge_refuses_a_substituted_private_document_and_retries_only_after_explicit_action() {
    let temp = Temp::new();
    let state = ManagementState::default();
    let rev = state.with(&temp.0, |m| Ok(temp.install(m).revision)).unwrap();
    let directory = temp.0.join("plugin-management-v1/storage").join(ID);
    fs::create_dir(&directory).unwrap();
    fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).unwrap();
    let marker = temp.0.join("outside-fixture");
    fs::write(&marker, b"keep").unwrap();
    let link = directory.join("storage.json");
    symlink(&marker, &link).unwrap();
    assert!(matches!(state.purge(&temp.0, state.epoch().unwrap(), ID, &rev), Err(Error::CleanupPending)));
    assert!(link.is_symlink());
    assert_eq!(fs::read(&marker).unwrap(), b"keep");
    fs::remove_file(link).unwrap();
    let fresh = state.with(&temp.0, |m| m.list()).unwrap();
    assert!(fresh.plugins[0].cleanup_pending);
    assert!(state.purge(&temp.0, state.epoch().unwrap(), ID, &fresh.revision).unwrap().plugins.is_empty());
}

#[test]
fn secret_mutation_reservation_survives_reset_and_reports_uncertain_native_outcome() {
    use std::{sync::mpsc, thread};
    let temp = Temp::new();
    temp.set_test_secret(true, "1.0.0");
    let (entered, started) = mpsc::channel();
    let (release, finish) = mpsc::channel();
    let finish = Mutex::new(finish);
    let state = Arc::new(ManagementState {
        secret_write: Some(Arc::new(move |_, _, _| {
            entered.send(()).unwrap();
            finish.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(())
        })),
        ..ManagementState::default()
    });
    let initial = state.with(&temp.0, |m| Ok(temp.install(m))).unwrap();
    let writer = state.clone();
    let root = temp.0.clone();
    let task = thread::spawn(move || writer.change_secret(&root, writer.epoch().unwrap(), ID, "token", &initial.revision, None));
    started.recv_timeout(Duration::from_secs(2)).unwrap();
    state.reset();
    let revision = state.with(&temp.0, |m| Ok(m.list()?.revision)).unwrap();
    assert!(matches!(state.with(&temp.0, |m| m.remove(ID, &revision)), Err(Error::Busy)));
    assert!(matches!(state.change_secret(&temp.0, state.epoch().unwrap(), ID, "token", &revision, None), Err(Error::Busy)));
    release.send(()).unwrap();
    assert!(matches!(task.join().unwrap(), Err(Error::SecretWriteUncertain)));
    state.with(&temp.0, |m| m.remove(ID, &revision)).unwrap();
}

#[test]
fn blocked_secret_status_allows_list_remove_and_reset_and_discards_the_late_result() {
    use std::{sync::mpsc, thread};
    for reset_epoch in [false, true] {
        let temp = Temp::new();
        let path = temp.0.join("package/plugin.json");
        let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        manifest["settings"].as_array_mut().unwrap().push(json!({"type":"secret","key":"token","label":"Token"}));
        fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let state = Arc::new(ManagementState::with_secret_presence(Arc::new(move |_, _| {
            entered_tx.send(()).unwrap();
            release_rx.lock().unwrap().recv_timeout(Duration::from_secs(5)).unwrap();
            Ok(true)
        })));
        let installed = state.with(&temp.0, |m| Ok(temp.install(m))).unwrap();
        let read_state = state.clone();
        let root = temp.0.clone();
        let read = thread::spawn(move || read_state.secret_status(&root, read_state.epoch().unwrap(), ID, "token", &installed.revision));
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let (done_tx, done_rx) = mpsc::channel();
        let root = temp.0.clone();
        let change = thread::spawn(move || {
            let revision = state.with(&root, |m| Ok(m.list()?.revision)).unwrap();
            if reset_epoch { state.reset(); }
            else { state.with(&root, |m| m.remove(ID, &revision)).unwrap(); }
            done_tx.send(()).unwrap();
        });
        let progressed = done_rx.recv_timeout(Duration::from_secs(1)).is_ok();
        release_tx.send(()).unwrap();
        change.join().unwrap();
        assert_eq!(read.join().unwrap(), Err(Error::Stale));
        assert!(progressed);
    }
}

#[test]
fn close_retires_immediately_while_management_io_mutex_is_occupied() {
    use std::{sync::mpsc, thread};
    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    let selection = state
        .with(&temp.0, |m| m.reserve(SourceKind::Directory, "0"))
        .unwrap();
    let old = state.epoch().unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let worker_state = state.clone();
    let root = temp.0.clone();
    let worker = thread::spawn(move || {
        worker_state.with(&root, |_| {
            entered_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(())
        })
    });
    entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let (reset_tx, reset_rx) = mpsc::channel();
    let reset_state = state.clone();
    let reset = thread::spawn(move || {
        reset_state.reset();
        reset_tx.send(()).unwrap();
    });
    let immediate = reset_rx.recv_timeout(Duration::from_millis(500)).is_ok();
    // Always release a deliberately blocked worker before reporting failure.
    release_tx.send(()).unwrap();
    reset.join().unwrap();
    let result = worker.join().unwrap();
    assert!(immediate, "reset must not wait on disk-operation mutex");
    assert_eq!(result, Err(Error::Stale));
    assert!(!state.selection_current(&selection));
    assert!(state
        .with_epoch::<()>(&temp.0, old, |_| panic!(
            "queued old command must never enter"
        ))
        .is_err());
    let new = state
        .with(&temp.0, |m| m.reserve(SourceKind::Directory, "0"))
        .unwrap();
    assert!(state.selection_current(&new));
    assert!(state
        .with(&temp.0, |m| m.selected(selection, None))
        .is_err());
    assert!(state.selection_current(&new));
    assert!(state
        .with(&temp.0, |m| m.selected(new, None))
        .unwrap()
        .is_none());
}
#[test]
fn valid_other_platform_package_is_unsupported_not_corrupt() {
    let temp = Temp::new();
    let path = temp.0.join("package/plugin.json");
    let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    value["supportedPlatforms"] = json!(["windows"]);
    fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    let mut m = Management::load(&temp.0).unwrap();
    let selection = m.reserve(SourceKind::Directory, "0").unwrap();
    assert!(matches!(
        m.selected(selection, Some(&temp.0.join("package"))),
        Err(Error::IncompatiblePlatform)
    ));
    assert!(m.list().unwrap().plugins.is_empty());
}

#[test]
fn uncertain_commit_drops_poison_without_retry_and_explicit_reload_reads_actual_disk() {
    use super::super::private_file_macos::Failure;
    let temp = Temp::new();
    let state = ManagementState::default();
    let preview = state.with(&temp.0, |m| Ok(temp.preview(m))).unwrap();
    state
        .with(&temp.0, |m| {
            m.host.inject_commit_failure(Failure::AfterRename);
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        state.with(&temp.0, |m| m.commit(
            &preview.token,
            &preview.expected_revision,
            preview.required_permissions.clone()
        )),
        Err(Error::CommitUncertain)
    ));
    assert!(state.inner.lock().unwrap().is_none());
    let last = state.with(&temp.0, |m| m.diagnostic(ID)).unwrap().last_operation.unwrap();
    assert_eq!(last.phase, super::super::diagnostics::Phase::Persistence);
    assert_eq!(last.state_commit_outcome, super::super::diagnostics::CommitOutcome::Unknown);
    let path = temp
        .0
        .join("plugin-management-v1/inventory/com.uipilot.inventory/plugins.json");
    let committed = fs::read(&path).unwrap();
    let snapshot = state.with(&temp.0, |m| m.list()).unwrap();
    assert_eq!(snapshot.revision, "1");
    assert_eq!(snapshot.plugins.len(), 1);
    assert_eq!(fs::read(&path).unwrap(), committed);
    assert!(state
        .with(&temp.0, |m| m.commit(
            &preview.token,
            &snapshot.revision,
            preview.required_permissions
        ))
        .is_err());
    assert_eq!(fs::read(&path).unwrap(), committed);
    fs::write(&path, b"not a valid inventory").unwrap();
    for _ in 0..2 {
        assert!(state.with(&temp.0, |m| m.list()).is_err());
        assert!(state.inner.lock().unwrap().is_none());
    }
    assert_eq!(fs::read(&path).unwrap(), b"not a valid inventory");
}

#[test]
fn storage_failure_retires_queued_commands_and_outstanding_native_selection() {
    let temp = Temp::new();
    let state = ManagementState::default();
    state
        .with(&temp.0, |m| {
            temp.install(m);
            Ok(())
        })
        .unwrap();
    let revision = state.with(&temp.0, |m| m.list()).unwrap().revision;
    let selection = state
        .with(&temp.0, |m| m.reserve(SourceKind::Directory, &revision))
        .unwrap();
    let queued = state.epoch().unwrap();
    fs::write(
        temp.0
            .join("plugin-management-v1/inventory/com.uipilot.inventory/plugins.json"),
        b"corrupt",
    )
    .unwrap();
    assert!(matches!(
        state.with(&temp.0, |m| m.list()),
        Err(Error::Storage)
    ));
    assert!(!state.selection_current(&selection));
    assert!(state
        .with_epoch::<()>(&temp.0, queued, |_| panic!(
            "old queued operation must not run"
        ))
        .is_err());
}

#[test]
fn command_preferences_follow_ids_across_rename_reopen_upgrade_and_removal() {
    let temp = Temp::new();
    let path = temp.0.join("package/plugin.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut upper = manifest.as_object_mut().unwrap().remove("command").unwrap();
    upper["id"] = json!("upper"); upper["defaultName"] = json!("demo-upper");
    let mut lower = upper.clone(); lower["id"] = json!("lower"); lower["defaultName"] = json!("demo-lower");
    manifest["commands"] = json!([upper, lower]);
    manifest["minimumHostVersion"] = json!("0.5.0");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let mut m = Management::load(&temp.0).unwrap();
    let first = temp.install(&mut m);
    let configured=m.command_shortcut(ID,"upper",Some("Meta+K".into()),&first.revision).unwrap();
    assert_eq!(configured.plugins[0].commands[0].hotkey.as_deref(),Some("Meta+K"));
    let candidates = m.hotkey_candidates().unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].0.command_id, "upper");
    assert_eq!(candidates[0].0.binding_revision, configured.revision);
    assert_eq!(candidates[0].0.hotkey, "Meta+K");
    assert!(matches!(m.command_shortcut(ID,"lower",Some("Super+K".into()),&configured.revision),Err(Error::Conflict)));
    assert!(matches!(m.command_shortcut(ID,"upper",None,&first.revision),Err(Error::Stale)));
    let saved = m.command_preference(ID, "upper", CommandPreference { hotkey: None, name_override: Some("mac-upper".into()), favorite: true }, &configured.revision).unwrap();
    assert_eq!(saved.plugins[0].commands[0].hotkey.as_deref(),Some("Meta+K"));
    assert_eq!(saved.plugins[0].commands[0].name, "mac-upper");
    assert!(saved.plugins[0].commands[0].favorite);
    let active_binding = m.hotkey_candidates().unwrap()[0].0.clone();
    m.favorite(ID, "upper", false).unwrap();
    assert_eq!(m.hotkey_candidates().unwrap()[0].0, active_binding);
    m.favorite(ID, "upper", true).unwrap();
    assert_eq!(m.hotkey_candidates().unwrap()[0].0, active_binding);
    assert_eq!(saved.plugins[0].commands[1].name, "demo-lower");
    assert!(!saved.plugins[0].commands[1].favorite);
    let rows = command_entries(&saved, "", &[]);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].title, "/mac-upper");
    assert!(rows[0].favorite.as_ref().unwrap().favorite);
    assert_eq!(rows[1].title, "/demo-lower");
    assert!(!rows[1].favorite.as_ref().unwrap().favorite);
    let lower = command_entries(&saved, "/demo-lower hello", &[]);
    assert_eq!(lower.len(), 1);
    assert!(!lower[0].favorite.as_ref().unwrap().favorite);

    assert!(m.runtime_catalog.iter().any(|c| c.command_id == "upper" && c.name == "mac-upper" && c.favorite));
    assert!(!m.runtime_catalog.iter().any(|c| c.name == "demo-upper"));
    assert!(matches!(m.command_preference(ID, "upper", CommandPreference::default(), &first.revision), Err(Error::Stale)));
    drop(m);
    let mut m = Management::load(&temp.0).unwrap();
    assert_eq!(m.list().unwrap().plugins[0].commands[0].name, "mac-upper");
    let restored=m.list().unwrap();
    assert_eq!(restored.plugins[0].commands[0].hotkey.as_deref(),Some("Meta+K"));
    let cleared=m.command_shortcut(ID,"upper",None,&restored.revision).unwrap();
    assert!(cleared.plugins[0].commands[0].hotkey.is_none());
    manifest["version"] = json!("1.0.1");
    manifest["commands"][0]["defaultName"] = json!("new-upper");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let preview = temp.preview(&mut m);
    assert_eq!(preview.plugin.commands[0].name, "mac-upper");
    assert!(preview.plugin.commands[0].favorite);
    let upgraded = m.commit(&preview.token, &preview.expected_revision, preview.required_permissions).unwrap();
    let command = &upgraded.plugins[0].commands[0];
    assert_eq!(command.default_name, "new-upper"); assert_eq!(command.name, "mac-upper"); assert!(command.favorite);
    m.favorite(ID, "upper", false).unwrap();
    let current = m.list().unwrap();
    assert_eq!(current.plugins[0].commands[0].name, "mac-upper");
    let reset = m.command_preference(ID, "upper", CommandPreference::default(), &current.revision).unwrap();
    assert_eq!(reset.plugins[0].commands[0].name, "new-upper");
    m.remove(ID, &reset.revision).unwrap();
    let reinstalled = temp.install(&mut m);
    assert!(!reinstalled.plugins[0].commands[0].favorite);
    assert!(reinstalled.plugins[0].commands[0].name_override.is_none());
}

#[test]
fn invalid_or_conflicting_command_changes_never_mutate_the_inventory() {
    let temp = Temp::new();
    let mut m = Management::load(&temp.0).unwrap();
    let installed = temp.install(&mut m);
    for name in ["", "Bad", "/test", "two words", "find", "web-search"] {
        let error = m.command_preference(ID, "default", CommandPreference { hotkey: None, name_override: Some(name.into()), favorite: true }, &installed.revision).err().unwrap();
        assert!(matches!(error, Error::InvalidCommand | Error::Conflict));
        let unchanged = m.list().unwrap();
        assert_eq!(unchanged.revision, installed.revision);
        assert_eq!(unchanged.plugins[0].commands[0].name, "settings-demo");
        assert!(!unchanged.plugins[0].commands[0].favorite);
    }
    assert!(matches!(m.command_preference(ID, "missing", CommandPreference::default(), &installed.revision), Err(Error::InvalidCommand)));
    let path = temp.0.join("package/plugin.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["pluginId"] = json!("com.test.second"); manifest["command"]["defaultName"] = json!("second");
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let current = temp.install(&mut m);
    assert!(matches!(m.command_preference(ID, "default", CommandPreference { hotkey: None, name_override: Some("second".into()), favorite: false }, &current.revision), Err(Error::Conflict)));
    assert_eq!(m.list().unwrap().revision, current.revision);
}

#[cfg(all(feature = "macos-plugin-signed-mainresult", not(feature = "macos-plugin-local-qa")))]
#[test]
fn signed_mainresult_catalog_restores_scoped_https_after_reopen() {
    let temp = Temp::new();
    let path = temp.0.join("package/plugin.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["minimumHostVersion"] = json!("0.4.0");
    manifest["permissions"] = json!(["network.https"]);
    manifest["network"] = json!({"httpsHosts":["httpbin.org"]});
    fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    {
        let mut manager = Management::load(&temp.0).unwrap();
        manager.network_candidate = true;
        temp.install(&mut manager);
        assert!(manager.runtime_catalog.iter().any(|command| command.plugin_id == ID));
    }
    let mut manager = Management::load(&temp.0).unwrap();
    manager.main_results_only = true;
    let snapshot = manager.list().unwrap();
    assert!(snapshot.plugins.iter().any(|plugin| plugin.plugin_id == ID));
    assert!(manager.runtime_catalog.iter().any(|c| c.plugin_id == ID));
    assert!(manager.shortcut_catalog.iter().any(|c| c.plugin_id == ID));
}

#[test]
fn closed_runtime_catalog_reflects_installed_command_favorites_renames_and_disable_on_reopen() {
    let temp = Temp::new();
    let state = ManagementState::default();
    assert!(state.launcher_entries(&temp.0, "", false).unwrap().is_empty());
    assert!(!temp.0.join("plugin-management-v1").exists());
    {
        let mut manager = Management::load(&temp.0).unwrap();
        let installed = temp.install(&mut manager);
        manager.command_preference(ID, "default", CommandPreference {
            hotkey: None,
            name_override: Some("mac-demo".into()), favorite: true,
        }, &installed.revision).unwrap();
    }
    for query in ["", "/", "/mac", "/mac-demo", "/mac-demo hello", "无关", "/普通设置"] {
        let rows = state.launcher_entries(&temp.0, query, false).unwrap();
        assert_eq!(rows.len(), 1, "{query}");
        assert_eq!(rows[0].title, "/mac-demo");
        assert!(rows[0].favorite.as_ref().unwrap().favorite);
        assert!(!rows[0].has_default_action);
        assert!(rows[0].result_actions.is_none());
        assert!(rows[0].subtitle.as_ref().unwrap().contains("demo 普通设置 · default · 查看当前普通设置 · 当前 Mac 版本暂不可运行"));
        assert!(matches!(&rows[0].activation, crate::model::LauncherResultActivation::UnavailablePlugin { plugin_id, command_id, favorite: true } if plugin_id == ID && command_id == "default"));
    }
    let runnable = state.launcher_entries(&temp.0, "", true).unwrap();
    assert!(matches!(&runnable[0].activation, crate::model::LauncherResultActivation::MainResultActivation {
        plugin_id, command_id, command_label, favorite: true, .. } if plugin_id == ID && command_id == "default" && command_label == "mac-demo"));
    for query in ["/settings-demo", "/mac hello", "/find", "/普通设置 参数"] {
        assert!(state.launcher_entries(&temp.0, query, false).unwrap().is_empty(), "{query}");
    }
    state.with(&temp.0, |m| m.favorite(ID, "default", false)).unwrap();
    for query in ["无关", "普通设置"] {
        assert!(state.launcher_entries(&temp.0, query, false).unwrap().is_empty());
    }
    assert_eq!(state.launcher_entries(&temp.0, "MAC-DE", false).unwrap().len(), 1);
    assert!(!state.launcher_entries(&temp.0, "", false).unwrap()[0].favorite.as_ref().unwrap().favorite);
    state.with(&temp.0, |m| { let revision = m.list()?.revision; m.enabled(ID, false, &revision)?; Ok(()) }).unwrap();
    assert!(state.launcher_entries(&temp.0, "", false).unwrap().is_empty());
    state.with(&temp.0, |m| { let revision = m.list()?.revision; m.enabled(ID, true, &revision)?; Ok(()) }).unwrap();
    assert_eq!(state.launcher_entries(&temp.0, "", false).unwrap().len(), 1);
    state.with(&temp.0, |m| { let revision = m.list()?.revision; m.remove(ID, &revision)?; Ok(()) }).unwrap();
    assert!(state.launcher_entries(&temp.0, "", false).unwrap().is_empty());
}

#[test]
fn package_toggle_survives_reload_and_preserves_each_command_settings_and_denied_permission() {
    let temp = Temp::new();
    temp.add_permission();
    let manifest_path = temp.0.join("package/plugin.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&manifest_path).unwrap()).unwrap();
    let command = manifest.as_object_mut().unwrap().remove("command").unwrap();
    let mut upper = command.clone();
    upper["id"] = json!("upper"); upper["defaultName"] = json!("demo-upper");
    let mut lower = command;
    lower["id"] = json!("lower"); lower["defaultName"] = json!("demo-lower");
    manifest["commands"] = json!([upper, lower]);
    manifest["minimumHostVersion"] = json!("0.5.0");
    fs::write(manifest_path, serde_json::to_vec(&manifest).unwrap()).unwrap();

    let mut manager = Management::load(&temp.0).unwrap();
    let installed = temp.install(&mut manager);
    let named = manager.command_preference(ID, "upper", CommandPreference {
        hotkey: None,
        name_override: Some("mac-upper".into()), favorite: true,
    }, &installed.revision).unwrap();
    let saved = manager.settings(ID, &BTreeMap::from([("greeting".into(), json!("Mac test"))]), &named.revision).unwrap();
    let denied = manager.permission(ID, PublicPermission::ClipboardWrite, false, &saved.revision).unwrap();
    let expected = serde_json::to_value(&denied.plugins[0]).unwrap();
    let disabled = manager.enabled(ID, false, &denied.revision).unwrap();
    drop(manager);

    let state = ManagementState::default();
    assert!(state.launcher_entries(&temp.0, "/", false).unwrap().is_empty());
    drop(state);
    let mut manager = Management::load(&temp.0).unwrap();
    let loaded = manager.list().unwrap();
    assert_eq!(loaded.revision, disabled.revision);
    let mut actual = serde_json::to_value(&loaded.plugins[0]).unwrap();
    assert_eq!(actual["enabled"], json!(false));
    actual["enabled"] = json!(true);
    assert_eq!(actual, expected, "disabling must retain every other setting");
    manager.enabled(ID, true, &loaded.revision).unwrap();
    drop(manager);

    // A new manager represents a fresh application session, not a cached list.
    let mut manager = Management::load(&temp.0).unwrap();
    assert_eq!(serde_json::to_value(&manager.list().unwrap().plugins[0]).unwrap(), expected);
    drop(manager);
    let rows = ManagementState::default().launcher_entries(&temp.0, "/", false).unwrap();
    assert_eq!(rows.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), ["/mac-upper", "/demo-lower"]);
    assert!(rows.iter().any(|row| row.title == "/mac-upper" && row.favorite.as_ref().unwrap().favorite));
    assert!(rows.iter().any(|row| row.title == "/demo-lower" && !row.favorite.as_ref().unwrap().favorite));
    assert!(rows.iter().all(|row| !row.has_default_action));
}

fn quicklink_input(command: &str) -> crate::quicklinks::QuicklinkSaveInput {
    crate::quicklinks::QuicklinkSaveInput { id: None, name: "测试链接".into(), command: command.into(), template: "https://example.test/?q={Query}".into(), icon_token: None }
}
#[test]
fn quicklinks_and_plugin_commands_share_both_sides_of_namespace() {
    let temp = Temp::new();
    let mut m = Management::load(&temp.0).unwrap();
    let installed = temp.install(&mut m);
    assert_eq!(m.save_quicklink(quicklink_input("settings-demo")).unwrap().unwrap_err(), crate::quicklinks::QuicklinkErrorCode::CommandConflict);
    m.enabled(ID, false, &installed.revision).unwrap();
    assert!(m.save_quicklink(quicklink_input("settings-demo")).unwrap().is_err());
    for reserved in ["settings", "plugins", "find", "quicklinks", "web-search", "screenshot"] {
        assert_eq!(m.save_quicklink(quicklink_input(reserved)).unwrap().unwrap_err(), crate::quicklinks::QuicklinkErrorCode::CommandConflict);
    }
    let link = m.save_quicklink(quicklink_input("shared-link")).unwrap().unwrap();
    let revision = m.list().unwrap().revision;
    assert!(matches!(m.command_preference(ID, "default", CommandPreference { hotkey: None, name_override: Some("shared-link".into()), favorite: true }, &revision), Err(Error::Conflict)));
    assert_eq!(m.list().unwrap().plugins[0].commands[0].name, "settings-demo");
    drop(m);
    let mut reopened = Management::load(&temp.0).unwrap();
    assert_eq!(reopened.quicklinks.list().items, vec![link]);
    assert_eq!(reopened.save_quicklink(quicklink_input("settings-demo")).unwrap().unwrap_err(), crate::quicklinks::QuicklinkErrorCode::CommandConflict);
}
#[test]
fn quicklink_created_after_plugin_preview_prevents_commit_without_overwriting_either() {
    let temp = Temp::new();
    let mut m = Management::load(&temp.0).unwrap();
    let preview = temp.preview(&mut m);
    let link = m.save_quicklink(quicklink_input("settings-demo")).unwrap().unwrap();
    assert!(matches!(m.commit(&preview.token, &preview.expected_revision, preview.required_permissions), Err(Error::Conflict)));
    assert!(m.list().unwrap().plugins.is_empty());
    assert_eq!(m.quicklinks.list().items, vec![link]);
    let rev = m.list().unwrap().revision;
    let selection = m.reserve(SourceKind::Directory, &rev).unwrap();
    assert!(matches!(m.selected(selection, Some(&temp.0.join("package"))), Err(Error::Conflict)));
}
#[test]
fn lazy_quicklink_catalog_is_shared_with_mutations_without_creating_inventory() {
    let temp = Temp::new();
    let state = ManagementState::default();
    let catalog = state.quicklinks(&temp.0).unwrap();
    assert!(catalog.list().items.is_empty());
    assert!(!temp.0.join("plugin-management-v1").exists());
    state.with(&temp.0, |m| { m.save_quicklink(quicklink_input("shared"))?.unwrap(); Ok(()) }).unwrap();
    assert_eq!(catalog.list().items.len(), 1);
    assert!(state.quicklinks(&temp.0.join("other")).is_err());
}

#[test]
fn image_discovery_reads_only_eligible_installed_command_metadata() {
    let temp = Temp::new();
    let state = ManagementState::default();
    assert!(state.installed_image_commands(&temp.0, false).unwrap().is_empty());
    assert!(!temp.0.join("plugin-management-v1").exists());

    // Isolate catalog eligibility and ordering from package staging and runtime availability.
    let mut manifest: Value = serde_json::from_slice(&fs::read(temp.0.join("package/plugin.json")).unwrap()).unwrap();
    manifest["command"]["inputCapabilities"] = json!(["image.ocr"]);
    manifest["permissions"] = json!(["clipboard.write"]);
    let mut row = InstalledView {
        generation:1,
        fault: None,
        icon_url: None,
        manifest: serde_json::from_value(manifest).unwrap(),
        enabled: true, cleanup_pending: false, grants: BTreeSet::new(), settings: BTreeMap::new(), commands: BTreeMap::new(),
    };
    assert_eq!(image_commands(std::slice::from_ref(&row))[0].disabled_reason, Some("请在设置中授予 OCR 所需权限"));
    row.grants.insert(PublicPermission::ClipboardWrite);
    assert_eq!(image_commands(std::slice::from_ref(&row))[0].command_id, "default");
    row.cleanup_pending = true;
    assert!(image_commands(std::slice::from_ref(&row)).is_empty());
    row.cleanup_pending = false;
    row.enabled = false;
    assert!(image_commands(std::slice::from_ref(&row)).is_empty());
}

#[test]
fn signed_network_candidate_requires_new_host_consent_and_unsigned_reopen_preserves_management() {
    let temp=Temp::new();
    let path=temp.0.join("package/plugin.json");
    let set_hosts=|hosts:Value| {
        let mut m:Value=serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        m["permissions"]=json!(["network.https"]);
        m["network"]=json!({"httpsHosts":hosts});
        m["command"]["activationMode"]=json!("submit");
        m["minimumHostVersion"]=json!("0.3.2");
        fs::write(&path,serde_json::to_vec(&m).unwrap()).unwrap();
    };
    set_hosts(json!(["api.example.com"]));
    let mut manager=Management::load(&temp.0).unwrap();
    manager.network_candidate=true;
    let first=temp.preview(&mut manager);
    assert_eq!(first.required_permissions,[PublicPermission::NetworkHttps]);
    manager.commit(&first.token,&first.expected_revision,first.required_permissions).unwrap();
    set_hosts(json!(["api.example.com","new.example.com"]));
    let changed=temp.preview(&mut manager);
    assert_eq!(changed.plugin.https_hosts,["api.example.com","new.example.com"]);
    assert_eq!(changed.required_permissions,[PublicPermission::NetworkHttps]);
    assert!(manager.commit(&changed.token,&changed.expected_revision,vec![]).is_err());
    drop(manager);
    let mut manager=Management::load(&temp.0).unwrap();
    let snapshot=manager.list().unwrap();
    assert_eq!(snapshot.plugins[0].https_hosts,["api.example.com"]);
    manager.permission(ID,PublicPermission::NetworkHttps,false,&snapshot.revision).unwrap();
}

#[test]
fn changed_bearer_mapping_on_existing_hosts_requires_fresh_consent() {
    let temp=Temp::new();
    let path=temp.0.join("package/plugin.json");
    let configure=|key:&str, host:&str| {
        let mut m:Value=serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        m["minimumHostVersion"]=json!("0.4.0");
        m["command"]["activationMode"]=json!("submit");
        m["permissions"]=json!(["network.https"]);
        m["settings"]=json!([{"type":"secret","key":"a","label":"A"},{"type":"secret","key":"b","label":"B"}]);
        m["network"]=json!({"httpsHosts":["one.example.com","two.example.com"],"credentials":[{"id":"ref","settingKey":key,"host":host,"type":"bearer"}]});
        fs::write(&path,serde_json::to_vec(&m).unwrap()).unwrap();
    };
    let mut manager=Management::load(&temp.0).unwrap();
    manager.network_candidate=true;
    configure("a","one.example.com");
    temp.install(&mut manager);
    for (key, host) in [("b","one.example.com"),("b","two.example.com")] {
        configure(key,host);
        let proposal=temp.preview(&mut manager);
        assert_eq!(proposal.required_permissions,[PublicPermission::NetworkHttps]);
        assert!(manager.commit(&proposal.token,&proposal.expected_revision,vec![]).is_err());
        let snapshot=temp.install(&mut manager);
        assert_eq!(snapshot.plugins[0].network_credentials[0].setting_key,key);
        assert_eq!(snapshot.plugins[0].network_credentials[0].host,host);
    }
    assert!(temp.preview(&mut manager).required_permissions.is_empty());
}

#[test]
fn archive_and_directory_choosers_distinguish_platform_api_permissions_and_corruption() {
    use std::io::Write;
    let temp=Temp::new();
    let mut manager=Management::load(&temp.0).unwrap();
    let original=Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/public-plugins/com.uipilot.demo-auth-check/package").canonicalize().unwrap();
    let generated=temp.0.join("package");
    let qa=fs::read(generated.join("plugin.json")).unwrap();
    for (dir, expected) in [
        (&original,"incompatiblePlatform"), (&generated,"incompatibleApi"),
        (&generated,"unsupportedPermission"), (&generated,"pluginManagementInvalidPackage"),
    ] {
        if dir == &generated {
            let mut m:Value=serde_json::from_slice(&qa).unwrap();
            match expected {
                "incompatibleApi" => m["minimumHostVersion"]=json!("99.0.0"),
                "unsupportedPermission" => {
                    m["minimumHostVersion"]=json!("0.4.0");
                    m["permissions"]=json!(["network.https"]);
                    m["network"]=json!({"httpsHosts":["api.example.com"]});
                },
                _ => { m.as_object_mut().unwrap().remove("pluginId"); },
            }
            fs::write(generated.join("plugin.json"),serde_json::to_vec(&m).unwrap()).unwrap();
        }
        let archive=temp.0.join("qa.uipilot-plugin");
        let mut writer=zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        let names=&["plugin.json","dist/runtime.js","icon.png","runtime.js"];
        for name in names {
            if let Ok(bytes)=fs::read(dir.join(name)) {
                writer.start_file(*name,zip::write::SimpleFileOptions::default()).unwrap();
                writer.write_all(&bytes).unwrap();
            }
        }
        writer.finish().unwrap();
        for (kind, path) in [(SourceKind::Archive,&archive), (SourceKind::Directory,dir)] {
            let selection=manager.reserve(kind,"0").unwrap();
            assert_eq!(manager.selected(selection,Some(path)).err().unwrap().code(),expected);
            assert!(manager.pending.is_none());
            assert!(manager.list().unwrap().plugins.is_empty());
        }
    }
    fs::write(generated.join("plugin.json"),qa).unwrap();
    assert_eq!(temp.preview(&mut manager).plugin.plugin_id,ID);
}

#[test]
fn same_version_refresh_requires_staged_readiness_and_retains_original_install() {
    let temp = Temp::new();
    let mut m = Management::load(&temp.0).unwrap();
    let revision = temp.install(&mut m).revision;
    let original = m.host.diagnostic_state(ID);
    let source = temp.0.join("package");
    let target = |m: &mut Management| m.reserve_target(SourceKind::Directory, &revision, Some(ID.into())).unwrap();
    let s = target(&mut m);
    let p = m.selected(s, Some(&source)).unwrap().unwrap();
    assert!(matches!(m.commit(&p.token, &revision, p.required_permissions), Err(Error::RuntimeNotReady)));
    assert_eq!(m.host.diagnostic_state(ID), original);
    let report = m.diagnostic(ID).unwrap().preview().unwrap();
    assert!(report.contains("runtimeNotReady") && report.contains("notAttempted"));
    temp.set_test_secret(false, "1.2.3");
    let s = target(&mut m);
    assert!(matches!(m.selected(s, Some(&source)), Err(Error::RefreshVersionMismatch)));
    assert_eq!(m.list().unwrap().revision, revision);
}

#[test]
fn diagnostic_noop_and_stale_revision_are_distinct_from_committed_writes() {
    use super::super::diagnostics::{CommitOutcome, Phase};
    let temp = Temp::new();
    let mut m = Management::load(&temp.0).unwrap();
    let current = temp.install(&mut m);
    assert_eq!(m.enabled(ID, true, &current.revision).unwrap().revision, current.revision);
    let noop = m.diagnostic(ID).unwrap().last_operation.unwrap();
    assert_eq!((noop.phase, noop.state_commit_outcome, noop.error_code), (Phase::Complete, CommitOutcome::NotAttempted, None));
    assert!(matches!(m.enabled(ID, false, "0"), Err(Error::Stale)));
    let stale = m.diagnostic(ID).unwrap().last_operation.unwrap();
    assert_eq!((stale.phase, stale.state_commit_outcome), (Phase::Validation, CommitOutcome::NotAttempted));
    assert_eq!(stale.error_code, Some(super::super::PublicPluginManagementError::StaleInventory));
    drop(m);
    assert!(Management::load(&temp.0).unwrap().diagnostic(ID).unwrap().last_operation.is_none());
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn signed_install_readiness_preserves_uninstalled_and_disabled_states() {
    use super::super::diagnostics::{CommitOutcome, Operation, Phase};
    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    state.enable_signed_network_candidate();
    let preview = || state.with(&temp.0, |m| Ok(temp.preview(m))).unwrap();
    let confirm = |p: Preview| state.commit_install(
        &temp.0, state.epoch().unwrap(), &p.token, &p.expected_revision, p.required_permissions,
    );
    let entry = temp.0.join("package/runtime.js");
    temp.add_permission();
    let p = preview();
    assert!(matches!(state.commit_install(&temp.0, state.epoch().unwrap(), &p.token, &p.expected_revision, vec![]), Err(Error::ConsentRequired)));
    assert!(matches!(confirm(preview()), Err(Error::RuntimeNotReady)));
    let failure = || state.with(&temp.0, |m| Ok(m.diagnostic(ID)?.last_operation.unwrap())).unwrap();
    let first = failure();
    assert_eq!((first.operation, first.phase, first.state_commit_outcome),
               (Operation::Prepare, Phase::Readiness, CommitOutcome::NotAttempted));
    let _runtime = super::super::launcher_runtime_macos::LauncherRuntime::local_service(state.clone());
    fs::write(&entry, "export function onCommand() { throw Error('must not run'); }").unwrap();
    let installed = confirm(preview()).unwrap();
    let disabled = state.with(&temp.0, |m| m.enabled(ID, false, &installed.revision)).unwrap();
    temp.set_test_secret(false, "2.0.0");
    fs::write(&entry, "export const buildLabel = 'broken';").unwrap();
    assert!(matches!(confirm(preview()), Err(Error::RuntimeNotReady)));
    let replace = failure();
    assert_eq!((replace.operation, replace.phase, replace.state_commit_outcome),
               (Operation::Replace, Phase::Readiness, CommitOutcome::NotAttempted));
    assert_eq!(state.with(&temp.0, |m| m.list()).unwrap().revision, disabled.revision);
    fs::write(&entry, "export function onCommand() { throw Error('must not run'); }").unwrap();
    let updated = confirm(preview()).unwrap();
    assert!(!updated.plugins[0].enabled);
    assert_eq!(updated.plugins[0].version, "2.0.0");
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn signed_install_late_probe_cannot_publish_after_new_selection_or_page_close() {
    for close_page in [false, true] {
        let temp = Temp::new();
        let state = Arc::new(ManagementState::default());
        state.enable_signed_network_candidate();
        let _runtime = super::super::launcher_runtime_macos::LauncherRuntime::local_service(state.clone());
        fs::write(temp.0.join("package/runtime.js"), "while (true) {} export function onCommand() {}").unwrap();
        let p = state.with(&temp.0, |m| Ok(temp.preview(m))).unwrap();
        let epoch = state.epoch().unwrap();
        std::thread::scope(|scope| {
            let probe = scope.spawn(|| state.commit_install(&temp.0, epoch.clone(), &p.token, &p.expected_revision, vec![]));
            let deadline = Instant::now() + Duration::from_secs(4);
            while !state.with(&temp.0, |m| Ok(m.pending.as_ref().is_some_and(|p| p.readiness.is_some()))).unwrap() {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            assert!(matches!(state.commit_install(&temp.0, epoch.clone(), &p.token, &p.expected_revision, vec![]), Err(Error::Busy)));
            if close_page {
                state.reset_page();
            } else {
                state.with(&temp.0, |m| m.reserve(SourceKind::Archive, &p.expected_revision)).unwrap();
            }
            assert!(matches!(probe.join().unwrap(), Err(Error::Stale)));
        });
        let inventory = state.with(&temp.0, |m| m.list()).unwrap();
        assert!(inventory.plugins.is_empty());
        assert_eq!(inventory.revision, p.expected_revision);
    }
}

#[cfg(feature="macos-plugin-runtime-acceptance")]
#[test]
fn refresh_service_checks_the_immutable_graph_without_invoking_its_handler() {
    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    let _transport = super::super::launcher_runtime_macos::LauncherRuntime::local_service(state.clone());
    let initial = state.with(&temp.0, |m| Ok(temp.install(m))).unwrap();
    let source = temp.0.join("package");
    let entry = source.join("runtime.js");
    let preview = |revision: &str| state.with(&temp.0, |m| {
        let s=m.reserve_target(SourceKind::Directory, revision, Some(ID.into()))?;
        Ok(m.selected(s, Some(&source))?.unwrap())
    }).unwrap();
    fs::write(&entry,"export async function onCommand() { throw Error('never invoked'); }").unwrap();
    let p=preview(&initial.revision);
    fs::write(&entry,"export const onCommand = 123;").unwrap();
    let updated=state.commit_install(&temp.0,state.epoch().unwrap(),&p.token,&p.expected_revision,p.required_permissions).unwrap();
    assert_ne!(initial.revision,updated.revision);
    let p=preview(&updated.revision);
    assert!(matches!(state.commit_install(&temp.0,state.epoch().unwrap(),&p.token,&p.expected_revision,p.required_permissions),Err(Error::RuntimeNotReady)));
    assert_eq!(state.with(&temp.0, |m| m.list()).unwrap().revision,updated.revision);
}

#[cfg(feature="macos-plugin-runtime-acceptance")]
#[test]
fn cancel_staged_refresh_while_evaluating_invalidates_its_lease() {
    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    let _transport = super::super::launcher_runtime_macos::LauncherRuntime::local_service(state.clone());
    let revision = state.with(&temp.0, |m| Ok(temp.install(m).revision)).unwrap();
    let source = temp.0.join("package");
    fs::write(source.join("runtime.js"),"while (true) {} export function onCommand() {}").unwrap();
    let p = state.with(&temp.0, |m| {
        let s = m.reserve_target(SourceKind::Directory, &revision, Some(ID.into()))?;
        Ok(m.selected(s, Some(&source))?.unwrap())
    }).unwrap();
    std::thread::scope(|scope| {
        let pending = scope.spawn(|| state.commit_install(&temp.0, state.epoch().unwrap(), &p.token, &revision, vec![]));
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            let stopped = state.with(&temp.0, |m| {
                if m.pending.as_ref().is_some_and(|p| p.readiness.is_some()) {
                    m.cancel(&p.token)?;
                    return Ok(true);
                }
                Ok(false)
            }).unwrap();
            if stopped { break; }
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(matches!(pending.join().unwrap(), Err(Error::Stale)));
    });
    assert_eq!(state.with(&temp.0, |m| m.list()).unwrap().revision, revision);
}

#[test]
fn installed_icon_uses_the_immutable_verified_package_and_exact_generation() {
    let temp = Temp::new();
    let state = ManagementState::default();
    let png = include_bytes!("../../../examples/public-plugins/com.uipilot.demo-return/package/icon.png");
    let source = temp.0.join("package/icon.png");
    fs::write(&source, png).unwrap();
    let preview = state.with(&temp.0, |manager| Ok(temp.preview(manager))).unwrap();
    let url = preview.plugin.icon_url.as_deref().unwrap();
    let preview_path = url.strip_prefix("uipilot-public-plugin://localhost").unwrap();
    assert_eq!(state.package_icon(&temp.0, preview_path).as_deref(), Some(png.as_slice()));
    state.with(&temp.0, |manager| manager.cancel(&preview.token)).unwrap();
    assert!(state.package_icon(&temp.0, preview_path).is_none());
    let snapshot = state.with(&temp.0, |manager| Ok(temp.install(manager))).unwrap();
    let url = snapshot.plugins[0].icon_url.as_ref().unwrap();
    let path = url.strip_prefix("uipilot-public-plugin://localhost").unwrap();
    fs::remove_file(source).unwrap();
    assert_eq!(state.package_icon(&temp.0, path).as_deref(), Some(png.as_slice()));
    assert!(state.package_icon(&temp.0, &path.replace("/1/icon.png", "/999/icon.png")).is_none());
    assert!(state.package_icon(&temp.0, &path.replace("icon.png", "plugin.json")).is_none());
}

#[test]
fn command_gesture_survives_optional_copy_revocation_but_copy_authority_does_not() {
    let temp = Temp::new();
    temp.add_permission();
    let path = temp.0.join("package/plugin.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let mut help = manifest.as_object_mut().unwrap().remove("command").unwrap();
    help["id"] = json!("help"); help["defaultName"] = json!("help-demo");
    let mut copy = help.clone(); copy["id"] = json!("copy"); copy["defaultName"] = json!("copy-demo");
    manifest["commands"] = json!([help, copy]); manifest["minimumHostVersion"] = json!("0.5.0");
    fs::write(path,serde_json::to_vec(&manifest).unwrap()).unwrap();
    let mut manager = Management::load(&temp.0).unwrap();
    let installed = temp.install(&mut manager);
    let configured = manager.command_shortcut(ID, "help", Some("Meta+J".into()), &installed.revision).unwrap();
    let updated = manager.permission(ID, PublicPermission::ClipboardWrite, false, &configured.revision).unwrap();
    let entries = manager.hotkey_candidates().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!((entries[0].0.command_id.as_str(), &entries[0].0.binding_revision), ("help", &updated.revision));
    let Some(super::super::diagnostics::DiagnosticState::Installed { generation, .. }) = manager.host.diagnostic_state(ID) else { panic!("missing installed state") };
    let generation = generation.parse().unwrap();
    assert!(!manager.host.clipboard_write_current(ID, generation).unwrap());
    manager.enabled(ID, false, &updated.revision).unwrap();
    assert!(manager.hotkey_candidates().unwrap().is_empty());
}

#[test]
fn management_retain_then_purge_retires_mixed_owners_and_retries_only_the_target() {
    use crate::clipboard_history::{
        macos_owner::{Grants, HistoryOwner},
        MixedHistory,
    };
    let temp = Temp::new();
    let state = ManagementState::default();
    let revision = state
        .with(&temp.0, |m| Ok(temp.install(m).revision))
        .unwrap();
    state
        .history_owner
        .set(HistoryOwner::quiet_qa())
        .ok()
        .unwrap();
    const OTHER: &str = "com.test.untouched";
    let grant = |state: &ManagementState| {
        // The ordinary reference manifest has no image-history grant. Supply only synthetic
        // grants to this isolated observer; the real management operation retires them.
        let owner = state.history_owner.get().unwrap();
        owner.update(
            &temp.0,
            Grants::from([(ID.into(), (1, true)), (OTHER.into(), (1, true))]),
        );
        assert!(owner.drained());
        owner.current(&temp.0).unwrap()
    };
    let history = grant(&state);
    let first = MixedHistory::open_qa_owner(&history, &temp.0, ID).unwrap();
    let again = MixedHistory::open_qa_owner(&history, &temp.0, ID).unwrap();
    assert!(Arc::ptr_eq(&first, &again));
    let other = MixedHistory::open_qa_owner(&history, &temp.0, OTHER).unwrap();
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(7, 4, image::Rgba([7, 6, 5, 127]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let png = bytes.into_inner();
    assert!(first.capture_png_qa(&png, "target"));
    assert!(other.capture_png_qa(&png, "other"));
    let mixed = temp.0.join("clipboard-history-mixed-qa-v2");
    let target = mixed.join(ID);
    let marker = mixed.join(OTHER).join("index.json");
    let target_before = fs::read(target.join("index.json")).unwrap();
    let neighbor_before = fs::read(&marker).unwrap();
    state.with(&temp.0, |m| m.remove(ID, &revision)).unwrap();
    assert!(state.history_owner.get().unwrap().drained());
    assert!(!first.capture_png_qa(&png, "late"));
    assert_eq!(fs::read(target.join("index.json")).unwrap(), target_before);
    let revision = state
        .with(&temp.0, |m| Ok(temp.install(m).revision))
        .unwrap();
    let restored = grant(&state);
    let now = MixedHistory::open_qa_owner(&restored, &temp.0, ID).unwrap();
    assert!(!Arc::ptr_eq(&first, &now));
    assert!(now.capture_png_qa(&png, "retained duplicate"));
    assert_eq!(fs::read(target.join("index.json")).unwrap(), target_before);
    let sentinel = temp.0.join("outside");
    fs::write(&sentinel, b"keep").unwrap();
    let link = target.join("index.pending");
    symlink(&sentinel, &link).unwrap();
    assert!(matches!(
        state.purge(&temp.0, state.epoch().unwrap(), ID, &revision),
        Err(Error::CleanupPending)
    ));
    assert!(!now.capture_png_qa(&png, "retired"));
    let snapshot = state.with(&temp.0, |m| m.list()).unwrap();
    assert!(snapshot.plugins[0].cleanup_pending && !snapshot.plugins[0].enabled);
    assert_eq!(fs::read(&sentinel).unwrap(), b"keep");
    assert_eq!(fs::read(&marker).unwrap(), neighbor_before);
    drop(state);
    let state = ManagementState::default();
    let snapshot = state.with(&temp.0, |m| m.list()).unwrap();
    assert!(snapshot.plugins[0].cleanup_pending);
    fs::remove_file(link).unwrap();
    assert!(state
        .purge(&temp.0, state.epoch().unwrap(), ID, &snapshot.revision)
        .unwrap()
        .plugins
        .is_empty());
    assert!(!target.exists());
    assert_eq!(fs::read(&marker).unwrap(), neighbor_before);
    state
        .with(&temp.0, |m| Ok(temp.install(m).revision))
        .unwrap();
    state
        .history_owner
        .set(HistoryOwner::quiet_qa())
        .ok()
        .unwrap();
    let fresh = grant(&state);
    let reinstalled = MixedHistory::open_qa_owner(&fresh, &temp.0, ID).unwrap();
    let document: Value =
        serde_json::from_slice(&fs::read(target.join("index.json")).unwrap()).unwrap();
    assert_eq!(document["entries"], json!([]));
    assert_eq!(document["revision"], "0");
    assert!(reinstalled.capture_png_qa(&png, "fresh"));
    assert_eq!(fs::read(&marker).unwrap(), neighbor_before);
}

#[test]
#[ignore = "explicit QA: unique named board, temporary history and injected collector"]
fn management_mixed_purge_drains_admitted_named_png_before_removal() {
    use crate::clipboard_history::{
        macos_owner::{Grants, HistoryOwner},
        MixedHistory, PrivatePngBoard,
    };
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    let temp = Temp::new();
    let state = ManagementState::default();
    let rev = state
        .with(&temp.0, |m| Ok(temp.install(m).revision))
        .unwrap();
    let owner = HistoryOwner::quiet_qa();
    owner.update(&temp.0, Grants::from([(ID.into(), (1, false))]));
    assert!(owner.drained());
    let history = owner.current(&temp.0).unwrap();
    let mixed = MixedHistory::open_qa_owner(&history, &temp.0, ID).unwrap();
    state.history_owner.set(owner).ok().unwrap();
    let board = PrivatePngBoard::new();
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(9, 2, image::Rgba([4, 3, 2, 127]))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    assert!(board.replace_fixture_png(bytes.get_ref()));
    let png = board.copied_png().unwrap();
    let (admitted, waiting) = mpsc::channel();
    let (release, proceed) = mpsc::channel();
    assert!(mixed.before_next_qa_publish(move || {
        admitted.send(()).unwrap();
        proceed.recv_timeout(Duration::from_secs(5)).unwrap();
    }));
    thread::scope(|s| {
        let write = s.spawn(|| mixed.capture_png_qa(&png, "admitted write"));
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        let purge = s.spawn(|| state.purge(&temp.0, state.epoch().unwrap(), ID, &rev));
        let deadline = Instant::now() + Duration::from_secs(5);
        while state
            .history_owner
            .get()
            .unwrap()
            .current(&temp.0)
            .is_some()
        {
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        assert!(!purge.is_finished());
        release.send(()).unwrap();
        assert!(write.join().unwrap());
        assert!(purge.join().unwrap().unwrap().plugins.is_empty());
    });
    assert!(!mixed.capture_png_qa(&png, "stale"));
    assert!(!temp
        .0
        .join("clipboard-history-mixed-qa-v2")
        .join(ID)
        .exists());
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
#[ignore = "real AppKit on a unique pasteboard with a temporary installed package"]
fn signed_history_readonly_management_and_panel_share_native_png() {
    exercise_signed_history_panel(false, false, false, false)
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
#[ignore = "unique named AppKit board, synthetic signed candidate and test authorization"]
fn signed_history_copy_upgrade_panel_publishes_and_rechecks_consent() {
    exercise_signed_history_panel(true, false, false, false)
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
#[ignore = "actual AppKit TIFF-only fixtures, private pasteboard, installed signed-profile Panel"]
fn signed_history_tiff_only_panel_and_explicit_copy() {
    exercise_signed_history_panel(true, true, false, false)
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
#[ignore = "uses a uniquely named pasteboard and an isolated host-authorized directory"]
fn signed_history_folder_scope_panel_capture_and_copy() {
    exercise_signed_history_panel(true,false,true,false)
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
#[ignore="private named AppKit board, simulated target and temporary installed reference Panel"]
fn signed_history_routed_paste_typed_and_retired_authority(){
    exercise_signed_history_panel(false,false,false,true)
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
fn exercise_signed_history_panel(upgrade_copy: bool, tiff_roundtrip: bool, files_roundtrip: bool,paste_mode:bool) {
    use super::super::{
        request_contract::PluginRequestContext,
        webview_audio_guard::{
            complete_bootstrap, NativeNavigation, WebViewGuardAuthority, WebViewGuardError,
            WebViewGuardOwner,
        },
    };
    use crate::clipboard_history::{macos_owner::HistoryOwner, PrivatePngBoard};
    struct Navigation;
    impl NativeNavigation for Navigation {
        fn navigate(&mut self) -> std::result::Result<(), WebViewGuardError> {
            Ok(())
        }
    }
    let temp = Temp::new();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join(if paste_mode {"../tests/fixtures/public-plugins/clipboard-history-host-fixture"} else {"../examples/public-plugins/com.uipilot.clipboard-history/package"});
    let package = temp.0.join("readonly-history");
    fs::create_dir_all(package.join("dist")).unwrap();
    for item in fs::read_dir(src.join("dist")).unwrap() {
        let item = item.unwrap();
        fs::copy(item.path(), package.join("dist").join(item.file_name())).unwrap();
    }
    if !paste_mode {fs::copy(src.join("icon.png"), package.join("icon.png")).unwrap();}
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(src.join("plugin.json")).unwrap()).unwrap();
    let id = if paste_mode {"com.uipilot.clipboard-history-host-fixture"} else {"com.test.readonly-history"};
    manifest["pluginId"] = json!(id);
    manifest["supportedPlatforms"] = json!(["windows", "macos"]);
    manifest["permissions"] = json!(["ui.panel", "clipboard.history.read"]);
    fs::write(
        package.join("plugin.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let host = Arc::new(ManagementState::default());
    let board = PrivatePngBoard::new();
    let (owner, report) = HistoryOwner::candidate_on_private_board(&board);
    assert!(host.history_owner.set(owner).is_ok());
    let prepare = |m: &mut Management| {
        let rev = m.list()?.revision;
        let token = m.reserve(SourceKind::Directory, &rev)?;
        m.selected(token, Some(&package))?.ok_or(Error::Stale)
    };
    assert!(host.with(&temp.0, prepare).is_err());
    let roles = (paste_mode && cfg!(feature = "macos-plugin-signed-presentation"))
        .then(|| Arc::new(std::sync::atomic::AtomicU8::new(super::super::package_macos::SIGNED_PANEL_ROLE)));
    if roles.is_none() { host.enable_signed_network_candidate(); }
    let _runtime=super::super::launcher_runtime_macos::LauncherRuntime::local_service_with_roles(
        host.clone(), crate::result_registry::ResultRegistries::default().main().clone(),
        std::time::Duration::from_secs(30), roles.clone());
    let p = host.with(&temp.0, prepare).unwrap();
    assert_eq!(p.required_permissions.len(), 2);
    let namespace = temp.0.join("clipboard-history-candidate-v2");
    assert!(!namespace.exists());
    let snapshot = host
        .commit_install(
            &temp.0,
            host.epoch().unwrap(),
            &p.token,
            &p.expected_revision,
            p.required_permissions,
        )
        .unwrap();
    let snapshot = if upgrade_copy || paste_mode {
        manifest["version"] = json!("1.2.2");
        manifest["permissions"] = json!(["ui.panel","clipboard.history.read",if paste_mode {"clipboard.history.paste"}else{"clipboard.history.copy"}]);
        fs::write(
            package.join("plugin.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        let ordinary = ManagementState::default();
        let unsigned_root = Temp::new();
        assert!(matches!(
            ordinary.with(&unsigned_root.0, prepare),
            Err(Error::IncompatibleApi | Error::UnsupportedPermission)
        ));
        let preview = host.with(&temp.0, prepare).unwrap();
        assert_eq!(
            preview.required_permissions,
            [if paste_mode {PublicPermission::ClipboardHistoryPaste}else{PublicPermission::ClipboardHistoryCopy}]
        );
        assert!(host
            .commit_install(
                &temp.0,
                host.epoch().unwrap(),
                &preview.token,
                &preview.expected_revision,
                vec![]
            )
            .is_err());
        let preview = host.with(&temp.0, prepare).unwrap();
        let saved = host
            .commit_install(
                &temp.0,
                host.epoch().unwrap(),
                &preview.token,
                &preview.expected_revision,
                preview.required_permissions,
            )
            .unwrap();
        saved
    } else {
        snapshot
    };
    let snapshot = host
        .with(&temp.0, |m| m.enabled(id, true, &snapshot.revision))
        .unwrap();
    let owner = host.history_owner.get().unwrap();
    assert!(owner.drained());
    assert!(namespace.join(id).join("index.json").is_file());
    let attach = |session, revision| {
        let authority = Arc::new(WebViewGuardAuthority::default());
        let context = PluginRequestContext {
            plugin_id: id.into(),
            plugin_generation: host
                .with(&temp.0, |m| {
                    m
                        .history_grants()
                        .get(id)
                        .map(|(generation, _)| *generation)
                        .ok_or(Error::Stale)
                })
                .unwrap(),
            request_id: "public-request-000000000000000a".into(),
        };
        let guard = authority
            .issue(WebViewGuardOwner::Content {
                label: "fixture".into(),
                plugin_id: id.into(),
                session_generation: session,
            })
            .unwrap();
        complete_bootstrap(&authority, &guard, &mut Navigation).unwrap();
        let doc = host
            .attach_guarded_panel(
                &temp.0,
                &host.epoch().unwrap(),
                &context,
                revision,
                session,
                authority,
                guard,
                None,
                None,
            )
            .unwrap();
        {
            let mut panels = host.panels.lock().unwrap();
            assert!(panels.key_receiver(&doc));
            assert!(panels.ready(&doc));
        }
        doc
    };
    let doc = attach(1, snapshot.revision.parse().unwrap());
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(3, 2, image::Rgba([80, 123, 255, 64]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let observed = |expected_types: &[&str], expected_accepted| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let expected_count = board.count();
        loop {
            let (count, types, accepted) = report
                .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                .unwrap();
            if count == expected_count {
                assert_eq!(types, expected_types);
                assert_eq!(accepted, expected_accepted);
                break;
            }
        }
    };
    assert!(board.replace_fixture_text("candidate first text"));
    observed(&["public.utf8-plain-text"], 1);
    assert!(board.replace_fixture_image_formats(Some(png.get_ref()), true, false));
    observed(&["public.png", "public.tiff"], 1);
    let snapshot = serde_json::to_value(host.panel_history(&doc, "").unwrap()).unwrap();
    assert_eq!(snapshot["entries"][0]["kind"], "image");
    assert_eq!(snapshot["entries"][0]["width"], 3);
    assert_eq!(snapshot["entries"][0]["height"], 2);
    assert!(snapshot["entries"][0]["previewDataUrl"]
        .as_str()
        .unwrap()
        .starts_with("data:image/png;base64,"));
    assert!(host.panel_history(&doc, "png").unwrap().entries.is_empty());
    assert_eq!(snapshot["entries"][1]["kind"], "text");
    assert_eq!(snapshot["entries"][1]["id"], "1");
    assert_eq!(snapshot["entries"][0]["id"], "2");
    if paste_mode {
        use super::super::panel_document_macos::{HistoryPaste, HistoryPastePort, PastePayload};
        use super::super::panel_native_macos::{history_copy_reply, history_operation_reply};
        use crate::clipboard_history::FileScope;
        struct SimulatedTarget(std::sync::Mutex<Option<HistoryPaste>>, std::sync::atomic::AtomicBool);
        impl HistoryPastePort for SimulatedTarget {
            fn target(&self) -> Option<u64> {
                self.1.load(std::sync::atomic::Ordering::Acquire).then_some(81)
            }
            fn deliver(&self, request: HistoryPaste) {
                assert!(self.0.lock().unwrap().replace(request).is_none());
            }
        }
        let target = Arc::new(SimulatedTarget(Default::default(), true.into()));
        assert!(host.history_paste.set(target.clone()).is_ok());
        assert_eq!(
            history_copy_reply(&host, &doc, "1")["error"],
            "PermissionDenied"
        );
        let session = std::cell::Cell::new(2_u64);
        let wire = |owner:&Arc<ManagementState>,doc:&super::super::share_macos::Document,body:&str| {
            #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
            { super::super::panel_native_macos::cef_launcher::history_wire_reply(owner,doc,body).unwrap() }
            #[cfg(not(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation")))]
            { let (op,data)=body.split_once('\n').unwrap(); history_operation_reply(owner,doc,if op=="history.paste"{42}else{43},data.as_bytes()) }
        };
        let routed = |record: &str| {
            assert!(owner.drained());
            let n = session.get();
            session.set(n + 1);
            let rev = host.with(&temp.0, |m| Ok(m.host.revision())).unwrap();
            let doc = attach(n, rev);
            let ctx = PluginRequestContext {
                plugin_id: id.into(),
                plugin_generation: host
                    .with(&temp.0, |m| Ok(m.history_grants()[id].0))
                    .unwrap(),
                request_id: "public-request-000000000000000a".into(),
            };
            let mut panels = host.panels.lock().unwrap();
            assert!(panels.queue_update(
                &doc,
                &ctx,
                String::new(),
                super::super::request_contract::PluginInvocationTheme::Dark,
                "2026-11-25T00:00:00Z".into(),
                Value::Null
            ));
            assert!(panels.take_update(&doc).is_some());
            assert!(panels.acknowledge(&doc, &n.to_string(), &ctx.request_id));
            drop(panels);
            let payload = serde_json::to_vec(&json!({"routeSequence":"1","id":record})).unwrap();
            assert_eq!(
                wire(&host, &doc, &format!("history.paste\n{}", std::str::from_utf8(&payload).unwrap()))["error"],
                "ExpiredPanelSession"
            );
            let enter=serde_json::from_value(json!({"clientSequence":1,"declaration":"Enter","key":"Enter","ctrlKey":false,"metaKey":false,"shiftKey":false,"altKey":false})).unwrap();
            let mut panels = host.panels.lock().unwrap();
            assert!(panels.queue_key(&doc, enter).is_some());
            assert!(panels.take_key(&doc).is_some());
            drop(panels);
            let baseline = board.count();
            target.1.store(false, std::sync::atomic::Ordering::Release);
            assert_eq!(wire(&host, &doc, &format!("history.paste\n{}", std::str::from_utf8(&payload).unwrap()))["error"], "PasteTargetUnavailable");
            assert!(target.0.lock().unwrap().is_none());
            assert_eq!(board.count(), baseline);
            target.1.store(true, std::sync::atomic::Ordering::Release);
            assert_eq!(
                wire(&host, &doc, &format!("history.paste\n{}", std::str::from_utf8(&payload).unwrap())),
                json!({"outcome":"admitted"})
            );
            assert!(target.0.lock().unwrap().is_none());
            assert_eq!(board.count(), baseline);
            assert_eq!(wire(&host, &doc, "history.pasteObserved\n01")["error"], "PermissionDenied");
            assert!(wire(&host, &doc, "history.pasteObserved\n1").is_null());
            assert_eq!(
                wire(&host, &doc, "history.pasteObserved\n1")["error"],
                "ExpiredPanelSession"
            );
            let request = target.0.lock().unwrap().take().unwrap();
            assert_eq!(request.show, 81);
            let PastePayload::Mixed(prepared) = request.payload else {
                panic!("signed candidate requires typed preparation")
            };
            (prepared, request.lease, request.history)
        };
        assert!(host.paste_capture_needed());
        if let Some(flags) = &roles {
            flags.store(2, std::sync::atomic::Ordering::Release);
            assert!(!host.paste_capture_needed());
            assert!(!host.history_paste_role_available());
            flags.store(1, std::sync::atomic::Ordering::Release);
            assert!(host.history_paste_role_available());
        }
        #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
        if let Some(flags) = &roles {
            let n = session.get();
            session.set(n + 1);
            let previous = attach(n, host.with(&temp.0, |m| Ok(m.host.revision())).unwrap());
            flags.store(2, std::sync::atomic::Ordering::Release);
            assert_eq!(wire(&host, &previous, "history.pasteObserved\n1")["error"], "PermissionDenied");
            flags.store(1, std::sync::atomic::Ordering::Release);
            assert!(super::super::panel_native_macos::cef_launcher::history_wire_reply(&host,&previous,"history.pasteObserved\n1").is_none());
        }
        let (text, doc_lease, history) = routed("1");
        let published = text.publish(&doc_lease, || true).unwrap();
        assert_eq!(board.copied_text().as_deref(), Some("candidate first text"));
        observed(
            &[
                "com.uipilot.history-copy",
                "org.uipilot.explicit-paste-receipt",
                "public.utf8-plain-text",
            ],
            0,
        );
        let hidden = std::cell::Cell::new(false);
        assert!(published.with_current_panel(&doc_lease, || { hidden.set(true); true }));
        assert!(hidden.get());
        host.reset_page();
        assert!(!published.with_current_panel(&doc_lease, || panic!("retired Panel cannot hide")));
        assert!(!doc_lease.valid());
        assert!(published.with_current(|| true));
        history.paste_sent("1");
        let promoted = serde_json::to_value(history.list("").unwrap()).unwrap();
        assert_eq!(promoted["entries"][0]["id"], "1");

        let (picture, lease, _) = routed("2");
        let published = picture.publish(&lease, || true).unwrap();
        assert!(board.appkit_reads_image());
        assert_eq!(
            image::load_from_memory(&board.copied_png().unwrap())
                .unwrap()
                .into_rgba8()
                .get_pixel(0, 0)
                .0,
            [80, 123, 255, 64]
        );
        observed(
            &[
                "com.uipilot.history-copy",
                "org.uipilot.explicit-paste-receipt",
                "public.png",
                "public.tiff",
            ],
            0,
        );
        assert!(published.with_current(|| true));
        assert!(board.replace_fixture_text("external"));
        assert!(!published.with_current(|| panic!("changed board cannot submit")));
        observed(&["public.utf8-plain-text"], 1);
        let external=serde_json::to_value(history.list("external").unwrap()).unwrap();
        let external_id=external["entries"][0]["id"].as_str().unwrap();
        let (removed,lease,scope)=routed(external_id);
        scope.mutate(&lease,Some(external_id)).unwrap();
        let baseline=board.count();
        assert!(removed.publish(&lease,||true).is_err());
        assert_eq!(board.count(),baseline);

        let (obsolete,lease,_)=routed("1");
        let tiff=include_bytes!("../../../tests/fixtures/macos-history-tiff/appkit-sample.tiff");
        assert!(board.replace_fixture_tiff(tiff,None));
        observed(&["public.tiff"],1);
        let baseline=board.count();
        assert!(obsolete.publish(&lease,||true).is_err());
        assert_eq!(board.count(),baseline);
        let images=serde_json::to_value(history.list("").unwrap()).unwrap();
        let image_id=images["entries"][0]["id"].as_str().unwrap();
        let (normalized,lease,_)=routed(image_id);
        normalized.publish(&lease,||true).unwrap();
        let image=image::load_from_memory(&board.copied_png().unwrap()).unwrap().into_rgba8();
        assert_eq!(image.get_pixel(0,0).0,[27,58,99,127]);
        observed(&["com.uipilot.history-copy","org.uipilot.explicit-paste-receipt","public.png","public.tiff"],0);
        let scope = FileScope::new();
        let file = scope.root().join("first file");
        let directory = scope.root().join("second");
        fs::write(&file, b"fixture").unwrap();
        fs::create_dir(&directory).unwrap();
        let before = *board.baseline.0.lock().unwrap();
        assert!(owner
            .folder_request(&temp.0, id)
            .unwrap()
            .complete(Some(scope.clone())));
        let (now, _) = board
            .baseline
            .1
            .wait_timeout_while(
                board.baseline.0.lock().unwrap(),
                std::time::Duration::from_secs(5),
                |r| *r == before,
            )
            .unwrap();
        assert!(*now > before);
        drop(now);
        assert!(board.replace_fixture_files(&[&file, &directory, &file]));
        let count = board.count();
        loop {
            let (seen, _, accepted) = report
                .recv_timeout(std::time::Duration::from_secs(5))
                .unwrap();
            if seen == count {
                assert_eq!(accepted, 1);
                break;
            }
        }
        let d = attach(
            session.get(),
            host.with(&temp.0, |m| Ok(m.host.revision())).unwrap(),
        );
        session.set(session.get() + 1);
        let rows = serde_json::to_value(host.panel_history(&d, "second").unwrap()).unwrap();
        let file_id = rows["entries"][0]["id"].as_str().unwrap();
        let (moved,lease,_)=routed(file_id);
        let missing=scope.root().join("moved");
        fs::rename(&file,&missing).unwrap();
        let baseline=board.count();
        assert!(moved.publish(&lease,||true).is_err());
        assert_eq!(board.count(),baseline);
        fs::rename(&missing,&file).unwrap();
        let (files, lease, _) = routed(file_id);
        let published = files.publish(&lease, || true).unwrap();
        assert!(board.pasted_files_match(&[(&file, false), (&directory, true), (&file, false)]));
        let mut types = vec!["com.uipilot.history-copy"; 3];
        types.extend(["org.uipilot.explicit-paste-receipt"; 3]);
        types.extend(["public.file-url"; 3]);
        observed(&types, 0);

        assert!(owner.folder_request(&temp.0, id).unwrap().complete(None));
        assert!(!published.with_current(|| panic!("revoked folder cannot submit")));
        let (blocked, lease, _) = routed("1");
        let count = board.count();
        assert!(blocked.publish(&lease, || false).is_err());
        assert_eq!(board.count(), count);
        let (text, lease, _) = routed("1");
        let published = text.publish(&lease, || true).unwrap();
        host.with(&temp.0, |m| {
            let r = m.list()?.revision;
            m.permission(id, PublicPermission::ClipboardHistoryPaste, false, &r)
        })
        .unwrap();
        assert!(!published.with_current_panel(&lease, || panic!("revoked paste cannot hide")));
        assert!(!published.with_current(|| panic!("revoked paste cannot submit")));
        host.with(&temp.0, |m| {
            let r = m.list()?.revision;
            m.permission(id, PublicPermission::ClipboardHistoryPaste, true, &r)
        })
        .unwrap();
        let (before_replacement, lease, _) = routed("1");
        let index = namespace.join(id).join("index.json");
        let substitute = index.with_file_name("replacement");
        fs::copy(&index, &substitute).unwrap();
        fs::rename(&substitute, &index).unwrap();
        let baseline = board.count();
        assert!(before_replacement.publish(&lease, || true).is_err());
        assert_eq!(board.count(), baseline);
        return;
    }
    let copy = |id| super::super::panel_native_macos::history_copy_reply(&host, &doc, id);
    if upgrade_copy {
        let text_copy_reply = copy("1");
        assert_eq!(text_copy_reply, json!({"outcome":"copied"}));
        assert_eq!(board.copied_text().as_deref(), Some("candidate first text"));
        observed(&["com.uipilot.history-copy", "public.utf8-plain-text"], 0);
        let image_copy_reply = copy("2");
        assert_eq!(image_copy_reply, json!({"outcome":"copied"}));
        assert!(board.appkit_reads_image());
        let rgba = image::load_from_memory(&board.copied_png().unwrap())
            .unwrap()
            .into_rgba8();
        assert_eq!(rgba.get_pixel(1, 1).0, [80, 123, 255, 64]);
        observed(
            &["com.uipilot.history-copy", "public.png", "public.tiff"],
            0,
        );
    } else {
        assert_eq!(copy("2"), json!({"error":"PermissionDenied"}));
    }
    assert!(board.replace_fixture_image_formats(None, true, false));
    observed(&["public.tiff"], 0);
    assert!(board.replace_fixture_image_formats(Some(png.get_ref()), true, true));
    observed(
        &["com.uipilot.history-copy", "public.png", "public.tiff"],
        0,
    );
    assert_eq!(
        host.panel_history(&doc, "").unwrap().revision,
        snapshot["revision"].as_str().unwrap()
    );
    let mutation = crate::panel_effects::EffectLease::new();
    host.history_scope(&doc)
        .unwrap()
        .mutate(&mutation, Some("1"))
        .unwrap();
    assert_eq!(host.panel_history(&doc, "").unwrap().entries.len(), 1);
    if upgrade_copy {
        let current = host.clone();
        let root = temp.0.clone();
        *board.before_copy_commit.lock().unwrap() = Some(Box::new(move || {
            current
                .with(&root, |m| {
                    let revision = m.list()?.revision;
                    m.permission(id, PublicPermission::ClipboardHistoryCopy, false, &revision)
                })
                .unwrap();
        }));
        let baseline = board.count();
        let refused = copy("2");
        assert!(["PermissionDenied", "ExpiredPanelSession"]
            .contains(&refused["error"].as_str().unwrap()));
        assert_eq!(board.count(), baseline);
        let regranted = host
            .with(&temp.0, |m| {
                let rev = m.list()?.revision;
                m.permission(id, PublicPermission::ClipboardHistoryCopy, true, &rev)
            })
            .unwrap();
        assert!(owner.drained());
        assert_eq!(copy("2")["error"], "ExpiredPanelSession");
        let replacement = attach(2, regranted.revision.parse().unwrap());
        assert_eq!(
            super::super::panel_native_macos::history_copy_reply(&host, &replacement, "2"),
            json!({"outcome":"copied"})
        );
        observed(
            &["com.uipilot.history-copy", "public.png", "public.tiff"],
            0,
        );
        if files_roundtrip {
            use crate::clipboard_history::FileScope;
            let fixture = FileScope::new();
            assert!(FileScope::from_host_selection(&fixture.root().join("absent")).is_none());
            let scope = Arc::new(FileScope::from_host_selection(fixture.root()).unwrap());
            let file = scope.root().join("first %.txt");
            let dir = scope.root().join("nested folder");
            fs::write(&file, b"fixture").unwrap();
            fs::create_dir(&dir).unwrap();
            let files = [file.as_path(), dir.as_path(), file.as_path()];
            let catalog =
                |query| serde_json::to_value(host.panel_history(&replacement, query).unwrap()).unwrap();
            let observe_files = |expected| {
                let count = board.count();
                loop {
                    let (seen, types, accepted) = report
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                    if seen == count {
                        assert_eq!(accepted, expected);
                        assert_eq!(
                            types
                                .iter()
                                .filter(|t| t.as_str() == "public.file-url")
                                .count(),
                            files.len()
                        );
                        break;
                    }
                }
            };
            assert!(board.replace_fixture_files(&files));
            observe_files(0);
            let initial = *board.baseline.0.lock().unwrap();
            let stale = owner.folder_request(&temp.0, id).unwrap();
            crate::macos_plugin_management::folder::exercise_picker_receipt(
                &host,&temp.0,id,&regranted.revision,scope.clone(),
            );
            assert!(!stale.complete(Some(scope.clone())));
            let (reset, _) = board
                .baseline
                .1
                .wait_timeout_while(
                    board.baseline.0.lock().unwrap(),
                    std::time::Duration::from_secs(5),
                    |r| *r == initial,
                )
                .unwrap();
            assert!(*reset > initial);
            drop(reset);
            assert!(catalog("nested")["entries"].as_array().unwrap().is_empty());
            assert!(board.replace_fixture_files(&files));
            observe_files(1);
            let listed = catalog("NESTED");
            let row = &listed["entries"][0];
            assert_eq!(row["kind"], "files");
            assert_eq!(row["fileCount"], 3);
            assert_eq!(row["firstFileName"], "first %.txt");
            assert_eq!(row["available"], true);
            assert_eq!(row.as_object().unwrap().len(), 6);
            let rec = row["id"].as_str().unwrap();
            let copy =
                || super::super::panel_native_macos::history_copy_reply(&host, &replacement, rec);
            assert_eq!(copy(), json!({"outcome":"copied"}));
            assert!(board.copied_files_match(&[(&file, false), (&dir, true), (&file, false)]));
            observe_files(0);
            let pending = owner.folder_request(&temp.0, id).unwrap();
            let same = scope.clone();
            *board.before_copy_commit.lock().unwrap() =
                Some(Box::new(move || assert!(pending.complete(Some(same)))));
            let prior = board.count();
            assert_eq!(copy()["error"], "RecordUnavailable");
            assert_eq!(board.count(), prior);
            assert!(owner.folder_request(&temp.0, id).unwrap().complete(None));
            let changed = catalog("nested");
            assert_ne!(changed["revision"], listed["revision"]);
            assert_eq!(changed["entries"][0]["available"], false);
            crate::macos_plugin_management::folder::exercise_close_after_receipt_taken(
                &host, &temp.0, id, &regranted.revision, scope,
            );
        }
        if tiff_roundtrip {
            let straight =
                include_bytes!("../../../tests/fixtures/macos-history-tiff/appkit-sample.tiff");
            let associated = include_bytes!(
                "../../../tests/fixtures/macos-history-tiff/appkit-associated-sample.tiff"
            );
            for (tiff, expected) in [
                (straight.as_slice(), [27, 58, 99, 127]),
                (associated.as_slice(), [26, 58, 98, 127]),
            ] {
                assert!(board.replace_fixture_tiff(tiff, None));
                observed(&["public.tiff"], 1);
                let snapshot =
                    serde_json::to_value(host.panel_history(&replacement, "").unwrap()).unwrap();
                let row = &snapshot["entries"][0];
                assert_eq!(row["kind"], "image");
                assert_eq!(row["width"], 5);
                assert_eq!(row["height"], 3);
                let encoded = row["previewDataUrl"]
                    .as_str()
                    .unwrap()
                    .strip_prefix("data:image/png;base64,")
                    .unwrap();
                use base64::Engine;
                let preview = base64::engine::general_purpose::STANDARD
                    .decode(encoded)
                    .unwrap();
                assert_eq!(
                    image::load_from_memory(&preview)
                        .unwrap()
                        .into_rgba8()
                        .get_pixel(0, 0)
                        .0,
                    expected
                );
                let tiff_copy_reply = super::super::panel_native_macos::history_copy_reply(
                    &host,
                    &replacement,
                    row["id"].as_str().unwrap(),
                );
                assert_eq!(tiff_copy_reply, json!({"outcome":"copied"}));
                assert!(board.appkit_reads_image());
                assert_eq!(
                    image::load_from_memory(&board.copied_png().unwrap())
                        .unwrap()
                        .into_rgba8()
                        .get_pixel(0, 0)
                        .0,
                    expected
                );
                observed(
                    &["com.uipilot.history-copy", "public.png", "public.tiff"],
                    0,
                );
            }
            for (p3, expected) in [(true, [27, 57, 99, 127]), (false, [26, 56, 98, 127])] {
                let encoded = crate::clipboard_history::appkit_icc_fixture(p3, false);
                assert!(board.replace_fixture_tiff(&encoded, None));
                observed(&["public.tiff"], 1);
                let list = serde_json::to_value(host.panel_history(&replacement, "").unwrap()).unwrap();
                let row = &list["entries"][0];
                let preview = base64::Engine::decode(
                    &base64::engine::general_purpose::STANDARD,
                    row["previewDataUrl"]
                        .as_str()
                        .unwrap()
                        .strip_prefix("data:image/png;base64,")
                        .unwrap(),
                )
                .unwrap();
                assert_eq!(
                    image::load_from_memory(&preview)
                        .unwrap()
                        .into_rgba8()
                        .get_pixel(0, 0)
                        .0,
                    expected
                );
                let icc_copy_reply = super::super::panel_native_macos::history_copy_reply(
                    &host,
                    &replacement,
                    row["id"].as_str().unwrap(),
                );
                assert_eq!(icc_copy_reply, json!({"outcome":"copied"}));
                assert_eq!(
                    image::load_from_memory(&board.copied_png().unwrap())
                        .unwrap()
                        .into_rgba8()
                        .get_pixel(0, 0)
                        .0,
                    expected
                );
                observed(
                    &["com.uipilot.history-copy", "public.png", "public.tiff"],
                    0,
                );
            }
            let revision = host.panel_history(&replacement, "").unwrap().revision;
            let unknown = crate::clipboard_history::appkit_icc_fixture(true, true);
            assert!(board.replace_fixture_tiff(&unknown,None));
            observed(&["public.tiff"],0);
            assert_eq!(host.panel_history(&replacement,"").unwrap().revision,revision);
            assert!(board.replace_fixture_tiff(&unknown, Some(png.get_ref())));
            observed(&["public.png", "public.tiff"], 1);
            let snap = serde_json::to_value(host.panel_history(&replacement, "").unwrap()).unwrap();
            assert_eq!(snap["entries"][0]["id"], "2");
        }
    }
    let rev = host.with(&temp.0, |m| Ok(m.list()?.revision)).unwrap();
    host.with(&temp.0, |m| {
        m.permission(id, PublicPermission::UiPanel, false, &rev)
    })
    .unwrap();
    assert!(owner.drained());
    assert!(owner.current(&temp.0).is_none());
    assert!(host.panel_history(&doc, "").is_err());
    drop(_runtime);
    drop(host);
    if upgrade_copy {
        let reopened = ManagementState::default()
            .with(&temp.0, |m| m.list())
            .unwrap();
        assert!(reopened
            .plugins
            .iter()
            .any(|p| p.plugin_id == id && p.version == "1.2.2"));
    }
}

#[test]
fn command_shortcut_native_rejection_rollback_and_retry_preserve_the_durable_owner() {
    use super::super::private_file_macos::Failure;
    use crate::macos_host::command_hotkeys::{Edit, Registry};
    use std::cell::RefCell;
    use tauri_plugin_global_shortcut::Shortcut;

    let temp = Temp::new();
    let state = ManagementState::default();
    let registry = Registry::default();
    let installed = state.with(&temp.0, |m| Ok(temp.install(m))).unwrap();
    let command = &installed.plugins[0].commands[0].id;
    let index = temp
        .0
        .join("plugin-management-v1/inventory/com.uipilot.inventory/plugins.json");
    let bindings = RefCell::new(std::collections::BTreeSet::new());
    let register = |chord: Shortcut, add: bool| {
        let changed = if add {
            bindings.borrow_mut().insert(chord.id())
        } else {
            bindings.borrow_mut().remove(&chord.id())
        };
        assert!(changed);
        Ok(())
    };
    let save =
        |key,
         revision: &str,
         native: &mut dyn FnMut(Shortcut, bool) -> std::result::Result<(), Error>| {
            registry.save(
                &state,
                &temp.0,
                state.epoch().unwrap(),
                Edit {
                    plugin: ID,
                    command,
                    key: Some(key),
                    revision,
                },
                |_| true,
                |_| true,
                native,
            )
        };
    let old = save("Meta+J", &installed.revision, &mut register.clone()).unwrap();
    let disk = fs::read(&index).unwrap();
    let physical = bindings.borrow().clone();
    assert_eq!(physical.len(), 1);
    let check_old = || {
        assert_eq!(*bindings.borrow(), physical);
        assert_eq!(fs::read(&index).unwrap(), disk);
        assert_eq!(
            registry.status(ID, command, "Meta+J", &old.revision),
            Some(true)
        );
    };
    assert!(matches!(
        save("Meta+K", &old.revision, &mut |_, add| {
            assert!(add);
            Err(Error::ShortcutUnavailable)
        }),
        Err(Error::ShortcutUnavailable)
    ));
    check_old();
    assert!(matches!(
        save("Meta+K", &old.revision, &mut |chord, add| {
            if add && !physical.contains(&chord.id()) {
                state.reset_page();
            }
            register(chord, add)
        }),
        Err(Error::Stale)
    ));
    check_old();
    state
        .with(&temp.0, |m| {
            m.host.inject_commit_failure(Failure::BeforeRename);
            Ok(())
        })
        .unwrap();
    assert!(save("Meta+K", &old.revision, &mut register.clone()).is_err());
    check_old();
    let retry = save("Meta+K", &old.revision, &mut register.clone()).unwrap();
    assert_eq!(
        registry.status(ID, command, "Meta+K", &retry.revision),
        Some(true)
    );
    assert_ne!(*bindings.borrow(), physical);
    assert_eq!(bindings.borrow().len(), 1);
    state
        .with(&temp.0, |m| {
            m.host.inject_commit_failure(Failure::AfterRename);
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        save("Meta+J", &retry.revision, &mut register.clone()),
        Err(Error::CommitUncertain)
    ));
    assert!(bindings.borrow().is_empty());
    let recovered = state.with(&temp.0, |m| m.list()).unwrap();
    assert_eq!(
        recovered.plugins[0].commands[0].hotkey.as_deref(),
        Some("Meta+J")
    );
}

#[test]
fn command_shortcut_uncertain_native_handle_requires_fresh_registration() {
    use crate::macos_host::command_hotkeys::{Edit, Registry};
    use tauri_plugin_global_shortcut::Shortcut;

    let temp = Temp::new();
    let state = ManagementState::default();
    let registry = Registry::default();
    let installed = state.with(&temp.0, |m| Ok(temp.install(m))).unwrap();
    let command = &installed.plugins[0].commands[0].id;
    let save =
        |key,
         revision: &str,
         native: &mut dyn FnMut(Shortcut, bool) -> std::result::Result<(), Error>| {
            registry.save(
                &state,
                &temp.0,
                state.epoch().unwrap(),
                Edit {
                    plugin: ID,
                    command,
                    key: Some(key),
                    revision,
                },
                |_| true,
                |_| true,
                native,
            )
        };
    let old = save("Meta+J", &installed.revision, &mut |_, _| Ok(())).unwrap();
    registry.present_confirmed_for_test(1, "Meta+J");
    assert!(registry.presented_entry(1).is_some());
    assert!(matches!(save("Meta+K", &old.revision, &mut |_, _| Err(Error::ShortcutUnavailable)),
        Err(Error::ShortcutUnavailable)));
    assert!(registry.presented_entry(1).is_none());
    registry.present_confirmed_for_test(2, "Meta+J");
    assert!(registry.presented_entry(2).is_some());
    let old_id = crate::macos_host::hotkey::chord_id("Meta+J").unwrap();
    assert!(matches!(
        save("Meta+K", &old.revision, &mut |chord, add| {
            if !add && chord.id() == old_id {
                Err(Error::ShortcutUnavailable)
            } else {
                Ok(())
            }
        }),
        Err(Error::ShortcutUncertain)
    ));
    assert!(registry.presented_entry(2).is_none());
    assert_eq!(state.with(&temp.0, |m| m.list()).unwrap().revision, old.revision);
    assert_eq!(
        registry.status(ID, command, "Meta+J", &old.revision),
        Some(false)
    );
    // Carbon can forget its handle before unregister returns an error. Its next
    // unregister is then a successful no-op. Only a new registration is proof.
    let mut calls = Vec::new();
    assert!(matches!(
        save("Meta+J", &old.revision, &mut |chord, add| {
            calls.push((chord.id(), add));
            if add {
                Err(Error::ShortcutUnavailable)
            } else {
                Ok(())
            }
        }),
        Err(Error::ShortcutUncertain)
    ));
    assert!(calls.contains(&(old_id, true)));
    assert_eq!(
        registry.status(ID, command, "Meta+J", &old.revision),
        Some(false)
    );
    let confirmed = save("Meta+J", &old.revision, &mut |_, _| Ok(())).unwrap();
    assert_eq!(
        registry.status(ID, command, "Meta+J", &confirmed.revision),
        Some(true)
    );

    assert!(matches!(
        save("Meta+K", &confirmed.revision, &mut |chord, add| {
            if add && chord.id() != old_id {
                state
                    .with(&temp.0, |m| m.enabled(ID, false, &confirmed.revision))
                    .unwrap();
            }
            Ok(())
        }),
        Err(Error::Stale)
    ));
    let disabled = state.with(&temp.0, |m| m.list()).unwrap();
    assert!(!disabled.plugins[0].enabled);
    let paused = save("Meta+L", &disabled.revision, &mut |_, _| {
        panic!("paused command reached native registration")
    })
    .unwrap();
    assert_eq!(
        paused.plugins[0].commands[0].hotkey.as_deref(),
        Some("Meta+L")
    );
}

#[cfg(feature = "macos-plugin-local-qa")]
#[test]
#[ignore = "acceptance archive, isolated inventory, local QuickJS service and unique named pasteboard"]
fn installed_clipboard_history_launcher_panel_copies_only_on_private_board() {
    let archive = PathBuf::from(std::env::var_os("UIPILOT_HISTORY_QA_ARCHIVE").unwrap());
    exercise_installed_history_archive(archive, None);
}

#[cfg(all(feature = "macos-plugin-signed-presentation", not(feature = "macos-plugin-local-qa")))]
#[test]
fn signed_panel_history_original_archive_on_named_board_and_temporary_inventory() {
    let archive = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/launcher-local-qa/com.uipilot.clipboard-history-1.2.1-mac-qa.uipilot-plugin");
    exercise_installed_history_archive(archive, Some(Arc::new(std::sync::atomic::AtomicU8::new(1))));
}

#[cfg(all(feature = "macos-plugin-signed-presentation", not(feature = "macos-plugin-local-qa")))]
#[test]
fn signed_panel_legacy_paste_fixture_requires_live_panel_role_and_declared_enter() {
    let temp = Temp::new();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/public-plugins/clipboard-history-host-fixture");
    let plugin = temp.0.join("legacy-paste");
    fs::create_dir_all(plugin.join("dist")).unwrap();
    for item in fs::read_dir(fixture.join("dist")).unwrap() {
        let item = item.unwrap();
        fs::copy(item.path(), plugin.join("dist").join(item.file_name())).unwrap();
    }
    let mut manifest: Value = serde_json::from_slice(&fs::read(fixture.join("plugin.json")).unwrap()).unwrap();
    manifest["supportedPlatforms"] = json!(["windows", "macos"]);
    fs::write(plugin.join("plugin.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    let profile = PublicPluginHost::current(PublicPlatform::Macos);
    let legacy = read_directory_profile(&plugin, &profile, true).unwrap();
    assert!(super::super::package_macos::read_signed_surface_source(&plugin, &profile, true, 1).is_ok());
    assert!(super::super::package_macos::read_signed_surface_source(&plugin, &profile, true, 2).is_err());
    let mut manager = Management::load(&temp.0).unwrap();
    manager.host.seed_candidate_panel(legacy);
    assert_eq!(manager.host.history_grants(None).len(), 1);
    for roles in [None, Some(0), Some(1), Some(2), Some(3)] {
        manager.signed_surfaces = roles;
        assert_eq!(manager.history_grants().len(), usize::from(matches!(roles, Some(1 | 3))));
    }
    manifest["panel"]["hostKeys"] = json!(["Tab"]);
    fs::write(plugin.join("plugin.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
    assert!(super::super::package_macos::read_signed_surface_source(&plugin, &profile, true, 1).is_err());
}

#[cfg(any(feature = "macos-plugin-local-qa", feature = "macos-plugin-signed-presentation"))]
fn exercise_installed_history_archive(archive:PathBuf, roles:Option<Arc<std::sync::atomic::AtomicU8>>) {
    use crate::clipboard_history::{macos_owner::HistoryOwner, PrivatePngBoard};
    use crate::public_plugins::{
        launcher_runtime_macos::LauncherRuntime,
        panel_native_macos::{history_copy_reply, PanelDestination},
        request_contract::PluginInvocationTheme,
        webview_audio_guard::{complete_bootstrap, NativeNavigation, WebViewGuardAuthority,
            WebViewGuardError, WebViewGuardOwner},
    };

    struct Navigation;
    impl NativeNavigation for Navigation {
        fn navigate(&mut self) -> std::result::Result<(), WebViewGuardError> { Ok(()) }
    }

    let temp = Temp::new();
    let archive = archive.canonicalize().unwrap();
    let host = Arc::new(ManagementState::default());
    let board = PrivatePngBoard::new();
    let (owner, report) = HistoryOwner::candidate_on_private_board(&board);
    assert!(host.history_owner.set(owner).is_ok());
    if roles.is_none() { host.enable_signed_network_candidate(); }
    let registry = crate::result_registry::ResultRegistries::default().main().clone();
    let runtime = LauncherRuntime::local_service_with_roles(host.clone(), registry.clone(), std::time::Duration::from_secs(30), roles.clone());
    let preview = host.with(&temp.0, |manager| {
        let revision = manager.list()?.revision;
        let ticket = manager.reserve(SourceKind::Archive, &revision)?;
        manager.selected(ticket, Some(&archive))?.ok_or(Error::Stale)
    }).unwrap();
    assert_eq!(preview.required_permissions, [
        PublicPermission::UiPanel, PublicPermission::ClipboardHistoryRead, PublicPermission::ClipboardHistoryCopy,
    ]);
    assert!(host.history_owner.get().unwrap().current(&temp.0).is_none());
    let epoch = host.epoch().unwrap();
    host.commit_install(&temp.0, epoch, &preview.token, &preview.expected_revision, preview.required_permissions).unwrap();
    let plugin = "com.uipilot.clipboard-history";
    let query = "/clipboard-history";
    let (revision, items) = host.launcher_surface_catalog(&temp.0, query, true, true, false).unwrap();
    assert_eq!(items.len(), 1);
    assert!(matches!(items[0].activation, crate::model::LauncherResultActivation::PanelActivation { .. }));
    registry.on_show("1".into());
    runtime.begin_invocation(1);
    runtime.route(&temp.0, 1, 1, query, PluginInvocationTheme::Light, false, None).unwrap();
    let token = registry.begin_query(crate::result_registry::QueryDomain::Application, "1", 1).unwrap();
    let (request, row) = registry.publish_if_latest(token,
        items.into_iter().map(|row| crate::macos_apps::catalog_entry(row,revision)).collect(),
        || true, |request,rows| (request, rows.into_iter().next().unwrap().0)).unwrap();
    let ticket = runtime.prepare_panel(&temp.0, 1, 1, plugin, "default", "", &request, &row).unwrap();
    let authority = Arc::new(WebViewGuardAuthority::default());
    let guard = authority.issue(WebViewGuardOwner::Content {
        label: "private-history-fixture".into(), plugin_id: plugin.into(), session_generation: 1,
    }).unwrap();
    complete_bootstrap(&authority, &guard, &mut Navigation).unwrap();
    let (document, _) = runtime.mount_panel(&temp.0, ticket, &PanelDestination::for_test(authority, guard, 1)).unwrap();
    {
        let mut panels = host.panels.lock().unwrap();
        assert!(panels.key_receiver(&document) && panels.ready(&document));
    }
    let (_, request_id) = runtime.submit_mounted_panel(&temp.0, 1, 1, "", PluginInvocationTheme::Light).unwrap();
    assert_eq!(host.panels.lock().unwrap().take_update(&document).unwrap().request_id, request_id);
    assert!(host.history_owner.get().unwrap().drained());
    assert!(host.history_owner.get().unwrap().current(&temp.0).is_some());
    assert!(host.panel_history(&document, "").unwrap().entries.is_empty());
    assert!(board.replace_fixture_text("Private QA sample"));
    let published = board.count();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let (count, _, accepted) = report.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).unwrap();
        if count == published { assert_eq!(accepted, 1); break; }
    }
    let snapshot = serde_json::to_value(host.panel_history(&document, "sample").unwrap()).unwrap();
    let id = snapshot["entries"][0]["id"].as_str().unwrap();
    assert_eq!(history_copy_reply(&host, &document, id)["outcome"], "copied");
    assert_eq!(board.copied_text().as_deref(), Some("Private QA sample"));
    if let Some(roles) = roles {
        assert!(host.history_paste.get().is_none());
        assert!(host.panel_history(&document, "no matching history").unwrap().entries.is_empty());
        use super::super::panel_native_macos::history_operation_reply;
        assert_eq!(history_operation_reply(&host, &document, 37, id.as_bytes()), json!({}));
        assert!(host.panel_history(&document, "sample").unwrap().entries.is_empty());
        assert_eq!(history_operation_reply(&host, &document, 38, &[]), json!({}));
        host.with(&temp.0, |manager| {
            let revision = manager.list()?.revision;
            manager.permission(plugin, PublicPermission::ClipboardHistoryCopy, false, &revision)?;
            Ok(())
        }).unwrap();
        assert!(board.replace_fixture_text("Private denied-copy marker"));
        let denied = history_copy_reply(&host, &document, id);
        assert!(matches!(denied["error"].as_str(), Some("ExpiredPanelSession" | "PermissionDenied")), "{denied}");
        assert_eq!(board.copied_text().as_deref(), Some("Private denied-copy marker"));
        let grants = host.with(&temp.0, |m| Ok(m.history_grants())).unwrap();
        assert_eq!(grants.get(plugin).map(|(_, copy)| *copy), Some(false));
        roles.store(2, std::sync::atomic::Ordering::Release);
        assert!(host.with(&temp.0, |m| Ok(m.history_grants())).unwrap().is_empty());
        assert!(host.history_owner.get().unwrap().drained());
        assert!(host.history_owner.get().unwrap().current(&temp.0).is_none());
        assert!(host.panel_history(&document, "").is_err());
        roles.store(1, std::sync::atomic::Ordering::Release);
        host.with(&temp.0, |manager| {
            let revision = manager.list()?.revision;
            manager.permission(plugin, PublicPermission::ClipboardHistoryRead, false, &revision)?;
            assert!(manager.history_grants().is_empty());
            Ok(())
        }).unwrap();
        assert!(host.history_owner.get().unwrap().drained());
        assert!(host.history_owner.get().unwrap().current(&temp.0).is_none());
    }
}

#[cfg(any(feature="macos-plugin-local-qa", feature="macos-plugin-signed-presentation"))]
#[test]
#[ignore = "two original provider archives and local QuickJS service"]
fn installed_provider_panels_submit_from_verified_archives_without_credentials() {
    use crate::public_plugins::{
        launcher_runtime_macos::LauncherRuntime,
        panel_native_macos::PanelDestination,
        request_contract::PluginInvocationTheme,
        webview_audio_guard::{complete_bootstrap, NativeNavigation, WebViewGuardAuthority, WebViewGuardError, WebViewGuardOwner},
    };
    struct Navigation;
    impl NativeNavigation for Navigation {
        fn navigate(&mut self) -> std::result::Result<(), WebViewGuardError> { Ok(()) }
    }
    let archives = std::env::var_os("UIPILOT_PROVIDER_QA_ARCHIVES").map(PathBuf::from).unwrap_or_else(||
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/launcher-local-qa"));
    for (plugin, version, query) in [("com.uipilot.translate","1.5.0","/translate"), ("com.uipilot.ocr","1.1.0","/ocr")] {
        let temp = Temp::new();
        let archive = archives.join(format!("{plugin}-{version}-mac-qa.uipilot-plugin")).canonicalize().unwrap();
        let host = Arc::new(ManagementState::default());
        host.enable_signed_network_candidate();
        let registry = crate::result_registry::ResultRegistries::default().main().clone();
        let roles = Arc::new(std::sync::atomic::AtomicU8::new(1));
        let signed = cfg!(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")));
        let runtime = LauncherRuntime::local_service_with_roles(host.clone(), registry.clone(), std::time::Duration::from_secs(30), signed.then(||roles.clone()));
        if signed && plugin == "com.uipilot.translate" {
            use crate::macos_keychain::{Address, Backend, Result as VaultResult, SecretBytes};
            struct NoSecrets;
            impl Backend for NoSecrets {
                fn contains(&self, _: &Address) -> VaultResult<bool> { panic!("unexpected credential lookup") }
                fn get(&self, _: &Address, _: usize) -> VaultResult<Option<SecretBytes>> { panic!("unexpected credential read") }
                fn put(&self, _: &Address, _: &SecretBytes) -> VaultResult<()> { panic!("unexpected credential write") }
                fn delete(&self, _: &Address) -> VaultResult<bool> { panic!("unexpected credential delete") }
            }
            let credentials = crate::credentials::macos::Store::new(temp.0.clone(), NoSecrets);
            assert!(host.register_youdao(Arc::new(move |input, retire| credentials.prepare_youdao(input, retire))));
        }
        let preview = host.with(&temp.0, |manager| {
            let revision = manager.list()?.revision;
            let ticket = manager.reserve(SourceKind::Archive, &revision)?;
            manager.selected(ticket, Some(&archive))?.ok_or(Error::Stale)
        }).unwrap();
        assert!(preview.required_permissions.contains(&PublicPermission::NetworkHttps));
        assert!(!preview.required_permissions.iter().any(|p| p.is_host_service()));
        host.commit_install(&temp.0, host.epoch().unwrap(), &preview.token, &preview.expected_revision, preview.required_permissions).unwrap();
        if signed && plugin == "com.uipilot.translate" {
            host.with(&temp.0, |m| {
                let rev = m.list()?.revision;
                m.permission(plugin, PublicPermission::CredentialsYoudaoTranslation, true, &rev)
            }).unwrap();
        }
        let (revision, rows) = host.launcher_surface_catalog(&temp.0, query, true, true, false).unwrap();
        assert_eq!(rows.len(),1);
        registry.on_show("1".into());
        runtime.begin_invocation(1);
        runtime.route(&temp.0,1,1,query,PluginInvocationTheme::Light,false,None).unwrap();
        let token = registry.begin_query(crate::result_registry::QueryDomain::Application,"1",1).unwrap();
        let (request,result) = registry.publish_if_latest(token,rows.into_iter().map(|r| crate::macos_apps::catalog_entry(r,revision)).collect(),
            || true, |id,rows| (id,rows.into_iter().next().unwrap().0)).unwrap();
        let mut ticket = runtime.prepare_panel(&temp.0,1,1,plugin,"default","",&request,&result).unwrap();
        if signed && plugin == "com.uipilot.translate" {
            use crate::macos_host::command_hotkeys::{Edit, Registry};
            let bindings = Arc::new(Registry::default());
            let rev = host.with(&temp.0, |m| Ok(m.list()?.revision)).unwrap();
            bindings.save(&host, &temp.0, host.epoch().unwrap(), Edit {plugin, command:"default", key:Some("Meta+J"), revision:&rev},
                |mode| mode == PublicOutputMode::Panel, |_| true, |_,_| Ok(())).unwrap();
            // Saving the binding changes inventory authority. Republish the command under the new owner.
            roles.store(0, Ordering::Release);
            assert!(host.with(&temp.0, |m| m.hotkey_candidates()).unwrap().is_empty());
            roles.store(1, Ordering::Release);
            bindings.present_confirmed_for_test(1,"Meta+J");
            let entry = bindings.presented_entry(1).unwrap();
            assert!(host.with(&temp.0, |m| m.hotkey_candidates()).unwrap().iter().any(|(current,_)|current==&entry));
            assert!(!ticket.bind_hotkey(&entry, || false));
            let (revision, rows) = host.launcher_surface_catalog(&temp.0, query, true, true, false).unwrap();
            runtime.route(&temp.0,1,2,query,PluginInvocationTheme::Light,false,None).unwrap();
            let token = registry.begin_query(crate::result_registry::QueryDomain::Application,"1",2).unwrap();
            let (request,result) = registry.publish_if_latest(token, rows.into_iter().map(|r| crate::macos_apps::catalog_entry(r,revision)).collect(),
                || true, |id,rows| (id,rows.into_iter().next().unwrap().0)).unwrap();
            ticket = runtime.prepare_panel(&temp.0,1,2,plugin,"default","",&request,&result).unwrap();
            let active = bindings.clone();
            let receipt = entry.clone();
            assert!(ticket.bind_hotkey(&entry, move || active.presented_entry(1).as_ref()==Some(&receipt)));
        }
        let authority = Arc::new(WebViewGuardAuthority::default());
        let guard = authority.issue(WebViewGuardOwner::Content { label:"provider-panel".into(),plugin_id:plugin.into(),session_generation:1 }).unwrap();
        complete_bootstrap(&authority,&guard,&mut Navigation).unwrap();
        let (doc,_) = runtime.mount_panel(&temp.0,ticket,&PanelDestination::for_test(authority,guard,1)).unwrap();
        {
            let mut panels = host.panels.lock().unwrap();
            if plugin == "com.uipilot.ocr" { assert!(panels.key_receiver(&doc)); }
            assert!(panels.ready(&doc));
        }
        let input=if plugin=="com.uipilot.translate" {"划词测试 🙂"} else {""};
        if plugin=="com.uipilot.translate" {
            assert_eq!(runtime.selection_permission(&temp.0).unwrap().1,"translate");
            if signed {
                roles.store(2, Ordering::Release);
                assert!(runtime.selection_permission(&temp.0).is_none());
                roles.store(1, Ordering::Release);
            }
        }
        let (_,id) = runtime.submit_mounted_panel(&temp.0,1,1,input,PluginInvocationTheme::Light).unwrap();
        let update=host.panels.lock().unwrap().take_update(&doc).unwrap();
        assert_eq!(update.request_id,id);
        if plugin=="com.uipilot.translate" {assert_eq!(update.data["text"],input);}
        assert!(host.panels.lock().unwrap().acknowledge(&doc,"1",&id));
        let (action, denial) = if plugin == "com.uipilot.ocr" {
            let launcher = crate::macos_launcher_image_session::Images::default();
            let display = launcher.synthetic_display(1);
            let panel = host.panels.lock().unwrap().images(&doc).unwrap();
            panel.replace(launcher.confirmed("1",&display)).unwrap();
            (json!({"requestId":id,"action":"recognize","imageId":"panel-image-1-2","payload":{"providerId":"baidu"}}),
                "ServicePermissionDeniedError")
        } else {
            (json!({"requestId":id,"action":"translate","payload":{"providerId":"youdao","sourceLanguage":"auto","targetLanguage":"en","text":"sample"}}),
                if signed { "CREDENTIAL_NOT_CONFIGURED" } else { "SERVICE_PERMISSION_DENIED" })
        };
        let result = runtime.panel_action(&doc,serde_json::from_value(action).unwrap()).unwrap();
        assert_eq!(result["ok"], false);
        assert_eq!(result["code"], denial, "{result}");
        if plugin=="com.uipilot.translate" {
            let revision=runtime.selection_permission(&temp.0).unwrap().0;
            for granted in [false,true] {
                host.with(&temp.0, |manager| {
                    let rev=manager.list()?.revision;
                    manager.permission(plugin,PublicPermission::SelectionRead,granted,&rev)
                }).unwrap();
                let permission=runtime.selection_permission(&temp.0);
                assert_eq!(permission.is_some(),granted);
                if let Some((current,_,_))=permission {assert_ne!(current,revision);}
            }
        }

    }
}

#[cfg(feature="macos-plugin-local-qa")]
#[test]
fn installed_panel_and_window_hotkeys_use_the_registered_binding_and_catalog_identity() {
    use crate::macos_host::command_hotkeys::{Edit,Registry};
    use crate::public_plugins::{launcher_runtime_macos::{InvocationTheme,LauncherRuntime,Route}, manifest::PublicOutputMode::*};
    let temp=Temp::new();
    let host=Arc::new(ManagementState::default());
    host.enable_signed_network_candidate();
    let catalog=crate::result_registry::ResultRegistries::default().main().clone();
    let runtime=LauncherRuntime::local_service_with_registry(host.clone(),catalog.clone(),std::time::Duration::from_secs(30));
    let keys=Registry::default();
    for (n, (short, key, mode)) in [
        ("demo-panel","Meta+J",Panel),
        ("demo-win","Meta+Y",Window),
    ].into_iter().enumerate() {
        let plugin=format!("com.uipilot.{short}");
        let query=format!("/{short} sample");
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let source = root.join("../examples/public-plugins").join(&plugin).join("package/plugin.json");
        let manifest: Value = serde_json::from_slice(&fs::read(source).unwrap()).unwrap();
        let version = manifest["version"].as_str().unwrap();
        let archive = root.join("tests/fixtures/launcher-local-qa")
            .join(format!("{plugin}-{version}-mac-qa.uipilot-plugin")).canonicalize().unwrap();
        let prepared=host.with(&temp.0,|manager|{
            let rev=manager.list()?.revision;
            let ticket=manager.reserve(SourceKind::Archive,&rev)?;
            manager.selected(ticket,Some(&archive))?.ok_or(Error::Stale)
        }).unwrap();
        host.commit_install(&temp.0,host.epoch().unwrap(),&prepared.token,&prepared.expected_revision,prepared.required_permissions).unwrap();
        let rev=host.with(&temp.0,|m|Ok(m.list()?.revision)).unwrap();
        let mut registration=None;
        keys.save(&host,&temp.0,host.epoch().unwrap(),Edit{plugin:&plugin,command:"default",key:Some(key),revision:&rev},
            |candidate|candidate==mode, |_|true, |k,add| {assert!(add);registration=Some(k);Ok(())}).unwrap();
        assert!(registration.is_some());
        let invocation=n as u64+1;
        keys.present_confirmed_for_test(invocation,key);
        let entry=keys.presented_entry(invocation).unwrap();
        let current=|e:&crate::macos_host::command_hotkeys::Entry|keys.presented_entry(invocation).as_ref()==Some(e);
        let enabled=host.with(&temp.0,|m|m.hotkey_candidates()).unwrap();
        assert!(enabled.iter().any(|(e,c)|e==&entry && c.output_mode==mode));
        catalog.on_show(invocation.to_string());
        runtime.begin_invocation(invocation);
        if mode==Window {
            assert!(matches!(runtime.route_bound(&temp.0,invocation,1,&query,InvocationTheme::Light,true,None,Some(&entry),|_|false).unwrap(),Route::Stale));
            let mut old=entry.clone();
            old.binding_revision="0".into();
            assert!(matches!(runtime.route_bound(&temp.0,invocation,2,&query,InvocationTheme::Light,true,None,Some(&old),|_|true).unwrap(),Route::Stale));
            assert!(matches!(runtime.route_bound(&temp.0,invocation,3,&query,InvocationTheme::Light,true,None,Some(&entry),current).unwrap(),Route::Window(_)));
        } else {
            assert!(matches!(runtime.route(&temp.0,invocation,1,&query,InvocationTheme::Light,false,None).unwrap(),Route::NotHandled));
            let (revision,rows)=host.launcher_surface_catalog(&temp.0,&query,true,true,true).unwrap();
            let token=catalog.begin_query(crate::result_registry::QueryDomain::Application,&invocation.to_string(),1).unwrap();
            let (request,result)=catalog.publish_if_latest(token,rows.into_iter().map(|r|crate::macos_apps::catalog_entry(r,revision)).collect(),
                ||true,|id,rows|(id,rows.into_iter().next().unwrap().0)).unwrap();
            let mut ticket=runtime.prepare_panel(&temp.0,invocation,1,&plugin,"default","sample",&request,&result).unwrap();
            let mut wrong=entry.clone();
            wrong.command_id="other".into();
            assert!(!ticket.bind_hotkey(&wrong,||true));
            assert!(!ticket.bind_hotkey(&entry,||false));
            assert!(current(&entry) && ticket.bind_hotkey(&entry,||true));
        }
        // The saved gesture stays visible in settings after the structural
        // permission is withdrawn, but is no longer a registration candidate.
        host.with(&temp.0, |m|{
            let snapshot=m.list()?;
            let permission=if mode==Panel {PublicPermission::UiPanel} else {PublicPermission::UiWindow};
            m.permission(&plugin,permission,false,&snapshot.revision)?;
            assert!(!m.hotkey_candidates()?.iter().any(|(e,_)|e.plugin_id==plugin));
            let snapshot=m.list()?;
            let command=&snapshot.plugins.iter().find(|row|row.plugin_id==plugin).unwrap().commands[0];
            assert_eq!(command.hotkey.as_deref(),Some(key));
            Ok(())
        }).unwrap();
    }
}

#[cfg(feature = "macos-plugin-signed-presentation")]
#[test]
fn signed_window_demo_notification_uses_current_install_and_ten_second_schedule() {
    use super::super::{launcher_runtime_macos::LauncherRuntime, notifications_macos::Notifications,
        request_contract::PluginInvocationTheme};
    use crate::macos_messages::Messages;
    const DEMO: &str = "com.uipilot.demo-win";
    let temp = Temp::new();
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/public-plugins/com.uipilot.demo-win/package");
    let package = temp.0.join("window");
    fs::create_dir_all(package.join("dist")).unwrap();
    fs::copy(source.join("icon.png"), package.join("icon.png")).unwrap();
    for entry in fs::read_dir(source.join("dist")).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), package.join("dist").join(entry.file_name())).unwrap();
    }
    let mut manifest: Value = serde_json::from_slice(&fs::read(source.join("plugin.json")).unwrap()).unwrap();
    let write_manifest = |v: &Value| fs::write(package.join("plugin.json"), serde_json::to_vec(v).unwrap()).unwrap();
    let state = Arc::new(ManagementState::default());
    let runtime = LauncherRuntime::local_service(state.clone());
    let preview = |roles| state.with(&temp.0, |m| {
        m.signed_surfaces = Some(roles);
        let revision = m.list()?.revision;
        let selection = m.reserve(SourceKind::Directory, &revision)?;
        m.selected(selection, Some(&package))?.ok_or(Error::Stale)
    });
    write_manifest(&manifest);
    assert!(preview(2).is_err());
    manifest["supportedPlatforms"] = json!(["windows","macos"]);
    write_manifest(&manifest);
    assert!(preview(1).is_err());
    let denied = preview(2).unwrap();
    assert_eq!(denied.plugin.available_output, Some(PublicOutputMode::Window));
    assert!(denied.required_permissions.contains(&PublicPermission::NotificationsPublish));
    let confirm = |p: Preview, permissions| state.commit_install(&temp.0, state.epoch().unwrap(), &p.token, &p.expected_revision, permissions);
    assert!(matches!(confirm(denied, vec![PublicPermission::UiWindow]), Err(Error::ConsentRequired)));
    let install = || {
        let p = preview(2).unwrap();
        let grants = p.required_permissions.clone();
        confirm(p, grants).unwrap()
    };
    let installed = install();
    assert_eq!(installed.plugins[0].available_output, Some(PublicOutputMode::Window));
    state.with(&temp.0, |manager| {
        for roles in [1, 2] {
            manager.signed_surfaces = Some(roles);
            let snapshot = manager.list()?;
            assert_eq!(snapshot.plugins[0].available_output, (roles == 2).then_some(PublicOutputMode::Window));
            assert_eq!(manager.shortcut_catalog.iter().any(|c| c.plugin_id == DEMO), roles == 2);
        }
        Ok(())
    }).unwrap();
    let receipts = Arc::new(Mutex::new(Vec::new()));
    let sink = receipts.clone();
    let broker = Notifications::new(Arc::new(Messages::load(&temp.0)), move |_, name, text| {
        sink.lock().unwrap().push((name.to_owned(), text.to_owned()));
    });
    // Startup can register the broker after the command inventory has been loaded.
    assert!(state.register_notifications(broker.clone()));
    let run = |snapshot: &Snapshot, input| runtime.initialize_window(&temp.0, &state.epoch().unwrap(),
        DEMO, "default", snapshot.authority_revision.parse().unwrap(), input, PluginInvocationTheme::Light, 1);
    let start = Instant::now();
    assert!(run(&installed, "first").is_some());
    broker.deliver_due(start + Duration::from_millis(9_999));
    assert!(receipts.lock().unwrap().is_empty());
    broker.deliver_due(Instant::now() + Duration::from_secs(10));
    {
        let entries = receipts.lock().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].0, "demo Window");
        assert!(entries[0].1.starts_with("first "));
    }
    let grant = |s: &Snapshot, value| state.with(&temp.0, |m|
        m.permission(DEMO, PublicPermission::NotificationsPublish, value, &s.revision)).unwrap();
    assert!(run(&installed, "revoked before delivery").is_some());
    let revoked = grant(&installed, false);
    assert!(run(&revoked, "denied").is_none());
    let enabled = grant(&revoked, true);
    assert!(run(&enabled, "replaced before delivery").is_some());
    manifest["version"] = json!("1.0.5");
    write_manifest(&manifest);
    let replaced = install();
    assert!(run(&enabled, "stale generation").is_none());
    assert!(run(&replaced, "replacement").is_some());
    broker.deliver_due(Instant::now() + Duration::from_secs(10));
    let entries = receipts.lock().unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries[1].1.starts_with("replacement "));
}

#[cfg(all(
    feature = "macos-plugin-signed-presentation",
    not(feature = "macos-plugin-local-qa")
))]
#[test]
#[ignore = "requires the five release-source desktop candidates"]
fn signed_mac_upgrades_published_desktop_candidates_preserving_preferences_and_grants() {
    use super::super::launcher_runtime_macos::LauncherRuntime;
    let directory =
        PathBuf::from(std::env::var_os("UIPILOT_DESKTOP_CANDIDATES").expect("candidate directory"));
    let previous = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/launcher-local-qa");
    let cases = [
        (
            "clipboard-history",
            "com.uipilot.clipboard-history-1.2.1-mac-qa.uipilot-plugin",
            PublicPermission::ClipboardHistoryCopy,
        ),
        (
            "ocr",
            "com.uipilot.ocr-1.1.0-mac-qa.uipilot-plugin",
            PublicPermission::ClipboardWrite,
        ),
        (
            "pomodoro",
            "pomodoro-1.2.0-local-qa.uipilot-plugin",
            PublicPermission::NotificationsPublish,
        ),
        (
            "translate",
            "com.uipilot.translate-1.5.0-mac-qa.uipilot-plugin",
            PublicPermission::SpeechSpeak,
        ),
        ("notes", "", PublicPermission::UiPanel),
    ];
    for (slug, original, grant) in cases {
        let root = Temp::new();
        let id = format!("com.uipilot.{slug}");
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/public-plugins")
            .join(&id)
            .join("package/plugin.json");
        let current: Value = serde_json::from_slice(&fs::read(source).unwrap()).unwrap();
        let version = current["version"].as_str().unwrap();
        let candidate = directory.join(format!("{id}-{version}-desktop-candidate.uipilot-plugin"));
        let baseline = if original.is_empty() {
            candidate.clone()
        } else {
            previous.join(original)
        };
        let host = Arc::new(ManagementState::default());
        let _runtime = LauncherRuntime::local_service_with_roles(
            host.clone(),
            crate::result_registry::ResultRegistries::default()
                .main()
                .clone(),
            std::time::Duration::from_secs(30),
            Some(Arc::new(std::sync::atomic::AtomicU8::new(3))),
        );
        let preview = |path: &Path| {
            host.with(&root.0, |manager| {
                let revision = manager.list()?.revision;
                let selection = manager.reserve(SourceKind::Archive, &revision)?;
                manager.selected(selection, Some(path))?.ok_or(Error::Stale)
            })
            .unwrap()
        };
        let commit = |p: Preview| {
            host.commit_install(
                &root.0,
                host.epoch().unwrap(),
                &p.token,
                &p.expected_revision,
                p.required_permissions,
            )
            .unwrap()
        };
        let installed = commit(preview(&baseline));
        let old = &installed.plugins[0];
        let name = format!("saved-{slug}");
        let configured = host
            .with(&root.0, |manager| {
                let first = manager.command_preference(
                    &id,
                    "default",
                    CommandPreference {
                        hotkey: None,
                        name_override: Some(name.clone()),
                        favorite: true,
                    },
                    &installed.revision,
                )?;
                manager.permission(&id, grant, false, &first.revision)
            })
            .unwrap();
        let proposal = preview(&candidate);
        let additions: &[PublicPermission] = if slug == "clipboard-history" {
            &[PublicPermission::ClipboardHistoryPaste]
        } else {
            &[]
        };
        assert_eq!(proposal.required_permissions.as_slice(), additions);
        host.with(&root.0, |m| m.cancel(&proposal.token)).unwrap();
        let after_cancel = host.with(&root.0, |m| m.list()).unwrap();
        assert_eq!(
            after_cancel.plugins[0].version, old.version,
            "{id} cancelled replacement"
        );
        let updated = commit(preview(&candidate));
        assert_eq!(updated.plugins.len(), 1);
        let row = &updated.plugins[0];
        assert_eq!(row.version, version);
        assert_eq!(row.plugin_id, id);
        assert_eq!(
            row.commands[0].name_override.as_deref(),
            Some(name.as_str())
        );
        assert!(row.commands[0].favorite);
        assert!(
            !row.permissions
                .iter()
                .find(|p| p.permission == grant)
                .unwrap()
                .granted
        );
        for before in &configured.plugins[0].permissions {
            assert!(row.permissions.iter().any(|p| {
                p.permission == before.permission && p.granted == before.granted
            }));
        }
        assert_eq!(row.permissions.len(), configured.plugins[0].permissions.len() + additions.len());
        for added in additions {
            assert!(row.permissions.iter().any(|p| p.permission == *added && p.granted));
        }
        assert_eq!(row.values, configured.plugins[0].values);
        println!(
            "{id} {} -> {version}, saved command, favorite and existing grants retained, {} new permissions accepted",
            old.version,
            additions.len()
        );
    }
}

#[test]
fn archive_batch_binds_reviewed_bytes_and_revisions_across_individual_commits() {
    use std::io::Write;
    let temp = Temp::new();
    let state = ManagementState::default();
    let epoch = state.epoch().unwrap();
    let dir = temp.0.join("package");
    let mut paths = Vec::new();
    for name in ["first", "second", "win"] {
        let path = temp.0.join(format!("{name}.uipilot-plugin"));
        let mut writer = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let mut manifest: Value = serde_json::from_slice(&fs::read(dir.join("plugin.json")).unwrap()).unwrap();
        manifest["pluginId"] = json!(format!("com.example.{name}"));
        manifest["command"]["defaultName"] = json!(name);
        if name == "win" { manifest["supportedPlatforms"] = json!(["windows"]); }
        for (file, bytes) in [("plugin.json", serde_json::to_vec(&manifest).unwrap()), ("runtime.js", fs::read(dir.join("runtime.js")).unwrap())] {
            writer.start_file(file, zip::write::SimpleFileOptions::default()).unwrap();
            writer.write_all(&bytes).unwrap();
        }
        writer.finish().unwrap();
        paths.push(path);
    }
    paths.push(paths[0].clone());
    let batch = state.with_epoch(&temp.0, epoch.clone(), |m| {
        let ticket = m.reserve(SourceKind::Archive, "0")?;
        m.selected_archives(ticket, &paths)
    }).unwrap();
    assert_eq!(batch.rejected.iter().map(|r| r.reason).collect::<Vec<_>>(), ["incompatiblePlatform", "duplicatePluginId"]);
    assert_eq!(batch.previews.len(), 2);
    fs::remove_file(&paths[1]).unwrap();
    let commit = |index: usize, revision: &str| {
        let p = &batch.previews[index];
        state.commit_install(&temp.0, epoch.clone(), &p.token, revision, p.required_permissions.clone())
    };
    let first = commit(0, "0").unwrap();
    assert!(matches!(commit(1, "0"), Err(Error::Stale)));
    let second = commit(1, &first.revision).unwrap();
    assert_eq!(second.plugins.len(), 2);
    assert!(matches!(commit(0, &second.revision), Err(Error::Stale)));
}

#[cfg(feature = "macos-plugin-local-qa")]
#[test]
#[ignore = "requires the five locally packaged desktop archives in UIPILOT_QA_BATCH_DIR"]
fn mac_dev_mixed_business_archive_batch_installs_four_plugins() {
    let directory = PathBuf::from(std::env::var_os("UIPILOT_QA_BATCH_DIR").unwrap()).canonicalize().unwrap();
    let expected = ["clipboard-history", "notes", "pomodoro", "translate"];
    let mut paths = Vec::new();
    for slug in expected.into_iter().chain(["text-snippet"]) {
        let id = format!("com.uipilot.{slug}");
        let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/public-plugins").join(&id).join("package/plugin.json");
        let manifest: Value = serde_json::from_slice(&fs::read(manifest_path).unwrap()).unwrap();
        let version = manifest["version"].as_str().unwrap();
        paths.push(directory.join(format!("{id}-{version}.uipilot-plugin")));
    }

    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    state.enable_signed_network_candidate();
    let _runtime = super::super::launcher_runtime_macos::LauncherRuntime::local_service(state.clone());
    let epoch = state.epoch().unwrap();
    let batch = state.with_epoch(&temp.0, epoch.clone(), |m| {
        let selection = m.reserve(SourceKind::Archive, "0")?;
        m.selected_archives(selection, &paths)
    }).unwrap();
    assert_eq!(batch.rejected.len(), 1);
    assert_eq!(batch.rejected[0].reason, "incompatiblePlatform");
    assert_eq!(batch.rejected[0].file, paths.last().unwrap().file_name().unwrap().to_str().unwrap());
    assert_eq!(batch.previews.len(), expected.len());
    let mut revision = String::from("0");
    for preview in batch.previews {
        let snapshot = state.commit_install(&temp.0, epoch.clone(), &preview.token,
                                            &revision, preview.required_permissions).unwrap();
        revision = snapshot.revision;
    }
    let snapshot = state.with(&temp.0, |m| m.list()).unwrap();
    let ids: BTreeSet<_> = snapshot.plugins.into_iter().map(|row| row.plugin_id).collect();
    assert_eq!(ids, expected.map(|slug| format!("com.uipilot.{slug}")).into_iter().collect());
}
