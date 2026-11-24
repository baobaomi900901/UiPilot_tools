//! Fixed, build-time execution check for the isolated XPC packaging candidate.
//! This C entry point accepts no pointer, message, path or plugin-provided code.
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use uipilot_plugin_runtime_engine::{evaluate, EngineError, PackageModules};

#[derive(Clone)]
struct FixedDemo;
const ENTRY: &str = "dist/runtime.js";
impl PackageModules for FixedDemo {
    fn entry(&self) -> &str {
        ENTRY
    }
    fn source(&self, name: &str) -> Option<&str> {
        (name == ENTRY).then_some(include_str!(
            "../../../examples/public-plugins/com.uipilot.demo-return/package/dist/runtime.js"
        ))
    }
    fn resolve(&self, _: &str, _: &str) -> Option<String> {
        None
    }
}

fn check() -> bool {
    let invocation = json!({
        "apiVersion": 1,
        "requestId": "public-request-0123456789abcdef",
        "input": "candidate",
        "context": {"platform": "macos", "theme": "dark", "invokedAt": "2026-11-23T12:00:00Z"}
    });
    let expected = json!({
        "requestId": invocation["requestId"],
        "results": [{"id": "demo-return-copy", "title": "candidate 2026-11-23",
            "subtitle": "Demo return result", "defaultAction": {"type": "copyText", "text": "candidate 2026-11-23"}}]
    });
    let Ok(result) = evaluate(
        FixedDemo,
        &invocation,
        Instant::now() + Duration::from_secs(1),
        |_| Err(EngineError::Unavailable),
    ) else {
        return false;
    };
    serde_json::from_str::<Value>(&result).ok().as_ref() == Some(&expected)
}

#[no_mangle]
pub extern "C" fn uipilot_check_fixed_package() -> bool {
    std::panic::catch_unwind(check).unwrap_or(false)
}
