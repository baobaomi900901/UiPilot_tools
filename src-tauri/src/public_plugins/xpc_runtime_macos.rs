//! Explicit signed acceptance transport; never selected by the default build.
use super::super::{
    runtime_data_macos::DataOperation,
    storage_document::limits::{
        CONTROL_FRAME, NETWORK_REPLY_FRAME, NETWORK_REQUEST_FRAME, VALUE_FRAME,
    },
};
use super::*;
use serde_json::json;
#[no_mangle]
extern "C" fn uipilot_port_data_limit() -> usize {
    NETWORK_REPLY_FRAME
}
use std::ffi::c_void;

pub(super) struct SignedAcceptance;

extern "C" fn cancelled(owner: *const c_void) -> bool {
    // Native calls this only while run() owns the borrowed Cancellation.
    unsafe { &*owner.cast::<Cancellation>() }.is_cancelled()
}

struct Port {
    binding: RuntimeDataBinding,
    cancel: Cancellation,
    deadline: Instant,
}
impl Port {
    fn current(&self) -> bool {
        !self.cancel.is_cancelled() && Instant::now() < self.deadline
    }
    fn call(&self, bytes: &[u8], send: impl FnOnce(&[u8]) -> bool) -> Option<()> {
        if !self.current() {
            return None;
        }
        super::super::storage_document::validate_bounded_mac_json(bytes, VALUE_FRAME)?;
        let call: super::super::runtime_data_macos::DataCall =
            serde_json::from_slice(bytes).ok()?;
        let (request_limit, reply_limit) = match &call.request {
            DataOperation::BaiduOcr { .. } | DataOperation::NetworkRequest { .. } | DataOperation::YoudaoTranslate { .. } => (NETWORK_REQUEST_FRAME, NETWORK_REPLY_FRAME),
            DataOperation::StorageSet { .. } => (VALUE_FRAME, CONTROL_FRAME),
            DataOperation::StorageGet { .. } | DataOperation::SettingGet { .. } => {
                (CONTROL_FRAME, VALUE_FRAME)
            }
            _ => (CONTROL_FRAME, CONTROL_FRAME),
        };
        if bytes.len() > request_limit {
            return None;
        }
        let id = call.call_id;
        let reply = self.binding.installed_call(call).ok()?;
        let body = match reply.result {
            Ok(value) => json!({"ok":true,"value":value}),
            Err(error) => json!({"ok":false,"error":error}),
        };
        let bytes =
            serde_json::to_vec(&json!({"context":self.binding.context(),"callId":id,"body":body}))
                .ok()?;
        if bytes.len() > reply_limit || !self.current() {
            return None;
        }
        let sent = send(&bytes);
        drop(reply.permit); // Native has synchronously admitted the bounded reply to the original connection.
        sent.then_some(())
    }
}

#[no_mangle]
unsafe extern "C" fn uipilot_port_retain(port: *const c_void) {
    unsafe {
        Arc::increment_strong_count(port.cast::<Port>());
    }
}
#[no_mangle]
unsafe extern "C" fn uipilot_port_release(port: *const c_void) {
    unsafe {
        Arc::decrement_strong_count(port.cast::<Port>());
    }
}

#[no_mangle]
unsafe extern "C" fn uipilot_port_call(
    port: *const c_void,
    input: *const u8,
    count: usize,
    send: extern "C" fn(*const c_void, *const u8, usize) -> bool,
    sender: *const c_void,
) -> bool {
    if port.is_null() || input.is_null() || count == 0 || count > VALUE_FRAME || sender.is_null() {
        return false;
    }
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let port = unsafe { &*port.cast::<Port>() };
        let bytes = unsafe { std::slice::from_raw_parts(input, count) };
        port.call(bytes, |reply| send(sender, reply.as_ptr(), reply.len()))
            .is_some()
    }))
    .unwrap_or(false)
}

unsafe extern "C" {
    fn uipilot_runtime_submit_until(
        bytes: *const u8,
        count: usize,
        budget_ms: u32,
        deadline_uptime_ns: u64,
        cancelled: extern "C" fn(*const c_void) -> bool,
        owner: *const c_void,
        port: *const c_void,
        output: *mut u8,
        capacity: usize,
    ) -> usize;
}

fn request_frame<I: serde::Serialize>(input: &RuntimeInput<I>, remaining_ms: u32, deadline_uptime_ns: u64, window_action: bool,result_action:bool) -> Result<Vec<u8>, Error> {
    let owner = input.binding.context();
    let frame = serde_json::to_vec(&json!({
        "version":1, "owner":owner, "invocation":input.invocation, "graph":input.modules,
        "remainingMs":remaining_ms, "deadlineUptimeNs":deadline_uptime_ns, "windowAction":window_action,"resultAction":result_action, "networkEnabled":input.binding.network_enabled(),
    }))
    .map_err(|_| Error::Unavailable)?;
    if frame.len() > super::super::runtime_modules::MAX_MODULE_INIT_BYTES {
        return Err(Error::Unavailable);
    }
    Ok(frame)
}

extern "C" fn readiness_cancelled(owner: *const c_void) -> bool {
    !unsafe { &*owner.cast::<AtomicBool>() }.load(Ordering::Acquire)
}
#[cfg(test)]
pub(super) fn readiness_local(frame: &[u8], active: &AtomicBool) -> Option<Vec<u8>> {
    extern "C" fn denied(_: *const c_void, _: *const u8, _: usize, _: *mut u8, _: usize) -> usize { 0 }
    let mut out = vec![0;65536];
    let n = unsafe { uipilot_macos_plugin_service::uipilot_service_evaluate(frame.as_ptr(),frame.len(),out.as_mut_ptr(),out.len(),readiness_cancelled,denied,(active as *const AtomicBool).cast()) };
    if n == 0 || n > out.len() { return None; }
    out.truncate(n); Some(out)
}
impl RuntimeTransport for SignedAcceptance {
    fn timeout_proof(&self) -> bool { true }
    fn readiness(&self, frame: &[u8], active: &AtomicBool) -> Option<Vec<u8>> {
        self.submit_no_data(frame, active)
    }
    fn run(&self, input: RuntimeInput, cancel: Cancellation) -> Result<TerminalResult, Error> {
        self.submit(input, cancel, false,false)
    }
    fn window(&self, input: RuntimeInput<super::super::request_contract::PluginPanelActionInvocation>, cancel: Cancellation) -> Result<TerminalResult, Error> {
        self.submit(input, cancel, true,false)
    }
    fn action(&self,input:RuntimeInput<super::super::request_contract::PluginResultActionInvocation>,cancel:Cancellation)->Result<TerminalResult,Error>{
        self.submit(input,cancel,false,true)
    }
    fn panel(&self, input: RuntimeInput<super::super::request_contract::PluginPanelActionInvocation>, cancel: Cancellation) -> Result<TerminalResult, Error> {
        self.submit(input, cancel, false,false)
    }
}
fn request_budget(deadline: Instant) -> Result<(u32,u64), Error> {
    let uptime = super::super::request_contract::uptime_ns();
    let nanos = u64::try_from(deadline.saturating_duration_since(Instant::now()).as_nanos()).map_err(|_| Error::Unavailable)?;
    if nanos == 0 || nanos > 30_000_000_000 { return Err(Error::Unavailable); }
    Ok((nanos.div_ceil(1_000_000) as u32, uptime.checked_add(nanos).ok_or(Error::Unavailable)?))
}

fn terminal(output: &[u8], deadline: Instant, cancel: &Cancellation) -> Result<TerminalResult, Error> {
    use super::super::request_contract::{PLUGIN_EXECUTION_FAULT, PLUGIN_TIMEOUT, TIMEOUT_PROOF_GRACE};
    if cancel.is_cancelled() || output.is_empty() { return Err(Error::Unavailable); }
    let now = Instant::now();
    if output == PLUGIN_TIMEOUT.as_bytes() && now >= deadline && now < deadline + TIMEOUT_PROOF_GRACE {
        return Err(Error::PluginTimeout);
    }
    if now >= deadline || output == PLUGIN_TIMEOUT.as_bytes() { return Err(Error::Unavailable); }
    if output == PLUGIN_EXECUTION_FAULT.as_bytes() { return Err(Error::PluginExecution); }
    Ok(TerminalResult { raw: output.to_owned() })
}
impl SignedAcceptance {
    pub(super) fn submit_no_data(&self, frame: &[u8], active: &AtomicBool) -> Option<Vec<u8>> {
        let mut out = vec![0;65536];
        let n = unsafe { uipilot_runtime_submit_until(frame.as_ptr(),frame.len(),5000,0,readiness_cancelled,(active as *const AtomicBool).cast(),
            std::ptr::null(),out.as_mut_ptr(),out.len()) };
        if n == 0 || n > out.len() { return None; }
        out.truncate(n); Some(out)
    }

    fn submit<I: serde::Serialize>(&self, input: RuntimeInput<I>, cancel: Cancellation, window_action: bool,result_action:bool) -> Result<TerminalResult, Error> {
        let (remaining, end) = request_budget(input.deadline)?;
        if cancel.is_cancelled() { return Err(Error::Unavailable); }
        let frame = request_frame(&input, remaining, end, window_action, result_action)?;
        let port = Arc::new(Port {
            binding: input.binding.clone(),
            cancel: cancel.clone(),
            deadline: input.deadline,
        });
        let mut output = vec![0; 65536];
        let count = unsafe {
            uipilot_runtime_submit_until(
                frame.as_ptr(),
                frame.len(),
                remaining, end,
                cancelled,
                (&cancel as *const Cancellation).cast(),
                Arc::as_ptr(&port).cast(),
                output.as_mut_ptr(),
                output.len(),
            )
        };
        terminal(output.get(..count).ok_or(Error::Unavailable)?, input.deadline, &cancel)
    }
}

#[cfg(test)]
pub(super) fn test_engine_port(
    input: RuntimeInput,
    cancel: Cancellation,
) -> Result<TerminalResult, Error> {
    test_engine_port_measured(input, cancel).map(|(response, _)| response)
}
#[cfg(test)]
pub(super) fn test_engine_port_measured<I: serde::Serialize>(
    input: RuntimeInput<I>,
    cancel: Cancellation,
) -> Result<(TerminalResult, usize), Error> {
    test_engine_marked(input, cancel, false)
}
#[cfg(test)]
pub(super) fn test_engine_marked<I: serde::Serialize>(
    input: RuntimeInput<I>, cancel: Cancellation, window_action: bool,
) -> Result<(TerminalResult, usize), Error> {
    test_engine_mode(input,cancel,window_action,false)
}
#[cfg(test)]
pub(super) fn test_engine_action(input:RuntimeInput<super::super::request_contract::PluginResultActionInvocation>,cancel:Cancellation)->Result<(TerminalResult,usize),Error>{
    test_engine_mode(input,cancel,false,true)
}
#[cfg(test)]
fn test_engine_mode<I:serde::Serialize>(input:RuntimeInput<I>,cancel:Cancellation,window_action:bool,result_action:bool)->Result<(TerminalResult,usize),Error>{
    // Only the unit-test binary links the service. Normal application builds contain
    // the client alone; the signed acceptance path always uses XPC.
    struct Local {
        replies: std::cell::Cell<usize>,
        port: Port,
        cancel: Cancellation,
    }
    extern "C" fn stopped(raw: *const c_void) -> bool {
        unsafe { &*raw.cast::<Local>() }.cancel.is_cancelled()
    }
    extern "C" fn exchange(
        raw: *const c_void,
        input: *const u8,
        len: usize,
        out: *mut u8,
        cap: usize,
    ) -> usize {
        let local = unsafe { &*raw.cast::<Local>() };
        let request = unsafe { std::slice::from_raw_parts(input, len) };
        let mut count = 0;
        local
            .port
            .call(request, |body| {
                if body.len() > cap {
                    return false;
                }
                unsafe { std::ptr::copy_nonoverlapping(body.as_ptr(), out, body.len()) };
                count = body.len();
                local.replies.set(local.replies.get() + 1);
                true
            })
            .map_or(0, |_| count)
    }
    let (remaining, end) = request_budget(input.deadline)?;
    let frame = request_frame(&input, remaining, end, window_action,result_action)?;
    let local = Local {
        replies: Default::default(),
        port: Port {
            binding: input.binding,
            deadline: input.deadline,
            cancel: cancel.clone(),
        },
        cancel,
    };
    let mut output = vec![0; 65536];
    let count = unsafe {
        uipilot_macos_plugin_service::uipilot_service_evaluate(
            frame.as_ptr(),
            frame.len(),
            output.as_mut_ptr(),
            output.len(),
            stopped,
            exchange,
            (&local as *const Local).cast(),
        )
    };
    let response = terminal(output.get(..count).ok_or(Error::Unavailable)?, input.deadline, &local.cancel)?;
    Ok((response, local.replies.get()))
}

#[cfg(test)]
#[test]
fn grace_accepts_only_the_current_timeout_terminal() {
    use super::super::request_contract::{PLUGIN_TIMEOUT,TIMEOUT_PROOF_GRACE};
    let stop = Cancellation(Arc::default());
    let deadline = Instant::now() - Duration::from_millis(10);
    assert!(matches!(terminal(PLUGIN_TIMEOUT.as_bytes(), deadline, &stop), Err(Error::PluginTimeout)));
    for raw in [&b"{\"requestId\":\"x\"}"[..], super::super::request_contract::PLUGIN_EXECUTION_FAULT.as_bytes(), &[]] {
        assert!(matches!(terminal(raw, deadline, &stop), Err(Error::Unavailable)));
    }
    assert!(matches!(terminal(PLUGIN_TIMEOUT.as_bytes(), deadline - TIMEOUT_PROOF_GRACE, &stop), Err(Error::Unavailable)));
    assert!(matches!(terminal(PLUGIN_TIMEOUT.as_bytes(), Instant::now() + Duration::from_secs(1), &stop), Err(Error::Unavailable)));
    stop.0.cancelled.store(true, Ordering::Release);
    assert!(matches!(terminal(PLUGIN_TIMEOUT.as_bytes(), deadline, &stop), Err(Error::Unavailable)));
}
