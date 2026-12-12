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
    assert!(matches!(
        host.protect_replacement(&preview.token, |_| true),
        Err(PublicPluginManagementError::PluginInUse)
    ));
    let guard = host
        .protect_replacement(&preview.token, |_| false)
        .unwrap()
        .unwrap();
    host.commit_with_readiness_with_effects(
        "main",
        &preview.token,
        BTreeSet::new(),
        Some(&revision),
        now,
        |_| true,
        &mut ManagementEffects::default(),
    )
    .unwrap();
    drop(guard);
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
