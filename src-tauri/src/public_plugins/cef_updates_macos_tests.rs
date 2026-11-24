//! Generates fixed first-update wire fixtures through the actual document owners.
use super::super::{
    panel_document_macos::PanelDocuments,
    request_contract::{PluginInvocationTheme, PluginRequestContext},
    storage::{PluginStorageStore, WindowStorage},
    webview_audio_guard::{
        complete_bootstrap, NativeNavigation, WebViewGuardAuthority, WebViewGuardError,
        WebViewGuardOwner,
    },
    window_document_macos::{WindowDocuments, WindowUpdate},
};
use super::{PanelContent, VerifiedPackage, WindowContent};
use serde_json::json;
use std::{path::Path, sync::Arc};

struct TestNavigation;
impl NativeNavigation for TestNavigation {
    fn navigate(&mut self) -> Result<(), WebViewGuardError> {
        Ok(())
    }
}

pub(super) fn updates(package: &VerifiedPackage, panel: bool, root: &Path) {
    let authority = Arc::new(WebViewGuardAuthority::default());
    let mut panels = PanelDocuments::default();
    let mut windows = WindowDocuments::default();
    for epoch in 1..=2 {
        let plugin_id = package.manifest().plugin_id.clone();
        let guard = authority
            .issue(WebViewGuardOwner::Content {
                label: "cef-qa".into(),
                plugin_id: plugin_id.clone(),
                session_generation: epoch,
            })
            .unwrap();
        complete_bootstrap(&authority, &guard, &mut TestNavigation).unwrap();
        let theme = if epoch == 1 {
            PluginInvocationTheme::Light
        } else {
            PluginInvocationTheme::Dark
        };
        let invoked_at = format!("2026-11-{}T00:10:00+08:00", 24 + epoch);
        let req = PluginRequestContext {
            plugin_id: plugin_id.clone(),
            plugin_generation: 1,
            request_id: format!(
                "public-request-{:016x}",
                (if panel { 0x10 } else { 0x20 }) + epoch
            ),
        };
        let dto = if panel {
            let doc = panels
                .attach(
                    PanelContent::from_installed(package).unwrap(),
                    epoch,
                    1,
                    1,
                    authority.clone(),
                    guard,
                )
                .unwrap();
            let input = format!("验收{epoch}");
            let data = json!({"ok":true,"filter":input,"templates":[{"id":format!("template-{epoch}"),
                "revision":epoch,"title":format!("{input} 预设")}]});
            assert!(panels.queue_update(&doc, &req, input, theme, invoked_at, data));
            assert!(panels.take_update(&doc).is_none());
            assert!(panels.key_receiver(&doc) && panels.ready(&doc));
            let dto = panels.take_update(&doc).unwrap();
            assert!(panels.acknowledge(&doc, &epoch.to_string(), &req.request_id));
            panels.close();
            assert!(!panels.acknowledge(&doc, &epoch.to_string(), &req.request_id));
            serde_json::to_value(dto).unwrap()
        } else {
            use std::os::unix::fs::DirBuilderExt;
            let storage_root = root.join(format!("store-{epoch}"));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&storage_root)
                .unwrap();
            let storage =
                Arc::new(PluginStorageStore::load(&storage_root, Default::default()).unwrap());
            let storage = WindowStorage::new(storage, &plugin_id, 1, epoch).unwrap();
            let input = format!("Mac原页 {epoch} 井🧪");
            let data = json!({"returnText":format!("{input} {}",&invoked_at[..10])});
            let update = WindowUpdate {
                request_id: req.request_id.clone(),
                input,
                platform: "macos",
                theme,
                invoked_at,
                instance_number: 1,
                data,
            };
            let doc = windows
                .attach(
                    WindowContent::from_installed(package, false, false, 1).unwrap(),
                    storage,
                    req.clone(),
                    1,
                    epoch,
                    authority.clone(),
                    guard,
                    update,
                )
                .unwrap();
            let dto = doc.take().unwrap();
            assert!(doc.acknowledge(&req.request_id));
            windows.close();
            assert!(!doc.acknowledge(&req.request_id));
            serde_json::to_value(dto).unwrap()
        };
        println!(
            "CEF_UPDATE {}",
            json!({"panel":panel,"epoch":epoch,"update":dto})
        );
    }
}
