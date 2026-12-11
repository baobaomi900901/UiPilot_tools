#[test]
fn windows_builtins_are_available_without_installation_and_immutable() {
    let dir = TestDir::new("windows-builtins");
    let host = PublicPluginHost::current(PublicPlatform::Windows);
    let load = || {
        PublicPluginManager::load(
            dir.path(),
            host,
            [],
            Arc::new(MessageCenterService::load(dir.path())),
            &crate::settings::Settings::default(),
        )
        .unwrap()
    };
    let manager = load();
    let inventory = manager.inventory().unwrap();
    assert_eq!(inventory.items.len(), 2);
    assert!(inventory.items.iter().all(|item| item.source == "builtin"
        && item.installation_directory.is_none()
        && item.enabled));
    assert_eq!(manager.selection_translation_authority(), None);
    let id = "com.uipilot.translate";
    assert!(manager
        .image_commands("")
        .unwrap()
        .iter()
        .any(|(entry, reason)| entry.plugin_id == "com.uipilot.ocr"
            && entry.command_id == "default"
            && reason.is_none()));
    let translate_receives = |manager: &PublicPluginManager| {
        manager.share_catalog().unwrap().iter().any(|receiver| {
            receiver.plugin_id == id
                && receiver.command_id == "default"
                && receiver.receiver_id == "translate"
                && receiver.max_bytes == 8192
                && receiver.disabled_reason.is_none()
        })
    };
    assert!(translate_receives(&manager));
    let bundle = manager.bundles.confirmed_bundle(id).unwrap().unwrap();
    assert!(bundle
        .runtime
        .resources
        .contains_key("dist/panel-capabilities.js"));
    assert!(bundle.runtime.manifest.translation_panel_compatible());
    assert!(bundle
        .config
        .permission_grants
        .contains(&PublicPermission::CredentialsYoudaoTranslation));
    assert!(!bundle
        .runtime
        .manifest
        .permissions
        .contains(&PublicPermission::CredentialsBaiduOcr));
    let now = Instant::now();
    write_discovery_package(&dir.source(), id, "fixture", "fixture", "fixture");
    assert!(matches!(
        manager.prepare("main", source(&dir.source()), now),
        Err(PublicPluginManagementError::PermissionDenied)
    ));
    assert!(matches!(
        manager.begin_uninstall(id, false),
        Err(PublicPluginManagementError::PermissionDenied)
    ));
    manager.rename_command(id, "default", Some("tr")).unwrap();
    manager.set_favorite(id, true).unwrap();
    manager
        .set_enabled_with_readiness(id, false, |_| true)
        .unwrap();
    assert!(!translate_receives(&manager));
    let saved = manager.inventory().unwrap();
    drop(manager);
    let manager = load();
    assert_eq!(manager.inventory().unwrap(), saved);
    manager
        .set_enabled_with_readiness(id, true, |_| true)
        .unwrap();
    assert!(manager.bundles.confirmed_bundle(id).unwrap().is_some());
    assert!(translate_receives(&manager));
}

#[test]
fn windows_builtins_preserve_existing_commands_on_takeover_conflicts() {
    let dir = TestDir::new("windows-builtin-name-conflicts");
    let host = PublicPluginHost::current(PublicPlatform::Windows);
    let legacy = manager(&dir);
    write_discovery_package(
        &dir.source(),
        "org.example.reader",
        "Reader",
        "ocr",
        "Reader",
    );
    install_discovery_package(&legacy, &dir.source(), Instant::now());
    drop(legacy);
    let mut settings = crate::settings::Settings::default();
    settings.builtin_names.insert(
        crate::settings::ManagedBuiltinFeature::Screenshot,
        "builtin-ocr".into(),
    );
    let load = || {
        PublicPluginManager::load(
            dir.path(),
            host,
            ["translate".into()],
            Arc::new(MessageCenterService::load(dir.path())),
            &settings,
        )
        .unwrap()
    };
    let manager = load();
    let snapshot = manager.inventory().unwrap();
    for (id, alias) in [
        ("com.uipilot.translate", "builtin-translate"),
        ("com.uipilot.ocr", "builtin-ocr-2"),
    ] {
        let item = snapshot
            .items
            .iter()
            .find(|item| item.plugin_id == id)
            .unwrap();
        assert!(!item.enabled);
        assert_eq!(item.fault, Some(PublicPluginFault::CommandNameConflict));
        assert_eq!(item.commands[0].effective_name, alias);
    }
    let reader = snapshot
        .items
        .iter()
        .find(|item| item.plugin_id == "org.example.reader")
        .unwrap();
    assert!(reader.enabled);
    assert_eq!(reader.commands[0].effective_name, "ocr");
    drop(manager);
    let manager = load();
    assert_eq!(manager.inventory().unwrap(), snapshot);
    manager
        .rename_command("com.uipilot.ocr", "default", Some("read-image"))
        .unwrap();
    manager
        .set_enabled_with_readiness("com.uipilot.ocr", true, |_| true)
        .unwrap();
    assert!(manager
        .state
        .config("com.uipilot.ocr")
        .unwrap()
        .unwrap()
        .fault
        .is_none());
}

#[test]
fn windows_builtins_retry_failed_persistence_before_publishing() {
    let dir = TestDir::new("windows-builtin-retry");
    let host = PublicPluginHost::current(PublicPlatform::Windows);
    let load = || {
        PublicPluginManager::load(
            dir.path(),
            host,
            [],
            Arc::new(MessageCenterService::load(dir.path())),
            &crate::settings::Settings::default(),
        )
        .unwrap()
    };
    let state_root = dir.path().join("public-plugins/state");
    fs::create_dir_all(&state_root).unwrap();
    let obstacle = state_root.join("com.uipilot.ocr");
    fs::write(&obstacle, b"existing file").unwrap();
    let manager = load();
    let first = manager.builtin_inventory().unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(first.items[0].plugin_id, "com.uipilot.translate");
    assert!(manager.bundles.bundle("com.uipilot.ocr").unwrap().is_none());
    drop(manager);
    fs::remove_file(obstacle).unwrap();
    let manager = load();
    let retry = manager.builtin_inventory().unwrap();
    assert_eq!(retry.items.len(), 2);
    assert!(retry.items.contains(&first.items[0]));
}

#[test]
fn windows_builtins_take_over_legacy_state_and_retain_package_directories() {
    let dir = TestDir::new("windows-builtins-legacy");
    let host = PublicPluginHost::current(PublicPlatform::Windows);
    let id = "com.uipilot.translate";
    let legacy = manager(&dir);
    let canonical = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../examples/public-plugins/com.uipilot.translate/package");
    let now = Instant::now();
    let preview = legacy.prepare("main", source(&canonical), now).unwrap();
    legacy
        .commit_with_readiness(
            "main",
            &preview.token,
            preview.permissions.iter().copied().collect(),
            now,
            |_| true,
        )
        .unwrap();
    legacy
        .set_network_access_with_effects(id, false, None, &mut ManagementEffects::default())
        .unwrap();
    legacy
        .set_permission_access_with_effects(
            id,
            PublicPermission::SelectionRead,
            true,
            &legacy.inventory().unwrap().revision,
            &mut ManagementEffects::default(),
        )
        .unwrap();
    legacy
        .rename_command(id, "default", Some("legacy"))
        .unwrap();
    legacy.set_favorite(id, true).unwrap();
    legacy
        .set_enabled_with_readiness(id, false, |_| true)
        .unwrap();
    let scope = PluginDataScope::new(id).unwrap();
    let preferences =
        json!({"sourceLanguage": "en", "targetLanguage": "fr", "providerId": "youdao"});
    legacy
        .storage
        .set(&scope, id, "translate.preferences.v1", preferences.clone())
        .unwrap();
    let original = legacy.inventory().unwrap().items.remove(0);
    let legacy_runtime =
        Path::new(original.installation_directory.as_ref().unwrap()).join("dist/runtime.js");
    package::make_file_writable(&legacy_runtime);
    fs::write(&legacy_runtime, "/* legacy fixture */").unwrap();
    drop(legacy);
    let manager = PublicPluginManager::load(
        dir.path(),
        host,
        [],
        Arc::new(MessageCenterService::load(dir.path())),
        &crate::settings::Settings::default(),
    )
    .unwrap();
    let migrated = manager
        .inventory()
        .unwrap()
        .items
        .into_iter()
        .find(|item| item.plugin_id == id)
        .unwrap();
    assert_eq!(migrated.commands, original.commands);
    assert!(!migrated.enabled);
    assert!(Path::new(original.installation_directory.as_ref().unwrap()).is_dir());
    assert!(migrated.generation > original.generation);
    assert_eq!(
        manager
            .storage
            .get(&scope, id, "translate.preferences.v1")
            .unwrap(),
        Some(preferences)
    );
    assert_eq!(fs::read(&legacy_runtime).unwrap(), b"/* legacy fixture */");

    assert_eq!(manager.selection_translation_authority(), None);
    manager
        .set_enabled_with_readiness(id, true, |_| true)
        .unwrap();
    assert!(manager.selection_translation_authority().is_some());
    let runtime = manager.bundles.confirmed_bundle(id).unwrap().unwrap();
    assert_ne!(
        runtime.runtime.resources["dist/runtime.js"].bytes,
        b"/* legacy fixture */"
    );
    let config = manager.state.config(id).unwrap().unwrap();
    assert!(!config
        .permission_grants
        .contains(&PublicPermission::CredentialsYoudaoTranslation));
    assert!(!config
        .permission_grants
        .contains(&PublicPermission::NetworkHttps));
}

#[test]
fn windows_builtins_keep_verified_legacy_owner_until_takeover_commits() {
    let dir = TestDir::new("windows-builtin-legacy-retry");
    let id = "com.uipilot.translate";
    let legacy = manager(&dir);
    let canonical = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../examples/public-plugins/com.uipilot.translate/package");
    let now = Instant::now();
    let preview = legacy.prepare("main", source(&canonical), now).unwrap();
    legacy
        .commit_with_readiness(
            "main",
            &preview.token,
            preview.permissions.iter().copied().collect(),
            now,
            |_| true,
        )
        .unwrap();
    for permission in [
        PublicPermission::SelectionRead,
        PublicPermission::CredentialsYoudaoTranslation,
    ] {
        legacy
            .set_permission_access_with_effects(
                id,
                permission,
                true,
                &legacy.inventory().unwrap().revision,
                &mut ManagementEffects::default(),
            )
            .unwrap();
    }
    let config = legacy.state.config(id).unwrap().unwrap();
    assert!(config
        .permission_grants
        .contains(&PublicPermission::NetworkHttps));
    assert!(config
        .permission_grants
        .contains(&PublicPermission::CredentialsYoudaoTranslation));
    assert!(legacy.selection_translation_authority().is_some());
    let previous = legacy.public_inventory().unwrap().items.remove(0);
    drop(legacy);
    let backup = dir
        .path()
        .join("public-plugins/state")
        .join(id)
        .join("state.json.backup");
    fs::remove_file(&backup).unwrap();
    fs::create_dir(&backup).unwrap();
    let load = || {
        PublicPluginManager::load(
            dir.path(),
            PublicPluginHost::current(PublicPlatform::Windows),
            [],
            Arc::new(MessageCenterService::load(dir.path())),
            &crate::settings::Settings::default(),
        )
        .unwrap()
    };
    let manager = load();
    assert!(!manager.is_builtin(id));
    assert_eq!(manager.public_inventory().unwrap().items, [previous]);
    assert!(manager
        .command_suggestions("translate")
        .unwrap()
        .iter()
        .any(|row| row.plugin_id == id && !row.builtin));
    assert!(manager.is_builtin("com.uipilot.ocr"));
    let legacy_bundle = manager.bundles.confirmed_bundle(id).unwrap().unwrap();
    assert_eq!(legacy_bundle.config, config);
    assert!(manager.selection_translation_authority().is_some());
    assert!(matches!(
        manager.prepare("main", source(&canonical), Instant::now()),
        Err(PublicPluginManagementError::PermissionDenied)
    ));
    drop(manager);
    fs::remove_dir(backup).unwrap();
    let recovered = load();
    assert!(recovered.is_builtin(id));
    let migrated = recovered.state.config(id).unwrap().unwrap();
    assert_eq!(migrated.permission_grants, config.permission_grants);
    assert_eq!(
        migrated.network_https_hosts_grant,
        config.network_https_hosts_grant
    );
    assert!(recovered.selection_translation_authority().is_some());
    assert!(recovered.public_inventory().unwrap().items.is_empty());
    assert_eq!(recovered.builtin_inventory().unwrap().items.len(), 2);
}
