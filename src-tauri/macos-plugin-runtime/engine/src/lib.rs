//! Only the sandboxed service links this library. Its input is an immutable
//! snapshot; it never opens a package path or looks up a system credential.
#![allow(dead_code)]
use serde::Deserialize;
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::time::{Duration, Instant};
use uipilot_plugin_runtime_engine::{DataOperation, EngineError, EntryPoint, PackageModules};
#[path = "../../../src/public_plugins/content_json.rs"]
mod content_json;

#[path = "../../../src/public_plugins/data_wire_limits.rs"]
mod limits;
use limits::{
    CONTROL_FRAME, NETWORK_REPLY_FRAME, NETWORK_REQUEST_FRAME, STORAGE_BYTES, VALUE_FRAME,
};
#[no_mangle]
pub extern "C" fn uipilot_service_data_limit() -> usize {
    NETWORK_REPLY_FRAME
}

#[path = "../../../src/public_plugins/identity.rs"]
mod identity;
#[path = "../../../src/public_plugins/package_error.rs"]
mod package_error;
mod manifest {
    pub(crate) use crate::{identity::valid_plugin_id, package_error::PublicPackageError};
}
#[path = "../../../src/public_plugins/bounded_json.rs"]
mod bounded_json;
#[path = "../../../src/public_plugins/package_rules.rs"]
mod package_rules;
#[path = "../../../src/public_plugins/request_contract.rs"]
mod request_contract;
#[path = "../../../src/public_plugins/runtime_modules.rs"]
mod runtime_modules;

impl PackageModules for runtime_modules::RuntimeModuleGraph {
    fn entry(&self) -> &str {
        self.entry()
    }
    fn source(&self, name: &str) -> Option<&str> {
        self.source(name)
    }
    fn resolve(&self, base: &str, name: &str) -> Option<String> {
        self.resolve(base, name)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Graph {
    entry: String,
    modules: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    version: u8,
    owner: request_contract::PluginRequestContext,
    invocation: Invocation,
    graph: Graph,
    remaining_ms: u32,
    #[serde(default)]
    deadline_uptime_ns: Option<u64>,
    #[serde(default)]
    network_enabled: bool,
    #[serde(default)]
    window_action: bool,
    #[serde(default)]
    result_action: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Readiness {
    version: u8,
    readiness: String,
    panel_actions: bool,
    window_actions: bool,
    #[serde(default)]
    result_actions: bool,
    graph: Graph,
    remaining_ms: u32,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Invocation {
    Command(request_contract::PluginInvocation),
    Panel(request_contract::PluginPanelActionInvocation),
    ResultAction(request_contract::PluginResultActionInvocation),
}

#[cfg(test)]
fn run(bytes: &[u8], cancelled: impl Fn() -> bool + 'static,
       call: impl Fn(&request_contract::PluginRequestContext,u64,DataOperation) -> Result<Value, EngineError> + 'static) -> Option<String> {
    run_body(false, bytes, cancelled, call)
}

fn run_body(
    report_plugin_fault: bool,
    bytes: &[u8],
    cancelled: impl Fn() -> bool + 'static,
    call: impl Fn(
            &request_contract::PluginRequestContext,
            u64,
            DataOperation,
        ) -> Result<Value, EngineError>
        + 'static,
) -> Option<String> {
    let start = Instant::now();
    bounded_json::validate_bounded_mac_json(bytes, runtime_modules::MAX_MODULE_INIT_BYTES)?;
    if let Ok(request) = serde_json::from_slice::<Readiness>(bytes) {
        if request.version != 1 || request.readiness.len() != 64 || !request.readiness.bytes().all(|c| c.is_ascii_hexdigit())
            || !(1..=5000).contains(&request.remaining_ms) { return None; }
        let graph = runtime_modules::RuntimeModuleGraph::new(&request.graph.entry, request.graph.modules.iter().map(|(k,v)| (k.as_str(),v.as_bytes()))).ok()?;
        uipilot_plugin_runtime_engine::ready(graph, request.panel_actions, request.window_actions, request.result_actions, start + Duration::from_millis(request.remaining_ms.into()), cancelled).ok()?;
        return Some(json!({"ready":request.readiness}).to_string());
    }
    let request: Request = serde_json::from_slice(bytes).ok()?;
    let (version, id, environment, entry_point) = match &request.invocation {
        Invocation::Command(i) if !request.window_action && !request.result_action => (i.api_version, &i.request_id, &i.context, EntryPoint::Command),
        Invocation::Command(_) => return None,
        Invocation::ResultAction(i) => {
            let id = |s:&str| s.len()<=32 && s.as_bytes().first().is_some_and(u8::is_ascii_lowercase) && s.bytes().all(|c|c.is_ascii_lowercase() || c.is_ascii_digit() || c==b'-');
            if !request.result_action || request.window_action || !id(&i.action_id) || !id(&i.command_id)
                || i.result_id.is_empty() || i.result_id.len()>128 || i.result_id.chars().any(char::is_control)
                || !content_json::valid_json(&i.payload) { return None; }
            (i.api_version,&i.request_id,&i.context,EntryPoint::ResultAction)
        }
        Invocation::Panel(i) => {
            if request.result_action {return None;}
            if !request_contract::valid_panel_action(&i.action) || !content_json::valid_json(&i.payload) { return None; }
            if request.window_action && i.image.is_some() {return None;}
            (i.api_version, &i.request_id, &i.context, if request.window_action {EntryPoint::WindowAction} else {EntryPoint::PanelAction})
        }
    };
    if request.version != 1
        || !request.owner.valid_shape()
        || version != 1
        || id != &request.owner.request_id
        || environment.platform != request_contract::PluginInvocationPlatform::Macos
        || !(1..=30_000).contains(&request.remaining_ms)
    {
        return None;
    }
    let graph = runtime_modules::RuntimeModuleGraph::new(
        &request.graph.entry,
        request
            .graph
            .modules
            .iter()
            .map(|(name, source)| (name.as_str(), source.as_bytes())),
    )
    .ok()?;
    let invocation = match request.invocation {
        Invocation::Command(i) => serde_json::to_value(i),
        Invocation::Panel(i) => serde_json::to_value(i),
        Invocation::ResultAction(i) => serde_json::to_value(i),
    }.ok()?;
    let mut deadline = start + Duration::from_millis(u64::from(request.remaining_ms));
    let reached_absolute_deadline = || {
        #[cfg(target_os = "macos")]
        { request.deadline_uptime_ns.is_some_and(|end| request_contract::uptime_ns() >= end) }
        #[cfg(not(target_os = "macos"))]
        { false }
    };
    if let Some(end) = request.deadline_uptime_ns {
        #[cfg(target_os = "macos")]
        {
            let sampled = Instant::now();
            let left = end.checked_sub(request_contract::uptime_ns())?;
            if left == 0 || left > u64::from(request.remaining_ms) * 1_000_000 { return None; }
            deadline = deadline.min(sampled + Duration::from_nanos(left));
        }
        #[cfg(not(target_os = "macos"))]
        { let _ = end; return None; }
    }
    let next = Cell::new(1_u64);
    let result = uipilot_plugin_runtime_engine::evaluate_cancellable(
        graph,
        &invocation,
        deadline,
        move |op| {
            let key = match &op {
                DataOperation::ProcessList | DataOperation::NotificationPublish(_) | DataOperation::NotificationSchedule(_) | DataOperation::BaiduOcr(_) | DataOperation::NetworkRequest(_) | DataOperation::YoudaoTranslate(_) => "",
                DataOperation::SettingGet(key)
                | DataOperation::SecretConfigured(key)
                | DataOperation::StorageGet(key)
                | DataOperation::StorageRemove(key)
                | DataOperation::StorageSet(key, _) => key,
            };
            if !matches!(&op, DataOperation::ProcessList | DataOperation::NotificationPublish(_) | DataOperation::NotificationSchedule(_) | DataOperation::BaiduOcr(_) | DataOperation::NetworkRequest(_) | DataOperation::YoudaoTranslate(_))
                && (key.is_empty() || key.len() > 64)
            {
                return Ok(json!({"ok":false,"error":"invalidOperation"}));
            }
            if let DataOperation::StorageSet(_, value) = &op {
                if serde_json::to_vec(value).map_err(|_| EngineError::Unavailable)?.len() > STORAGE_BYTES {
                    return Ok(json!({"ok":false,"error":"storage"}));
                }
            }
            let id = next.get();
            next.set(id.checked_add(1).ok_or(EngineError::Unavailable)?);
            call(&request.owner, id, op)
        },
        cancelled,
        request.network_enabled,
        // Bounded product heap fits the quota-sized string, JSON serialization
        // and parsed response concurrently. Diagnostic helper keeps its 8 MiB.
        64 * 1024 * 1024,
        true,
        entry_point,
    );
    let result = match result {
        Ok(result) => result,
        Err(EngineError::PluginTimeout) if report_plugin_fault && reached_absolute_deadline() => return Some(request_contract::PLUGIN_TIMEOUT.into()),
        Err(EngineError::PluginExecution) if report_plugin_fault => return Some(request_contract::PLUGIN_EXECUTION_FAULT.into()),
        Err(_) => return None,
    };
    if matches!(entry_point, EntryPoint::PanelAction | EntryPoint::WindowAction) {
        let envelope: Value = serde_json::from_str(&result).ok()?;
        if !envelope.as_object().is_some_and(|fields| fields.len() == 2 && fields.contains_key("data")) || !content_json::valid_json(&envelope) {
            return report_plugin_fault.then(|| request_contract::PLUGIN_EXECUTION_FAULT.to_owned());
        }
    }
    (Instant::now() < deadline).then_some(result)
}

type DataPort = extern "C" fn(*const c_void, *const u8, usize, *mut u8, usize) -> usize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireReply {
    context: request_contract::PluginRequestContext,
    call_id: u64,
    body: Value,
}

fn exchange(
    owner: &request_contract::PluginRequestContext,
    call_id: u64,
    operation: DataOperation,
    send: impl FnOnce(&[u8], &mut [u8]) -> usize,
) -> Result<Value, EngineError> {
    let (write_limit, read_limit) = match &operation {
        DataOperation::BaiduOcr(_) | DataOperation::NetworkRequest(_) | DataOperation::YoudaoTranslate(_) => (NETWORK_REQUEST_FRAME, NETWORK_REPLY_FRAME),
        DataOperation::StorageSet(_, _) => (VALUE_FRAME, CONTROL_FRAME),
        DataOperation::ProcessList | DataOperation::StorageGet(_) | DataOperation::SettingGet(_) => (CONTROL_FRAME, VALUE_FRAME),
        _ => (CONTROL_FRAME, CONTROL_FRAME),
    };
    let request = match operation {
        DataOperation::ProcessList => json!({"operation":"processList"}),
        DataOperation::NotificationPublish(input) => json!({"operation":"notificationPublish","input":input}),
        DataOperation::NotificationSchedule(input) => json!({"operation":"notificationSchedule","input":input}),
        DataOperation::BaiduOcr(input) => json!({"operation":"baiduOcr","input":input}),
        DataOperation::YoudaoTranslate(input) => json!({"operation":"youdaoTranslate","input":input}),
        DataOperation::NetworkRequest(request) => {
            json!({"operation":"networkRequest","request":request})
        }
        DataOperation::SettingGet(key) => json!({"operation":"settingGet","key":key}),
        DataOperation::SecretConfigured(key) => json!({"operation":"secretConfigured","key":key}),
        DataOperation::StorageGet(key) => json!({"operation":"storageGet","key":key}),
        DataOperation::StorageSet(key, value) => {
            json!({"operation":"storageSet","key":key,"value":value})
        }
        DataOperation::StorageRemove(key) => json!({"operation":"storageRemove","key":key}),
    };
    let bytes = serde_json::to_vec(&json!({"context":owner,"callId":call_id,"request":request}))
        .map_err(|_| EngineError::Unavailable)?;
    if bytes.len() > write_limit {
        if write_limit == NETWORK_REQUEST_FRAME {
            return Ok(json!({"ok":false,"error":"invalidNetworkRequest"}));
        }
        return Err(EngineError::Unavailable);
    }
    let mut reply = vec![0_u8; read_limit];
    let length = send(&bytes, &mut reply);
    let raw = reply.get(..length).ok_or(EngineError::Unavailable)?;
    bounded_json::validate_bounded_mac_json(raw, reply.len()).ok_or(EngineError::Unavailable)?;
    let parsed: WireReply = serde_json::from_slice(raw).map_err(|_| EngineError::Unavailable)?;
    if parsed.context != *owner || parsed.call_id != call_id {
        return Err(EngineError::Unavailable);
    }
    Ok(parsed.body)
}

/// C boundary for a single authenticated request. The caller supplies distinct
/// readable input and writable output ranges for the duration of this call.
/// No pointer is retained after evaluation returns. Data calls use only the supplied request port.
#[no_mangle]
pub unsafe extern "C" fn uipilot_service_evaluate(
    input: *const u8,
    length: usize,
    output: *mut u8,
    capacity: usize,
    is_cancelled: extern "C" fn(*const c_void) -> bool,
    data_port: DataPort,
    owner: *const std::ffi::c_void,
) -> usize {
    if input.is_null()
        || output.is_null()
        || length == 0
        || length > runtime_modules::MAX_MODULE_INIT_BYTES
        || capacity == 0
        || capacity > 65536
    {
        return 0;
    }
    std::panic::catch_unwind(|| {
        let bytes = unsafe { std::slice::from_raw_parts(input, length) };
        let Some(result) = run_body(
            true, bytes,
            move || is_cancelled(owner),
            move |context, id, op| {
                exchange(context, id, op, |request, reply| {
                    data_port(
                        owner,
                        request.as_ptr(),
                        request.len(),
                        reply.as_mut_ptr(),
                        reply.len(),
                    )
                })
            },
        ) else {
            return 0;
        };
        if result.is_empty() || result.len() > capacity {
            return 0;
        }
        unsafe {
            std::ptr::copy_nonoverlapping(result.as_ptr(), output, result.len());
        }
        result.len()
    })
    .unwrap_or(0)
}

#[cfg(test)]
mod service_tests {
    use super::*;
    use serde_json::json;
    fn request() -> Value {
        let id = "public-request-0000000000000001";
        json!({"version":1,"owner":{"pluginId":"com.example.synthetic","pluginGeneration":1,"requestId":id},
        "invocation":{"apiVersion":1,"requestId":id,"input":"hello","context":{"platform":"macos","theme":"dark","invokedAt":"2026-11-23T00:00:00Z"}},
        "graph":{"entry":"runtime.js","modules":{"runtime.js":"export async function onCommand(i) {return {requestId:i.requestId, data:i.input};}"}},
        "remainingMs":500})
    }
    #[test]
    fn fault_terminal_requires_a_current_plugin_execution_and_cannot_be_a_success_payload() {
        let evaluate = |source: &str, reply: Value, cancelled: bool| {
            let mut frame = request();
            frame["graph"]["modules"]["runtime.js"] = json!(source);
            run_body(true, &serde_json::to_vec(&frame).unwrap(), move || cancelled, move |_, _, _| Ok(reply.clone()))
        };
        let throwing = "export async function onCommand() { throw Error('private details'); }";
        let marker = "!plugin-execution-v1";
        assert_eq!(evaluate(throwing, Value::Null, false).as_deref(), Some(marker));
        assert!(evaluate(throwing, Value::Null, true).is_none());
        let with_port = "export async function onCommand(i,api) { await api.storage.get('k'); throw Error('private'); }";
        for response in [json!({"ok":false}), json!({"ok":"wrong"}), json!({})] {
            assert!(evaluate(with_port, response, false).is_none());
        }
        let forged = "export async function onCommand(i) { return {requestId:i.requestId,data:'!plugin-execution-v1'}; }";
        let raw = evaluate(forged, Value::Null, false).unwrap();
        assert_ne!(raw, marker);
        assert_eq!(serde_json::from_str::<Value>(&raw).unwrap()["data"], marker);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn timeout_proof_requires_an_on_cpu_interrupt_inside_the_absolute_budget() {
        let run = |script: &str, absolute: Option<u64>, cancel: bool, stall: bool| {
            let mut frame = request();
            frame["remainingMs"] = json!(100);
            frame["graph"]["modules"]["runtime.js"] = json!(script);
            if let Some(ns) = absolute { frame["deadlineUptimeNs"] = json!(ns); }
            run_body(true, &serde_json::to_vec(&frame).unwrap(), move || cancel, move |_,_,_| {
                if stall { std::thread::sleep(Duration::from_millis(150)); }
                Ok(json!({"ok":true,"value":null}))
            })
        };
        let end = || Some(request_contract::uptime_ns() + 100_000_000);
        let cpu = "export async function onCommand() { while(true){} }";
        assert_eq!(run(cpu, end(), false, false).as_deref(), Some(request_contract::PLUGIN_TIMEOUT));
        assert!(run(cpu, None, false, false).is_none());
        assert!(run(cpu, end(), true, false).is_none());
        assert!(run(cpu, Some(request_contract::uptime_ns()-1), false, false).is_none());
        let stalled = "export async function onCommand(i,api){ await api.storage.get('k'); while(true){} }";
        assert!(run(stalled, end(), false, true).is_none());
    }

    #[test]
    fn released_text_snippet_classifies_links_without_host_effects() {
        let mut frame=request();
        frame["invocation"]["commandId"]=json!("transform");
        frame["graph"]["modules"]["runtime.js"]=json!(include_str!("../../../../examples/public-plugins/com.uipilot.text-snippet/package/dist/runtime.js"));
        for (text,link) in [("https://example.org/a?q=1",true),("http://例子.测试/路径",true),("https://user:pass@example.org/",false),("file:///tmp/fixture",false),("not a link",false)] {
            frame["invocation"]["input"]=json!(text);
            let result=run(&serde_json::to_vec(&frame).unwrap(),||false,|_,_,op|{
                assert!(matches!(op,DataOperation::StorageGet(_)));
                Ok(json!({"ok":true,"value":null}))
            }).unwrap();
            let rows:Value=serde_json::from_str(&result).unwrap();
            let actions=rows["results"][0]["actions"].as_array().unwrap();
            let types:Vec<_>=actions.iter().map(|a|a["type"].as_str().unwrap()).collect();
            if link {
                assert_eq!(types,["copyText","runtime","openUrl","pasteText"]);
                assert_eq!(actions[2]["url"],text);
            }else{assert!(!types.contains(&"openUrl"));}
        }
    }

    #[test]
    fn released_snippet_saves_then_reads_in_separate_owned_requests() {
        use std::{rc::Rc,cell::RefCell};
        let mut frame=request();
        frame["graph"]["modules"]["runtime.js"]=json!(include_str!("../../../../examples/public-plugins/com.uipilot.text-snippet/package/dist/runtime.js"));
        frame["invocation"]["commandId"]=json!("transform");
        let saved=Rc::new(RefCell::new(Value::Null));
        let execute=|frame:&Value|{
            let saved=saved.clone();
            let response=run(&serde_json::to_vec(frame).unwrap(),||false,move |_,_,op|{
                let value=match op{
                    DataOperation::StorageGet(_)=>saved.borrow().clone(),
                    DataOperation::StorageSet(_,value)=>{*saved.borrow_mut()=value;Value::Null},
                    _=>panic!("unexpected effect")
                };
                Ok(json!({"ok":true,"value":value}))
            })?;
            serde_json::from_str::<Value>(&response).ok()
        };
        let response=execute(&frame).unwrap();
        let save=&response["results"][0]["actions"][1];
        frame["invocation"]["actionId"]=save["id"].clone();
        frame["invocation"]["resultId"]=response["results"][0]["id"].clone();
        frame["invocation"]["payload"]=save["payload"].clone();
        assert!(execute(&frame).is_none());
        frame["resultAction"]=json!(true);
        frame["invocation"]["requestId"]=json!("public-request-0000000000000002");
        assert!(execute(&frame).is_none());
        frame["owner"]["requestId"]=frame["invocation"]["requestId"].clone();
        assert!(execute(&frame).is_some());
        assert_eq!(saved.borrow()["text"],"hello");
        frame["invocation"]["commandId"]=json!("latest");
        frame["invocation"]["resultId"]=json!("read");
        frame["invocation"]["actionId"]=json!("read");
        frame["invocation"]["payload"]=Value::Null;
        assert_eq!(execute(&frame).unwrap()["results"][0]["detail"],"hello");
    }
    #[test]
    fn released_ocr_panel_action_calls_baidu_only_with_its_request_image() {
        let mut value = request();
        value["networkEnabled"] = json!(true);
        let invocation = &mut value["invocation"];
        invocation.as_object_mut().unwrap().remove("input");
        invocation["action"] = json!("recognize");
        invocation["payload"] = json!({"providerId":"baidu"});
        invocation["image"] = json!({"id":"request-image-example","width":1,"height":1,"mimeType":"image/png","byteLength":68});
        value["graph"]["modules"] = json!({
            "runtime.js":include_str!("../../../../tests/fixtures/public-plugins/macos-ocr/runtime.js"),
            "providers.js":include_str!("../../../../tests/fixtures/public-plugins/macos-ocr/providers.js")
        });
        let execute = |value: &Value| run(&serde_json::to_vec(value).unwrap(), || false, |owner, seq, operation| {
            assert_eq!(seq, 1);
            assert_eq!(owner.request_id, "public-request-0000000000000001");
            let DataOperation::BaiduOcr(image) = operation else { panic!("unexpected data operation") };
            assert_eq!(image, json!({"imageId":"request-image-example"}));
            Ok(json!({"ok":true,"value":{"text":"识别🙂\n第二行"}}))
        });
        let result: Value = serde_json::from_str(&execute(&value).unwrap()).unwrap();
        assert_eq!(result["data"], json!({"ok":true,"text":"识别🙂\n第二行","lines":["识别🙂","第二行"]}));
        value["invocation"].as_object_mut().unwrap().remove("image");
        assert!(execute(&value).unwrap().contains("InvalidServiceRequestError"));
        value["invocation"]["input"] = json!("invalid mixed envelope");
        assert!(execute(&value).is_none());
    }

    #[test]
    fn json_workbench_window_initializes_formats_saves_and_reopens() {
        use std::{rc::Rc,cell::RefCell};
        let mut wire=request();
        wire["graph"]["modules"]["runtime.js"]=json!(include_str!("../../../../examples/public-plugins/com.uipilot.demo-json-workbench/package/dist/runtime.js"));
        let storage=Rc::new(RefCell::new(Value::Null));
        let execute=|wire:&Value| {
            let storage=storage.clone();
            let result=run(&serde_json::to_vec(wire).unwrap(),||false,move |_,_,call| {
                let value=match call {
                    DataOperation::StorageGet(key) if key=="workbench.draft" => storage.borrow().clone(),
                    DataOperation::StorageSet(key,value) if key=="workbench.draft" => { *storage.borrow_mut()=value;Value::Null },
                    _=>panic!("unexpected operation"),
                };
                Ok(json!({"ok":true,"value":value}))
            })?;
            serde_json::from_str::<Value>(&result).ok()
        };
        let initial=wire.clone();
        assert_eq!(execute(&initial).unwrap()["data"]["hasSaved"],false);
        wire["windowAction"]=json!(true);
        assert!(execute(&wire).is_none());
        wire["invocation"].as_object_mut().unwrap().remove("input");
        wire["invocation"]["action"]=json!("format");
        wire["invocation"]["payload"]=json!({"text":"{\"a\":1}"});
        assert_eq!(execute(&wire).unwrap()["data"]["formatted"],"{\n  \"a\": 1\n}");
        wire["invocation"]["action"]=json!("save");
        wire["invocation"]["payload"]=json!({"text":" 草稿🙂 ","expectedRevision":0});
        assert_eq!(execute(&wire).unwrap()["data"]["revision"],1);
        assert_eq!(execute(&wire).unwrap()["data"]["code"],"revision-conflict");
        assert_eq!(execute(&initial).unwrap()["data"]["text"]," 草稿🙂 ");
    }

    #[test]
    fn disconnect_interrupts_a_running_engine_before_its_deadline() {
        let mut value = request();
        value["graph"]["modules"]["runtime.js"] =
            json!("export async function onCommand(){while(true) {}}");
        value["remainingMs"] = json!(30_000);
        let begin = Instant::now();
        assert!(run(
            &serde_json::to_vec(&value).unwrap(),
            move || begin.elapsed() >= Duration::from_millis(20),
            |_, _, _| Err(EngineError::Unavailable)
        )
        .is_none());
        assert!(begin.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn evaluates_a_bounded_owned_snapshot_and_rejects_stale_or_extra_authority() {
        let mut value = request();
        let run_value = |v: &Value| {
            run(
                &serde_json::to_vec(v).unwrap(),
                || false,
                |_, _, _| Err(EngineError::Unavailable),
            )
        };
        assert!(run_value(&value).unwrap().contains("hello"));
        value["owner"]["requestId"] = json!("public-request-0000000000000002");
        assert!(run_value(&value).is_none());
        let mut value = request();
        value["remainingMs"] = json!(30001);
        assert!(run_value(&value).is_none());
        let mut value = request();
        value["path"] = json!("runtime.js");
        assert!(run_value(&value).is_none());
    }
}

#[cfg(test)]
#[test]
fn readiness_checks_each_installed_output_declaration_without_calling_handlers() {
    let token = "a".repeat(64);
    let frame = |panel,window,source| json!({"version":1,"readiness":token,"panelActions":panel,"windowActions":window,
        "remainingMs":500,"graph":{"entry":"runtime.js","modules":{"runtime.js":source}}});
    let check = |v:Value| run(&serde_json::to_vec(&v).unwrap(),|| false, |_,_,_| panic!("readiness has no data port")).is_some();
    let command = "export function onCommand(){throw Error()}";
    assert!(check(frame(false,false,command)));
    let mut opted=frame(false,false,command);
    opted["resultActions"]=json!(true);
    assert!(!check(opted.clone()));
    opted["graph"]["modules"]["runtime.js"]=json!("export function onCommand(){};export function onAction(){throw Error()}");
    assert!(check(opted));
    assert!(!check(frame(true,false,command)));
    assert!(!check(frame(false,true,command)));
    assert!(check(frame(true,false,"export function onCommand(){};export function onPanelAction(){}")));
    assert!(check(frame(false,true,"export function onCommand(){};export function onWindowAction(){}")));
}
