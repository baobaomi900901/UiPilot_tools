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

// The Window SDK harness replays the DTOs produced here in its two CEF documents.
pub(super) fn demo_window_updates(package: &VerifiedPackage, root: &Path) {
    use crate::public_plugins::{
        launcher_runtime_macos::LauncherRuntime, management_macos::ManagementState,
        notifications_macos::Notifications,
    };
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    let host = Arc::new(ManagementState::default());
    let delivered = Arc::new(Mutex::new(Vec::new()));
    let sink = delivered.clone();
    let notices = Notifications::new(Arc::new(crate::macos_messages::Messages::load(root)),
        move |_, _, content| sink.lock().unwrap().push(content.to_owned()));
    assert!(host.notifications.set(notices.clone()).is_ok());
    host.with(root, |manager| { manager.seed_candidate_panel(package.clone()); Ok(()) }).unwrap();
    let registry = crate::result_registry::ResultRegistries::default().main().clone();
    let runtime = LauncherRuntime::local_service_with_registry(host.clone(), registry.clone(), Duration::from_secs(30));
    let plugin = &package.manifest().plugin_id;
    use super::super::{
        launcher_runtime_macos::{Route, panel::{WindowInitialization, transfer::{ReservedWindow, WindowRenderer, WindowTransfers}}},
        panel_native_macos::window::WindowDestination,
        webview_audio_guard::WebViewGuardHandle, window_document_macos::WindowDocument,
    };
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    #[derive(Default)]
    struct Sink {
        ready: AtomicBool,
        session: AtomicU64,
        current: Mutex<Option<Arc<WindowDocument>>>,
    }
    struct View {
        sink: Arc<Sink>, session: u64, authority: Arc<WebViewGuardAuthority>,
        guard: WebViewGuardHandle, destination: WindowDestination, _alive: Arc<()>,
    }
    impl ReservedWindow for View {
        fn destination(&self) -> &WindowDestination { &self.destination }
        fn present(self: Box<Self>, init: WindowInitialization) -> bool {
            let Some(doc) = init.attach(self.session, self.authority, self.guard) else { return false };
            self.sink.current.lock().unwrap().replace(doc);
            true
        }
    }
    struct Renderer(Arc<Sink>);
    impl WindowRenderer for Renderer {
        fn ready(&self) -> bool { self.0.ready.load(Ordering::Acquire) }
        fn reserve(&self, plugin: &str, _: u8) -> Option<Box<dyn ReservedWindow>> {
            let session = self.0.session.fetch_add(1, Ordering::AcqRel) + 1;
            let authority = Arc::new(WebViewGuardAuthority::default());
            let guard = authority.issue(WebViewGuardOwner::Content {
                label: "cef-demo-window".into(), plugin_id: plugin.into(), session_generation: session,
            }).unwrap();
            complete_bootstrap(&authority, &guard, &mut TestNavigation).unwrap();
            let alive = Arc::new(());
            let destination = WindowDestination::for_test(authority.clone(), guard.clone(), session, &alive);
            Some(Box::new(View { sink: self.0.clone(), session, authority, guard, destination, _alive: alive }))
        }
    }
    let sink = Arc::new(Sink::default());
    let transfers = WindowTransfers::new(Arc::new(Renderer(sink.clone())));
    let mut seq = 0;
    for epoch in 1..=2 {
        // First attempt: even a valid installed Window cannot execute before the backend is ready.
        let invocation: u64 = epoch;
        registry.on_show(invocation.to_string());
        runtime.begin_invocation(invocation);
        let input = format!("窗口 {epoch} 🧪");
        let query = format!("/demo-win {input}");
        let theme = if epoch == 1 { PluginInvocationTheme::Light } else { PluginInvocationTheme::Dark };
        let mut route = || {
            seq += 1;
            let Route::Window(ticket) = runtime.route(root, invocation, seq, &query, theme, true, None).unwrap()
                else { panic!("expected installed Window route") };
            ticket
        };
        sink.ready.store(false, Ordering::Release);
        assert!(transfers.prepare(&runtime, root, invocation, route()).is_none());
        notices.deliver_due(Instant::now() + Duration::from_secs(11));
        assert_eq!(delivered.lock().unwrap().len(), (epoch-1) as usize);
        sink.ready.store(true, Ordering::Release);
        let (_, rows) = host.launcher_surface_catalog(root, &query, true, false, transfers.ready()).unwrap();
        assert!(matches!(&rows[0].activation, crate::model::LauncherResultActivation::WindowActivation{plugin_id, initial_argument, ..} if plugin_id==plugin && initial_argument==&input));
        let response = transfers.prepare(&runtime, root, invocation, route()).unwrap();
        let token = response.window_transfer_token.unwrap();
        assert!(!transfers.commit(invocation, "wrong-token"));
        assert!(transfers.commit(invocation, &token));
        assert!(!transfers.commit(invocation, &token));
        let doc = sink.current.lock().unwrap().take().unwrap();
        let update = doc.take().unwrap();
        notices.deliver_due(Instant::now() + Duration::from_secs(11));
        let records = delivered.lock().unwrap();
        assert_eq!(records.len(), epoch as usize);
        assert_eq!(update.data["returnText"], records.last().unwrap().as_str());
        assert!(update.data["returnText"].as_str().unwrap().starts_with(&input));
        assert!(doc.acknowledge(&update.request_id));
        doc.close();
        assert!(!doc.acknowledge(&update.request_id));
        println!("CEF_UPDATE {}", json!({"panel":false, "epoch":epoch, "update":update}));
    }
}
