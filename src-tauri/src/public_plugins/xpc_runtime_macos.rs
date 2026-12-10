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

#[cfg(feature="macos-plugin-renderer-acceptance")]
struct FirstRead {
    key: &'static str,
    peer: std::os::fd::OwnedFd,
    used: AtomicBool,
}
struct Port {
    #[cfg(feature="macos-plugin-renderer-acceptance")]
    first_read: Option<FirstRead>,
    binding: RuntimeDataBinding,
    cancel: Cancellation,
    deadline: Instant,
}
impl Port {
    fn current(&self) -> bool {
        #[cfg(feature="macos-plugin-renderer-acceptance")]
        if let Some(first)=&self.first_read {
            use std::os::fd::AsRawFd;
            let mut p=libc::pollfd{fd:first.peer.as_raw_fd(),events:libc::POLLIN,revents:0};
            if unsafe {libc::poll(&mut p,1,0)}!=0 {return false;}
        }
        !self.cancel.is_cancelled() && Instant::now() < self.deadline
    }
    fn call(&self, bytes: &[u8], send: impl FnOnce(&[u8]) -> bool) -> Option<()> {
        if !self.current() {
            return None;
        }
        super::super::storage_document::validate_bounded_mac_json(bytes, VALUE_FRAME)?;
        let call: super::super::runtime_data_macos::DataCall =
            serde_json::from_slice(bytes).ok()?;
        #[cfg(feature="macos-plugin-renderer-acceptance")]
        if let Some(first)=&self.first_read {
            if !matches!(&call.request,DataOperation::StorageGet{key} if key==first.key) ||
               first.used.swap(true,Ordering::AcqRel) {return None;}
        }
        let (request_limit, reply_limit) = match &call.request {
            DataOperation::BaiduOcr { .. } | DataOperation::NetworkRequest { .. } | DataOperation::YoudaoTranslate { .. } => (NETWORK_REQUEST_FRAME, NETWORK_REPLY_FRAME),
            DataOperation::StorageSet { .. } => (VALUE_FRAME, CONTROL_FRAME),
            DataOperation::ProcessList {} | DataOperation::StorageGet { .. } | DataOperation::SettingGet { .. } => {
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
            #[cfg(feature="macos-plugin-renderer-acceptance")]
            first_read:None,
            binding: input.binding.clone(),
            cancel: cancel.clone(),
            deadline: input.deadline,
        });
        self.submit_port(&frame,remaining,end,&port)
    }
    fn submit_port(&self,frame:&[u8],remaining:u32,end:u64,port:&Arc<Port>)->Result<TerminalResult,Error>{
        extern "C" fn port_stopped(owner:*const c_void)->bool {
            let port=unsafe{&*owner.cast::<Port>()};
            #[cfg(feature="macos-plugin-renderer-acceptance")]
            if port.first_read.is_some() {return !port.current();}
            // Regular invocations permit their existing bounded timeout proof after expiry.
            port.cancel.is_cancelled()
        }
        let mut output=vec![0;65536];
        let ptr=Arc::as_ptr(port).cast();
        let count=unsafe{uipilot_runtime_submit_until(frame.as_ptr(),frame.len(),remaining,end,
            port_stopped,ptr,ptr,output.as_mut_ptr(),output.len())};
        terminal(output.get(..count).ok_or(Error::Unavailable)?,port.deadline,&port.cancel)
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
            #[cfg(feature="macos-plugin-renderer-acceptance")]
            first_read:None,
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

#[cfg(feature = "macos-plugin-renderer-acceptance")]
pub(super) fn frozen_templates_first(
    data: super::super::runtime_data_macos::RuntimeDataHost,
    module: &[u8],
    id: &str,
    peer: std::os::fd::OwnedFd,
    deadline: Instant,
) -> Option<Vec<u8>> {
    frozen_first_with(
        FixedDocument::Templates,
        data,
        module,
        id,
        peer,
        deadline,
        |frame, remaining, end, port| SignedAcceptance.submit_port(frame, remaining, end, port),
    )
}

#[cfg(feature = "macos-plugin-renderer-acceptance")]
#[derive(Clone, Copy)]
enum FixedDocument {
    Templates,
    #[cfg(feature = "macos-plugin-signed-installed-acceptance")]
    Workbench,
}

#[cfg(feature = "macos-plugin-signed-installed-acceptance")]
pub(super) fn frozen_workbench_first(
    data: super::super::runtime_data_macos::RuntimeDataHost, id: &str, peer: std::os::fd::OwnedFd, deadline: Instant,
) -> Option<Vec<u8>> {
    frozen_first_with(FixedDocument::Workbench, data,
        include_bytes!("../../../examples/public-plugins/com.uipilot.demo-json-workbench/package/dist/runtime.js"),
        id, peer, deadline, |frame, remaining, end, port| SignedAcceptance.submit_port(frame, remaining, end, port))
}

#[cfg(feature = "macos-plugin-renderer-acceptance")]
fn frozen_first_with(
    document: FixedDocument,
    mut data: super::super::runtime_data_macos::RuntimeDataHost,
    module: &[u8],
    id: &str,
    peer: std::os::fd::OwnedFd,
    deadline: Instant,
    submit: impl FnOnce(&[u8], u32, u64, &Arc<Port>) -> Result<TerminalResult, Error>,
) -> Option<Vec<u8>> {
    use super::super::request_contract::{
        PluginInvocationTheme, PluginPanelUpdate, PluginRequestContext,
    };
    use super::super::runtime_data_macos::{NetworkAccess, ServiceAccess};
    use sha2::{Digest, Sha256};
    // This function is a fixed-fixture contract, not a module submission API.
    let (plugin, key, digest) = match document {
        FixedDocument::Templates => ("com.uipilot.templates", "templates.catalog-v1", "93bc233c75db3e65cdf6781710e13a041c6abc95f933b1e152a9384f86e76194"),
        #[cfg(feature = "macos-plugin-signed-installed-acceptance")]
        FixedDocument::Workbench => ("com.uipilot.json-workbench", "workbench.draft", "5b49ea0b8d17d5c26047b72bf2276a50c646f4cf7a3bf0ef78a01a57db450bde"),
    };
    if format!("{:x}", Sha256::digest(module)) != digest {
        return None;
    }
    let owner = PluginRequestContext {
        plugin_id: plugin.into(),
        plugin_generation: 1,
        request_id: id.into(),
    };
    if !owner.valid_shape() {
        return None;
    }
    let graph = super::super::runtime_modules::RuntimeModuleGraph::new(
        "dist/runtime.js",
        [("dist/runtime.js", module)],
    )
    .ok()?;
    let binding = data
        .open_installed_request(
            owner.clone(),
            &[],
            &Default::default(),
            NetworkAccess::Undeclared,
            ServiceAccess::default(),
            deadline,
            || Ok(()),
        )
        .ok()?;
    let port = Arc::new(Port {
        binding,
        deadline,
        cancel: Cancellation(Arc::default()),
        first_read: Some(FirstRead {
            key, peer,
            used: AtomicBool::new(false),
        }),
    });
    let time = super::super::invoked_at_rfc3339();
    let input = "签名验收";
    let result = (|| {
        if !port.current() {
            return None;
        }
        let (remaining, end) = request_budget(deadline).ok()?;
        let frame=serde_json::to_vec(&json!({"version":1,"owner":owner,"graph":graph,
            "invocation":{"apiVersion":1,"requestId":id,"input":input,"context":{"platform":"macos","theme":"light","invokedAt":time}},
            "remainingMs":remaining,"deadlineUptimeNs":end})).ok()?;
        let response = submit(&frame, remaining, end, &port).ok()?;
        let terminal: serde_json::Value = serde_json::from_slice(&response.raw).ok()?;
        let expected = match document {
            FixedDocument::Templates => json!({"ok":true,"filter":input,"templates":[]}),
            #[cfg(feature = "macos-plugin-signed-installed-acceptance")]
            FixedDocument::Workbench => json!({"ok":true,"revision":0,"text":"","hasSaved":false}),
        };
        if terminal != json!({"requestId":id,"data":expected})
            || !port.first_read.as_ref()?.used.load(Ordering::Acquire)
            || !port.current()
        {
            return None;
        }
        #[cfg(feature = "macos-plugin-signed-installed-acceptance")]
        if matches!(document, FixedDocument::Workbench) {
            return serde_json::to_vec(&super::super::window_document_macos::WindowUpdate {
                request_id: id.into(), input: input.into(), platform:"macos", theme:PluginInvocationTheme::Light,
                invoked_at:time, instance_number:1, data:terminal.get("data")?.clone(),
            }).ok();
        }
        serde_json::to_vec(&PluginPanelUpdate {
            request_id: id.into(),
            input: input.into(),
            platform: "macos",
            theme: PluginInvocationTheme::Light,
            invoked_at: time,
            session_epoch: "1".into(),
            data: terminal.get("data")?.clone(),
        })
        .ok()
    })();
    data.close(|| Ok(())).ok()?;
    result
}

#[cfg(feature = "macos-plugin-renderer-acceptance")]
pub(super) fn prepare_fixed_store(
    root: &std::path::Path,
) -> Option<super::super::runtime_data_macos::RuntimeDataHost> {
    use std::os::unix::fs::DirBuilderExt;
    let storage = root.join("storage");
    let settings = root.join("settings");
    for dir in [&storage, &settings] {
        std::fs::DirBuilder::new().mode(0o700).create(dir).ok()?;
    }
    super::super::runtime_data_macos::RuntimeDataHost::load(&storage, &settings).ok()
}

#[cfg(all(test, feature = "macos-plugin-renderer-acceptance"))]
#[test]
fn signed_templates_fixed_command_uses_exact_quickjs_read_and_current_peer() {
    use std::io::Write;
    use std::os::unix::net::UnixStream;
    use std::process::Command;
    let module=Command::new("git").args(["--no-replace-objects","show","bccecb134ed06e9692a8322be9d8a9b39e03c4a3:examples/public-plugins/com.uipilot.demo-templates/package/dist/runtime.js"]).output().unwrap();
    assert!(module.status.success());
    let run = |mode: &str, module: &[u8]| {
        let root = tempfile::tempdir_in("/private/tmp").unwrap();
        let (peer, mut browser) = UnixStream::pair().unwrap();
        if mode == "extra" {
            browser.write_all(b"x").unwrap();
        }
        let mut browser = Some(browser);
        let mut submissions = 0;
        let dto = frozen_first_with(
            FixedDocument::Templates,
            prepare_fixed_store(root.path()).unwrap(),
            module,
            "public-request-1234567890abcdef",
            peer.into(),
            Instant::now() + Duration::from_secs(2),
            |frame, _, _, port| {
                submissions += 1;
                if mode == "denied" {
                    let owner = port.binding.context();
                    let raw=serde_json::to_vec(&json!({"context":owner,"callId":1,"request":{"operation":"storageSet","key":"templates.catalog-v1","value":1}})).unwrap();
                    assert!(port.call(&raw, |_| panic!("unexpected write")).is_none());
                }
                let result = frozen_local_submit(frame, port);
                if mode == "retired" {
                    drop(browser.take());
                }
                result
            },
        );
        (submissions, dto)
    };
    for mode in ["current", "denied"] {
        let (n, result) = run(mode, &module.stdout);
        assert_eq!(n, 1);
        let dto: serde_json::Value = serde_json::from_slice(&result.unwrap()).unwrap();
        assert_eq!(
            dto["data"],
            json!({"ok":true,"filter":"签名验收","templates":[]})
        );
    }
    assert_eq!(run("extra", &module.stdout), (0, None));
    assert_eq!(run("retired", &module.stdout), (1, None));
    assert_eq!(run("current", b"wrong module"), (0, None));
}

#[cfg(all(test, feature = "macos-plugin-signed-installed-acceptance"))]
#[test]
fn signed_window_first_runs_original_workbench_and_rejects_stale_owner() {
    use std::os::unix::net::UnixStream;
    let module = include_bytes!("../../../examples/public-plugins/com.uipilot.demo-json-workbench/package/dist/runtime.js");
    for retired in [false,true] {
        let root=tempfile::tempdir_in("/private/tmp").unwrap();
        let (host, renderer)=UnixStream::pair().unwrap();
        let request="public-request-9876543210abcdef";
        let dto=frozen_first_with(FixedDocument::Workbench,prepare_fixed_store(root.path()).unwrap(),
            module,request,host.into(),Instant::now()+Duration::from_secs(5),|frame,_,_,port|{
                let owner=port.binding.context();
                assert_eq!(owner.plugin_id,"com.uipilot.json-workbench");
                assert_eq!(owner.plugin_generation,1);
                assert_eq!(owner.request_id,request);
                let invalid=json!({"context":owner,"callId":1,"request":{"operation":"storageGet","key":"templates.catalog-v1"}});
                assert!(port.call(&serde_json::to_vec(&invalid).unwrap(), |_|panic!("wrong key admitted")).is_none());
                let result=frozen_local_submit(frame,port);
                if retired { renderer.shutdown(std::net::Shutdown::Both).unwrap(); }
                result
            });
        if retired { assert!(dto.is_none()); } else {
            let dto:serde_json::Value=serde_json::from_slice(&dto.unwrap()).unwrap();
            assert_eq!(dto["requestId"],request);
            assert_eq!(dto["instanceNumber"],1);
            assert_eq!(dto["data"],json!({"ok":true,"revision":0,"text":"","hasSaved":false}));
        }
    }
}

#[cfg(all(test, feature = "macos-plugin-renderer-acceptance"))]
fn frozen_local_submit(frame: &[u8], port: &Arc<Port>) -> Result<TerminalResult, Error> {
    extern "C" fn stopped(owner: *const c_void) -> bool {
        !unsafe { &*owner.cast::<Port>() }.current()
    }
    extern "C" fn exchange(
        owner: *const c_void,
        p: *const u8,
        n: usize,
        out: *mut u8,
        cap: usize,
    ) -> usize {
        let port = unsafe { &*owner.cast::<Port>() };
        let mut count = 0;
        port.call(unsafe { std::slice::from_raw_parts(p, n) }, |reply| {
            if reply.len() > cap {
                return false;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), out, reply.len());
            }
            count = reply.len();
            true
        })
        .map_or(0, |_| count)
    }
    let mut out = vec![0; 65536];
    let n = unsafe {
        uipilot_macos_plugin_service::uipilot_service_evaluate(
            frame.as_ptr(),
            frame.len(),
            out.as_mut_ptr(),
            out.len(),
            stopped,
            exchange,
            Arc::as_ptr(port).cast(),
        )
    };
    terminal(
        out.get(..n).ok_or(Error::Unavailable)?,
        port.deadline,
        &port.cancel,
    )
}

#[cfg(all(test, feature = "macos-plugin-renderer-acceptance"))]
#[test]
#[ignore = "isolated signed renderer live controller ABI fixture"]
fn frozen_templates_abi_dto_for_owned_renderer() {
    use std::os::unix::net::UnixStream;
    let suffix = std::env::var("UIPILOT_QA_FIRST_REQUEST").unwrap();
    assert!(suffix.len() == 16 && suffix.bytes().all(|b| b.is_ascii_hexdigit()));
    let material=std::process::Command::new("git").args(["--no-replace-objects","show","bccecb134ed06e9692a8322be9d8a9b39e03c4a3:examples/public-plugins/com.uipilot.demo-templates/package/dist/runtime.js"]).current_dir(env!("CARGO_MANIFEST_DIR")).output().unwrap();
    assert!(material.status.success());
    let (peer, _browser) = UnixStream::pair().unwrap();
    let root = tempfile::tempdir_in("/private/tmp").unwrap();
    let dto = frozen_first_with(
        FixedDocument::Templates,
        prepare_fixed_store(root.path()).unwrap(),
        &material.stdout,
        &format!("public-request-{suffix}"),
        peer.into(),
        Instant::now() + Duration::from_secs(5),
        |f, _, _, p| frozen_local_submit(f, p),
    )
    .unwrap();
    println!("FIXED_RUNTIME_DTO {}", std::str::from_utf8(&dto).unwrap());
}

#[cfg(all(test, feature = "macos-plugin-signed-installed-acceptance"))]
#[test]
#[ignore = "exports the exact local engine result for an owned offline Window renderer"]
fn frozen_workbench_abi_dto_for_owned_renderer() {
    use std::os::unix::net::UnixStream;
    let suffix = std::env::var("UIPILOT_QA_FIRST_REQUEST").unwrap();
    assert!(suffix.len() == 16 && suffix.bytes().all(|b| b.is_ascii_hexdigit()));
    let (peer, _renderer) = UnixStream::pair().unwrap();
    let root = tempfile::tempdir_in("/private/tmp").unwrap();
    let module = include_bytes!("../../../examples/public-plugins/com.uipilot.demo-json-workbench/package/dist/runtime.js");
    let dto = frozen_first_with(FixedDocument::Workbench, prepare_fixed_store(root.path()).unwrap(),
        module, &format!("public-request-{suffix}"), peer.into(), Instant::now()+Duration::from_secs(5),
        |frame,_,_,port| frozen_local_submit(frame,port)).unwrap();
    println!("FIXED_RUNTIME_DTO {}", std::str::from_utf8(&dto).unwrap());
}

#[cfg(all(test, feature = "macos-plugin-renderer-acceptance"))]
#[test]
fn expired_fixed_worker_cannot_recreate_retired_temporary_storage() {
    use std::os::unix::net::UnixStream;
    let temp = tempfile::tempdir_in("/private/tmp").unwrap();
    let path = temp.path().to_owned();
    let store = prepare_fixed_store(&path).unwrap();
    let module=std::process::Command::new("git").args(["--no-replace-objects","show","bccecb134ed06e9692a8322be9d8a9b39e03c4a3:examples/public-plugins/com.uipilot.demo-templates/package/dist/runtime.js"]).output().unwrap();
    assert!(module.status.success());
    let (peer, browser) = UnixStream::pair().unwrap();
    let (send, release) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        let deadline = release.recv().unwrap();
        frozen_first_with(
            FixedDocument::Templates,
            store,
            &module.stdout,
            "public-request-0000000000000001",
            peer.into(),
            deadline,
            |_, _, _, _| panic!("retired worker reached transport"),
        )
    });
    drop(browser);
    temp.close().unwrap();
    send.send(Instant::now()).unwrap();
    assert!(worker.join().unwrap().is_none());
    assert!(!path.exists());
}
