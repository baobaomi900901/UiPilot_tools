use super::*;
use crate::public_plugins::{
    launcher_runtime_macos::LauncherRuntime,
    manifest::{PublicPlatform, PublicPluginHost},
    package_macos::PanelContent,
    request_contract::PluginInvocationTheme,
    webview_audio_guard::{
        complete_bootstrap, NativeNavigation, WebViewGuardAuthority, WebViewGuardError,
        WebViewGuardOwner,
    },
};
use serde_json::{json, Value};
use std::{
    io::{BufRead, Read, Write},
    path::Path,
};

const PLUGIN: &str = "com.uipilot.templates";

struct SyntheticNavigation;
impl NativeNavigation for SyntheticNavigation {
    fn navigate(&mut self) -> Result<(), WebViewGuardError> {
        Ok(())
    }
}

struct Opened {
    endpoint: Endpoint,
    runtime: Arc<LauncherRuntime>,
    pending: Option<(std::path::PathBuf,u64,String,PluginInvocationTheme)>,
    request_id: String,
}

impl Opened {
    fn open(root: &Path, package: &Path, epoch: u64) -> Self {
        Self::open_input(root, package, epoch, "")
    }
    fn open_input(root: &Path, package: &Path, epoch: u64, input: &str) -> Self {
        Self::open_reference(root, package, epoch, input, false)
    }
    fn open_reference(root: &Path, package: &Path, epoch: u64, input: &str, demo: bool) -> Self {
        use sha2::{Digest, Sha256};
        let runtime_bytes = std::fs::read(package.join("dist/runtime.js")).unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(runtime_bytes)),
            if demo { "1a335f276299d07e273d1b0f786efb66ba8c95f0767d076895e32720b086cc5f" } else { "93bc233c75db3e65cdf6781710e13a041c6abc95f933b1e152a9384f86e76194" }
        );
        let release = PanelContent::released_fixture(
            package,
            false,
            &PublicPluginHost::current(PublicPlatform::Windows),
        )
        .unwrap();
        let host = Arc::new(ManagementState::default());
        host.with(root, |state| {
            state.seed_candidate_panel(release);
            Ok(())
        })
        .unwrap();
        let registry = crate::result_registry::ResultRegistries::default()
            .main()
            .clone();
        registry.on_show("1".into());
        let runtime = LauncherRuntime::local_service_with_registry(
            host.clone(),
            registry.clone(),
            std::time::Duration::from_secs(30),
        );
        Self::mount(root, epoch, input, demo, host, runtime, registry)
    }

    fn mount(root: &Path, epoch: u64, input: &str, demo: bool, host: Arc<ManagementState>,
             runtime: Arc<LauncherRuntime>, registry: crate::result_registry::ResultRegistry) -> Self {
        let plugin = if demo { "com.uipilot.demo-panel" } else { PLUGIN };
        runtime.begin_invocation(1);
        assert!(matches!(
            runtime
                .route(
                    root,
                    1,
                    1,
                    if demo { "/demo-panel" } else { "/templates" },
                    PluginInvocationTheme::Light,
                    false,
                    None
                )
                .unwrap(),
            crate::public_plugins::launcher_runtime_macos::Route::NotHandled
        ));
        assert!(runtime.available());
        let theme = if epoch == 1 && (demo || input.is_empty()) {
            PluginInvocationTheme::Light
        } else {
            PluginInvocationTheme::Dark
        };
        let query = format!("/{} {}", if demo { "demo-panel" } else { "templates" }, input);
        let query = query.trim_end();
        let (_, disabled) = host.launcher_surface_catalog(root, query, true, false, false).unwrap();
        assert_eq!(disabled.len(), 1);
        assert!(matches!(disabled[0].activation, crate::model::LauncherResultActivation::UnavailablePlugin { .. }));
        let (revision, items) = host.launcher_surface_catalog(root, query, true, true, false).unwrap();
        assert_eq!(items.len(), 1);
        let token = registry.begin_query(crate::result_registry::QueryDomain::Application, "1", 1).unwrap();
        let (request, item) = registry.publish_if_latest(
            token, items.into_iter().map(|item| crate::macos_apps::catalog_entry(item, revision)).collect(),
            || true, |id, rows| (id, rows.into_iter().next().unwrap().0),
        ).unwrap();
        for (seq, argument, id) in [
            (2, "", item.as_str()),
            (1, "other", item.as_str()),
            (1, "", "unknown-row"),
        ] {
            assert!(runtime
                .prepare_panel(root, 1, seq, plugin, "default", argument, &request, id)
                .is_none());
        }
        assert!(runtime
            .submit_mounted_panel(root, epoch, 1, input, theme)
            .is_none());
        let ticket = runtime
            .prepare_panel(root, 1, 1, plugin, "default", input, &request, &item)
            .unwrap();
        let authority = Arc::new(WebViewGuardAuthority::default());
        let guard = authority
            .issue(WebViewGuardOwner::Content {
                label: format!("cef-templates-{epoch}"),
                plugin_id: plugin.into(),
                session_generation: epoch,
            })
            .unwrap();
        let unproved = runtime
            .prepare_panel(root, 1, 1, plugin, "default", input, &request, &item)
            .unwrap();
        assert!(runtime
            .mount_panel(
                root,
                unproved,
                &PanelDestination {
                    authority: authority.clone(),
                    guard: guard.clone(),
                    session: epoch
                }
            )
            .is_none());
        complete_bootstrap(&authority, &guard, &mut SyntheticNavigation).unwrap();
        let (doc, _) = runtime
            .mount_panel(
                root,
                ticket,
                &PanelDestination {
                    authority,
                    guard,
                    session: epoch,
                },
            )
            .unwrap();
        // Attachment returns the epoch without evaluating onCommand or queuing an update.
        assert!(host.panels.lock().unwrap().take_update(&doc).is_none());
        let mut opened = Self {
            endpoint: Endpoint { share: None, host, doc },
            runtime,
            pending: Some((root.to_owned(),epoch,input.to_owned(),theme)),
            request_id: String::new(),
        };
        if !demo {
            opened.submit();
        }
        opened
    }

    fn submit(&mut self) {
        let (root, epoch, input, theme) = self.pending.take().unwrap();
        self.request_id = self.runtime.submit_mounted_panel(&root, epoch, 1, &input, theme).unwrap().1;
        assert!(self.runtime.submit_mounted_panel(&root, epoch, 1, &input, theme).is_none());
    }

    fn call(&self, op: u32, body: &str) -> Option<String> {
        unsafe extern "C" fn receive(p: *mut c_void, mime: u32, data: *const u8, len: usize) {
            assert_eq!(mime, 1);
            // The dispatch callback is synchronous and the buffer is owned by it.
            let output = unsafe { &mut *p.cast::<Option<String>>() };
            let bytes = unsafe { std::slice::from_raw_parts(data, len) };
            *output = Some(String::from_utf8(bytes.to_vec()).unwrap());
        }
        let mut output = None;
        let ok = unsafe {
            dispatch::<Endpoint>(
                (&self.endpoint as *const Endpoint).cast_mut().cast(),
                op,
                body.as_ptr(),
                body.len(),
                (&mut output as *mut Option<String>).cast(),
                Some(receive),
            )
        };
        if op == 5 && ok {
            return Some("true".into());
        }
        assert_eq!(ok, output.is_some());
        output
    }
}

#[test]
#[cfg(not(feature="macos-plugin-local-qa"))]
fn launcher_panel_mounts_before_submission_and_expires_with_its_document() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let package = root.join("templates");
    crate::public_plugins::package_macos::write_cef_reference_package("templates", &package);
    let opened = Opened::open(&root, &package, 1);
    assert!(opened.call(9, "keys.ready").is_some());
    assert!(opened.call(2, "ready").is_some());
    let take: Value = serde_json::from_str(&opened.call(3, "take").unwrap()).unwrap();
    assert_eq!(take["requestId"], opened.request_id);
    assert_eq!(take["data"]["templates"], json!([]));
    assert_eq!(opened.call(5, "").unwrap(), "true");
    assert!(opened
        .runtime
        .submit_mounted_panel(&root, 1, 2, "", PluginInvocationTheme::Light)
        .is_none());
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Packet {
    surface: String,
    epoch: u64,
    operation: String,
    body: String,
}

#[test]
#[ignore = "isolated CEF templates QA pipe"]
fn cef_templates_action_driver() {
    serve_reference(false, false);
}

#[test]
#[ignore = "isolated candidate TemplatesClient first-update QA pipe"]
fn cef_candidate_templates_first_update_driver() {
    serve_reference(true, false);
}

#[test]
#[ignore = "private CEF demo-panel endpoint"]
fn cef_demo_panel_driver() {
    serve_reference(false, true);
}

fn serve_reference(first_only: bool, demo: bool) {
    let source = tempfile::tempdir().unwrap();
    let sample = if demo { "panel" } else { "templates" };
    let package = source.path().canonicalize().unwrap().join(sample);
    crate::public_plugins::package_macos::write_cef_reference_package(sample, &package);
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut opened = None::<Opened>;
    let mut active = 0;
    let mut first_ops = Vec::new();
    let mut old_request = None::<String>;
    let stdout = std::io::stdout();
    let mut output = stdout.lock();
    writeln!(output, "CEF_ENDPOINT_READY").unwrap();
    output.flush().unwrap();

    // A host wire message can be escaped again in its NDJSON wrapper.
    const MAX_LINE: u64 = 6 * (65_792 + 44) + 256;
    let mut input = std::io::stdin().lock();
    loop {
        let mut line = String::new();
        if input
            .by_ref()
            .take(MAX_LINE + 1)
            .read_line(&mut line)
            .unwrap()
            == 0
        {
            break;
        }
        assert!(line.ends_with('\n') && line.len() as u64 <= MAX_LINE);
        let p: Packet = serde_json::from_str(&line).unwrap();
        assert_eq!(p.surface, "panel");
        assert!((1..=2).contains(&p.epoch));
        if first_only {
            assert_eq!(p.epoch, 1);
            assert!(matches!(p.operation.as_str(), "open" | "close" | "keys.ready" | "ready" | "take" | "ack"));
        }
        let reply = match p.operation.as_str() {
            "open" => {
                assert!(opened.is_none() && p.epoch == active + 1 && (p.body.is_empty() || (first_only && p.body=="filtered")));
                active = p.epoch;
                let input = match (demo, active, p.body.as_str()) {
                    (true, 1, _) => "首轮 🧪",
                    (true, 2, _) => "重开 中文",
                    (false, _, "filtered") => "晨间 QA",
                    _ => "",
                };
                opened = Some(Opened::open_reference(&root, &package, active, input, demo));
                if let Some(previous) = &old_request {
                    let current = opened.as_ref().unwrap();
                    assert_ne!(&current.request_id, previous);
                }
                Some(if first_only { opened.as_ref().unwrap().request_id.clone() } else { "true".into() })
            }
            "submit" if demo && p.epoch == active => {
                opened.as_mut().unwrap().submit();
                Some("true".into())
            }
            "resource" if demo && p.epoch == active => {
                let ep = &opened.as_ref().unwrap().endpoint;
                let docs = ep.host.panels.lock().unwrap();
                docs.renderer_resource(&ep.doc, &p.body).map(|r|r.to_string())
            }
            "close" => {
                assert_eq!(p.epoch, active);
                if first_only {
                    let expected = match p.body.as_str() {
                        "accepted" => vec!["keys.ready", "ready", "take", "ack"],
                        "rejected" => vec!["keys.ready", "ready", "take"],
                        _ => panic!("missing expected first-update outcome")
                    };
                    assert_eq!(first_ops, expected);
                }
                let endpoint = opened.take().unwrap();
                assert_eq!(endpoint.call(5, ""), Some("true".to_owned()));
                let stale = json!({"requestId":endpoint.request_id,"action":"save","payload":{
                        "id":null,"expectedRevision":null,"title":"never save","body":"stale","values":[]
                    }}).to_string();
                if demo {
                    let write = json!({"operation":"set","key":"demo-panel.last-input","value":"retired"});
                    let denied: Value = serde_json::from_str(&endpoint.call(39, &write.to_string()).unwrap()).unwrap();
                    assert_eq!(denied, json!({"error":"ExpiredWindowSessionError"}));
                } else {
                    let denied: Value = serde_json::from_str(&endpoint.call(22, &stale).unwrap()).unwrap();
                    assert_eq!(denied, json!({"error":"ExpiredPanelSession"}));
                }
                eprintln!("retired Mac endpoint rejected save for epoch {}", p.epoch);
                old_request = Some(endpoint.request_id.clone());
                drop(endpoint);
                Some("true".to_owned())
            }
            _ if p.epoch != active || opened.is_none() => None,
            operation => {
                let endpoint = opened.as_ref().unwrap();
                match operation {
                    "keys.ready" => endpoint.call(9, &p.body),
                    "ready" => endpoint.call(2, &p.body),
                    "take" => endpoint.call(3, &p.body),
                    "ack" => endpoint.call(4, &p.body),
                    "storage" if demo => {
                        let body = p.body.strip_prefix("storage\n").unwrap();
                        let op: Value = serde_json::from_str(body).unwrap();
                        let input = if active == 1 { "首轮 🧪" } else { "重开 中文" };
                        let key = "demo-panel.last-input";
                        assert!(op == json!({"operation":"get", "key":key})
                            || op == json!({"operation":"set", "key":key, "value":input}));
                        endpoint.call(39, body)
                    }
                    "action" if !demo => {
                        endpoint.call(22, p.body.strip_prefix("action\n").unwrap_or(&p.body))
                    }
                    _ => None,
                }
            }
        };
        if first_only && matches!(p.operation.as_str(),"keys.ready" | "ready" | "take" | "ack") {
            assert!(reply.is_some());
            first_ops.push(p.operation.clone());
        }
        let response = json!({"ok":reply.is_some(),"value":reply.unwrap_or_default()});
        writeln!(output, "CEF_ENDPOINT {response}").unwrap();
        output.flush().unwrap();
    }
    assert!(opened.is_none() && active == if first_only { 1 } else { 2 });
}


#[test]
#[cfg(feature="macos-plugin-local-qa")]
fn local_renderer_requires_mac_declaration_for_runtime_action_panels() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let package = root.join("templates");
    crate::public_plugins::package_macos::write_cef_reference_package("templates", &package);
    let release=PanelContent::released_fixture(&package,false,&PublicPluginHost::current(PublicPlatform::Windows)).unwrap();
    let mut manifest=release.manifest().clone();
    manifest.supported_platforms.push(PublicPlatform::Macos);
    assert_eq!(crate::public_plugins::manifest::basic_mac_surface(&manifest),Some(crate::public_plugins::manifest::PublicOutputMode::Panel));
    let host=ManagementState::default();
    host.with(&root,|state|{state.seed_candidate_panel(release);Ok(())}).unwrap();
    let (_,rows)=host.launcher_surface_catalog(&root,"/templates",true,true,true).unwrap();
    assert_eq!(rows.len(),1);
    assert!(matches!(rows[0].activation,crate::model::LauncherResultActivation::UnavailablePlugin{..}));
    assert!(host.launcher_panel_command(&root,&host.epoch().unwrap(),PLUGIN,"default").unwrap().is_none());
}

#[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
fn open_signed_template_for_effects(permissions: &[crate::manifest::PublicPermission]) -> (tempfile::TempDir, Opened) {
    use crate::public_plugins::management_macos::SourceKind;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let package = root.join("templates");
    crate::public_plugins::package_macos::write_cef_reference_package("templates", &package);
    let path = package.join("plugin.json");
    let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    manifest["supportedPlatforms"] = json!(["windows", "macos"]);
    manifest["permissions"] = json!(permissions);
    if permissions.contains(&crate::manifest::PublicPermission::SpeechSpeak) { manifest["minimumHostVersion"] = json!("0.18.0"); }
    std::fs::write(&path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    let host = Arc::new(ManagementState::default());
    let registry = crate::result_registry::ResultRegistries::default().main().clone();
    registry.on_show("1".into());
    let roles = Arc::new(std::sync::atomic::AtomicU8::new(1));
    let runtime = LauncherRuntime::local_service_with_roles(host.clone(), registry.clone(),
        std::time::Duration::from_secs(5), Some(roles));
    let prepared = host.with(&root, |m| {
        let revision = m.list()?.revision;
        let selection = m.reserve(SourceKind::Directory, &revision)?;
        Ok(m.selected(selection, Some(&package))?.unwrap())
    }).unwrap();
    assert_eq!(prepared.required_permissions.iter().copied().collect::<std::collections::BTreeSet<_>>(), permissions.iter().copied().collect());
    host.commit_install(&root, host.epoch().unwrap(), &prepared.token, &prepared.expected_revision,
        prepared.required_permissions).unwrap();
    let panel = Opened::mount(&root, 1, "", false, host, runtime, registry);
    (temp, panel)
}

#[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
#[test]
fn signed_offline_panel_text_effects_are_granted_independently_and_retired_with_the_document() {
    use crate::manifest::PublicPermission::{UiPanel, SpeechSpeak, ClipboardWrite};
    for (permissions, clipboard, speech) in [
        (vec![UiPanel], false, false), (vec![UiPanel, ClipboardWrite], true, false),
        (vec![UiPanel, SpeechSpeak], false, true), (vec![UiPanel, SpeechSpeak, ClipboardWrite], true, true),
    ] {
        let (_temp, panel) = open_signed_template_for_effects(&permissions);
        let endpoint = &panel.endpoint;
        assert_eq!(endpoint.host.panels.lock().unwrap().speech_owner(&endpoint.doc).is_ok(), speech);
        let result = endpoint.clipboard_write("已明确授权的示例文本", |_, admit| {
            assert!(clipboard && admit());
            Ok(crate::clipboard_history::HostCopyOutcome::Accepted)
        });
        assert_eq!(result, if clipboard { Ok(()) } else { Err("PermissionDenied") });
        panel.call(5, "").unwrap();
        assert!(endpoint.host.panels.lock().unwrap().speech_owner(&endpoint.doc).is_err());
        assert!(endpoint.clipboard_write("retired", |_, _| panic!("expired document")).is_err());
    }
}

#[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
#[test]
fn frozen_templates_saves_through_current_signed_panel_and_rejects_retired_edit() {
    let (_temp, panel) = open_signed_template_for_effects(&[crate::manifest::PublicPermission::UiPanel]);
    panel.call(9, "keys.ready").unwrap();
    panel.call(2, "ready").unwrap();
    let update: Value = serde_json::from_str(&panel.call(3, "take").unwrap()).unwrap();
    assert_eq!(update["data"]["templates"], json!([]));
    panel.call(4, &json!({"sessionEpoch":"1","requestId":panel.request_id}).to_string()).unwrap();
    let action = |id: &str, name: &str, payload: Value| -> Value {
        serde_json::from_str(&panel.call(22, &json!({"requestId":id,"action":name,"payload":payload}).to_string()).unwrap()).unwrap()
    };
    let save = json!({"id":null,"expectedRevision":null,"title":"离线模板","body":"正文","values":[]});
    assert!(action("old-request","save",save.clone()).get("error").is_some());
    let saved = action(&panel.request_id,"save",save.clone());
    assert_eq!(saved["data"]["id"], "template-1", "{saved}");
    let loaded = action(&panel.request_id,"load",json!({"id":"template-1"}));
    assert_eq!(loaded["data"]["template"]["body"],"正文","{loaded}");
    panel.call(5, "").unwrap();
    assert_eq!(action(&panel.request_id,"save",save), json!({"error":"ExpiredPanelSession"}));
}
