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
    _runtime: Arc<LauncherRuntime>,
    request_id: String,
}

impl Opened {
    fn open(root: &Path, package: &Path, epoch: u64) -> Self {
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
        let runtime = LauncherRuntime::local_service(host.clone());
        assert!(runtime.available());
        let management = host.epoch().unwrap();
        let theme = if epoch == 1 {
            PluginInvocationTheme::Light
        } else {
            PluginInvocationTheme::Dark
        };
        let (context, revision, invoked_at, data) = runtime
            .templates_fixture_update(root, &management, theme)
            .expect("actual onCommand in local Runtime");
        let authority = Arc::new(WebViewGuardAuthority::default());
        let guard = authority
            .issue(WebViewGuardOwner::Content {
                label: format!("cef-templates-{epoch}"),
                plugin_id: PLUGIN.into(),
                session_generation: epoch,
            })
            .unwrap();
        complete_bootstrap(&authority, &guard, &mut SyntheticNavigation).unwrap();
        let doc = host
            .attach_guarded_panel(
                root,
                &management,
                &context,
                revision,
                epoch,
                authority,
                guard,
                None,
                None,
            )
            .unwrap();
        assert!(host.panels.lock().unwrap().queue_update(
            &doc,
            &context,
            String::new(),
            theme,
            invoked_at,
            data
        ));
        Self {
            endpoint: Endpoint {
                share: None,
                host,
                doc,
            },
            _runtime: runtime,
            request_id: context.request_id,
        }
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
    let source = tempfile::tempdir().unwrap();
    let package = source.path().canonicalize().unwrap().join("templates");
    crate::public_plugins::package_macos::write_cef_reference_package("templates", &package);
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let mut opened = None::<Opened>;
    let mut active = 0;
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
        let reply = match p.operation.as_str() {
            "open" => {
                assert!(opened.is_none() && p.epoch == active + 1 && p.body.is_empty());
                active = p.epoch;
                opened = Some(Opened::open(&root, &package, active));
                if let Some(previous) = &old_request {
                    let current = opened.as_ref().unwrap();
                    assert_ne!(&current.request_id, previous);
                }
                Some("true".to_owned())
            }
            "close" => {
                assert_eq!(p.epoch, active);
                let endpoint = opened.take().unwrap();
                assert_eq!(endpoint.call(5, ""), Some("true".to_owned()));
                let stale = json!({"requestId":endpoint.request_id,"action":"save","payload":{
                        "id":null,"expectedRevision":null,"title":"never save","body":"stale","values":[]
                    }}).to_string();
                let denied: Value =
                    serde_json::from_str(&endpoint.call(22, &stale).unwrap()).unwrap();
                assert_eq!(denied, json!({"error":"ExpiredPanelSession"}));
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
                    "action" => {
                        endpoint.call(22, p.body.strip_prefix("action\n").unwrap_or(&p.body))
                    }
                    _ => None,
                }
            }
        };
        let response = json!({"ok":reply.is_some(),"value":reply.unwrap_or_default()});
        writeln!(output, "CEF_ENDPOINT {response}").unwrap();
        output.flush().unwrap();
    }
    assert!(opened.is_none() && active == 2);
}
