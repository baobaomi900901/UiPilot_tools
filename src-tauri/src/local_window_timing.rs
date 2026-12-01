//! Fixed stages for a normal local-QA launcher session. The only identifiers in
//! the log come from the host's invocation, query and Runtime request counters.
use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

static MANUAL: AtomicBool = AtomicBool::new(false);
static RUNNING: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

pub fn enable() -> bool {
    if !std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--plugin-local-qa-window-timing")])
        || !crate::plugin_runtime_local_qa_preflight()
    {
        return false;
    }
    MANUAL.store(true, Ordering::Release);
    event("sessionStart", serde_json::json!({}));
    true
}
pub(crate) fn manual() -> bool {
    MANUAL.load(Ordering::Acquire)
}
pub(crate) fn active() -> bool {
    manual() || crate::local_launcher_smoke::active()
}
pub(crate) fn now() -> u64 {
    crate::public_plugins::uptime_ns() / 1000
}
pub(crate) fn at(time: u64, stage: &'static str, mut fields: serde_json::Value) {
    fields["windowTrace"] = stage.into();
    fields["uptimeUs"] = time.into();
    eprintln!("{fields}");
}
pub(crate) fn event(stage: &'static str, fields: serde_json::Value) {
    at(now(), stage, fields);
}
pub(crate) fn number(id: &str) -> Option<u64> {
    let hex = id.strip_prefix("public-request-")?;
    if hex.len() != 16
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    u64::from_str_radix(hex, 16).ok().filter(|n| *n != 0)
}

unsafe extern "C" {
    fn uipilot_window_trace_request(id: u64);
}
pub(crate) struct Running(u64);
impl Running {
    pub(crate) fn new(id: u64) -> Self {
        if let Ok(mut ids) = RUNNING.lock() {
            ids.insert(id);
        }
        // submit_until samples this thread-local on the same synchronous worker,
        // then captures the scalar for its private XPC callbacks.
        unsafe { uipilot_window_trace_request(id) };
        Self(id)
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        unsafe { uipilot_window_trace_request(0) };
        if let Ok(mut ids) = RUNNING.lock() {
            ids.remove(&self.0);
        }
    }
}
pub(crate) fn scheduling(id: &str) -> bool {
    active() && number(id).is_some_and(|n| RUNNING.lock().is_ok_and(|ids| ids.contains(&n)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_nonzero_host_request_numbers_can_be_logged() {
        assert_eq!(number("public-request-000000000000002a"), Some(42));
        for value in [
            "private input",
            "public-request-0000000000000000",
            "public-request-00000000000000AF",
            "public-request-42",
            "public-request-000000000000002a\n",
        ] {
            assert_eq!(number(value), None);
        }
    }
}
