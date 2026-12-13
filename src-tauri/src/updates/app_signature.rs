use serde_json::Value;
use tauri::{AppHandle, Runtime};
use tauri_plugin_updater::{Update, UpdaterExt};

fn restore<R: Runtime>(
    app: &AppHandle<R>,
    public_key: &str,
    raw_json: &Value,
    repository: &str,
    before_exit: impl Fn() + Send + Sync + 'static,
) -> Result<Option<Update>, String> {
    // UpdaterBuilder requires an endpoint even for offline restore. It never
    // fetches this URL here. Host transport owns all remote I/O.
    let endpoint = format!(
        "https://github.com/{repository}/releases/latest/download/{}",
        super::APP_FEED
    );
    let updater = app
        .updater_builder()
        .pubkey(public_key)
        .target(super::PLATFORM)
        .clear_installer_args()
        .restart_after_install(true)
        .on_before_exit(before_exit)
        .endpoints(vec![endpoint.parse().map_err(|_| "无效的更新配置")?])
        .and_then(|builder| builder.build())
        .map_err(|_| "无法初始化更新校验")?;
    if !super::SUPPORTED
        || !raw_json["platforms"][super::PLATFORM].is_object()
        || raw_json.get("url").is_some()
        || raw_json.get("signature").is_some()
    {
        return Err("主程序更新平台不匹配".into());
    }
    // restore_update forcibly requires the signed version. None is the
    // comparator's no-upgrade outcome, using app.package_info().version.
    updater
        .restore_update(raw_json.clone())
        .map_err(|_| "主程序更新清单无效".into())
}

pub(super) fn verified(
    app: &AppHandle,
    public_key: &str,
    raw_json: &Value,
    bytes: &[u8],
    before_exit: impl Fn() + Send + Sync + 'static,
) -> Result<Update, String> {
    let repo = option_env!("UIPILOT_APP_RELEASE_REPO")
        .filter(|s| !s.is_empty())
        .ok_or("未配置更新仓库")?;
    let update = restore(app, public_key, raw_json, repo, before_exit)?
        .ok_or("该版本不高于当前主程序版本")?;
    update
        .verify(bytes)
        .map_err(|_| "主程序签名或版本校验失败")?;
    Ok(update)
}

pub(super) fn verify(
    app: &AppHandle,
    public_key: &str,
    raw_json: &Value,
    bytes: &[u8],
) -> Result<(), String> {
    verified(app, public_key, raw_json, bytes, || {}).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};
    use tauri::test::{mock_builder, mock_context, noop_assets};

    #[test]
    fn restores_cli_signatures_offline_in_a_separate_process() {
        let root = std::env::temp_dir().join(format!("uipilot-signing-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let status = Command::new(if cfg!(windows) { "python" } else { "python3" })
            .arg(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../scripts/test_update_signing.py"
            ))
            .arg("--fixture")
            .arg(&root)
            .status()
            .unwrap();
        assert!(status.success());
        let read = |name: &str| {
            fs::read_to_string(root.join(name))
                .unwrap()
                .trim()
                .to_owned()
        };
        let public = read("test.key.pub");
        let other = read("other.key.pub");
        let mut manifest: Value = serde_json::from_str(&read("latest.json")).unwrap();
        let platform = super::super::PLATFORM;
        if cfg!(target_os = "macos") {
            let entry = manifest["platforms"]
                .as_object_mut()
                .unwrap()
                .remove("windows-x86_64")
                .unwrap();
            manifest["platforms"][platform] = entry;
        }
        let legacy = read("legacy.bin.sig");
        let bytes = fs::read(root.join("sample.bin")).unwrap();
        fs::remove_dir_all(root).unwrap();

        // No updater HTTP request, actual window or installation.
        let mut context = mock_context(noop_assets());
        context.config_mut().plugins.0.insert(
            "updater".into(),
            serde_json::json!({"pubkey": "", "requireSignedVersion": true}),
        );
        let host = mock_builder()
            .plugin(tauri_plugin_updater::Builder::new().build())
            .build(context)
            .unwrap();
        let app = host.handle();
        let check = |key: &str, raw: &Value, data: &[u8]| {
            restore(app, key, raw, "uipilot-test/app", || {})
                .unwrap()
                .unwrap()
                .verify(data)
        };
        check(&public, &manifest, &bytes).unwrap();
        assert!(check(&other, &manifest, &bytes).is_err());
        assert!(check(&public, &manifest, b"changed").is_err());
        manifest["version"] = "300.2.2".into();
        assert!(check(&public, &manifest, &bytes).is_err());
        manifest["version"] = "300.2.1".into();
        manifest["platforms"][platform]["signature"] = legacy.into();
        assert!(check(&public, &manifest, &bytes).is_err());
        for version in ["0.0.0".to_owned(), app.package_info().version.to_string()] {
            manifest["version"] = version.into();
            assert!(restore(app, &public, &manifest, "uipilot-test/app", || {})
                .unwrap()
                .is_none());
        }
    }
}
