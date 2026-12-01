use super::*;
use crate::public_plugins::{
    launcher_runtime_macos::{LauncherRuntime, Route},
    management_macos::SourceKind,
    manifest::PublicPermission::UiWindow,
};
use std::sync::atomic::AtomicU8;

#[test]
fn action_only_workbench_formats_and_saves_without_authorizing_the_file_picker() {
    let temp = Temp::new();
    let root = temp.root();
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../examples/public-plugins/com.uipilot.demo-json-workbench/package");
    let package = root.join("workbench");
    fs::create_dir_all(package.join("dist")).unwrap();
    for entry in fs::read_dir(source.join("dist")).unwrap() {
        let entry = entry.unwrap();
        fs::copy(entry.path(), package.join("dist").join(entry.file_name())).unwrap();
    }
    let mut manifest: Value =
        serde_json::from_slice(&fs::read(source.join("plugin.json")).unwrap()).unwrap();
    assert_eq!(manifest["version"], "1.1.1");
    manifest["supportedPlatforms"] = json!(["windows", "macos"]);
    manifest["permissions"] = json!(["ui.window"]);
    fs::write(
        package.join("plugin.json"),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let host = Arc::new(ManagementState::default());
    let registry = crate::result_registry::ResultRegistries::default()
        .main()
        .clone();
    registry.on_show("1".into());
    let runtime = LauncherRuntime::local_service_with_roles(
        host.clone(),
        registry,
        std::time::Duration::from_secs(5),
        Some(Arc::new(AtomicU8::new(2))),
    );
    let prepared = host
        .with(root, |m| {
            let revision = m.list()?.revision;
            let selection = m.reserve(SourceKind::Directory, &revision)?;
            Ok(m.selected(selection, Some(&package))?.unwrap())
        })
        .unwrap();
    assert_eq!(prepared.required_permissions, [UiWindow]);
    host.commit_install(
        root,
        host.epoch().unwrap(),
        &prepared.token,
        &prepared.expected_revision,
        prepared.required_permissions,
    )
    .unwrap();
    runtime.begin_invocation(1);
    let Route::Window(ticket) = runtime
        .route(
            root,
            1,
            1,
            "/json-workbench",
            PluginInvocationTheme::Light,
            true,
            None,
        )
        .unwrap()
    else {
        panic!("expected installed Window command")
    };
    let authority = Arc::new(WebViewGuardAuthority::default());
    let guard = authority
        .issue(WebViewGuardOwner::Content {
            label: "action-only".into(),
            plugin_id: "com.uipilot.json-workbench".into(),
            session_generation: 1,
        })
        .unwrap();
    complete_bootstrap(&authority, &guard, &mut Navigation).unwrap();
    let life = Arc::new(());
    let destination = WindowDestination {
        guard: guard.clone(),
        authority: authority.clone(),
        session: 1,
        alive: Arc::downgrade(&life),
        channel: None,
    };
    let doc = ticket
        .initialize(&runtime, root, &destination)
        .unwrap()
        .attach(1, authority, guard)
        .unwrap();
    let update = doc.take().unwrap();
    assert!(doc.acknowledge(&update.request_id));
    let request = &update.request_id;
    let action = |id: &str, name: &str, payload: Value| -> Value {
        let bytes =
            serde_json::to_vec(&json!({"requestId":id,"action":name,"payload":payload})).unwrap();
        serde_json::from_str(&basic_renderer_call(host.clone(), doc.clone(), 30, &bytes).unwrap())
            .unwrap()
    };
    let result = action(request, "format", json!({"text":"[1]"}));
    assert_eq!(result["data"]["formatted"], "[\n  1\n]");
    let save = json!({"expectedRevision":0,"text":"[1]"});
    assert_eq!(
        action("old", "save", save.clone())["error"],
        "ExpiredWindowSessionError"
    );
    assert_eq!(action(request, "save", save.clone())["data"]["revision"], 1);
    assert_eq!(
        action(request, "save", save.clone())["data"]["code"],
        "revision-conflict"
    );
    assert_eq!(action(request, "load", Value::Null)["data"]["text"], "[1]");
    let denied = renderer_open_file(
        host.clone(),
        doc.clone(),
        request,
        Box::new(FakePicker {
            path: None,
            choose: Arc::new(|| panic!("picker opened without files.openText")),
            focus: Default::default(),
        }),
    )
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&denied).unwrap()["error"],
        "FileOpenPermissionError"
    );
    doc.close();
    let late =
        serde_json::to_vec(&json!({"requestId":request,"action":"save","payload":save})).unwrap();
    assert!(basic_renderer_call(host, doc, 30, &late).is_none());
}
