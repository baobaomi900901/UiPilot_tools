// These historical inputs are embedded so the portable native runner needs no repository checkout.
use super::*;

pub(super) fn exercise(candidate: &Path, id: &str) {
    let root = TestRoot::new("desktop-business-upgrade");
    let platform = PublicPluginHost::current(PublicPlatform::Windows);
    let previous: Option<(&[u8], bool)> = match id {
        "com.uipilot.clipboard-history" => Some((include_bytes!("../../tests/fixtures/launcher-local-qa/com.uipilot.clipboard-history-1.2.1-mac-qa.uipilot-plugin"), true)),
        "com.uipilot.pomodoro" => Some((include_bytes!("../../tests/fixtures/launcher-local-qa/pomodoro-1.2.0-local-qa.uipilot-plugin"), true)),
        "com.uipilot.translate" => Some((include_bytes!("../../../artifacts/sharing-delivery/com.uipilot.translate-1.5.0.uipilot-plugin"), false)),
        "com.uipilot.ocr" => Some((include_bytes!("../../../artifacts/sharing-delivery/com.uipilot.ocr-1.1.0.uipilot-plugin"), false)),
        "com.uipilot.notes" => None,
        _ => panic!("unexpected business ID"),
    };
    let previous_source = if let Some((bytes, restore_windows_declaration)) = previous {
        let archive = root.0.join("previous.uipilot-plugin");
        fs::write(&archive, bytes).unwrap();
        if restore_windows_declaration {
            // The frozen QA archive contains the prior release assets; its single
            // difference from that release was the additional Mac platform declaration.
            let dir = root.0.join("prior-windows-source");
            zip::ZipArchive::new(std::io::Cursor::new(bytes))
                .unwrap()
                .extract(&dir)
                .unwrap();
            let path = dir.join("plugin.json");
            let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            manifest["supportedPlatforms"] = json!(["windows"]);
            fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
            PublicPluginInstallSource::DevelopmentDirectory { path: dir }
        } else {
            PublicPluginInstallSource::Archive { path: archive }
        }
    } else {
        PublicPluginInstallSource::Archive {
            path: candidate.to_owned(),
        }
    };

    let app_data = root.0.join("app-data");
    let manager = PublicPluginManager::load_package_fixture(
        &app_data,
        platform,
        [],
        Arc::new(MessageCenterService::load(&app_data)),
    )
    .unwrap();
    let install = |source| manager.prepare("main", source, Instant::now()).unwrap();
    let previous = install(previous_source);
    manager
        .commit_with_readiness(
            "main",
            &previous.token,
            previous.permissions.iter().copied().collect(),
            Instant::now(),
            |_| true,
        )
        .unwrap();
    let name = format!("saved-{}", id.rsplit('.').next().unwrap());
    manager.rename_command(id, "default", Some(&name)).unwrap();
    manager.set_favorite(id, true).unwrap();
    let grant = match id {
        "com.uipilot.clipboard-history" => PublicPermission::ClipboardHistoryCopy,
        "com.uipilot.pomodoro" => PublicPermission::NotificationsPublish,
        "com.uipilot.ocr" => PublicPermission::ClipboardWrite,
        "com.uipilot.translate" => PublicPermission::SpeechSpeak,
        _ => PublicPermission::UiPanel,
    };
    manager
        .set_permission_access_with_effects(
            id,
            grant,
            false,
            &manager.inventory().unwrap().revision,
            &mut super::super::activation::ManagementEffects::default(),
        )
        .unwrap();
    let configured = manager.inventory().unwrap().items.pop().unwrap();
    let reopen = || {
        install(PublicPluginInstallSource::Archive {
            path: candidate.to_owned(),
        })
    };
    let preview = reopen();
    assert_eq!(
        preview.previous_version.as_deref(),
        Some(previous.version.as_str())
    );
    manager
        .cancel("main", &preview.token, Instant::now())
        .unwrap();
    assert_eq!(manager.inventory().unwrap().items, [configured.clone()]);
    let updated = reopen();
    let paste = PublicPermission::ClipboardHistoryPaste;
    let additions: Vec<_> = updated.permissions.iter()
        .filter(|permission| !previous.permissions.contains(permission))
        .copied()
        .collect();
    if id == "com.uipilot.clipboard-history" {
        assert_eq!(additions, [paste]);
    } else {
        assert!(additions.is_empty());
    }
    manager
        .commit_with_readiness(
            "main",
            &updated.token,
            updated.permissions.iter().copied().collect(),
            Instant::now(),
            |_| true,
        )
        .unwrap();
    let row = manager.inventory().unwrap().items.pop().unwrap();
    assert_eq!(row.version, updated.version);
    assert_eq!(
        row.commands[0].name_override.as_deref(),
        Some(name.as_str())
    );
    assert!(row.commands[0].favorite);
    for before in &configured.permissions {
        assert!(row.permissions.contains(before));
    }
    assert_eq!(row.permissions.len(), configured.permissions.len() + additions.len());
    for added in &additions {
        assert!(row.permissions.iter().any(|p| p.permission == *added && p.granted));
    }
    assert_eq!(row.settings, configured.settings);
    println!(
        "{id} {} -> {}, saved command, favorite and existing grants retained, {} new permissions accepted",
        previous.version,
        row.version,
        additions.len()
    );
}
