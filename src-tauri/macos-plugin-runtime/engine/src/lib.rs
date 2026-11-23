//! Only the sandboxed service links this library. Its input is an immutable
//! snapshot; it never opens a package path or looks up a system credential.
#![allow(dead_code)]
use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};
use uipilot_plugin_runtime_engine::{DataOperation, EngineError, PackageModules};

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
    invocation: request_contract::PluginInvocation,
    graph: Graph,
    remaining_ms: u32,
}

fn run(
    bytes: &[u8],
    cancelled: impl Fn() -> bool + 'static,
    call: impl Fn(DataOperation) -> Result<Value, EngineError> + 'static,
) -> Option<String> {
    let start = Instant::now();
    bounded_json::validate_bounded_mac_json(bytes, runtime_modules::MAX_MODULE_INIT_BYTES)?;
    let request: Request = serde_json::from_slice(bytes).ok()?;
    if request.version != 1
        || !request.owner.valid_shape()
        || request.invocation.api_version != 1
        || request.invocation.request_id != request.owner.request_id
        || request.invocation.context.platform != request_contract::PluginInvocationPlatform::Macos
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
    let invocation = serde_json::to_value(request.invocation).ok()?;
    let deadline = start + Duration::from_millis(u64::from(request.remaining_ms));
    let result = uipilot_plugin_runtime_engine::evaluate_cancellable(
        graph,
        &invocation,
        deadline,
        call,
        cancelled,
    )
    .ok()?;
    (Instant::now() < deadline).then_some(result)
}

/// C boundary for a single authenticated request. The caller supplies distinct
/// readable input and writable output ranges for the duration of this call.
/// No pointer is retained. Data APIs stay unavailable until a host port is bound.
#[no_mangle]
pub unsafe extern "C" fn uipilot_service_evaluate(
    input: *const u8,
    length: usize,
    output: *mut u8,
    capacity: usize,
    is_cancelled: extern "C" fn(*const std::ffi::c_void) -> bool,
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
        let Some(result) = run(bytes, move || is_cancelled(owner), |_| Err(EngineError)) else {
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
    fn disconnect_interrupts_a_running_engine_before_its_deadline() {
        let mut value = request();
        value["graph"]["modules"]["runtime.js"] =
            json!("export async function onCommand(){while(true) {}}");
        value["remainingMs"] = json!(30_000);
        let begin = Instant::now();
        assert!(run(
            &serde_json::to_vec(&value).unwrap(),
            move || begin.elapsed() >= Duration::from_millis(20),
            |_| Err(EngineError)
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
                |_| Err(EngineError),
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
