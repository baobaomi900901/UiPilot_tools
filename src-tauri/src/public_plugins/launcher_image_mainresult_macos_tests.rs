// Windows v0.20 business package, before its migration to Panel (c98c50fb).
use super::*;
use crate::macos_launcher_image_session::Images;
use crate::public_plugins::manifest::{PublicManifestV1, PublicPermission};

const ID: &str = "com.uipilot.baidu-ocr";
const MANIFEST: &[u8] =
    include_bytes!("../../../tests/fixtures/public-plugins/baidu-ocr-mainresult/plugin.json");
const SCRIPT: &[u8] =
    include_bytes!("../../../tests/fixtures/public-plugins/baidu-ocr-mainresult/dist/runtime.js");

fn prepare(temp: &Temp, edit: impl FnOnce(&mut Value), script: &[u8]) {
    let mut manifest: Value = serde_json::from_slice(MANIFEST).unwrap();
    assert_eq!(manifest["supportedPlatforms"], json!(["windows"]));
    manifest["supportedPlatforms"] = json!(["windows", "macos"]);
    edit(&mut manifest);
    temp.edit(|old| *old = manifest);
    fs::remove_file(temp.0.join("package/runtime.js")).unwrap();
    let scripts = temp.0.join("package/dist");
    fs::create_dir(&scripts).unwrap();
    fs::write(scripts.join("runtime.js"), script).unwrap();
}

fn install(temp: &Temp, state: &Arc<ManagementState>) -> Arc<LauncherRuntime> {
    let registry = registry();
    let runtime = LauncherRuntime::local_service_with_roles(
        state.clone(),
        registry.clone(),
        Duration::from_secs(10),
        Some(Arc::new(std::sync::atomic::AtomicU8::new(0))),
    );
    let preview = state
        .with(&temp.0, |manager| {
            let revision = manager.list()?.revision;
            let selection = manager.reserve(SourceKind::Directory, &revision)?;
            Ok(manager
                .selected(selection, Some(&temp.0.join("package")))?
                .unwrap())
        })
        .unwrap();
    state
        .commit_install(
            &temp.0,
            state.epoch().unwrap(),
            &preview.token,
            &preview.expected_revision,
            preview.required_permissions,
        )
        .unwrap();
    start(&runtime, &registry);
    runtime
}

fn permission(state: &ManagementState, temp: &Temp, permission: PublicPermission, grant: bool) {
    state
        .with(&temp.0, |manager| {
            let revision = manager.list()?.revision;
            manager.permission(ID, permission, grant, &revision)?;
            Ok(())
        })
        .unwrap();
}

#[test]
fn original_windows_ocr_returns_text_through_the_signed_image_launcher_and_checks_both_grants() {
    use crate::public_plugins::network::macos::offline_broker;
    use PublicPermission::{CredentialsBaiduOcr, NetworkHttps};

    let temp = Temp::new();
    prepare(&temp, |_| {}, SCRIPT);
    let state = Arc::new(ManagementState::default());
    let (credentials, _disable) = crate::credentials::macos::synthetic_baidu(&temp.0);
    assert!(state.register_baidu(Arc::new(credentials)));
    let runtime = install(&temp, &state);
    let rows = || state.installed_image_commands(&temp.0, true).unwrap();
    let row = rows().pop().unwrap();
    assert_eq!(
        (row.plugin_id.as_str(), row.command_id.as_str()),
        (ID, "default")
    );
    assert!(!row.runnable && !row.panel && row.disabled_reason.is_some());

    let images = Images::default();
    let shown = images.synthetic_display(1);
    let route = |sequence, display: &str| {
        runtime
            .route_image(
                &temp.0,
                1,
                sequence,
                InvocationTheme::Dark,
                &images,
                display,
                ID,
                "default",
            )
            .unwrap()
    };
    assert!(matches!(route(1, &shown), Route::Stale));
    permission(&state, &temp, CredentialsBaiduOcr, true);
    assert!(rows()[0].runnable);
    let (broker, sent) = offline_broker(vec![
        (
            200,
            br#"{"access_token":"test-token","scope":"brain_ocr","expires_in":300}"#.to_vec(),
        ),
        (
            200,
            br#"{"words_result":[{"words":"fixture recognized"}]}"#.to_vec(),
        ),
    ]);
    state
        .with(&temp.0, |m| {
            m.use_test_network(broker);
            Ok(())
        })
        .unwrap();
    assert!(matches!(route(2, "old-display-id"), Route::Stale));
    let Route::Published(result) = route(3, &shown) else {
        panic!("missing OCR result")
    };
    let item = &result.items[0];
    assert_eq!(item.title, "fixture recognized");
    assert!(item.has_default_action);
    let outbound = sent();
    assert_eq!(outbound.len(), 2);
    assert!(outbound.iter().all(|call| call.0 == "aip.baidubce.com"));
    permission(&state, &temp, NetworkHttps, false);
    assert!(!rows()[0].runnable);
    assert!(matches!(route(4, &shown), Route::Stale));
    assert!(sent().is_empty());
    drain(&runtime, &state);
}

fn named_commands(manifest: &mut Value) {
    let mut scan = manifest.as_object_mut().unwrap().remove("command").unwrap();
    scan["id"] = json!("scan");
    manifest["commands"] = json!([scan, {"id":"plain","defaultName":"ocr-status",
        "activationMode":"submit","outputMode":"mainResult","inputRequired":false}]);
}

#[test]
fn named_image_command_receives_only_its_descriptor_and_no_implicit_provider_grant() {
    let temp = Temp::new();
    prepare(&temp, |m| {
        named_commands(m);
        m.as_object_mut().unwrap().remove("network");
        m["permissions"] = json!([]);
    }, br#"export async function onCommand(i,api){
      if(i.commandId!=='scan'||Object.keys(i.image).sort().join()!=='byteLength,height,id,mimeType,width'||
         !Object.isFrozen(i.image)||i.image.mimeType!=='image/png'||!i.image.id.startsWith('request-image-')) throw Error('descriptor');
      if(typeof api.services?.baidu?.ocr==='function') throw Error('undeclared provider');
      return {requestId:i.requestId,results:[{id:'metadata',title:'descriptor only'}]}
    }"#);
    let state = Arc::new(ManagementState::default());
    let runtime = install(&temp, &state);
    let rows = state.installed_image_commands(&temp.0, true).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].command_id, "scan");
    assert!(rows[0].runnable);
    let manifest: PublicManifestV1 =
        serde_json::from_slice(&fs::read(temp.0.join("package/plugin.json")).unwrap()).unwrap();
    assert!(signed_mainresult::admits_invocation(
        &manifest, "scan", true
    ));
    assert!(!signed_mainresult::admits_invocation(
        &manifest, "plain", true
    ));
    assert!(!signed_mainresult::admits_invocation(
        &manifest, "absent", true
    ));
    let images = Images::default();
    let shown = images.synthetic_display(1);
    let route = |seq, cmd| {
        runtime
            .route_image(
                &temp.0,
                1,
                seq,
                InvocationTheme::Dark,
                &images,
                &shown,
                ID,
                cmd,
            )
            .unwrap()
    };
    assert!(matches!(route(1, "plain"), Route::Stale));
    let Route::Published(result) = route(2, "scan") else {
        panic!("missing descriptor result")
    };
    assert_eq!(result.items[0].title, "descriptor only");
    drain(&runtime, &state);
}

#[test]
fn replacing_the_displayed_image_discards_a_late_provider_response() {
    let temp = Temp::new();
    prepare(&temp, |_| {}, SCRIPT);
    let state = Arc::new(ManagementState::default());
    let (credentials, _disable) = crate::credentials::macos::synthetic_baidu(&temp.0);
    assert!(state.register_baidu(Arc::new(credentials)));
    let runtime = install(&temp, &state);
    permission(&state, &temp, PublicPermission::CredentialsBaiduOcr, true);
    let (broker, slow) = crate::public_plugins::network::macos::tests::late_broker();
    state
        .with(&temp.0, |m| {
            m.use_test_network(broker);
            Ok(())
        })
        .unwrap();
    let images = Arc::new(Images::default());
    let shown = images.synthetic_display(1);
    let path = temp.0.clone();
    let pending = {
        let images = images.clone();
        let runtime = runtime.clone();
        thread::spawn(move || {
            runtime.route_image(
                &path,
                1,
                1,
                InvocationTheme::Dark,
                &images,
                &shown,
                ID,
                "default",
            )
        })
    };
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(Duration::from_secs(4), slow.started.notified())
            .await
            .unwrap();
    });
    images.synthetic_display(1);
    slow.resume.notify_one();
    assert!(matches!(pending.join().unwrap(), Ok(Route::Stale)));
    drain(&runtime, &state);
}

#[test]
fn named_provider_rejects_a_previous_request_handle_before_reading_credentials_or_posting_pixels() {
    use crate::public_plugins::network::macos::offline_broker;

    let temp = Temp::new();
    prepare(
        &temp,
        named_commands,
        br#"export async function onCommand(i,api) {
      const old = await api.storage.get('request-image');
      let title = 'bound first handle';
      if (old) {
        if (old === i.image.id) throw Error('handle reused');
        try { await api.services.baidu.ocr({imageId:old}); throw Error('old handle accepted') }
        catch(e) { if (e.name !== 'ExpiredRequestError') throw e }
        const result = await api.services.baidu.ocr({imageId:i.image.id});
        title = result.text;
      }
      await api.storage.set('request-image',i.image.id);
      return {requestId:i.requestId,results:[{id:'scan',title}]}
    }"#,
    );
    let state = Arc::new(ManagementState::default());
    let (credentials, _disable) = crate::credentials::macos::synthetic_baidu(&temp.0);
    let reads = Arc::new(AtomicU64::new(0));
    let observed = reads.clone();
    assert!(state.register_baidu(Arc::new(move |retire| {
        observed.fetch_add(1, Ordering::SeqCst);
        credentials(retire)
    })));
    let runtime = install(&temp, &state);
    permission(&state, &temp, PublicPermission::CredentialsBaiduOcr, true);
    let (broker, sent) = offline_broker(vec![
        (
            200,
            br#"{"access_token":"fixture","scope":"brain_ocr","expires_in":300}"#.to_vec(),
        ),
        (
            200,
            br#"{"words_result":[{"words":"current handle only"}]}"#.to_vec(),
        ),
    ]);
    state
        .with(&temp.0, |m| {
            m.use_test_network(broker);
            Ok(())
        })
        .unwrap();
    let images = Images::default();
    let shown = images.synthetic_display(1);
    for (sequence, title) in [(1, "bound first handle"), (2, "current handle only")] {
        let Route::Published(result) = runtime
            .route_image(
                &temp.0,
                1,
                sequence,
                InvocationTheme::Dark,
                &images,
                &shown,
                ID,
                "scan",
            )
            .unwrap()
        else {
            panic!("no result")
        };
        assert_eq!(result.items[0].title, title);
    }
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    assert_eq!(sent().len(), 2);
    drain(&runtime, &state);
}
