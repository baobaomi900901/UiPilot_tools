use super::*;

#[path = "launcher_runtime_macos_process_tests.rs"]
mod process;
#[cfg(feature = "macos-plugin-signed-mainresult")]
#[path = "launcher_image_mainresult_macos_tests.rs"]
mod image_mainresult;
#[test]
fn exact_route_does_not_match_prefix_builtins_or_empty_commands() {
    assert_eq!(split_query("/demo  中文  😀 "), Some(("demo", "中文  😀")));
    for query in [
        "demo",
        "/",
        "/find test",
        "/settings",
        "/quicklinks",
        "/web-search",
    ] {
        assert!(split_query(query).is_none(), "{query}");
    }
}
use super::super::{
    management_macos::SourceKind,
    runtime_data_macos::{DataCall, DataOperation, DataRuntimeError},
};
use crate::result_registry::{ResultAction, ResultRegistries};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, sync::mpsc, thread};
static NEXT: AtomicU64 = AtomicU64::new(0);
const ID: &str = "com.uipilot.demo-settings";
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let path = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "uipilot-launcher-runtime-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(path.join("package")).unwrap();
        fs::write(
            path.join("package/plugin.json"),
            include_bytes!(
                "../../../examples/public-plugins/com.uipilot.demo-settings/package/plugin.json"
            ),
        )
        .unwrap();
        fs::write(
            path.join("package/runtime.js"),
            include_bytes!(
                "../../../examples/public-plugins/com.uipilot.demo-settings/package/runtime.js"
            ),
        )
        .unwrap();
        Self(path)
    }
    fn edit(&self, change: impl FnOnce(&mut Value)) {
        let path = self.0.join("package/plugin.json");
        let mut value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        change(&mut value);
        fs::write(path, serde_json::to_vec(&value).unwrap()).unwrap();
    }
    fn install(&self, state: &ManagementState) {
        state
            .with(&self.0, |m| {
                let revision = m.list()?.revision;
                let selection = m.reserve(SourceKind::Directory, &revision)?;
                let p = m
                    .selected(selection, Some(&self.0.join("package")))?
                    .unwrap();
                m.commit(&p.token, &p.expected_revision, p.required_permissions)?;
                Ok(())
            })
            .unwrap();
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
struct Fake<F>(F);
impl<F: Fn(RuntimeInput, Cancellation) -> Result<TerminalResult, Error> + Send + Sync>
    RuntimeTransport for Fake<F>
{
    fn run(&self, input: RuntimeInput, cancel: Cancellation) -> Result<TerminalResult, Error> {
        (self.0)(input, cancel)
    }
}
fn registry() -> ResultRegistry {
    ResultRegistries::default().main().clone()
}
fn completion(input: &RuntimeInput, title: &str) -> TerminalResult {
    TerminalResult {
        raw: serde_json::to_vec(&json!({
            "requestId": input.invocation.request_id,
            "results": [{"id": "private-row", "title": title}]
        }))
        .unwrap(),
    }
}
fn call(
    binding: &RuntimeDataBinding,
    id: u64,
    operation: DataOperation,
) -> Result<Value, DataRuntimeError> {
    binding
        .call(DataCall {
            context: binding.context().clone(),
            call_id: id,
            request: operation,
        })
        .and_then(|reply| reply.result)
}
fn launch(
    runtime: &LauncherRuntime,
    root: &Path,
    sequence: u64,
    query: &str,
    submit: bool,
) -> Result<Route, Error> {
    runtime.route(
        root,
        1,
        sequence,
        query,
        InvocationTheme::Dark,
        submit,
        None,
    )
}
fn start(runtime: &LauncherRuntime, registry: &ResultRegistry) {
    registry.on_show("1".into());
    runtime.begin_invocation(1);
}
fn drain(runtime: &LauncherRuntime, state: &ManagementState) {
    let owner = runtime
        .lane
        .lock()
        .unwrap()
        .active
        .as_ref()
        .map(|r| r.identity.clone());
    runtime.invalidate_current();
    if let Some(owner) = owner {
        state.close_runtime(&owner).unwrap();
    }
}

#[test]
fn installed_command_mode_caps_the_deadline_sent_to_the_transport() {
    for (mode, submit, seconds) in [("live", false, 5), ("submit", true, 30)] {
        let temp = Temp::new();
        temp.edit(|manifest| manifest["command"]["activationMode"] = json!(mode));
        let state = Arc::new(ManagementState::default());
        temp.install(&state);
        let registry = registry();
        let (sender, receiver) = mpsc::channel();
        let fake = Arc::new(Fake(move |input: RuntimeInput, _: Cancellation| {
            sender.send(input.deadline).unwrap();
            Ok(completion(&input, "done"))
        }));
        let runtime = LauncherRuntime::with_transport(
            state, registry.clone(), fake, Duration::from_secs(60),
        );
        start(&runtime, &registry);
        let before = Instant::now();
        launch(&runtime, &temp.0, 1, "/settings-demo hello", submit).unwrap();
        let deadline = receiver.recv_timeout(Duration::from_secs(1)).unwrap();
        let budget = Duration::from_secs(seconds);
        assert!(before + budget <= deadline && deadline <= Instant::now() + budget);
    }
}

#[test]
fn closed_factory_and_available_noncommands_do_not_load_inventory_or_consume_app_sequence() {
    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    let registry = registry();
    let runtime = LauncherRuntime::closed(state.clone(), registry.clone());
    start(&runtime, &registry);
    assert!(!runtime.available());
    assert!(matches!(
        launch(&runtime, &temp.0, 1, "/settings-demo", true),
        Ok(Route::NotHandled)
    ));
    assert!(!temp.0.join("plugin-management-v1").exists());
    assert!(registry
        .begin_query(QueryDomain::Application, "1", 1)
        .is_some());
    drop(runtime);
    let fake = Arc::new(Fake(|_: RuntimeInput, _: Cancellation| {
        panic!("must not run")
    }));
    let available =
        LauncherRuntime::with_transport(state, registry.clone(), fake, Duration::from_secs(2));
    registry.on_show("2".into());
    available.begin_invocation(2);
    for (seq, query) in [(1, "plain app"), (2, "/find x"), (3, "/web-search x")] {
        assert!(matches!(
            available.route(&temp.0, 2, seq, query, InvocationTheme::Light, true, None),
            Ok(Route::NotHandled)
        ));
        assert!(registry
            .begin_query(QueryDomain::Application, "2", seq)
            .is_some());
    }
    for (seq, input) in [(4, "x".repeat(64 * 1024 + 1)), (5, "x\0y".into())] {
        assert!(matches!(
            available.route(
                &temp.0,
                2,
                seq,
                &format!("/settings-demo {input}"),
                InvocationTheme::Light,
                true,
                None,
            ),
            Ok(Route::NotHandled)
        ));
        assert!(registry
            .begin_query(QueryDomain::Application, "2", seq)
            .is_some());
    }
    assert!(split_query(&format!("/demo {}", "x".repeat(64 * 1024))).is_some());
    assert_eq!(split_query("/notes x"), Some(("notes", "x")));
    assert!(!temp.0.join("plugin-management-v1").exists());
}
#[test]
fn persisted_install_routes_without_opening_management_and_publishes_real_information_rows() {
    let temp = Temp::new();
    {
        let state = ManagementState::default();
        temp.install(&state);
        state
            .with(&temp.0, |m| {
                let r = m.list()?.revision;
                m.settings(
                    ID,
                    &std::collections::BTreeMap::from([(
                        "greeting".into(),
                        json!("saved 中文 😀"),
                    )]),
                    &r,
                )?;
                Ok(())
            })
            .unwrap();
    }
    fs::remove_file(temp.0.join("package/plugin.json")).unwrap();
    fs::remove_file(temp.0.join("package/runtime.js")).unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let captures = seen.clone();
    let fake = Arc::new(Fake(move |input: RuntimeInput, _: Cancellation| {
        assert!(input
            .package
            .resource("runtime.js")
            .unwrap()
            .starts_with(b"const BUILD"));
        assert!(input.invocation.command_id.is_none());
        assert_eq!(input.invocation.input, "中文  😀");
        assert_eq!(input.invocation.context.theme, InvocationTheme::Dark);
        assert!(chrono::DateTime::parse_from_rfc3339(&input.invocation.context.invoked_at).is_ok());
        assert!(Instant::now() < input.deadline);
        let value = call(
            &input.binding,
            1,
            DataOperation::SettingGet {
                key: "greeting".into(),
            },
        )
        .unwrap();
        call(
            &input.binding,
            2,
            DataOperation::StorageSet {
                key: "sample".into(),
                value: value.clone(),
            },
        )
        .unwrap();
        assert_eq!(
            call(
                &input.binding,
                3,
                DataOperation::StorageGet {
                    key: "sample".into()
                }
            )
            .unwrap(),
            value
        );
        captures.lock().unwrap().push(input.binding.clone());
        Ok(completion(&input, value.as_str().unwrap()))
    }));
    let state = Arc::new(ManagementState::default());
    let registry = registry();
    let runtime = LauncherRuntime::with_transport(
        state.clone(),
        registry.clone(),
        fake,
        Duration::from_secs(2),
    );
    start(&runtime, &registry);
    let response = match launch(&runtime, &temp.0, 1, "/settings-demo  中文  😀 ", true).unwrap()
    {
        Route::Published(r) => r,
        _ => panic!("real publication expected"),
    };
    assert_eq!(response.items[0].title, "saved 中文 😀");
    assert!(response.replace_local_results);
    assert!(!response.items[0].has_default_action);
    assert!(registry
        .resolve(&response.request_id, &response.items[0].result_id)
        .is_err());
    assert!(call(
        &seen.lock().unwrap()[0],
        4,
        DataOperation::StorageGet {
            key: "sample".into()
        }
    )
    .is_err());
    drain(&runtime, &state);
    seen.lock().unwrap().clear();
}
#[test]
fn submit_input_required_disabled_exact_case_and_multi_command_contracts() {
    let temp = Temp::new();
    temp.edit(|m| {
        m["command"]["inputRequired"] = json!(true);
        m["command"]["inputPlaceholder"] = json!("请输入文本");
    });
    let state = Arc::new(ManagementState::default());
    temp.install(&state);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let captures = seen.clone();
    let fake = Arc::new(Fake(move |i: RuntimeInput, _: Cancellation| {
        captures.lock().unwrap().push(i.invocation.clone());
        Ok(completion(&i, "ok"))
    }));
    let registry = registry();
    let runtime = LauncherRuntime::with_transport(
        state.clone(),
        registry.clone(),
        fake,
        Duration::from_secs(2),
    );
    start(&runtime, &registry);
    for (seq, query, submit) in [(1, "/settings-demo", true), (2, "/settings-demo x", false)] {
        let Route::Published(response) = launch(&runtime, &temp.0, seq, query, submit).unwrap()
        else {
            panic!("expected the input hint")
        };
        assert_eq!(response.command_hint.as_deref(), Some("请输入文本"));
        assert!(response.items.is_empty());
    }
    for (seq, q, submit) in [(3, "/settings-dem x", true), (4, "/SETTINGS-DEMO x", true)] {
        assert!(matches!(
            launch(&runtime, &temp.0, seq, q, submit),
            Ok(Route::NotHandled)
        ));
    }
    assert!(seen.lock().unwrap().is_empty());
    assert!(matches!(
        launch(&runtime, &temp.0, 5, "/settings-demo x", true),
        Ok(Route::Published(_))
    ));
    state
        .with(&temp.0, |m| {
            let r = m.list()?.revision;
            m.enabled(ID, false, &r)?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        launch(&runtime, &temp.0, 6, "/settings-demo x", true),
        Ok(Route::NotHandled)
    ));
    temp.edit(|m| {
        m["minimumHostVersion"] = json!("0.5.0");
        let mut c = m.as_object_mut().unwrap().remove("command").unwrap();
        c["id"] = json!("read");
        c["activationMode"] = json!("live");
        m["commands"] = json!([c]);
    });
    temp.install(&state);
    state
        .with(&temp.0, |m| {
            let r = m.list()?.revision;
            m.enabled(ID, true, &r)?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(
        launch(&runtime, &temp.0, 7, "/settings-demo live", false),
        Ok(Route::Published(_))
    ));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].command_id.as_deref(), Some("read"));
    drain(&runtime, &state);
}

#[test]
fn ordinary_query_cancels_old_run_without_consuming_app_sequence_and_late_result_cannot_overwrite()
{
    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    temp.install(&state);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release = Mutex::new(release_rx);
    let fake = Arc::new(Fake(move |input: RuntimeInput, cancel: Cancellation| {
        entered_tx.send((input.binding.clone(), cancel)).unwrap();
        release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        Ok(completion(&input, "obsolete"))
    }));
    let registry = registry();
    let runtime = LauncherRuntime::with_transport(
        state.clone(),
        registry.clone(),
        fake,
        Duration::from_secs(3),
    );
    start(&runtime, &registry);
    let rt = runtime.clone();
    let root = temp.0.clone();
    let old = thread::spawn(move || launch(&rt, &root, 1, "/settings-demo", true));
    let (binding, cancel) = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(
        launch(&runtime, &temp.0, 2, "application", false),
        Ok(Route::NotHandled)
    ));
    assert!(cancel.is_cancelled());
    assert!(call(&binding, 1, DataOperation::StorageGet { key: "x".into() }).is_err());
    let query = registry
        .begin_query(QueryDomain::Application, "1", 2)
        .unwrap();
    let action = ResultAction::CopyBuiltInText {
        text: "fresh".into(),
    };
    let (set, rows) = registry
        .publish_if_latest(
            query,
            vec![("fresh", action.clone())],
            || true,
            |id, rows| (id, rows),
        )
        .unwrap();
    release_tx.send(()).unwrap();
    assert!(matches!(old.join().unwrap(), Ok(Route::Stale)));
    assert_eq!(registry.resolve(&set, &rows[0].0), Ok(action));
    drain(&runtime, &state);
}
#[test]
fn lower_sequence_and_old_invocation_do_not_cancel_new_active_request() {
    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    temp.install(&state);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release = Mutex::new(release_rx);
    let fake = Arc::new(Fake(move |input: RuntimeInput, cancel: Cancellation| {
        entered_tx.send((input.binding.clone(), cancel)).unwrap();
        release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        Ok(completion(&input, "current"))
    }));
    let registry = registry();
    let runtime = LauncherRuntime::with_transport(
        state.clone(),
        registry.clone(),
        fake,
        Duration::from_secs(3),
    );
    start(&runtime, &registry);
    let rt = runtime.clone();
    let root = temp.0.clone();
    let first = thread::spawn(move || launch(&rt, &root, 1, "/settings-demo", true));
    let (_, first_cancel) = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let rt = runtime.clone();
    let root = temp.0.clone();
    let second = thread::spawn(move || launch(&rt, &root, 2, "/settings-demo", true));
    assert!(first_cancel.wait(Duration::from_secs(2)));
    release_tx.send(()).unwrap();
    assert!(matches!(first.join().unwrap(), Ok(Route::Stale)));
    let (binding, cancel) = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(matches!(
        launch(&runtime, &temp.0, 1, "app", false),
        Ok(Route::Stale)
    ));
    assert!(matches!(
        runtime.route(&temp.0, 0, 99, "app", InvocationTheme::Light, false, None),
        Ok(Route::Stale)
    ));
    assert!(!cancel.is_cancelled());
    assert_eq!(
        call(
            &binding,
            1,
            DataOperation::SettingGet {
                key: "greeting".into()
            }
        )
        .unwrap(),
        json!("你好")
    );
    release_tx.send(()).unwrap();
    assert!(matches!(second.join().unwrap(), Ok(Route::Published(_))));
    drain(&runtime, &state);
}
#[test]
fn management_settings_disable_permission_and_upgrade_cancel_before_drain_and_new_owner_recovers() {
    for change in ["settings", "disable", "permission", "upgrade"] {
        let temp = Temp::new();
        temp.edit(|m| m["permissions"] = json!(["clipboard.write"]));
        let state = Arc::new(ManagementState::default());
        temp.install(&state);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release = Mutex::new(release_rx);
        let count = AtomicU64::new(0);
        let fake = Arc::new(Fake(move |input: RuntimeInput, cancel: Cancellation| {
            let first = count.fetch_add(1, Ordering::Relaxed) == 0;
            if first {
                entered_tx.send((input.binding.clone(), cancel)).unwrap();
                release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
            }
            let value = call(
                &input.binding,
                1,
                DataOperation::SettingGet {
                    key: "greeting".into(),
                },
            );
            if first {
                assert!(value.is_err());
                return Ok(completion(&input, "old"));
            }
            Ok(completion(&input, value.unwrap().as_str().unwrap()))
        }));
        let registry = registry();
        let runtime = LauncherRuntime::with_transport(
            state.clone(),
            registry.clone(),
            fake,
            Duration::from_secs(3),
        );
        start(&runtime, &registry);
        let rt = runtime.clone();
        let root = temp.0.clone();
        let run = thread::spawn(move || launch(&rt, &root, 1, "/settings-demo", true));
        let (old_binding, cancel) = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        if change == "upgrade" {
            temp.edit(|m| m["version"] = json!("1.0.1"));
        }
        let manager = state.clone();
        let root = temp.0.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let mutation = thread::spawn(move || {
            manager
                .with(&root, |m| {
                    let revision = m.list()?.revision;
                    match change {
                        "settings" => {
                            m.settings(
                                ID,
                                &std::collections::BTreeMap::from([(
                                    "greeting".into(),
                                    json!("changed"),
                                )]),
                                &revision,
                            )?;
                        }
                        "disable" => {
                            m.enabled(ID, false, &revision)?;
                        }
                        "permission" => {
                            m.permission(
                                ID,
                                super::super::manifest::PublicPermission::ClipboardWrite,
                                false,
                                &revision,
                            )?;
                        }
                        _ => {
                            let selected = m.reserve(SourceKind::Directory, &revision)?;
                            let p = m.selected(selected, Some(&root.join("package")))?.unwrap();
                            m.commit(&p.token, &p.expected_revision, p.required_permissions)?;
                        }
                    }
                    Ok(())
                })
                .unwrap();
            done_tx.send(()).unwrap();
        });
        assert!(cancel.wait(Duration::from_secs(2)));
        assert!(done_rx.try_recv().is_err());
        assert!(call(
            &old_binding,
            1,
            DataOperation::StorageGet { key: "x".into() }
        )
        .is_err());
        release_tx.send(()).unwrap();
        assert!(matches!(run.join().unwrap(), Ok(Route::Stale)));
        done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        mutation.join().unwrap();
        if change == "disable" {
            state
                .with(&temp.0, |m| {
                    let r = m.list()?.revision;
                    m.enabled(ID, true, &r)?;
                    Ok(())
                })
                .unwrap();
        }
        let response = match launch(&runtime, &temp.0, 2, "/settings-demo", true).unwrap() {
            Route::Published(r) => r,
            _ => panic!("new request expected"),
        };
        assert_eq!(
            response.items[0].title,
            if change == "settings" {
                "changed"
            } else {
                "你好"
            }
        );
        assert!(call(
            &old_binding,
            2,
            DataOperation::StorageGet { key: "x".into() }
        )
        .is_err());
        drain(&runtime, &state);
    }
}
#[test]
fn hide_and_management_reset_revoke_immediately_without_waiting_for_transport() {
    for hide in [false, true] {
        let temp = Temp::new();
        let state = Arc::new(ManagementState::default());
        temp.install(&state);
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release = Mutex::new(release_rx);
        let count = AtomicU64::new(0);
        let fake = Arc::new(Fake(move |input: RuntimeInput, cancel: Cancellation| {
            if count.fetch_add(1, Ordering::Relaxed) == 0 {
                entered_tx.send((input.binding.clone(), cancel)).unwrap();
                release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(3))
                    .unwrap();
            }
            Ok(completion(&input, "fresh"))
        }));
        let registry = registry();
        let runtime = LauncherRuntime::with_transport(
            state.clone(),
            registry.clone(),
            fake,
            Duration::from_secs(3),
        );
        start(&runtime, &registry);
        let rt = runtime.clone();
        let root = temp.0.clone();
        let run = thread::spawn(move || launch(&rt, &root, 1, "/settings-demo", true));
        let (binding, cancel) = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        if hide {
            registry.hide_and_clear();
            runtime.invalidate_current();
        } else {
            state.reset();
        }
        assert!(cancel.is_cancelled());
        assert!(call(&binding, 1, DataOperation::StorageGet { key: "x".into() }).is_err());
        release_tx.send(()).unwrap();
        assert!(matches!(run.join().unwrap(), Ok(Route::Stale)));
        if hide {
            registry.on_show("2".into());
            runtime.begin_invocation(2);
        }
        assert!(matches!(
            runtime.route(
                &temp.0,
                if hide { 2 } else { 1 },
                2,
                "/settings-demo",
                InvocationTheme::Light,
                true,
                None,
            ),
            Ok(Route::Published(_))
        ));
        drain(&runtime, &state);
    }
}
#[test]
fn timeout_failed_terminal_malformed_result_and_copy_action_never_publish() {
    for case in ["timeout", "failed", "malformed", "copy", "panic"] {
        let temp = Temp::new();
        let state = Arc::new(ManagementState::default());
        temp.install(&state);
        let fake = Arc::new(Fake(
            move |input: RuntimeInput, cancel: Cancellation| match case {
                "timeout" => {
                    assert!(cancel.wait(Duration::from_secs(2)));
                    Ok(completion(&input, "late"))
                }
                "failed" => Err(Error::Unavailable),
                "panic" => panic!("fixed transport panic"),
                "malformed" => Ok(TerminalResult {
                    raw: b"{}".to_vec(),
                }),
                _ => Ok(TerminalResult {
                    raw: serde_json::to_vec(&json!({
                        "requestId": input.invocation.request_id,
                        "results": [{
                            "id": "x", "title": "x",
                            "defaultAction": {"type": "copyText", "text": "must not copy"}
                        }]
                    }))
                    .unwrap(),
                }),
            },
        ));
        let registry = registry();
        let runtime = LauncherRuntime::with_transport(
            state.clone(),
            registry.clone(),
            fake,
            Duration::from_millis(40),
        );
        start(&runtime, &registry);
        assert!(
            !matches!(
                launch(&runtime, &temp.0, 1, "/settings-demo", true),
                Ok(Route::Published(_))
            ),
            "{case}"
        );
        assert!(registry
            .begin_query(QueryDomain::Application, "1", 2)
            .is_some());
        drain(&runtime, &state);
    }
}

#[test]
fn revoked_copy_permission_keeps_plugin_enabled_and_regrant_allows_fresh_copy() {
    use super::super::manifest::PublicPermission;
    let temp = Temp::new();
    temp.edit(|m| m["permissions"] = json!(["clipboard.write"]));
    let state = Arc::new(ManagementState::default());
    temp.install(&state);
    let set_grant = |granted| {
        state.with(&temp.0, |manager| {
            let revision = manager.list()?.revision;
            manager.permission(ID, PublicPermission::ClipboardWrite, granted, &revision)?;
            Ok(())
        }).unwrap();
    };
    let fake = Arc::new(Fake(|input: RuntimeInput, _: Cancellation| Ok(TerminalResult {
        raw: serde_json::to_vec(&json!({
            "requestId":input.invocation.request_id,
            "results":[{"id":"copy", "title":"recovered",
                "defaultAction":{"type":"copyText", "text":"recovered"}}]
        })).unwrap(),
    })));
    let registry = registry();
    let runtime = LauncherRuntime::with_transport(state.clone(), registry.clone(), fake, Duration::from_secs(5));
    start(&runtime, &registry);
    set_grant(false);
    for sequence in 1..=6 {
        let error = launch(&runtime, &temp.0, sequence, "/settings-demo", true).unwrap_err();
        assert_eq!(error.code(), "pluginPermissionDenied");
        state.with(&temp.0, |manager| {
            let snapshot = manager.list()?;
            let plugin = snapshot.plugins.iter().find(|p| p.plugin_id == ID).unwrap();
            assert!(plugin.enabled);
            assert!(plugin.permissions.iter().all(|p| !p.granted));
            Ok(())
        }).unwrap();
    }
    set_grant(true);
    let Route::Published(response) = launch(&runtime, &temp.0, 7, "/settings-demo", true).unwrap()
    else { panic!("fresh query after regrant must publish") };
    assert!(response.items[0].has_default_action);
    let mut writes = 0;
    runtime.copy_result(&temp.0, &response.request_id, &response.items[0].result_id, |text, admit| {
        assert_eq!(text, "recovered");
        assert!(admit());
        writes += 1;
        assert!(!admit());
        Ok(HostCopyOutcome::Accepted)
    }).unwrap();
    assert_eq!(writes, 1);
    drain(&runtime, &state);
}

#[test]
fn permission_regrant_preserves_explicit_disable_across_reload() {
    use super::super::manifest::PublicPermission;
    let temp = Temp::new();
    temp.edit(|m| m["permissions"] = json!(["clipboard.write"]));
    let state = ManagementState::default();
    temp.install(&state);
    state.with(&temp.0, |manager| {
        let revision = manager.list()?.revision;
        let snapshot = manager.permission(ID, PublicPermission::ClipboardWrite, false, &revision)?;
        let snapshot = manager.enabled(ID, false, &snapshot.revision)?;
        let snapshot = manager.permission(ID, PublicPermission::ClipboardWrite, true, &snapshot.revision)?;
        assert!(!snapshot.plugins[0].enabled);
        assert!(snapshot.plugins[0].permissions[0].granted);
        Ok(())
    }).unwrap();
    drop(state);
    ManagementState::default().with(&temp.0, |manager| {
        let snapshot = manager.list()?;
        assert!(!snapshot.plugins[0].enabled);
        assert!(snapshot.plugins[0].permissions[0].granted);
        Ok(())
    }).unwrap();
}
#[test]
fn stale_query_waiting_before_open_cannot_close_a_newly_attached_request() {
    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    temp.install(&state);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release = Mutex::new(release_rx);
    let fake = Arc::new(Fake(move |input: RuntimeInput, cancel: Cancellation| {
        entered_tx.send((input.binding.clone(), cancel)).unwrap();
        release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(3))
            .unwrap();
        Ok(completion(&input, "new"))
    }));
    let registry = registry();
    let runtime = LauncherRuntime::with_transport(
        state.clone(),
        registry.clone(),
        fake,
        Duration::from_secs(3),
    );
    start(&runtime, &registry);
    let (paused_tx, paused_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    *runtime.before_open.lock().unwrap() = Some(Box::new(move || {
        paused_tx.send(()).unwrap();
        resume_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    }));
    let rt = runtime.clone();
    let root = temp.0.clone();
    let old = thread::spawn(move || launch(&rt, &root, 1, "/settings-demo", true));
    paused_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let rt = runtime.clone();
    let root = temp.0.clone();
    let new = thread::spawn(move || launch(&rt, &root, 2, "/settings-demo", true));
    let (binding, cancel) = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    resume_tx.send(()).unwrap();
    assert!(matches!(old.join().unwrap(), Ok(Route::Stale)));
    assert!(!cancel.is_cancelled());
    assert!(call(
        &binding,
        1,
        DataOperation::SettingGet {
            key: "greeting".into()
        }
    )
    .is_ok());
    release_tx.send(()).unwrap();
    assert!(matches!(new.join().unwrap(), Ok(Route::Published(_))));
    drain(&runtime, &state);
}
#[test]
fn delayed_reset_notification_only_retires_its_captured_management_epoch() {
    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    temp.install(&state);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release = Mutex::new(release_rx);
    let count = AtomicU64::new(0);
    let fake = Arc::new(Fake(move |input: RuntimeInput, cancel: Cancellation| {
        if count.fetch_add(1, Ordering::Relaxed) > 0 {
            entered_tx.send((input.binding.clone(), cancel)).unwrap();
            release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(3))
                .unwrap();
        }
        Ok(completion(&input, "new epoch"))
    }));
    let registry = registry();
    let runtime = LauncherRuntime::with_transport(
        state.clone(),
        registry.clone(),
        fake,
        Duration::from_secs(3),
    );
    start(&runtime, &registry);
    assert!(matches!(
        launch(&runtime, &temp.0, 1, "/settings-demo", true),
        Ok(Route::Published(_))
    ));
    let (paused_tx, paused_rx) = mpsc::channel();
    let (resume_tx, resume_rx) = mpsc::channel();
    *state.before_reset_hook.lock().unwrap() = Some(Box::new(move || {
        paused_tx.send(()).unwrap();
        resume_rx.recv_timeout(Duration::from_secs(3)).unwrap();
    }));
    let reset_state = state.clone();
    let reset = thread::spawn(move || reset_state.reset());
    paused_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let rt = runtime.clone();
    let root = temp.0.clone();
    let new = thread::spawn(move || launch(&rt, &root, 2, "/settings-demo", true));
    let (binding, cancel) = entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    resume_tx.send(()).unwrap();
    reset.join().unwrap();
    assert!(!cancel.is_cancelled());
    assert!(call(
        &binding,
        1,
        DataOperation::SettingGet {
            key: "greeting".into()
        }
    )
    .is_ok());
    release_tx.send(()).unwrap();
    assert!(matches!(new.join().unwrap(), Ok(Route::Published(_))));
    drain(&runtime, &state);
}

#[test]
fn favorite_during_a_running_command_preserves_the_admitted_data_port_and_publication() {
    let temp = Temp::new();
    let host = Arc::new(ManagementState::default());
    temp.install(&host);
    let root = temp.0.clone();
    let editor = host.clone();
    let transport = Arc::new(Fake(move |input: RuntimeInput, cancel: Cancellation| {
        let stage = root.join("plugin-management-v1/inventory/com.uipilot.inventory/plugins.pending");
        fs::write(&stage, b"occupied fixture").unwrap();
        let error = editor.with(&root, |manager| manager.favorite(ID, "default", true)).unwrap_err();
        assert_eq!(error, super::super::management_macos::Error::FavoriteNotSaved);
        assert_eq!(error.code(), "pluginManagementStorage");
        assert_eq!(editor.with(&root, |m| m.list()).unwrap().revision, "1");
        assert!(!cancel.is_cancelled());
        fs::remove_file(stage).unwrap();
        editor.with(&root, |manager| manager.favorite(ID, "default", true)).unwrap();
        assert!(!cancel.is_cancelled());
        assert_eq!(call(&input.binding, 1, DataOperation::SettingGet {key:"greeting".into()}), Ok(json!("你好")));
        Ok(completion(&input, "finished after favorite"))
    }));
    let registry = registry();
    let runtime = LauncherRuntime::with_transport(host.clone(), registry.clone(), transport, Duration::from_secs(2));
    start(&runtime, &registry);
    let Route::Published(response) = launch(&runtime, &temp.0, 1, "/settings-demo", true).unwrap() else { panic!("lost result"); };
    assert_eq!(response.items[0].title, "finished after favorite");
    let saved: Value = serde_json::from_slice(&fs::read(temp.0.join(
        "plugin-management-v1/inventory/com.uipilot.inventory/plugins.json")).unwrap()).unwrap();
    assert_eq!(saved["revision"], 2);
    assert_eq!(saved["nextGeneration"], saved["revision"]);
    assert_eq!(saved["plugins"][ID]["generation"], 1);
    drain(&runtime, &host);
}

#[test]
fn renamed_favorite_catalog_and_dispatch_keep_the_original_command_identity() {
    let temp = Temp::new();
    let state = Arc::new(ManagementState::default());
    temp.install(&state);
    state.with(&temp.0, |m| {
        let revision = m.list()?.revision;
        m.command_preference(ID, "default", super::super::management_macos::CommandPreference {
            hotkey: None,
            name_override: Some("mac-settings".into()), favorite: true,
        }, &revision)?;
        Ok(())
    }).unwrap();
    let registry = registry();
    let fake = Arc::new(Fake(|input: RuntimeInput, _: Cancellation| {
        assert_eq!(input.package.manifest().plugin_id, ID);
        assert!(input.invocation.command_id.is_none());
        Ok(completion(&input, "renamed result"))
    }));
    let runtime = LauncherRuntime::with_transport(state.clone(), registry.clone(), fake, Duration::from_secs(5));
    start(&runtime, &registry);
    assert!(matches!(launch(&runtime, &temp.0, 1, "/普通设置", false), Ok(Route::NotHandled)));
    let catalog = state.launcher_entries(&temp.0, "/普通设置", true).unwrap();
    assert_eq!(catalog.len(), 1);
    assert_eq!(catalog[0].title, "/mac-settings");
    assert_eq!(catalog[0].subtitle.as_deref(), Some("demo 普通设置 · default · 查看当前普通设置"));
    assert!(matches!(&catalog[0].activation, crate::model::LauncherResultActivation::MainResultActivation {favorite:true,..}));
    assert!(matches!(launch(&runtime, &temp.0, 2, "/普通设置 argument", true), Ok(Route::NotHandled)));
    assert_eq!(catalog[0].favorite, crate::model::ResultFavorite::public_plugin(ID.into(), "default".into(), true));
    assert!(matches!(launch(&runtime, &temp.0, 3, "/settings-demo", true), Ok(Route::NotHandled)));
    let Route::Published(result) = launch(&runtime, &temp.0, 4, "/mac-settings", true).unwrap() else { panic!("dispatch missing") };
    assert_eq!(result.items[0].title, "renamed result");
    drain(&runtime, &state);
}

#[test]
fn reserved_commands_include_every_managed_builtin_default() {
    for feature in crate::settings::ManagedBuiltinFeature::ALL {
        assert!(host_command_names().any(|name| name == feature.default_name()));
    }
}

#[test]
fn invalid_module_source_never_enters_transport_and_retires_binding() {
    let temp = Temp::new();
    fs::write(temp.0.join("package/runtime.js"), [0xff]).unwrap();
    let state = Arc::new(ManagementState::default());
    temp.install(&state);
    let registry = registry();
    let fake = Arc::new(Fake(|_: RuntimeInput, _: Cancellation| panic!("invalid graph must not dispatch")));
    let runtime = LauncherRuntime::with_transport(state.clone(), registry.clone(), fake, Duration::from_secs(2));
    start(&runtime, &registry);
    assert!(matches!(launch(&runtime, &temp.0, 1, "/settings-demo", true), Err(Error::Unavailable)));
    drain(&runtime, &state);
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn service_abi_and_real_installed_port_share_only_owned_settings_and_storage() {
    let temp = Temp::new();
    temp.edit(|m| m["settings"].as_array_mut().unwrap().push(json!({"type":"secret","key":"token","label":"Token"})));
    fs::write(temp.0.join("package/runtime.js"), r#"
        export async function onCommand(i, api) {
            const greeting = await api.settings.get('greeting');
            const has = await api.settings.isSecretConfigured('token');
            try { await api.settings.get('token'); throw Error('secret was exposed'); }
            catch (error) {
                if (error.code !== 'invalidOperation' || error.message !== 'public plugin runtime operation failed') throw error;
            }
            let before = await api.storage.get('count') ?? 0;
            await api.storage.set('count', before + 1);
            await api.storage.set('scratch', 'ok');
            await api.storage.remove('scratch');
            const empty = await api.storage.get('scratch');
            return {requestId:i.requestId, results:[{id:'out', title:[greeting,has,before,empty===null].join('|')}]};
        }"#).unwrap();
    let state = Arc::new(ManagementState::with_secret_presence(Arc::new(|id, key| {
        assert_eq!((id, key), (ID, "token")); Ok(true)
    })));
    temp.install(&state);
    let registry = registry();
    let runtime = LauncherRuntime::with_transport(state.clone(), registry.clone(), Arc::new(Fake(xpc::test_engine_port)), Duration::from_secs(5));
    start(&runtime, &registry);
    for (sequence, suffix) in [(1, "|true|0|true"), (2, "|true|1|true")] {
        let Route::Published(response) = launch(&runtime, &temp.0, sequence, "/settings-demo", true).unwrap() else { panic!("missing result") };
        assert!(response.items[0].title.ends_with(suffix));
    }
    drain(&runtime, &state);
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn service_port_accepts_large_values_to_quota_and_more_than_diagnostic_call_count() {
    let temp = Temp::new();
    fs::write(temp.0.join("package/runtime.js"), r#"
        export async function onCommand(i, api) {
            for (let n = 0; n < 40; n++) await api.settings.get('greeting');
            const text = 'a'.repeat(8192);
            await api.storage.set('v', text);
            if (await api.storage.get('v') !== text) throw Error('small roundtrip');
            const limit = 5*1024*1024 - 8; // JSON values map {"v":""} has 8 bytes of overhead.
            const full = 'b'.repeat(limit);
            await api.storage.set('v', full);
            let rejected = 0;
            for (const excess of [1, 8192]) {
                try { await api.storage.set('v', full + 'c'.repeat(excess)); }
                catch { rejected++; }
            }
            const retained = await api.storage.get('v');
            await api.storage.remove('v');
            return {requestId:i.requestId, results:[{id:'quota', title:[retained.length,retained===full,rejected].join('|')}]};
        }"#).unwrap();
    let state = Arc::new(ManagementState::default());
    temp.install(&state);
    let registry = registry();
    let runtime = LauncherRuntime::with_transport(state.clone(), registry.clone(), Arc::new(Fake(xpc::test_engine_port)), Duration::from_secs(30));
    start(&runtime, &registry);
    let Route::Published(result) = launch(&runtime, &temp.0, 1, "/settings-demo", true).unwrap() else { panic!("missing result") };
    assert_eq!(result.items[0].title, format!("{}|true|2", 5 * 1024 * 1024 - 8));
    drain(&runtime, &state);
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn official_demo_http_uses_the_product_service_port_and_offline_host_broker() {
    use super::super::{manifest::{PublicPluginHost,PublicPlatform}, package_macos::read_directory, runtime_data_macos::{RuntimeDataHost,NetworkAccess}, network::macos::offline_broker};
    let dir = Temp::new();
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("examples/public-plugins/com.uipilot.demo-http/package").canonicalize().unwrap();
    let windows = PublicPluginHost { platform:PublicPlatform::Windows,version:[0,22,0],api_version:1 };
    let package = read_directory(&source,&windows).unwrap();
    assert!(read_directory(&source,&PublicPluginHost::current(PublicPlatform::Macos)).is_err());
    let hosts = &package.manifest().network.as_ref().unwrap().https_hosts;
    for item in ["storage","settings"] {
        fs::create_dir(dir.0.join(item)).unwrap();
        fs::set_permissions(dir.0.join(item), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut host = RuntimeDataHost::load(&dir.0.join("storage"),&dir.0.join("settings")).unwrap();
    let (broker,requests) = offline_broker(vec![(207,b"offline response".to_vec()),(200,b"offline get".to_vec())]);
    host.use_test_network(broker);
    for (n, (query,title,granted)) in [("post synthetic","POST 207",true),("get synthetic","GET 200",true),("denied","NetworkTargetDeniedError",true),("protected","InvalidNetworkRequestError",true),("get","PermissionDeniedError",false)].into_iter().enumerate() {
        let request_id = format!("public-request-{n:016x}");
        let context = super::super::request_contract::PluginRequestContext { plugin_id:package.manifest().plugin_id.clone(), plugin_generation:1, request_id:request_id.clone() };
        let deadline = Instant::now()+Duration::from_secs(10);
        let binding = host.open_installed_request(context,&[],&Default::default(),if granted { NetworkAccess::Granted(hosts, &[]) } else { NetworkAccess::Denied },Default::default(),deadline,|| Ok(())).unwrap();
        let input = RuntimeInput { invocation:serde_json::from_value(json!({"apiVersion":1,"requestId":request_id,"input":query,"context":{"platform":"macos","theme":"dark","invokedAt":"2026-11-24T00:00:00Z"}})).unwrap(),
            modules:package.runtime_modules().unwrap(),package:package.clone(),binding,deadline };
        let response = xpc::test_engine_port(input,Cancellation(Arc::new(Control::default()))).unwrap();
        let response: Value = serde_json::from_slice(&response.raw).unwrap();
        assert_eq!(response["results"][0]["title"],title, "{response:?}");
        if n==0 { assert_eq!(response["results"][0]["detail"],"offline response"); }
    }
    let sent = requests();
    assert_eq!(sent.len(),2);
    assert_eq!(sent[1],("httpbin.org".into(),"/get?text=synthetic".into(),vec![]));
    assert_eq!(sent[0],("httpbin.org".into(),"/anything".into(),br#"{"text":"synthetic"}"#.to_vec()));
    host.close(|| Ok(())).unwrap();
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn signed_candidate_consent_and_revocation_reach_the_normal_launcher_without_network_io() {
    use super::super::manifest::PublicPermission;
    let temp = Temp::new();
    temp.edit(|m| {
        m["permissions"]=json!(["network.https"]);
        m["network"]=json!({"httpsHosts":["httpbin.org"]});
        m["command"]["activationMode"]=json!("submit");
        m["minimumHostVersion"]=json!("0.3.2");
    });
    fs::write(temp.0.join("package/runtime.js"),include_bytes!("../../../examples/public-plugins/com.uipilot.demo-http/package/dist/runtime.js")).unwrap();
    let state=Arc::new(ManagementState::default());
    state.with(&temp.0, |m| {
        let rev=m.list()?.revision;
        let selection=m.reserve(SourceKind::Directory,&rev)?;
        assert!(m.selected(selection,Some(&temp.0.join("package"))).is_err());
        Ok(())
    }).unwrap();
    state.enable_signed_network_candidate(); // Substitute only the external signing preflight in this test.
    temp.install(&state);
    let registry=registry();
    let runtime=LauncherRuntime::with_transport(state.clone(),registry.clone(),Arc::new(Fake(xpc::test_engine_port)),Duration::from_secs(5));
    start(&runtime,&registry);
    let Route::Published(first)=launch(&runtime,&temp.0,1,"/settings-demo denied",true).unwrap() else {panic!("no result")};
    assert_eq!(first.items[0].title,"NetworkTargetDeniedError");
    state.with(&temp.0,|m| {
        let snapshot=m.list()?;
        assert_eq!(snapshot.plugins[0].https_hosts,["httpbin.org"]);
        m.permission(ID,PublicPermission::NetworkHttps,false,&snapshot.revision)?;
        Ok(())
    }).unwrap();
    let Route::Published(second)=launch(&runtime,&temp.0,2,"/settings-demo denied",true).unwrap() else {panic!("no result")};
    assert_eq!(second.items[0].title,"PermissionDeniedError");
    drain(&runtime,&state);
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
#[ignore = "requires the Windows-derived candidate archive from prepare-macos-https-acceptance.mjs"]
fn signed_https_acceptance_archive_uses_normal_import_and_launcher_with_offline_https() {
    let archive=PathBuf::from(std::env::var_os("UIPILOT_TEST_HTTPS_ARCHIVE").expect("supply the generated archive")).canonicalize().unwrap();
    let temp=Temp::new();
    let state=Arc::new(ManagementState::default());
    state.enable_signed_network_candidate();
    let (broker, sent)=super::super::network::macos::offline_broker(vec![(200,b"offline signed candidate fixture".to_vec())]);
    state.with(&temp.0, |m| {
        let rev=m.list()?.revision;
        let selection=m.reserve(SourceKind::Archive,&rev)?;
        let preview=m.selected(selection,Some(&archive))?.unwrap();
        assert_eq!(preview.plugin.plugin_id,"com.uipilot.qa-macos-https");
        assert_eq!(preview.plugin.https_hosts,["httpbin.org"]);
        assert_eq!(preview.required_permissions,[super::super::manifest::PublicPermission::NetworkHttps]);
        m.commit(&preview.token,&preview.expected_revision,preview.required_permissions)?;
        m.use_test_network(broker);
        Ok(())
    }).unwrap();
    let registry=registry();
    let runtime=LauncherRuntime::with_transport(state.clone(),registry.clone(),Arc::new(Fake(xpc::test_engine_port)),Duration::from_secs(5));
    start(&runtime,&registry);
    let Route::Published(response)=launch(&runtime,&temp.0,1,"/qa-macos-https get",true).unwrap() else {panic!("no result")};
    assert_eq!(response.items[0].title,"GET 200");
    assert_eq!(sent(),[("httpbin.org".into(),"/get".into(),vec![])]);
    drain(&runtime,&state);
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
fn youdao_fixture(temp: &Temp) -> (Arc<ManagementState>, impl Fn()) {
    fs::write(temp.0.join("package/plugin.json"), include_bytes!("../../../tests/fixtures/public-plugins/macos-youdao/plugin.json")).unwrap();
    fs::write(temp.0.join("package/runtime.js"), include_bytes!("../../../tests/fixtures/public-plugins/macos-youdao/runtime.js")).unwrap();
    let state=Arc::new(ManagementState::default());
    let (prepare,disable)=crate::credentials::macos::synthetic_youdao(&temp.0);
    assert!(state.register_youdao(prepare));
    (state,disable)
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn host_youdao_uses_only_the_configured_keychain_record_and_retires_derived_actions() {
    run_installed_youdao(false);
}

#[cfg(feature = "macos-plugin-signed-mainresult")]
#[test]
fn signed_main_result_installs_and_runs_the_original_youdao_plugin_without_a_renderer() {
    run_installed_youdao(true);
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
fn run_installed_youdao(signed_profile: bool) {
    let temp=Temp::new();
    let (state, disable) = youdao_fixture(&temp);
    let registry = registry();
    let budget = Duration::from_secs(5);
    let runtime = if signed_profile {
        let roles = Arc::new(std::sync::atomic::AtomicU8::new(0));
        let runtime = LauncherRuntime::local_service_with_roles(state.clone(), registry.clone(), budget, Some(roles));
        let preview = state.with(&temp.0, |manager| {
            let revision = manager.list()?.revision;
            let selection = manager.reserve(SourceKind::Directory, &revision)?;
            Ok(manager.selected(selection, Some(&temp.0.join("package")))?.unwrap())
        }).unwrap();
        state.commit_install(&temp.0, state.epoch().unwrap(), &preview.token,
            &preview.expected_revision, preview.required_permissions).unwrap();
        runtime
    } else {
        state.enable_signed_network_candidate();
        temp.install(&state);
        LauncherRuntime::with_transport(state.clone(), registry.clone(), Arc::new(Fake(xpc::test_engine_port)), budget)
    };
    let (broker, sent)=super::super::network::macos::offline_broker(vec![(200,br#"{"errorCode":"0","translation":["translated fixture"],"secret":"never expose"}"#.to_vec())]);
    state.with(&temp.0,|m|{
        let installed=m.list()?;
        let permission=super::super::manifest::PublicPermission::CredentialsYoudaoTranslation;
        assert!(installed.plugins[0].permissions.iter().any(|p|p.permission==permission && !p.granted));
        m.permission("com.uipilot.qa-macos-youdao",permission,true,&installed.revision)?;
        m.use_test_network(broker); Ok(())
    }).unwrap();
    start(&runtime,&registry);
    let Route::Published(response)=launch(&runtime,&temp.0,1,"/qa-macos-youdao hello",true).unwrap() else {panic!("no result")};
    assert_eq!(response.items[0].title,"translated fixture");
    let calls=sent(); assert_eq!(calls.len(),1);
    assert_eq!((&*calls[0].0,&*calls[0].1),("openapi.youdao.com","/api"));
    let form=url::form_urlencoded::parse(&calls[0].2).collect::<std::collections::BTreeMap<_,_>>();
    assert_eq!(form["q"],"hello"); assert_eq!(form["appKey"],"synthetic-id");
    assert_eq!(form["sign"].len(),64);
    assert!(!String::from_utf8_lossy(&calls[0].2).contains("synthetic-secret"));
    assert!(response.items[0].has_default_action);
    assert!(registry.resolve(&response.request_id,&response.items[0].result_id).is_ok());
    disable();
    assert!(registry.resolve(&response.request_id,&response.items[0].result_id).is_err());
    assert!(runtime.copy_result(&temp.0,&response.request_id,&response.items[0].result_id,|_,_| panic!("revoked action")).is_err());
    let Route::Published(next)=launch(&runtime,&temp.0,2,"/qa-macos-youdao hello",true).unwrap() else {panic!("no result")};
    assert_eq!(next.items[0].title,"CredentialDisabledError");
    state.with(&temp.0,|m| {
        let rev=m.list()?.revision;
        m.permission("com.uipilot.qa-macos-youdao",super::super::manifest::PublicPermission::CredentialsYoudaoTranslation,false,&rev)?;
        Ok(())
    }).unwrap();
    let Route::Published(denied)=launch(&runtime,&temp.0,3,"/qa-macos-youdao hello",true).unwrap() else {panic!("no result")};
    assert_eq!(denied.items[0].title,"ServicePermissionDeniedError");
    state.with(&temp.0, |manager| {
        use super::super::manifest::PublicPermission::{CredentialsYoudaoTranslation, NetworkHttps};
        let id = "com.uipilot.qa-macos-youdao";
        let revision = manager.list()?.revision;
        manager.permission(id, CredentialsYoudaoTranslation, true, &revision)?;
        let revision = manager.list()?.revision;
        manager.permission(id, NetworkHttps, false, &revision)?;
        Ok(())
    }).unwrap();
    let Route::Published(no_network) = launch(&runtime, &temp.0, 4, "/qa-macos-youdao hello", true).unwrap() else {
        panic!("missing installed command")
    };
    assert_eq!(no_network.items[0].title, "PermissionDeniedError");
    assert!(sent().is_empty());
    drain(&runtime,&state);
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn credential_disable_during_translation_discards_even_a_transport_that_replies_after_cancel() {
    let temp=Temp::new();
    let (state,disable)=youdao_fixture(&temp);
    state.enable_signed_network_candidate();
    let (broker, slow)=super::super::network::macos::tests::late_broker();
    temp.install(&state);
    state.with(&temp.0,|m|{
        let rev=m.list()?.revision;
        m.permission("com.uipilot.qa-macos-youdao",super::super::manifest::PublicPermission::CredentialsYoudaoTranslation,true,&rev)?;
        m.use_test_network(broker);Ok(())
    }).unwrap();
    let registry=registry();
    let runtime=LauncherRuntime::with_transport(state.clone(),registry.clone(),Arc::new(Fake(xpc::test_engine_port)),Duration::from_secs(10));
    start(&runtime,&registry);
    let rt=runtime.clone(); let path=temp.0.clone();
    let job=thread::spawn(move || launch(&rt,&path,1,"/qa-macos-youdao hello",true));
    tauri::async_runtime::block_on(async { tokio::time::timeout(Duration::from_secs(4),slow.started.notified()).await.unwrap(); });
    disable();
    slow.resume.notify_one();
    assert!(matches!(job.join().unwrap(),Ok(Route::Stale)));
    drain(&runtime,&state);
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn image_descriptor_and_sdk_call_cross_the_service_abi_without_transmitting_pixels() {
    use super::super::{manifest::{PublicPluginHost,PublicPlatform}, package_macos::read_directory, runtime_data_macos::{RuntimeDataHost,NetworkAccess,ServiceAccess}, network::macos::offline_broker, PluginRequestContext};
    let dir = Temp::new();
    fs::write(dir.0.join("package/runtime.js"), r#"export async function onCommand(i,api) {
      if (Object.keys(i.image).sort().join() !== 'byteLength,height,id,mimeType,width' || !Object.isFrozen(i.image))
        throw Error('descriptor');
      const result = await api.services.baidu.ocr({imageId:i.image.id});
      return {requestId:i.requestId,results:[{id:'line',title:result.text}]};
    }"#).unwrap();
    let package = read_directory(&dir.0.join("package"), &PublicPluginHost::current(PublicPlatform::Macos)).unwrap();
    for name in ["settings","storage"] {
        fs::create_dir(dir.0.join(name)).unwrap();
        fs::set_permissions(dir.0.join(name), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let mut host=RuntimeDataHost::load(&dir.0.join("storage"),&dir.0.join("settings")).unwrap();
    let (broker,sent)=offline_broker(vec![(200, br#"{"access_token":"abc","scope":"brain_ocr","expires_in":9}"#.to_vec()),(200, br#"{"words_result":[{"words":"fixture recognized"}]}"#.to_vec())]);
    host.use_test_network(broker);
    let (prepare,_) = crate::credentials::macos::synthetic_baidu(&dir.0);
    host.prepare_baidu = Some(Arc::new(prepare));
    let id = "public-request-0000000000000123";
    let ctx=PluginRequestContext{plugin_id:ID.into(),plugin_generation:1,request_id:id.into()};
    let deadline=Instant::now()+Duration::from_secs(10);
    let binding=host.open_installed_request(ctx,&[],&Default::default(),NetworkAccess::Granted(&["aip.baidubce.com".into()], &[]),ServiceAccess{ocr_command:true,baidu_granted:true,..Default::default()},deadline,||Ok(())).unwrap();
    assert!(binding.attach_service_retirement(Arc::new(|| {})));
    let images = crate::macos_launcher_image_session::Images::default();
    let shown=images.synthetic_display(1);
    let image=binding.attach_image(&images,"1",&shown).unwrap();
    assert_ne!(image.id,shown);
    let invocation=serde_json::from_value(json!({"image":image,"apiVersion":1,"requestId":id,"input":"","context":{"platform":"macos","theme":"dark","invokedAt":"2026-11-24T00:00:00Z"}})).unwrap();
    let input=RuntimeInput{invocation,modules:package.runtime_modules().unwrap(),package,binding,deadline};
    let response=xpc::test_engine_port(input,Cancellation(Arc::new(Control::default()))).unwrap();
    let value:Value=serde_json::from_slice(&response.raw).unwrap();
    assert_eq!(value["results"][0]["title"],"fixture recognized");
    assert_eq!(sent().len(),2);
    host.close(||Ok(())).unwrap();
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn both_reference_bearer_scripts_use_installed_consent_and_exact_owner_after_reopen() {
    use super::super::{manifest::PublicPermission, network::macos::offline_broker};
    for (name, package, key, target, title) in [
        ("auth-check", "demo-auth-check", "test-token", "httpbun.com", "认证成功（HTTP 200）"),
        ("demo-credentials", "demo-credentials", "api-token", "api.example.com", "HTTP 200"),
    ] {
        let temp = Temp::new();
        let id = format!("com.uipilot.{name}");
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/public-plugins").join(format!("com.uipilot.{package}")).join("package");
        let mut manifest: Value = serde_json::from_slice(&fs::read(root.join("plugin.json")).unwrap()).unwrap();
        assert_eq!(manifest["supportedPlatforms"], json!(["windows"]));
        manifest["supportedPlatforms"] = json!(["macos"]);
        manifest["runtime"]["entry"] = json!("runtime.js");
        temp.edit(|m| *m = manifest);
        fs::copy(root.join("dist/runtime.js"),temp.0.join("package/runtime.js")).unwrap();
        let first = Arc::new(ManagementState::default());
        let signed_runtime = |host, registry| LauncherRuntime::local_service_with_roles(
            host, registry, Duration::from_secs(5), Some(Arc::new(std::sync::atomic::AtomicU8::new(0))),
        );
        let initial_runtime = signed_runtime(first.clone(), registry());
        first.enable_signed_network_candidate();
        temp.install(&first);
        drop(initial_runtime);
        first.finish_test_host();
        let state = Arc::new(ManagementState::default());
        state.enable_signed_network_candidate();
        let (broker, sent) = offline_broker(vec![(200,b"synthetic response".to_vec())]);
        let owner = id.clone();
        let reads = Arc::new(AtomicU64::new(0));
        let counted = reads.clone();
        state.with(&temp.0, |m| {
            let inventory = m.list()?;
            assert_eq!(inventory.plugins[0].network_credentials[0].host, target);
            assert_eq!(inventory.plugins[0].network_credentials[0].setting_key,key);
            m.use_test_bearer(Arc::new(move |plugin, setting| {
                assert_eq!((plugin,setting),(owner.as_str(),key));
                counted.fetch_add(1, Ordering::SeqCst);
                Ok(Some(crate::macos_keychain::SecretBytes::new(b"sample-token".to_vec())))
            }));
            m.use_test_network(broker);
            Ok(())
        }).unwrap();
        let registry=registry();
        let runtime=signed_runtime(state.clone(),registry.clone());
        start(&runtime,&registry);
        let query = format!("/{name} request");
        let Route::Published(ok)=launch(&runtime,&temp.0,1,&query,true).unwrap() else {panic!("missing command")};
        assert_eq!(ok.items[0].title,title);
        assert_eq!(sent()[0].0,target);
        state.with(&temp.0, |m| {
            let rev=m.list()?.revision;
            m.permission(&id,PublicPermission::NetworkHttps,false,&rev)?;
            Ok(())
        }).unwrap();
        let Route::Published(denied)=launch(&runtime,&temp.0,2,&query,true).unwrap() else {panic!("missing command")};
        assert_eq!(denied.items[0].title,"PermissionDeniedError");
        assert_eq!(reads.load(Ordering::SeqCst),2);
        assert!(sent().is_empty());
        drain(&runtime,&state);
    }
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn released_ocr_document_action_reaches_the_fixed_offline_provider_with_its_original() {
    use super::super::{manifest::{PublicPluginHost,PublicPlatform},package_macos::PanelContent,request_contract::PluginRequestContext,
        webview_audio_guard::{NativeNavigation,WebViewGuardAuthority,WebViewGuardError,WebViewGuardOwner,complete_bootstrap}};
    struct Navigation;
    impl NativeNavigation for Navigation {fn navigate(&mut self)->Result<(),WebViewGuardError>{Ok(())}}
    let temp = Temp::new();
    let root = temp.0.join("ocr");
    let dist = root.join("dist");
    fs::create_dir_all(&dist).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/public-plugins");
    fs::copy(fixtures.join("macos-share/ocr.json"),root.join("plugin.json")).unwrap();
    for name in ["panel.html","panel.js","providers.js","runtime.js","panel-model.js"] {
        fs::copy(fixtures.join("macos-ocr").join(name),dist.join(name)).unwrap();
    }
    let package = PanelContent::released_fixture(&root,false,&PublicPluginHost{platform:PublicPlatform::Windows,version:[0,22,0],api_version:1}).unwrap();
    let host = Arc::new(ManagementState::default());
    let (prepare,_)=crate::credentials::macos::synthetic_baidu(&temp.0);
    assert!(host.register_baidu(Arc::new(prepare)));
    let (broker, sent)=super::super::network::macos::offline_broker(vec![(200,br#"{"access_token":"fixture","scope":"brain_ocr","expires_in":9}"#.to_vec()),(200,br#"{"words_result":[{"words":"first"},{"words":"second"}]}"#.to_vec())]);
    host.with(&temp.0,|m|{m.seed_candidate_panel(package); m.use_test_network(broker); Ok(())}).unwrap();
    let runtime = LauncherRuntime::local_service(host.clone());
    let authority=Arc::new(WebViewGuardAuthority::default());
    let context=PluginRequestContext{plugin_id:"com.uipilot.ocr".into(),plugin_generation:1,request_id:"public-request-000000000000000a".into()};
    let guard=authority.issue(WebViewGuardOwner::Content{label:"isolated-panel".into(),plugin_id:context.plugin_id.clone(),session_generation:12}).unwrap();
    complete_bootstrap(&authority,&guard,&mut Navigation).unwrap();
    let doc=host.attach_guarded_panel(&temp.0,&host.epoch().unwrap(),&context,1,12,authority,guard,None,None).unwrap();
    let images = {
        let mut p=host.panels.lock().unwrap();
        assert!(p.key_receiver(&doc));
        assert!(p.ready(&doc));
        assert!(p.queue_update(&doc,&context,String::new(),InvocationTheme::Dark,"2026-11-24T00:00:00Z".into(),json!({})));
        p.take_update(&doc).unwrap();
        drop(p);
        let attempt=|| serde_json::from_value(json!({"requestId":context.request_id,"action":"recognize","payload":null})).unwrap();
        assert_eq!(runtime.panel_action(&doc,attempt()),Err("PanelRequestBusyError"));
        let mut p=host.panels.lock().unwrap();
        assert!(p.acknowledge(&doc,"12",&context.request_id));
        let chord=serde_json::from_value(json!({"declaration":"Enter","key":"Enter","clientSequence":1,"ctrlKey":false,"metaKey":false,"shiftKey":false,"altKey":false})).unwrap();
        p.queue_key(&doc,chord).unwrap();
        p.take_key(&doc).unwrap();
        assert!(!p.finish_key(&doc,&context.request_id,"2"));
        drop(p);
        assert_eq!(runtime.panel_action(&doc,attempt()),Err("PanelRequestBusyError"));
        let mut p=host.panels.lock().unwrap();
        assert!(p.finish_key(&doc,&context.request_id,"1"));
        p.images(&doc).unwrap()
    };
    let launcher=crate::macos_launcher_image_session::Images::default();
    let display=launcher.synthetic_display(1);
    images.replace(launcher.confirmed("1",&display)).unwrap();
    launcher.reset(None);
    let action=|id:&str|serde_json::from_value(json!({"requestId":context.request_id,"action":"recognize","imageId":id,"payload":{"providerId":"baidu"}})).unwrap();
    assert_eq!(runtime.panel_action(&doc,action(&display)),Err("PanelRequestCancelledError"));
    assert!(sent().is_empty());
    assert_eq!(runtime.panel_action(&doc,action("panel-image-12-2")).unwrap(),json!({"ok":true,"text":"first\nsecond","lines":["first","second"]}));
    let calls=sent();
    assert_eq!(calls.len(),2);
    assert!(calls.iter().all(|call|call.0=="aip.baidubce.com"));
    let (delayed, slow)=super::super::network::macos::tests::late_broker();
    host.with(&temp.0,|m|{m.use_test_network(delayed);Ok(())}).unwrap();
    let first = action("panel-image-12-2");
    let rt=runtime.clone();
    let document=doc.clone();
    let job=thread::spawn(move || rt.panel_action(&document,first));
    tauri::async_runtime::block_on(async {tokio::time::timeout(Duration::from_secs(3),slow.started.notified()).await.unwrap()});
    assert_eq!(runtime.panel_action(&doc,action("panel-image-12-2")),Err("PanelRequestBusyError"));
    images.replace(None).unwrap();
    slow.resume.notify_one();
    assert_eq!(job.join().unwrap(),Err("PanelRequestCancelledError"));
    assert_eq!(runtime.panel_action(&doc,action("panel-image-12-2")),Err("PanelRequestCancelledError"));
    host.panels.lock().unwrap().close();
    assert_eq!(runtime.panel_action(&doc,action("panel-image-12-2")),Err("ExpiredPanelSession"));
    assert!(sent().is_empty());
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn cold_candidate_inventory_precedes_first_paste_target_capture() {
    use super::super::manifest::PublicPermission::ClipboardPaste;
    let temp = Temp::new();
    let install = ManagementState::default();
    install.enable_signed_network_candidate();
    install.warm_paste_inventory(&temp.0).unwrap();
    assert!(!install.paste_capture_needed());
    assert!(!temp.0.join("plugin-management-v1").exists());
    temp.edit(|manifest| {
        manifest["runtime"]["resultActions"] = json!(true);
        manifest["permissions"] = json!(["clipboard.write","clipboard.paste"]);
        manifest["minimumHostVersion"] = json!("0.14.0");
    });
    temp.install(&install);
    let competing = ManagementState::default();
    competing.enable_signed_network_candidate();
    assert!(competing.warm_paste_inventory(&temp.0).is_err());
    assert!(!competing.paste_capture_needed());
    drop(install);

    let ordinary = ManagementState::default();
    ordinary.warm_paste_inventory(&temp.0).unwrap();
    assert!(!ordinary.paste_capture_needed());
    let cold = ManagementState::default();
    cold.enable_signed_network_candidate();
    assert!(!cold.paste_capture_needed());
    cold.warm_paste_inventory(&temp.0).unwrap();
    assert!(cold.paste_capture_needed());
    cold.with(&temp.0, |manager| {
        let rev = manager.list()?.revision;
        manager.permission(ID, ClipboardPaste, false, &rev)?;
        Ok(())
    }).unwrap();
    drop(cold);
    let revoked = ManagementState::default();
    revoked.enable_signed_network_candidate();
    revoked.warm_paste_inventory(&temp.0).unwrap();
    assert!(!revoked.paste_capture_needed());
}

#[cfg(feature="macos-plugin-runtime-acceptance")]
#[test]
fn scoped_main_result_paste_requires_submit_write_and_exact_surface() {
    use super::super::manifest::{parse_manifest_profile, PublicPluginHost, PublicPlatform};
    let host=PublicPluginHost::current(PublicPlatform::Macos);
    let mut source:Value=serde_json::from_slice(include_bytes!("../../../examples/public-plugins/com.uipilot.text-snippet/package/plugin.json")).unwrap();
    source["supportedPlatforms"]=json!(["macos"]);
    let accepts=|manifest:&Value|parse_manifest_profile(&serde_json::to_vec(manifest).unwrap(),&host,true).is_ok();
    assert!(accepts(&source));
    let mut legacy=source.clone();
    let mut first=legacy["commands"][0].clone();
    first.as_object_mut().unwrap().remove("id");
    legacy.as_object_mut().unwrap().remove("commands");
    legacy["command"]=first;
    assert!(accepts(&legacy));
    for (ptr,value) in [
        ("/commands/1/activationMode",json!("live")),
        ("/commands/0/outputMode",json!("panel")),
        ("/commands/1/outputMode",json!("window")),
        ("/permissions",json!(["clipboard.paste"])),
        ("/permissions",json!(["clipboard.write","clipboard.paste","network.https"])),
        ("/runtime/resultActions",json!(false)),
    ] {
        let mut changed=source.clone();
        *changed.pointer_mut(ptr).unwrap()=value;
        assert!(!accepts(&changed),"{ptr}");
    }
}

#[cfg(feature="macos-plugin-runtime-acceptance")]
#[test]
fn released_snippet_publishes_opaque_action_metadata_from_the_command_entry() {
    let temp=Temp::new();
    let host=Arc::new(ManagementState::default());
    let path=Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/public-plugins/com.uipilot.text-snippet/package").canonicalize().unwrap();
    use std::io::Write;
    use super::super::manifest::PublicPermission::ClipboardPaste;
    let old = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/public-plugins/text-snippet-1.1");
    let archive = |manifest: &Path, module: &Path, name: &str| {
        let destination=temp.0.join(format!("{name}.uipilot-plugin"));
        let mut package=zip::ZipWriter::new(fs::File::create(&destination).unwrap());
        let mut manifest:Value=serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
        manifest["supportedPlatforms"]=json!(["windows","macos"]);
        for (name, bytes) in [("plugin.json",serde_json::to_vec(&manifest).unwrap()),
            ("dist/runtime.js",fs::read(module).unwrap()),("icon.png",fs::read(path.join("icon.png")).unwrap())] {
            package.start_file(name,zip::write::SimpleFileOptions::default()).unwrap();
            package.write_all(&bytes).unwrap();
        }
        package.finish().unwrap();
        destination
    };
    let base=archive(&old.join("plugin.json"),&old.join("runtime.js"),"base");
    let upgrade=archive(&path.join("plugin.json"),&path.join("dist/runtime.js"),"upgrade");
    let prepare=|m:&mut super::super::management_macos::Management,path:&Path|{
        let revision=m.list()?.revision;
        let selection=m.reserve(SourceKind::Archive,&revision)?;
        m.selected(selection,Some(path))
    };
    host.with(&temp.0,|m|{
        assert!(prepare(m,&upgrade).is_err());
        Ok(())
    }).unwrap();
    // Use normal signed inventory admission with no CEF roles. Only the Apple
    // XPC peer is substituted by the local product service ABI in this test.
    let signed_runtime = |host: Arc<ManagementState>| LauncherRuntime::local_service_with_roles(
        host, registry(), Duration::from_secs(30), Some(Arc::new(std::sync::atomic::AtomicU8::new(0))),
    );
    let runtime = signed_runtime(host.clone());
    host.enable_signed_network_candidate();
    host.with(&temp.0,|m|{
        let initial=prepare(m,&base)?.unwrap();
        m.commit(&initial.token,&initial.expected_revision,initial.required_permissions)?;
        Ok(())
    }).unwrap();
    start(&runtime,&runtime.registry);
    let Route::Published(before)=launch(&runtime,&temp.0,1,"/text-snippet saved before upgrade",true).unwrap() else {panic!()};
    let row=&before.items[0];
    let actions=&row.result_actions.as_ref().unwrap().actions;
    assert_eq!(actions.len(),2);
    let stage = temp.0.join("plugin-management-v1/inventory/com.uipilot.inventory/plugins.pending");
    fs::write(&stage, b"occupied fixture").unwrap();
    assert_eq!(host.with(&temp.0, |m| m.favorite("com.uipilot.text-snippet", "transform", true)),
        Err(super::super::management_macos::Error::FavoriteNotSaved));
    fs::remove_file(stage).unwrap();
    host.with(&temp.0, |manager| manager.favorite("com.uipilot.text-snippet", "transform", true)).unwrap();
    let save=super::super::result_action::ExecuteResultActionRequest {
        request_id:before.request_id.clone(),result_id:row.result_id.clone(),action_id:actions[1].action_id.clone()
    };
    assert!(matches!(runtime.execute_action(&temp.0,&save,|_,_|panic!(),|_,_|panic!()),super::super::result_action::ResultActionOutcome::ResultsUpdated{..}));
    drain(&runtime,&host);
    host.with(&temp.0,|m|{
        let pending=prepare(m,&upgrade)?.unwrap();
        assert_eq!(pending.required_permissions,vec![ClipboardPaste]);
        m.cancel(&pending.token)?;
        let pending=prepare(m,&upgrade)?.unwrap();
        assert!(m.commit(&pending.token,&pending.expected_revision,vec![]).is_err());
        assert_eq!(m.list()?.plugins[0].version,"1.1.0");
        let pending=prepare(m,&upgrade)?.unwrap();
        m.commit(&pending.token,&pending.expected_revision,vec![ClipboardPaste])?;
        Ok(())
    }).unwrap();
    drop(runtime);
    host.finish_test_host();
    let host=Arc::new(ManagementState::default());
    host.enable_signed_network_candidate();
    let runtime=signed_runtime(host.clone());
    assert!(!host.paste_capture_needed());
    host.warm_paste_inventory(&temp.0).unwrap();
    assert!(host.paste_capture_needed());
    start(&runtime,&runtime.registry);
    let Route::Published(restored)=launch(&runtime,&temp.0,1,"/latest-snippet",true).unwrap() else {panic!()};
    assert_eq!(restored.items[0].detail.as_deref(),Some("saved before upgrade"));
    let Route::Published(response)=launch(&runtime,&temp.0,2,"/text-snippet https://example.org/a?q=1",true).unwrap() else{panic!("expected action rows")};
    let row=&response.items[0];
    let menu=row.result_actions.as_ref().unwrap();
    assert_eq!(menu.actions.iter().map(|a|a.title.as_str()).collect::<Vec<_>>(),["复制","保存为最新片段","在浏览器打开","粘贴到原应用"]);
    let metadata=serde_json::to_value(menu).unwrap().to_string();
    assert!(!metadata.contains("https://") && !metadata.contains("payload") && !metadata.contains("expectedRevision"));
    assert_eq!(menu.default_action_id.as_ref(),Some(&menu.actions[0].action_id));
    assert!(runtime.registry.resolve_with_ticket(&response.request_id,&row.result_id).is_err());
    use super::super::result_action::{ExecuteResultActionRequest,ResultActionOutcome,ResultActionErrorCode};
    let select=|response:&SearchResponse,index:usize|{
        let row=&response.items[0];
        ExecuteResultActionRequest{request_id:response.request_id.clone(),result_id:row.result_id.clone(),action_id:row.result_actions.as_ref().unwrap().actions[index].action_id.clone()}
    };
    let paste=select(&response,3);
    assert_eq!(runtime.paste_invocation(&paste),Some(1));
    let rejected=runtime.execute_with_paste(&temp.0,&paste,|_,_|panic!(),|_,_|panic!(),|_,_,_|Err(ResultActionErrorCode::PasteInputBusy));
    assert!(matches!(rejected,ResultActionOutcome::Failed{code:ResultActionErrorCode::PasteInputBusy,source_consumed:false}));
    let open=select(&response,2);
    assert!(matches!(runtime.execute_action(&temp.0,&open,|_,_|panic!(),|url,admit|{assert_eq!(url,"https://example.org/a?q=1");admit()}),ResultActionOutcome::UrlOpened));
    assert!(matches!(runtime.execute_action(&temp.0,&open,|_,_|panic!(),|_,admit|admit()),ResultActionOutcome::Failed{code:ResultActionErrorCode::ActionAlreadyExecuted,..}));
    let Route::Published(fresh)=launch(&runtime,&temp.0,3,"/text-snippet save me",true).unwrap() else{panic!()};
    let save=select(&fresh,1);
    let ResultActionOutcome::ResultsUpdated{response:saved}=runtime.execute_action(&temp.0,&save,|_,_|panic!(),|_,_|panic!()) else{panic!("action failed")};
    assert_ne!(saved.request_id,fresh.request_id);
    let Route::Published(latest)=launch(&runtime,&temp.0,4,"/latest-snippet",true).unwrap() else{panic!()};
    assert_eq!(latest.items[0].detail.as_deref(),Some("save me"));
    let copy=select(&latest,0);
    assert!(matches!(runtime.execute_action(&temp.0,&copy,|text,admit|{assert_eq!(text,"save me");admit()},|_,_|panic!()),ResultActionOutcome::Copied));
    let Route::Published(to_paste)=launch(&runtime,&temp.0,5,"/text-snippet 再次🙂",true).unwrap() else{panic!()};
    let paste=select(&to_paste,2);
    let retained=std::cell::OnceCell::new();
    let attempt=||runtime.execute_with_paste(&temp.0,&paste,|_,_|panic!(),|_,_|panic!(),|text,claim,lease| {
        assert_eq!(text,"再次🙂"); if !claim(){return Err(ResultActionErrorCode::StaleRequest);} retained.set(lease.get().unwrap().clone()).ok().unwrap(); Ok(())
    });
    assert!(matches!(attempt(),ResultActionOutcome::PasteSent));
    assert!(matches!(attempt(),ResultActionOutcome::Failed{source_consumed:true,..}));
    runtime.retire_actions(&latest.request_id);
    assert!(matches!(runtime.execute_action(&temp.0,&copy,|_,_|panic!(),|_,_|panic!()),ResultActionOutcome::Failed{code:ResultActionErrorCode::StaleRequest,..}));
    host.reset_page();
    let lease=retained.get().unwrap();
    assert!(lease.valid());
    for granted in [false,true] {
        host.with(&temp.0,|m|{
            let rev=m.list()?.revision;
            m.permission("com.uipilot.text-snippet",ClipboardPaste,granted,&rev)?;
            Ok(())
        }).unwrap();
        assert!(!lease.valid());
    }

}

#[cfg(feature="macos-plugin-runtime-acceptance")]
#[test]
fn signed_result_actions_require_exact_consent_and_reopen_through_normal_management(){
    use super::super::result_action::*;
    use super::super::manifest::PublicPermission;
    let temp=Temp::new();
    temp.edit(|m|{
        m["permissions"]=json!(["url.open"]);
        m["runtime"]["resultActions"]=json!(true);
        m["minimumHostVersion"]=json!("0.12.0");
        m["command"]["activationMode"]=json!("submit");
    });
    fs::write(temp.0.join("package/runtime.js"),"export async function onCommand(i){return {requestId:i.requestId,results:[{id:'one',title:'Link',actions:[{id:'open',title:'Open',type:'openUrl',url:'https://example.org/'}]}]}};export async function onAction(i){return {requestId:i.requestId,results:[]}}").unwrap();
    let state=Arc::new(ManagementState::default());
    state.with(&temp.0,|m|{
        let rev=m.list()?.revision;
        let select=m.reserve(SourceKind::Directory,&rev)?;
        assert!(m.selected(select,Some(&temp.0.join("package"))).is_err());Ok(())
    }).unwrap();
    state.enable_signed_network_candidate();
    temp.install(&state);
    drop(state);
    let state=Arc::new(ManagementState::default());
    state.enable_signed_network_candidate();
    let runtime=LauncherRuntime::local_service(state.clone());
    start(&runtime,&runtime.registry);
    let Route::Published(first)=launch(&runtime,&temp.0,1,"/settings-demo test",true).unwrap() else{panic!()};
    let row=&first.items[0];
    let request=ExecuteResultActionRequest{request_id:first.request_id.clone(),result_id:row.result_id.clone(),action_id:row.result_actions.as_ref().unwrap().actions[0].action_id.clone()};
    let outcome=runtime.execute_action(&temp.0,&request,|_,_|panic!(),|_,admit|{
        state.with(&temp.0,|m|{
            let rev=m.list()?.revision;
            m.permission(ID,PublicPermission::UrlOpen,false,&rev)?;
            Ok(())
        }).unwrap();
        assert!(!admit());false
    });
    assert!(matches!(outcome,ResultActionOutcome::Failed{source_consumed:false,..}));
    assert!(matches!(launch(&runtime,&temp.0,2,"/settings-demo test",true),Err(Error::PermissionDenied)));
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn runtime_faults_from_real_handler_reset_on_success_and_survive_reopen() {
    let temp = Temp::new();
    fs::write(temp.0.join("package/runtime.js"), r#"export async function onCommand(input) {
        if (input.input === 'fail') throw Error('private details');
        return { requestId:input.requestId, results:[{id:"ok", title:"OK"}] };
    }"#).unwrap();
    let host = Arc::new(ManagementState::default());
    temp.install(&host);
    host.enable_signed_network_candidate();
    let runtime = LauncherRuntime::local_service(host.clone());
    start(&runtime, &runtime.registry);
    for (i, arg) in ["fail", "fail", "ok", "fail", "fail", "fail"].iter().enumerate() {
        let r = launch(&runtime, &temp.0, i as u64 + 1, &format!("/settings-demo {arg}"), true);
        if *arg == "ok" { assert!(matches!(r, Ok(Route::Published(_))), "{:?}", r.err()); }
        else { assert!(matches!(r, Err(Error::PluginExecution))); }
        assert_eq!(host.with(&temp.0, |m| Ok(m.list()?.plugins[0].enabled)).unwrap(), i < 5);
    }
    drop(runtime);
    host.finish_test_host();
    let host = Arc::new(ManagementState::default());
    host.enable_signed_network_candidate();
    let revision = host.with(&temp.0, |m| {
        let report = serde_json::to_value(m.diagnostic(ID).unwrap()).unwrap();
        assert_eq!(report["state"]["fault"], "runtimeUnavailable");
        Ok(m.list()?.revision)
    }).unwrap();
    assert!(host.set_enabled(&temp.0, host.epoch().unwrap(), ID, true, &revision).is_err());
    let _runtime = LauncherRuntime::local_service(host.clone());
    let saved = host.set_enabled(&temp.0, host.epoch().unwrap(), ID, true, &revision).unwrap();
    assert!(saved.plugins[0].enabled);
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn signed_enable_rechecks_disabled_legacy_install_without_fault() {
    let temp = Temp::new();
    let host = Arc::new(ManagementState::default());
    fs::write(temp.0.join("package/runtime.js"), "export const noHandler = true;").unwrap();
    temp.install(&host);
    let revision = host.with(&temp.0, |m| {
        let revision = m.list()?.revision;
        Ok(m.enabled(ID, false, &revision)?.revision)
    }).unwrap();
    host.enable_signed_network_candidate();
    let _runtime = LauncherRuntime::local_service(host.clone());
    assert!(matches!(host.set_enabled(&temp.0, host.epoch().unwrap(), ID, true, &revision),
        Err(super::super::management_macos::Error::RuntimeNotReady)));
    host.with(&temp.0, |m| {
        let report = serde_json::to_value(m.diagnostic(ID)?).unwrap();
        assert_eq!(report["state"]["enabled"], false);
        assert_eq!(report["state"]["fault"], Value::Null);
        assert_eq!(report["lastOperation"]["operation"], "enable");
        assert_eq!(report["lastOperation"]["phase"], "readiness");
        assert_eq!(report["lastOperation"]["stateCommitOutcome"], "notAttempted");
        Ok(())
    }).unwrap();
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn current_cpu_deadline_counts_after_exit_and_success_resets_timeouts() {
    let temp = Temp::new();
    fs::write(temp.0.join("package/runtime.js"), r#"export async function onCommand(i) {
        if (i.input === 'loop') { while (true) {} }
        return {requestId:i.requestId,results:[{id:'ok',title:'OK'}]};
    }"#).unwrap();
    let host = Arc::new(ManagementState::default());
    temp.install(&host);
    let runtime = LauncherRuntime::local_service_with_budget(host.clone(), Duration::from_millis(180));
    start(&runtime, &runtime.registry);
    for (i, arg) in ["loop","loop","ok","loop","loop","loop"].into_iter().enumerate() {
        let response = launch(&runtime, &temp.0, i as u64+1, &format!("/settings-demo {arg}"), true);
        if arg == "ok" { assert!(matches!(response, Ok(Route::Published(_)))); }
        else { assert!(matches!(response, Err(Error::PluginTimeout)), "{:?}",response.err()); }
        assert_eq!(host.with(&temp.0, |m| Ok(m.list()?.plugins[0].enabled)).unwrap(), i < 5);
    }
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn timeout_receipt_after_hide_does_not_fault_the_reopened_plugin() {
    struct Held {
        presented: mpsc::SyncSender<()>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl RuntimeTransport for Held {
        fn timeout_proof(&self) -> bool { true }
        fn run(&self, input: RuntimeInput, _: Cancellation) -> Result<TerminalResult, Error> {
            if input.invocation.input == "held" {
                thread::sleep(input.deadline.saturating_duration_since(Instant::now()));
                self.presented.send(()).unwrap();
                self.release.lock().unwrap().recv_timeout(Duration::from_secs(2)).unwrap();
                return Err(Error::PluginTimeout);
            }
            Err(Error::PluginExecution)
        }
    }
    let temp = Temp::new();
    let host = Arc::new(ManagementState::default());
    temp.install(&host);
    let (posted, received) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::channel();
    let registry = ResultRegistries::default().main().clone();
    let runtime = LauncherRuntime::with_transport(host.clone(), registry.clone(),
        Arc::new(Held { presented: posted, release: Mutex::new(wait) }), Duration::from_millis(150));
    start(&runtime, &registry);
    thread::scope(|scope| {
        let old = scope.spawn(|| launch(&runtime, &temp.0, 1, "/settings-demo held", true));
        received.recv_timeout(Duration::from_secs(2)).unwrap();
        runtime.invalidate_current();
        release.send(()).unwrap();
        assert!(matches!(old.join().unwrap(), Ok(Route::Stale)));
    });
    registry.on_show("2".into());
    runtime.begin_invocation(2);
    for sequence in 1..=2 {
        assert!(matches!(runtime.route(&temp.0, 2, sequence, "/settings-demo fail",
            InvocationTheme::Dark, true, None), Err(Error::PluginExecution)));
    }
    assert!(host.with(&temp.0, |m| Ok(m.list()?.plugins[0].enabled)).unwrap());
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn three_demo_return_frozen_service_and_copy() {
    let temp = Temp::new();
    let package = temp.0.join("package");
    fs::remove_dir_all(&package).unwrap();
    super::super::package_macos::write_cef_reference_package("return", &package);
    let state = Arc::new(ManagementState::default());
    temp.install(&state);
    let registry = registry();
    let runtime = LauncherRuntime::local_service_with_registry(state, registry.clone(), Duration::from_secs(5));
    start(&runtime, &registry);
    let Route::Published(response) = launch(&runtime, &temp.0, 1, "/demo-return 中文", true).unwrap() else {
        panic!("expected main result")
    };
    let row = &response.items[0];
    assert!(row.has_default_action && row.title.starts_with("中文 "));
    runtime.copy_result(&temp.0, &response.request_id, &row.result_id, |text, admit| {
        assert_eq!(text, row.title);
        assert!(admit());
        assert!(!admit());
        Ok(HostCopyOutcome::Accepted)
    }).unwrap();
}

#[cfg(feature = "macos-plugin-signed-presentation")]
#[path = "runtime_https_surface_tests.rs"]
mod runtime_https_surface;

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn submit_main_result_notification_is_request_bound_and_revocation_cancels_delayed_delivery() {
    use crate::public_plugins::{manifest::PublicPermission, notifications_macos::Notifications};

    let temp = Temp::new();
    temp.edit(|m| m["permissions"] = json!(["notifications.publish"]));
    fs::write(temp.0.join("package/runtime.js"), r#"
        export async function onCommand(i,api) {
          const publish=() => api.notifications.publish({content:'instant'});
          let title='accepted';
          try {
            if (i.input === 'now') {
              await publish();
              await publish();
            } else {
              await api.notifications.schedule({content:i.input,delayMs:10000});
            }
          } catch(e) { title=e.code; }
          return {requestId:i.requestId, results:[{id:'status',title}]};
        }
    "#).unwrap();
    let host=Arc::new(ManagementState::default());
    let registry=registry();
    let runtime=LauncherRuntime::local_service_with_roles(host.clone(),registry.clone(),Duration::from_secs(5),
        Some(Arc::new(std::sync::atomic::AtomicU8::new(0))));
    let events=Arc::new(Mutex::new(Vec::new()));
    let observed=events.clone();
    let notifications=Notifications::new(Arc::new(crate::macos_messages::Messages::load(&temp.0)),
        move |_,_,text| observed.lock().unwrap().push(text.to_owned()));
    assert!(host.register_notifications(notifications.clone()));
    let preview=host.with(&temp.0,|m|{
        let rev=m.list()?.revision;
        let choice=m.reserve(SourceKind::Directory,&rev)?;
        Ok(m.selected(choice,Some(&temp.0.join("package")))?.unwrap())
    }).unwrap();
    assert_eq!(preview.required_permissions,[PublicPermission::NotificationsPublish]);
    host.commit_install(&temp.0,host.epoch().unwrap(),&preview.token,&preview.expected_revision,preview.required_permissions).unwrap();
    start(&runtime,&registry);
    let submit=|seq, text:&str| {
        let query=format!("/settings-demo {text}");
        let Route::Published(response)=launch(&runtime,&temp.0,seq,&query,true).unwrap() else {panic!("missing result")};
        response.items[0].title.clone()
    };
    assert_eq!(submit(1,"now"),"alreadyPublished");
    assert_eq!(events.lock().unwrap().as_slice(), ["instant"]);
    assert_eq!(submit(2,"scheduled"),"accepted");
    notifications.deliver_due(Instant::now());
    assert_eq!(events.lock().unwrap().as_slice(), ["instant"]);
    notifications.deliver_due(Instant::now()+Duration::from_secs(11));
    assert_eq!(events.lock().unwrap().as_slice(), ["instant","scheduled"]);
    assert_eq!(submit(3,"retired"),"accepted");
    let grant=|enabled| host.with(&temp.0,|m|{
        let rev=m.list()?.revision;
        m.permission(ID,PublicPermission::NotificationsPublish,enabled,&rev)?;
        Ok(())
    }).unwrap();
    grant(false);
    assert_eq!(submit(4,"denied"),"permissionDenied");
    grant(true);
    notifications.deliver_due(Instant::now()+Duration::from_secs(11));
    assert_eq!(events.lock().unwrap().as_slice(), ["instant","scheduled"]);
    drain(&runtime,&host);
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[test]
fn installed_process_actions_list_revoke_regrant_stop_and_reject_replay() {
    use super::super::manifest::PublicPermission::{ProcessList, ProcessTerminate};
    use super::super::result_action::{ExecuteResultActionRequest, ResultActionOutcome};
    let temp = Temp::new();
    temp.edit(|m| {
        m["minimumHostVersion"] = json!("0.22.1");
        m["permissions"] = json!(["process.list", "process.terminate"]);
        m["runtime"]["resultActions"] = json!(true);
    });
    fs::write(temp.0.join("package/runtime.js"), r#"
        export async function onCommand(i, api) {
            let processes;
            try { processes = await api.processes.list(); }
            catch (e) { return {requestId:i.requestId, results:[{id:'status', title:e.code}]}; }
            const target = processes.find(p => String(p.pid) === i.input);
            return {requestId:i.requestId, results:target ? [{id:'child', title:target.name,
                actions:[{type:'terminateProcess', id:'stop', title:'Stop', target, force:false}]}] : []};
        }
        export async function onAction(i) { return {requestId:i.requestId, results:[]}; }
    "#).unwrap();
    let host = Arc::new(ManagementState::default());
    host.enable_signed_network_candidate();
    let registry = registry();
    let runtime = LauncherRuntime::local_service_with_roles(host.clone(), registry.clone(),
        Duration::from_secs(10), Some(Arc::new(std::sync::atomic::AtomicU8::new(0))));
    let preview = host.with(&temp.0, |m| {
        let rev = m.list()?.revision;
        let choice = m.reserve(SourceKind::Directory, &rev)?;
        Ok(m.selected(choice, Some(&temp.0.join("package")))?.unwrap())
    }).unwrap();
    assert_eq!(preview.required_permissions, [ProcessList, ProcessTerminate]);
    host.commit_install(&temp.0, host.epoch().unwrap(), &preview.token,
        &preview.expected_revision, preview.required_permissions).unwrap();
    start(&runtime, &registry);
    let mut child = std::process::Command::new("/bin/sleep").arg("15").spawn().unwrap();
    let query = format!("/settings-demo {}", child.id());
    let submit = |seq| {
        let Route::Published(response) = launch(&runtime,&temp.0,seq,&query,true).unwrap() else { panic!("missing results") };
        response
    };
    let select = |response: &SearchResponse| {
        let row = &response.items[0];
        let action = &row.result_actions.as_ref().unwrap().actions[0];
        let process = action.process.as_ref().unwrap();
        assert_eq!(process.pid, child.id());
        assert_eq!(process.name, "sleep");
        assert!(!process.force);
        assert!(!serde_json::to_string(row).unwrap().contains("token"));
        ExecuteResultActionRequest { request_id: response.request_id.clone(), result_id: row.result_id.clone(),
            action_id: action.action_id.clone() }
    };
    let execute = |request| runtime.execute_action(&temp.0, request, |_,_| panic!(), |_,_| panic!());
    let grant = |right, value| host.with(&temp.0, |m| {
        let revision = m.list()?.revision;
        m.permission(ID, right, value, &revision)?;
        Ok(())
    }).unwrap();
    let first = select(&submit(1));
    grant(ProcessTerminate, false);
    assert!(matches!(execute(&first), ResultActionOutcome::Failed {..}));
    grant(ProcessList, false);
    assert_eq!(submit(2).items[0].title, "permissionDenied");
    grant(ProcessList, true);
    grant(ProcessTerminate, true);
    assert!(matches!(execute(&first), ResultActionOutcome::Failed {..}));
    let current = select(&submit(3));
    assert!(child.try_wait().unwrap().is_none());
    assert!(matches!(execute(&current), ResultActionOutcome::ProcessTerminated));
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(child.wait().unwrap().signal(), Some(libc::SIGTERM));
    assert!(matches!(execute(&current), ResultActionOutcome::Failed {..}));
    drain(&runtime, &host);
}
