//! Run via scripts/verify-macos-plugin-archives.mjs against its exact CLI artifacts.
use super::*;
use crate::public_plugins::manifest::PublicPermission;
use crate::result_registry::RegistryError;
use std::collections::BTreeMap;

fn fixture_path(variable: &str) -> PathBuf {
    let path =
        PathBuf::from(std::env::var_os(variable).expect("run the archive verification script"));
    assert!(path.is_absolute());
    path
}

enum ArchiveEvidence {
    Process(Arc<QuickJsProbe>),
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    Service(Arc<Mutex<Option<usize>>>),
}
impl ArchiveEvidence {
    fn transport() -> (Self, Arc<dyn RuntimeTransport>) {
        #[cfg(feature = "macos-plugin-runtime-acceptance")]
        if std::env::var_os("UIPILOT_ARCHIVE_TEST_SERVICE_ABI").as_deref() == Some(std::ffi::OsStr::new("1")) {
            let evidence = Arc::new(Mutex::new(None));
            let copy = evidence.clone();
            let transport = Fake(move |input, cancel| {
                let (response, calls) = xpc::test_engine_port_measured(input, cancel)?;
                *copy.lock().unwrap() = Some(calls);
                Ok(response)
            });
            return (Self::Service(evidence), Arc::new(transport));
        }
        let probe = QuickJsProbe::new(None);
        (Self::Process(probe.clone()), probe)
    }
    fn assert_calls(&self, calls: Option<usize>) {
        match self {
            Self::Process(probe) => if let Some(expected) = calls {
                let report = probe.take_report();
                assert_eq!((report.data_calls, report.replies), (expected, expected));
            } else { assert!(probe.report.lock().unwrap().is_none()); },
            #[cfg(feature = "macos-plugin-runtime-acceptance")]
            Self::Service(replies) => assert_eq!(replies.lock().unwrap().take(), calls),
        }
    }
}

struct ArchiveHost {
    root: PathBuf,
    state: Arc<ManagementState>,
    runtime: Arc<LauncherRuntime>,
    registry: ResultRegistry,
    probe: ArchiveEvidence,
}

impl ArchiveHost {
    fn new(root: PathBuf) -> Self {
        let state = Arc::new(ManagementState::default());
        let registry = registry();
        let (probe, transport) = ArchiveEvidence::transport();
        let runtime = LauncherRuntime::with_transport(
            state.clone(),
            registry.clone(),
            transport,
            Duration::from_secs(5),
        );
        start(&runtime, &registry);
        Self {
            root,
            state,
            runtime,
            registry,
            probe,
        }
    }

    fn install(&self, name: &str, expected_id: &str, expected_version: &str) {
        let path =
            fixture_path("UIPILOT_ARCHIVE_TEST_INPUT").join(format!("{name}.uipilot-plugin"));
        self.state
            .with(&self.root, |manager| {
                let revision = manager.list()?.revision;
                let selection = manager.reserve(SourceKind::Archive, &revision)?;
                let preview = manager
                    .selected(selection, Some(&path))?
                    .expect("selected archive");
                assert_eq!(preview.plugin.plugin_id, expected_id);
                assert_eq!(preview.plugin.version, expected_version);
                manager.commit(
                    &preview.token,
                    &preview.expected_revision,
                    preview.required_permissions,
                )?;
                Ok(())
            })
            .unwrap();
    }

    fn save(&self, plugin: &str, values: BTreeMap<String, Value>) {
        self.state
            .with(&self.root, |manager| {
                let revision = manager.list()?.revision;
                manager.settings(plugin, &values, &revision)?;
                Ok(())
            })
            .unwrap();
    }

    fn query(&self, sequence: u64, query: &str, submit: bool) -> Result<Route, Error> {
        launch(&self.runtime, &self.root, sequence, query, submit)
    }

    fn run(&self, sequence: u64, query: &str, submit: bool, data_calls: usize) -> SearchResponse {
        let Route::Published(response) = self.query(sequence, query, submit).unwrap() else {
            panic!("expected a published result for {query}")
        };
        self.probe.assert_calls(Some(data_calls));
        response
    }

    fn close(self) {
        drain(&self.runtime, &self.state);
    }
}

fn assert_saved_settings(response: &SearchResponse, version: &str) {
    assert_eq!(response.items.len(), 1);
    assert_eq!(response.items[0].title, "【中文 HELLO × 3】");
    assert_eq!(
        response.items[0].subtitle.as_deref(),
        Some(format!("uppercase=true · style=boxed · build {version}").as_str())
    );
}

#[test]
#[ignore = "requires CLI archives and a signed diagnostic helper"]
fn seed_settings() {
    let path = fixture_path("UIPILOT_ARCHIVE_TEST_SETTINGS_ROOT");
    fs::create_dir(&path).expect("settings fixture must be new");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let host = ArchiveHost::new(path);
    host.install("demo-settings", ID, "1.0.0");
    host.save(
        ID,
        BTreeMap::from([
            ("greeting".into(), json!("中文 hello")),
            ("count".into(), json!(3)),
            ("uppercase".into(), json!(true)),
            ("style".into(), json!("boxed")),
        ]),
    );
    assert_saved_settings(&host.run(1, "/settings-demo", true, 4), "1.0.0");
    host.close();
}

#[test]
#[ignore = "requires CLI archives, the persisted seed and a signed diagnostic helper"]
fn settings_reopen_and_upgrade_keep_saved_values() {
    let host = ArchiveHost::new(fixture_path("UIPILOT_ARCHIVE_TEST_SETTINGS_ROOT"));
    let restored = host.run(1, "/settings-demo", true, 4);
    assert_saved_settings(&restored, "1.0.0");
    host.install("demo-settings-upgrade", ID, "1.0.1");
    assert_eq!(
        host.registry
            .resolve(&restored.request_id, &restored.items[0].result_id),
        Err(RegistryError::StaleRequest)
    );
    assert_saved_settings(&host.run(2, "/settings-demo", true, 4), "1.0.1");
    host.close();
}

#[test]
#[ignore = "requires CLI archives and a signed diagnostic helper"]
fn multi_archive_dispatches_live_and_submit_with_shared_storage() {
    let temp = Temp::new();
    let host = ArchiveHost::new(temp.0.clone());
    host.install("demo-multi", "com.uipilot.demo-multi", "1.0.0");
    host.save(
        "com.uipilot.demo-multi",
        BTreeMap::from([("prefix".into(), json!("[验收] "))]),
    );
    let Route::Published(preview) = host.query(1, "/demo-lower MiXeD", false).unwrap() else {
        panic!("expected submit hint")
    };
    assert_eq!(preview.command_hint.as_deref(), Some("Enter text"));
    host.probe.assert_calls(None);
    let upper = host.run(2, "/demo-upper MiXeD", false, 4);
    assert_eq!(upper.items[0].title, "[验收] MIXED");
    assert_eq!(
        upper.items[0].subtitle.as_deref(),
        Some("Shared invocation 1")
    );
    let lower = host.run(3, "/demo-lower MiXeD", true, 4);
    assert_eq!(lower.items[0].title, "[验收] mixed");
    assert_eq!(
        lower.items[0].subtitle.as_deref(),
        Some("Shared invocation 2")
    );
    assert_eq!(lower.main_result_command.unwrap().command_id, "lower");
    host.state.with(&host.root, |manager| {
        let revision = manager.list()?.revision;
        manager.command_preference("com.uipilot.demo-multi", "upper",
            crate::public_plugins::management_macos::CommandPreference {
                hotkey: None,
                name_override: Some("mac-upper".into()), favorite: true,
            }, &revision)?;
        Ok(())
    }).unwrap();
    assert!(matches!(host.query(4, "/demo-upper MiXeD", false), Ok(Route::NotHandled)));
    let upper = host.run(5, "/mac-upper MiXeD", false, 4);
    assert_eq!(upper.items[0].title, "[验收] MIXED");
    assert!(upper.main_result_command.is_none(), "live commands do not publish submit-only context");
    host.close();
    let reopened = ArchiveHost::new(temp.0.clone());
    reopened.state.with(&reopened.root, |manager| {
        let snapshot = manager.list()?;
        let commands = &snapshot.plugins[0].commands;
        assert!(commands.iter().any(|c| c.id == "upper" && c.name == "mac-upper" && c.favorite));
        assert!(commands.iter().any(|c| c.id == "lower" && c.name == "demo-lower" && !c.favorite));
        Ok(())
    }).unwrap();
    assert_eq!(reopened.run(1, "/mac-upper MiXeD", false, 4).items[0].title, "[验收] MIXED");
    reopened.close();
}

#[test]
#[ignore = "requires CLI archives and a signed diagnostic helper"]
fn return_archive_copies_with_grant_and_rejects_after_revocation() {
    let temp = Temp::new();
    let host = ArchiveHost::new(temp.0.clone());
    let plugin = "com.uipilot.demo-return";
    host.install("demo-return", plugin, "1.0.2");
    let response = host.run(1, "/demo-return 中文", true, 0);
    let item = &response.items[0];
    let mut written = None;
    host.runtime
        .copy_result(
            &host.root,
            &response.request_id,
            &item.result_id,
            |text, admit| {
                assert!(admit());
                written = Some(text.to_owned());
                Ok(HostCopyOutcome::Accepted)
            },
        )
        .unwrap();
    assert_eq!(written.as_deref(), Some(item.title.as_str()));
    assert!(item.title.starts_with("中文 "));

    host.state
        .with(&host.root, |manager| {
            let revision = manager.list()?.revision;
            manager.permission(plugin, PublicPermission::ClipboardWrite, false, &revision)?;
            Ok(())
        })
        .unwrap();
    for sequence in 2..=7 {
        assert!(matches!(
            host.query(sequence, "/demo-return 中文", true),
            Err(Error::PermissionDenied)
        ));
        host.probe.assert_calls(Some(0));
        host.state.with(&host.root, |manager| {
            assert!(manager.list()?.plugins.iter().find(|p| p.plugin_id == plugin).unwrap().enabled);
            Ok(())
        }).unwrap();
    }
    host.state.with(&host.root, |manager| {
        let revision = manager.list()?.revision;
        manager.permission(plugin, PublicPermission::ClipboardWrite, true, &revision)?;
        Ok(())
    }).unwrap();
    let response = host.run(8, "/demo-return recovered", true, 0);
    let item = &response.items[0];
    assert!(item.title.starts_with("recovered "));
    let mut writes = 0;
    host.runtime.copy_result(&host.root, &response.request_id, &item.result_id, |text, admit| {
        assert!(admit());
        assert!(!admit());
        assert_eq!(text, item.title);
        writes += 1;
        Ok(HostCopyOutcome::Accepted)
    }).unwrap();
    assert_eq!(writes, 1);
    host.close();
}
