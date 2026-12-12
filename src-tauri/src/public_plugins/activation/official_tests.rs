fn official_fixture(version: &str, marker: &str) -> (Vec<u8>, crate::updates::Entry) {
    use sha2::{Digest, Sha256};
    use std::io::{Cursor, Write};
    use zip::{write::SimpleFileOptions, ZipWriter};

    let id = "com.uipilot.notes";
    let manifest = json!({
        "schemaVersion": 1, "pluginId": id, "version": version, "apiVersion": 1,
        "minimumHostVersion": "0.2.0", "name": "Notes",
        "supportedPlatforms": ["windows"], "permissions": [],
        "command": {"defaultName":"notes","activationMode":"live","outputMode":"mainResult","inputRequired":false},
        "runtime": {"entry":"runtime.js"}
    });
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.set_comment(marker);
    zip.start_file("plugin.json", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(&serde_json::to_vec(&manifest).unwrap())
        .unwrap();
    zip.start_file("runtime.js", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"export async function onCommand() {}")
        .unwrap();
    if marker == "different" {
        zip.write_all(b"// different runtime").unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    let entry = crate::updates::Entry {
        plugin_id: id.into(),
        version: version.into(),
        minimum_host_version: "0.2.0".into(),
        supported_platforms: vec!["windows".into()],
        size: bytes.len() as u64,
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        url: String::new(),
        notes: String::new(),
    };
    (bytes, entry)
}

#[test]
fn official_replace_checks_identity_binding_in_use_and_late_archive() {
    let dir = TestDir::new("official-replacement");
    let host = manager(&dir);
    let now = Instant::now();
    let path = dir.path().join("notes.uipilot-plugin");
    let (bytes, entry) = official_fixture("1.0.0", "a");
    fs::write(&path, &bytes).unwrap();
    let install = |host: &PublicPluginManager| {
        let preview = host
            .prepare(
                "main",
                PublicPluginInstallSource::Archive { path: path.clone() },
                now,
            )
            .unwrap();
        assert!(!preview.source_verified);
        host.commit_with_readiness("main", &preview.token, BTreeSet::new(), now, |_| true)
            .unwrap();
        host.official_targets().pop().unwrap()
    };
    let current = install(&host);
    assert!(!current.bound);
    assert!(host.validate_official_archive(&bytes, &entry));
    let (other, _) = official_fixture("1.0.0", "b");
    assert!(!host.validate_official_archive(&other, &entry));
    let archive = |target| crate::updates::OfficialArchive {
        bytes: bytes.clone(),
        target,
        entry: entry.clone(),
    };
    let revision = host.inventory().unwrap().revision;
    assert!(host
        .prepare_official(
            "main",
            archive(current.clone()),
            false,
            revision.clone(),
            now
        )
        .is_err());
    let (different, changed_entry) = official_fixture("1.0.0", "different");
    let changed = host
        .prepare_official(
            "main",
            crate::updates::OfficialArchive {
                bytes: different,
                entry: changed_entry,
                target: current.clone(),
            },
            true,
            revision.clone(),
            now,
        )
        .unwrap();
    assert!(matches!(
        host.protect_replacement(&changed.token, |_| true),
        Err(PublicPluginManagementError::PluginInUse)
    ));
    let preview = host
        .prepare_official(
            "main",
            archive(current.clone()),
            true,
            revision.clone(),
            now,
        )
        .unwrap();
    assert!(preview.source_verified && preview.is_update);
    assert_eq!(host.official_targets(), vec![current.clone()]);
    let bundle = || {
        host.bundles
            .confirmed_bundle(&entry.plugin_id)
            .unwrap()
            .unwrap()
    };
    let before = bundle();
    assert!(host
        .protect_replacement(&preview.token, |_| true)
        .unwrap()
        .is_none());
    let commit = host
        .commit_with_readiness_with_effects(
            "main",
            &preview.token,
            BTreeSet::new(),
            Some(&revision),
            now,
            |_| panic!("identical snapshot should keep the running plugin"),
            &mut ManagementEffects::default(),
        )
        .unwrap();
    assert!(commit.previous_runtime_label.is_none());
    let after = bundle();
    assert!(Arc::ptr_eq(&before.runtime, &after.runtime));
    assert_eq!(before.activation_id, after.activation_id);
    assert_eq!(before.admission_epoch, after.admission_epoch);
    assert_ne!(host.inventory().unwrap().revision, revision);
    assert!(matches!(
        host.protect_replacement(&preview.token, |_| false),
        Err(PublicPluginManagementError::InvalidToken)
    ));
    let bound = host.official_targets().pop().unwrap();
    assert!(bound.bound);
    assert_ne!(bound.instance, current.instance);
    drop(host);
    let host = manager(&dir);
    assert_eq!(host.official_targets(), vec![bound.clone()]);
    let revision = host.inventory().unwrap().revision;
    assert_eq!(
        host.prepare_official("main", archive(bound.clone()), false, revision.clone(), now),
        Err(PublicPluginManagementError::RefreshVersionMismatch)
    );
    let (next, newer) = official_fixture("1.0.1", "next");
    let update = || crate::updates::OfficialArchive {
        bytes: next.clone(),
        target: bound.clone(),
        entry: newer.clone(),
    };
    for (submitted, when, error) in [
        (None, now, PublicPluginManagementError::StaleInventory),
        (
            Some(revision.as_str()),
            now + PREPARE_TTL,
            PublicPluginManagementError::ExpiredToken,
        ),
    ] {
        let preview = host
            .prepare_official("main", update(), false, revision.clone(), now)
            .unwrap();
        assert_eq!(
            host.commit_with_readiness_with_effects(
                "main",
                &preview.token,
                BTreeSet::new(),
                submitted,
                when,
                |_| panic!("invalid approval reached readiness"),
                &mut ManagementEffects::default()
            ),
            Err(error)
        );
    }
    let pending = host
        .prepare_official("main", update(), false, revision.clone(), now)
        .unwrap();
    assert!(matches!(
        host.protect_replacement(&pending.token, |_| true),
        Err(PublicPluginManagementError::PluginInUse)
    ));
    let guard = host
        .protect_replacement(&pending.token, |_| false)
        .unwrap()
        .unwrap();
    drop(guard);
    assert!(host
        .commit_with_readiness_with_effects(
            "main",
            &pending.token,
            BTreeSet::new(),
            Some(&revision),
            now,
            |_| false,
            &mut ManagementEffects::default()
        )
        .is_err());
    assert_eq!(host.official_targets(), vec![bound.clone()]);
    let pending = host
        .prepare_official("main", update(), false, revision.clone(), now)
        .unwrap();
    host.uninstall(&entry.plugin_id, false).unwrap();
    assert!(host.official_targets().is_empty());
    assert!(host
        .commit_with_readiness_with_effects(
            "main",
            &pending.token,
            BTreeSet::new(),
            Some(&revision),
            now,
            |_| panic!("uninstalled plugin reached readiness"),
            &mut ManagementEffects::default()
        )
        .is_err());
    let reinstalled = install(&host);
    assert_ne!(current.instance, reinstalled.instance);
    assert!(!reinstalled.bound);
    assert!(host
        .prepare_official(
            "main",
            archive(current),
            true,
            host.inventory().unwrap().revision,
            now
        )
        .is_err());
    write_discovery_package(
        &dir.source(),
        "com.uipilot.notes",
        "Notes",
        "notes",
        "Notes",
    );
    let refresh = host.prepare("main", source(&dir.source()), now).unwrap();
    host.commit_with_readiness("main", &refresh.token, BTreeSet::new(), now, |_| true)
        .unwrap();
    assert!(host.official_targets().is_empty());
}

#[test]
#[ignore = "requires Pomodoro archives in UIPILOT_POMODORO_CURRENT and UIPILOT_POMODORO_NEXT"]
fn official_replace_pomodoro_preserves_countdown_until_real_upgrade() {
    use sha2::{Digest, Sha256};

    let id = "com.uipilot.pomodoro";
    let dir = TestDir::new("official-pomodoro");
    let host = manager(&dir);
    let now = Instant::now();
    let grants = BTreeSet::from([
        PublicPermission::UiWindow,
        PublicPermission::NotificationsPublish,
        PublicPermission::TimerControl,
    ]);
    let path = PathBuf::from(std::env::var_os("UIPILOT_POMODORO_CURRENT").unwrap());
    let next = PathBuf::from(std::env::var_os("UIPILOT_POMODORO_NEXT").unwrap());
    let prepare = |path: &Path, switch: bool| {
        let bytes = fs::read(path).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).unwrap();
        let manifest: serde_json::Value =
            serde_json::from_reader(archive.by_name("plugin.json").unwrap()).unwrap();
        drop(archive);
        let entry = crate::updates::Entry {
            plugin_id: id.into(),
            version: manifest["version"].as_str().unwrap().into(),
            minimum_host_version: manifest["minimumHostVersion"].as_str().unwrap().into(),
            supported_platforms: vec!["windows".into(), "macos".into()],
            size: bytes.len() as u64,
            sha256: format!("{:x}", Sha256::digest(&bytes)),
            url: String::new(),
            notes: String::new(),
        };
        let target = host.official_targets().pop().unwrap();
        assert_eq!(target.bound, !switch);
        let revision = host.inventory().unwrap().revision;
        let preview = host
            .prepare_official(
                "main",
                crate::updates::OfficialArchive {
                    bytes,
                    target,
                    entry,
                },
                switch,
                revision.clone(),
                now,
            )
            .unwrap();
        (preview.token, revision)
    };
    let local = host
        .prepare(
            "main",
            PublicPluginInstallSource::Archive { path: path.clone() },
            now,
        )
        .unwrap();
    let runtime = host
        .commit_with_readiness("main", &local.token, grants.clone(), now, |_| true)
        .unwrap()
        .runtime;
    let running = host
        .window_timer_start(
            id,
            runtime.generation,
            runtime.activation_id,
            Some(PluginTimerStartInput {
                duration_ms: 900_000,
                completion_message: "done".into(),
            }),
        )
        .unwrap();
    assert_eq!(running.phase, PluginTimerPhase::Running);

    let (token, revision) = prepare(&path, true);
    assert!(host
        .protect_replacement(&token, |_| true)
        .unwrap()
        .is_none());
    let bound = host
        .commit_with_readiness_with_effects(
            "main",
            &token,
            grants.clone(),
            Some(&revision),
            now,
            |_| panic!("switch restarted the runtime"),
            &mut ManagementEffects::default(),
        )
        .unwrap();
    assert!(bound.source_only);
    assert_eq!(
        host.window_timer_get_state(id, runtime.generation, runtime.activation_id)
            .unwrap(),
        running
    );

    let (token, revision) = prepare(&next, false);
    assert!(matches!(
        host.protect_replacement(&token, |_| false),
        Err(PublicPluginManagementError::PluginInUse)
    ));
    host.window_timer_reset(id, runtime.generation, runtime.activation_id)
        .unwrap();
    let _guard = host
        .protect_replacement(&token, |_| false)
        .unwrap()
        .unwrap();
    let upgraded = host
        .commit_with_readiness_with_effects(
            "main",
            &token,
            grants,
            Some(&revision),
            now,
            |_| true,
            &mut ManagementEffects::default(),
        )
        .unwrap();
    assert!(!upgraded.source_only);
    assert!(upgraded.runtime.generation > runtime.generation);
    assert!(host.official_targets().pop().unwrap().bound);
}
