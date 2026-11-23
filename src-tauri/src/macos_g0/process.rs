//! One owned child per explicit test session. No terminal Provider smoke.
use super::{
    contract,
    diagnostics::{DirectoryDiagnostic, DirectoryDiagnostics},
};
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}},
    time::{Duration, Instant},
};
#[derive(Clone, Debug, Serialize)]
pub struct Reap {
    pub report_id: u64,
    pub pid: u32,
    pub finished: bool,
    pub child_reaped: bool,
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub mode: String,
    pub stderr_state: String,
    #[serde(flatten)]
    stderr: StderrReport,
}
fn registry() -> &'static Mutex<VecDeque<Reap>> {
    static R: std::sync::OnceLock<Mutex<VecDeque<Reap>>> = std::sync::OnceLock::new();
    R.get_or_init(|| Mutex::new(VecDeque::new()))
}
pub fn reaps() -> Vec<Reap> {
    registry().lock().unwrap().iter().cloned().collect()
}
fn register_report(pid: u32, mode: String, child_reaped: bool, code: Option<i32>, signal: Option<i32>, stderr: StderrReport) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut records = registry().lock().unwrap();
    while records.len() >= 8 {
        if let Some(index) = records.iter().position(|r| r.finished) { records.remove(index); } else { break; }
    }
    records.push_back(Reap { report_id:id, pid, finished:false, child_reaped, code, signal,
        mode, stderr_state:"pending".into(), stderr });
    id
}

/// Transfer sole ownership of an unreaped comparison child to the existing registry.
pub fn track_comparison_reap(mut child: tokio::process::Child, pid: u32, permit: Option<tokio::sync::OwnedSemaphorePermit>) -> u64 {
    use std::os::unix::process::ExitStatusExt;
    let stderr = StderrReport { stderr_bytes:0, stderr_retained:0, stderr_diagnostics:vec![], stderr_eof:true };
    let id = register_report(pid, "reap_pending".into(), false, None, None, stderr);
    tokio::spawn(async move {
        let _permit = permit;
        let result = child.wait().await;
        let mut records = registry().lock().unwrap();
        if let Some(record) = records.iter_mut().find(|r| r.report_id == id) {
            record.stderr_state = "complete".into();
            match result {
                Ok(status) => { record.child_reaped=true; record.finished=true;
                    record.code=status.code(); record.signal=status.signal(); record.mode="comparison_reaped".into(); }
                Err(_) => record.mode="wait_error".into(),
            }
        }
    });
    id
}

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, Command},
    sync::mpsc,
    task::JoinHandle,
};

#[derive(Default)]
struct Stderr {
    tail: VecDeque<u8>,
    total: u64,
    diagnostics: DirectoryDiagnostics,
    eof: bool,
}
impl Stderr {
    fn report(&self) -> StderrReport {
        StderrReport {
            stderr_bytes: self.total,
            stderr_retained: self.tail.len(),
            stderr_diagnostics: self.diagnostics.records().to_vec(),
            stderr_eof: self.eof,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
struct StderrReport {
    stderr_bytes: u64,
    stderr_retained: usize,
    stderr_diagnostics: Vec<DirectoryDiagnostic>,
    stderr_eof: bool,
}
#[derive(Clone, Debug, Serialize)]
pub struct Exit {
    pub report_id: Option<u64>,
    pub stderr_state: String,
    pub mode: String,
    pub signal: Option<i32>,
    pub terminate_requested: bool,
    pub force_kill_requested: bool,
    pub code: Option<i32>,
    pub elapsed_ms: u128,
    #[serde(flatten)]
    stderr: StderrReport,
    pub pid: u32,
}
pub struct Provider {
    child: Child,
    input: Option<ChildStdin>,
    frames: mpsc::Receiver<Result<Vec<u8>, String>>,
    reader: JoinHandle<()>,
    drain: JoinHandle<()>,
    stderr: Arc<Mutex<Stderr>>,
    next: u64,
    pid: u32,
    failed: bool,
}
async fn frame<R: tokio::io::AsyncBufRead + Unpin>(r: &mut R) -> Result<Option<Vec<u8>>, String> {
    let mut out = Vec::new();
    loop {
        let buf = r.fill_buf().await.map_err(|_| "stdout read failed")?;
        if buf.is_empty() {
            return if out.is_empty() {
                Ok(None)
            } else {
                Err("truncated stdout frame".into())
            };
        }
        let n = buf
            .iter()
            .position(|b| *b == b'\n')
            .map(|i| i + 1)
            .unwrap_or(buf.len());
        if out.len() + n > contract::FRAME_LIMIT + 2 {
            return Err("stdout frame limit".into());
        }
        out.extend_from_slice(&buf[..n]);
        r.consume(n);
        if out.last() == Some(&b'\n') {
            out.pop();
            if out.last() == Some(&b'\r') {
                out.pop();
            }
            if out.len() > contract::FRAME_LIMIT {
                return Err("stdout frame limit".into());
            }
            return Ok(Some(out));
        }
    }
}
impl Provider {
    pub fn spawn(path: &Path) -> Result<Self, String> {
        if reaps().iter().any(|r| !r.child_reaped) {
            return Err("previous child reap pending".into());
        }
        let mut c = Command::new(path);
        c.arg("--stdio")
            .env_clear()
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .env("LANG", "en_US.UTF-8");
        for key in ["HOME", "TMPDIR"] {
            if let Some(value) = std::env::var_os(key) {
                c.env(key, value);
            }
        }
        if let Some(parent) = path.parent() {
            c.current_dir(parent);
        }
        Self::command(c)
    }
    fn command(command: Command) -> Result<Self, String> {
        Self::command_with_drain_delay(command, Duration::ZERO)
    }
    fn command_with_drain_delay(mut command: Command, drain_delay: Duration) -> Result<Self, String> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|_| "embedded Provider spawn failed")?;
        let pid = child.id().ok_or("missing child ID")?;
        let input = child.stdin.take();
        let output = child.stdout.take().ok_or("missing stdout")?;
        let mut error = child.stderr.take().ok_or("missing stderr")?;
        let (send, frames) = mpsc::channel(2);
        let stderr = Arc::new(Mutex::new(Stderr::default()));
        let stats = stderr.clone();
        let reader = tokio::spawn(async move {
            let mut r = BufReader::new(output);
            loop {
                match frame(&mut r).await {
                    Ok(Some(f)) => {
                        if send.send(Ok(f)).await.is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        let _ = send.send(Err(e)).await;
                        break;
                    }
                }
            }
        });
        let drain = tokio::spawn(async move {
            if !drain_delay.is_zero() { tokio::time::sleep(drain_delay).await; }
            let mut bytes = [0; 2048];
            loop {
                match error.read(&mut bytes).await {
                    Ok(0) => {
                        let mut s = stats.lock().unwrap();
                        s.diagnostics.finish();
                        s.eof = true;
                        break;
                    }
                    Err(_) => break,
                    Ok(n) => {
                        let mut s = stats.lock().unwrap();
                        s.total = s.total.saturating_add(n as u64);
                        s.diagnostics.push(&bytes[..n]);
                        for b in &bytes[..n] {
                            if s.tail.len() == 8192 {
                                s.tail.pop_front();
                            }
                            s.tail.push_back(*b);
                        }
                    }
                }
            }
        });
        Ok(Self {
            child,
            input,
            frames,
            reader,
            drain,
            stderr,
            next: 0,
            pid,
            failed: false,
        })
    }
    pub fn pid(&self) -> u32 {
        self.pid
    }
    pub async fn call(
        &mut self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Vec<u8>, String> {
        if self.failed {
            return Err("connection retired".into());
        }
        if !matches!(
            method,
            "system.ping"
                | "permission.status"
                | "apps.list"
                | "tree.open"
                | "screenshot.windows"
                | "screenshot.probe"
                | "session.close"
        ) {
            return Err("method not allowed by G0".into());
        }
        self.next = self.next.checked_add(1).ok_or("request ID exhausted")?;
        let id = format!("g0-{}", self.next);
        let value = if method == "system.ping" {
            json!({"jsonrpc":"2.0","id":id,"method":method})
        } else {
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        };
        let mut bytes = serde_json::to_vec(&value).map_err(|_| "request encode")?;
        if method == "screenshot.windows" {
            contract::validate("windows_request", &bytes)?;
        }
        if method == "screenshot.probe" {
            contract::validate("probe_request", &bytes)?;
        }
        if bytes.len() > 1024 * 1024 {
            return Err("request frame limit".into());
        }
        bytes.push(b'\n');
        let response = tokio::time::timeout(timeout, async {
            self.input
                .as_mut()
                .ok_or("stdin closed")?
                .write_all(&bytes)
                .await
                .map_err(|_| "stdin write failed")?;
            self.frames
                .recv()
                .await
                .ok_or_else(|| "Provider disconnected".to_string())?
        })
        .await
        .map_err(|_| "host deadline".to_string())
        .and_then(|r| r);
        let raw = match response {
            Ok(r) => r,
            Err(e) => {
                self.failed = true;
                return Err(e);
            }
        };
        let envelope = match contract::parse(&raw) {
            Ok(v) => v,
            Err(e) => {
                self.failed = true;
                return Err(e);
            }
        };
        if !envelope.is_object()
            || envelope["jsonrpc"] != "2.0"
            || envelope["id"] != id
            || envelope
                .as_object()
                .unwrap()
                .keys()
                .any(|k| !["jsonrpc", "id", "result", "error"].contains(&k.as_str()))
            || envelope.get("result").is_some() == envelope.get("error").is_some()
        {
            self.failed = true;
            return Err("invalid response envelope/ID".into());
        }
        if envelope.get("error").is_some() {
            // Geometry errors use the candidate projection; legacy methods may add only
            // the base protocol's typed timing/native error metadata, never arbitrary text.
            if method.starts_with("screenshot.") {
                contract::validate("error_response", &raw)?;
            }
            let e = &envelope["error"];
            let kind = e["data"]["kind"].as_str().unwrap_or("invalid_error");
            exact(e, &["code", "message", "data"])?;
            let known = [
                "parse_error",
                "invalid_request",
                "method_not_found",
                "invalid_params",
                "internal_error",
                "permission_denied",
                "invalid_element",
                "cannot_complete",
                "unsupported",
                "stale_session",
                "stale_generation",
                "stale_tree",
                "resource_limit",
                "timeout",
                "cancelled",
                "invalid_token",
                "no_value",
                "invalid_property_type",
                "incomplete",
                "io_error",
            ];
            let index = known
                .iter()
                .position(|v| *v == kind)
                .ok_or("unknown RPC error")?;
            let expected = [-32700_i64, -32600, -32601, -32602, -32603]
                .get(index)
                .copied()
                .unwrap_or(-32001 - (index as i64 - 5));
            if e["code"].as_i64() != Some(expected) || e["message"] != kind {
                return Err("RPC code/kind mismatch".into());
            }
            let metadata = e["data"].as_object().ok_or("RPC error data")?;
            for (key, value) in metadata {
                let valid = match key.as_str() {
                    "kind" => value == kind,
                    "operation" => value
                        .as_str()
                        .is_some_and(|s| !s.is_empty() && s.len() <= 128),
                    "reason" => kind == "resource_limit" && value == "directory_busy",
                    "ax_error" | "process_errno" => {
                        value.as_i64().is_some_and(|v| i32::try_from(v).is_ok())
                    }
                    _ => false,
                };
                if !valid {
                    return Err("unknown/invalid RPC error metadata".into());
                }
            }
            return Err(if known.contains(&kind) {
                format!("rpc:{kind}")
            } else {
                "invalid RPC error".into()
            });
        }
        Ok(raw)
    }
    pub async fn handshake(&mut self) -> Result<Value, String> {
        let raw = self
            .call("system.ping", json!({}), Duration::from_secs(3))
            .await?;
        // The embedded Provider adds the base protocol permission observation
        // to the signed geometry ping projection; validate both strictly.
        let mut value = contract::parse(&raw)?;
        exact(&value["result"], &["version", "protocol_version", "platform", "permission", "capabilities", "features"])?;
        exact(&value["result"]["permission"], &["trusted"])?;
        let ping_trusted = value["result"]["permission"]["trusted"].as_bool().ok_or("invalid ping permission DTO")?;
        value["result"].as_object_mut().unwrap().remove("permission");
        let value = contract::validate("ping_response", &serde_json::to_vec(&value).map_err(|_| "ping projection")?)?;
        let ping = &value["result"];
        let feature = &ping["features"]["screenshot_probe_v1"];
        if feature["contract_revision"] != "g0-candidate-2"
            || feature["domain_id"] != "axwindow_rooted_v1"
            || feature["association_policy"] != "reject_if_exclusions_v1"
        {
            return Err("unsupported screenshot contract/domain/policy".into());
        }
        let capabilities = ping["capabilities"].as_array().ok_or("capabilities DTO")?;
        if capabilities.len() > 64
            || capabilities
                .iter()
                .any(|v| v.as_str().is_none_or(|s| s.is_empty() || s.len() > 128))
        {
            return Err("capabilities limit".into());
        }
        for method in [
            "system.ping",
            "permission.status",
            "apps.list",
            "tree.open",
            "session.close",
            "screenshot.windows",
            "screenshot.probe",
        ] {
            if !capabilities.contains(&json!(method)) {
                return Err("missing G0 capability".into());
            }
        }
        let raw = self
            .call("permission.status", json!({}), Duration::from_secs(3))
            .await?;
        let permission = contract::parse(&raw)?;
        exact(&permission["result"], &["trusted"])?;
        let trusted = permission["result"]["trusted"]
            .as_bool()
            .ok_or("invalid permission DTO")?;
        Ok(
            json!({"ping_trusted":ping_trusted,"trusted":trusted,"protocol_version":1,"contract_revision":"g0-candidate-2","validation_stage":"g0_pending","strategy":"app_hit_test","pid":self.pid}),
        )
    }
    pub async fn shutdown(self) -> Exit {
        self.shutdown_budget(Duration::from_secs(3), Duration::from_secs(1))
            .await
    }
    async fn shutdown_budget(mut self, first: Duration, second: Duration) -> Exit {
        let start = Instant::now();
        self.input.take();
        use std::os::unix::process::ExitStatusExt;
        let mut mode = "normal_exit";
        let mut status = None;
        let mut terminate_requested = false;
        let mut force_kill_requested = false;
        if let Ok(Ok(value)) = tokio::time::timeout(first, self.child.wait()).await {
            status = Some(value);
        }
        if status.is_none() {
            match self.child.try_wait() {
                Ok(Some(value)) => status = Some(value),
                Ok(None) => {
                    // This PID belongs to this unreaped Child. An unknown wait
                    // state never authorizes a signal to a potentially reused PID.
                    terminate_requested =
                        unsafe { libc::kill(self.pid as i32, libc::SIGTERM) } == 0;
                    if let Ok(Ok(value)) = tokio::time::timeout(second, self.child.wait()).await {
                        status = Some(value);
                    }
                    if status.is_none() {
                        match self.child.try_wait() {
                            Ok(Some(value)) => status = Some(value),
                            Ok(None) => {
                                force_kill_requested = self.child.start_kill().is_ok();
                                if let Ok(Ok(value)) = tokio::time::timeout(
                                    Duration::from_millis(100),
                                    self.child.wait(),
                                )
                                .await
                                {
                                    status = Some(value);
                                }
                            }
                            Err(_) => {}
                        }
                    }
                }
                Err(_) => {}
            }
        }
        let signal = status.as_ref().and_then(|s| s.signal());
        if status.is_none() {
            mode = "reap_pending"
        } else if signal == Some(libc::SIGKILL) {
            mode = "force_killed"
        } else if signal == Some(libc::SIGTERM) {
            mode = "terminated"
        } else if signal.is_some() {
            mode = "signal_exit"
        }
        let pid = self.pid;
        let code = status.as_ref().and_then(|s| s.code());
        self.reader.abort();
        let (report_id, stderr_state, stderr) = if mode == "reap_pending" {
            let stderr = self.stderr.lock().unwrap().report();
            let (id, _) = self.track_reap(stderr.clone());
            (Some(id), "pending", stderr)
        } else {
            match tokio::time::timeout(Duration::from_millis(250), &mut self.drain).await {
                Ok(_) => {
                    let report = self.stderr.lock().unwrap().report();
                    let state = if report.stderr_eof { "complete" } else { "incomplete" };
                    (None, state, report)
                }
                Err(_) => {
                    let report = self.stderr.lock().unwrap().report();
                    let id = self.track_drain(mode.to_owned(), code, signal, report.clone());
                    (Some(id), "pending", report)
                }
            }
        };
        Exit {
            report_id,
            stderr_state: stderr_state.into(),
            mode: mode.into(),
            signal,
            terminate_requested,
            force_kill_requested,
            code,
            elapsed_ms: start.elapsed().as_millis(),
            stderr,
            pid,
        }
    }

    fn register_report(&self, mode: String, child_reaped: bool, code: Option<i32>, signal: Option<i32>, stderr: StderrReport) -> u64 {
        register_report(self.pid, mode, child_reaped, code, signal, stderr)
    }

    /// Bound the additional wait: a descendant can inherit stderr indefinitely.
    async fn finish_background_drain(&mut self) -> (StderrReport, &'static str) {
        if tokio::time::timeout(Duration::from_secs(2), &mut self.drain).await.is_err() {
            self.drain.abort();
            let _ = (&mut self.drain).await;
        }
        let report = self.stderr.lock().unwrap().report();
        let state = if report.stderr_eof { "complete" } else { "incomplete" };
        (report, state)
    }

    fn track_drain(mut self, mode: String, code: Option<i32>, signal: Option<i32>, stderr: StderrReport) -> u64 {
        let id = self.register_report(mode, true, code, signal, stderr);
        tokio::spawn(async move {
            let (stderr, state) = self.finish_background_drain().await;
            let mut records = registry().lock().unwrap();
            if let Some(record) = records.iter_mut().find(|record| record.report_id == id) {
                record.stderr = stderr;
                record.stderr_state = state.into();
                record.finished = true;
            }
        });
        id
    }

    fn track_reap(mut self, stderr: StderrReport) -> (u64, JoinHandle<()>) {
        use std::os::unix::process::ExitStatusExt;
        let id = self.register_report("reap_pending".into(), false, None, None, stderr);
        let task = tokio::spawn(async move {
            let status = self.child.wait().await;
            if status.is_ok() {
                let mut records = registry().lock().unwrap();
                if let Some(record) = records.iter_mut().find(|record| record.report_id == id) { record.child_reaped = true; }
            }
            self.reader.abort();
            let (stderr, stderr_state) = self.finish_background_drain().await;
            let mut records = registry().lock().unwrap();
            if let Some(record) = records.iter_mut().find(|record| record.report_id == id) {
                record.stderr = stderr;
                record.stderr_state = stderr_state.into();
                record.finished = status.is_ok();
                match status {
                    Ok(status) => {
                        record.code = status.code();
                        record.signal = status.signal();
                        record.mode = match status.signal() {
                            Some(libc::SIGKILL) => "force_killed",
                            Some(libc::SIGTERM) => "terminated",
                            Some(_) => "signal_exit",
                            None => "normal_exit",
                        }.into();
                    }
                    Err(_) => record.mode = "wait_error".into(),
                }
            }
        });
        (id, task)
    }

}
pub fn exact(v: &Value, keys: &[&str]) -> Result<(), String> {
    let m = v.as_object().ok_or("expected object")?;
    if m.len() != keys.len() || m.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err("unknown/missing field".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fake(code: &str) -> Provider {
        let mut c = Command::new("/usr/bin/python3");
        c.args(["-u", "-c", code]);
        Provider::command(c).unwrap()
    }
    #[tokio::test]
    async fn passive_handshake_is_only_ping_and_status_and_rejects_wrong_revision() {
        let samples: Value =
            serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/examples.json")))
                .unwrap();
        let feature = samples["examples"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["definition"] == "ping_response")
            .unwrap()["value"]["result"]["features"]["screenshot_probe_v1"]
            .clone();
        for mode in ["valid", "wrong_revision", "missing_permission", "bad_permission", "extra_permission"] {
            let wrong = mode != "valid";
            let mut f = feature.clone();
            if mode == "wrong_revision" {
                f["contract_revision"] = json!("wrong");
            }
            let mut ping = samples["examples"].as_array().unwrap().iter()
                .find(|s| s["definition"] == "ping_response").unwrap()["value"]["result"].clone();
            ping["features"]["screenshot_probe_v1"] = f;
            ping["permission"] = match mode {
                "bad_permission" => json!({"trusted":"false"}),
                "extra_permission" => json!({"trusted":false,"extra":true}),
                _ => json!({"trusted":false}),
            };
            if mode == "missing_permission" { ping.as_object_mut().unwrap().remove("permission"); }
            let script=format!("import json,sys\nping=json.loads({:?})\ncount=0\nfor line in sys.stdin:\n r=json.loads(line);count+=1\n assert r['method'] in ['system.ping','permission.status']\n print(json.dumps({{'jsonrpc':'2.0','id':r['id'],'result':ping if r['method']=='system.ping' else {{'trusted':False}}}}),flush=True)\nassert count=={}",serde_json::to_string(&ping).unwrap(),if wrong{1}else{2});
            let mut p = fake(&script);
            let result = p.handshake().await;
            if wrong {
                assert!(result.is_err())
            } else {
                assert_eq!(result.unwrap()["trusted"], false);
            }
            assert!(p
                .call("permission.request", json!({}), Duration::from_millis(10))
                .await
                .is_err());
            let e = p.shutdown().await;
            assert_eq!(e.code, Some(0));
            assert_eq!(e.mode, "normal_exit");
        }
    }
    #[tokio::test]
    async fn fake_child_directory_uses_reviewed_exchange_and_rejects_bad_count() {
        let fixtures: Value = serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/d05-fixtures.json"))).unwrap();
        let exchange = fixtures["exchanges"].as_array().unwrap().iter().find(|x| x["case_id"] == "valid").unwrap();
        let app: super::super::dto::App = serde_json::from_value(exchange["source_app"].clone()).unwrap();
        let window = &exchange["directory_response"]["result"]["windows"][0]["ref"];
        let root: super::super::dto::Reference = serde_json::from_value(window.clone()).unwrap();
        for corrupt in [false, true] {
            let mut response = exchange["directory_response"].clone();
            if corrupt { response["result"]["raw_count"] = json!(2); }
            let script = format!("import json,sys\nr=json.loads(sys.stdin.readline())\nv=json.loads({:?})\nv['id']=r['id']\nprint(json.dumps(v),flush=True)\nsys.stdin.read()", serde_json::to_string(&response).unwrap());
            let mut child = fake(&script);
            let raw = child.call("screenshot.windows", exchange["windows_request"]["params"].clone(), Duration::from_secs(3)).await.unwrap();
            let parsed = super::super::dto::directory(&raw, &app, &root);
            assert_eq!(parsed.is_err(), corrupt);
            assert_eq!(child.shutdown().await.code, Some(0));
        }
    }

    #[tokio::test]
    async fn fake_child_candidate_reaches_real_consumer_and_publication_model() {
        use super::super::{dto, model};
        let fixtures: Value = serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/d05-fixtures.json"))).unwrap();
        let x = fixtures["exchanges"].as_array().unwrap().iter().find(|x| x["case_id"] == "valid").unwrap();
        let outputs = json!([x["directory_response"], x["probe_response"]]);
        let script = format!("import json,sys\na=json.loads({:?})\nfor v in a:\n r=json.loads(sys.stdin.readline());v['id']=r['id'];print(json.dumps(v),flush=True)\nsys.stdin.read()", serde_json::to_string(&outputs).unwrap());
        let mut child = fake(&script);
        let app: dto::App = serde_json::from_value(x["source_app"].clone()).unwrap();
        let root: dto::Reference = serde_json::from_value(x["probe_request"]["params"]["target"]["window_ref"].clone()).unwrap();
        let raw = child.call("screenshot.windows", x["windows_request"]["params"].clone(), Duration::from_secs(3)).await.unwrap();
        let directory = dto::directory(&raw, &app, &root).unwrap();
        let point = dto::Point { x: x["probe_request"]["params"]["point"]["x"].as_f64().unwrap(), y: x["probe_request"]["params"]["point"]["y"].as_f64().unwrap() };
        let bounds = directory.windows[0].bounds;
        let snapshot = model::Snapshot { complete: true, displays: vec![model::Display { id: 1, bounds, pixel_width: 640, pixel_height: 480, rotation: 0. }],
            windows: vec![model::CgWindow { id: 5, pid: app.pid, launch_id: Some(app.launch_id.clone()), bounds, layer: 0, onscreen: true, alpha: 1. }], cg_diagnostics: Default::default() };
        let window = model::associate(&directory, &snapshot, point).unwrap();
        let request = dto::request(x["probe_request"]["params"]["request_tag"].as_str().unwrap(), &app, window, directory.directory_revision.unwrap(), point, vec![456,789]);
        let raw = child.call("screenshot.probe", request["params"].clone(), Duration::from_secs(3)).await.unwrap();
        let evidence = dto::probe(&raw, &request).unwrap();
        let rect = evidence.clipped_bounds.unwrap();
        assert!(model::publication_is_valid(&directory, &snapshot, &snapshot, &snapshot, point, rect));
        let mut blocked = snapshot.clone();
        let mut overlay = blocked.windows[0].clone(); overlay.id = 9; overlay.pid = 42; overlay.layer = 1;
        overlay.bounds = rect; blocked.windows.insert(0, overlay);
        assert!(!model::publication_is_valid(&directory, &snapshot, &snapshot, &blocked, point, rect));
        let mut duplicate = snapshot.clone(); let mut hidden = duplicate.windows[0].clone();
        hidden.id = 10; hidden.onscreen = false; duplicate.windows.push(hidden);
        assert!(!model::publication_is_valid(&directory, &snapshot, &snapshot, &duplicate, point, rect));
        let mut sequence = model::Sequence::default();
        let old = sequence.start_hover().unwrap(); let current = sequence.start_hover().unwrap();
        assert!(!sequence.publish(old, rect)); assert!(sequence.publish(current, rect));
        assert_eq!(child.shutdown().await.code, Some(0));
    }

    #[tokio::test]
    async fn a_blocked_stdin_writer_cannot_block_shutdown() {
        let mut p = fake("import time;time.sleep(60)");
        let result = p
            .call(
                "permission.status",
                json!({"padding":"x".repeat(900000)}),
                Duration::from_millis(100),
            )
            .await;
        assert!(result.is_err());
        let e = p
            .shutdown_budget(Duration::from_millis(50), Duration::from_millis(100))
            .await;
        assert!(matches!(
            e.mode.as_str(),
            "terminated" | "force_killed" | "reap_pending"
        ));
    }
    #[tokio::test]
    async fn required_response_arrives_before_stdin_is_closed_and_stderr_is_bounded() {
        let mut p=fake("import sys,json\nfor line in sys.stdin:\n r=json.loads(line);sys.stderr.write('x'*100000);sys.stderr.flush();print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'ok':True}}),flush=True)");
        assert!(p
            .call("permission.status", json!({}), Duration::from_secs(3))
            .await
            .is_ok());
        let exit = p.shutdown().await;
        assert_eq!(exit.mode, "normal_exit");
        assert_eq!(exit.code, Some(0));
        let stderr = complete_stderr(&exit).await;
        assert!(stderr.stderr_bytes >= 100000);
        assert_eq!(stderr.stderr_retained, 8192);
        assert!(stderr.stderr_diagnostics.is_empty());
        assert!(stderr.stderr_eof);
    }
    #[tokio::test]
    async fn close_and_eof_diagnostics_are_drained_separately_from_stdout() {
        let mut provider = fake(
            r#"import sys, json
request = json.loads(sys.stdin.readline())
assert request['method'] == 'session.close'
print(json.dumps({'jsonrpc':'2.0','id':request['id'],'result':{}}), flush=True)
assert sys.stdin.read() == ''
sys.stderr.buffer.write(b'private arbitrary error\n')
sys.stderr.buffer.write(b'{"stage":"directory.AXMinimized.')
sys.stderr.flush()
sys.stderr.buffer.write(b'read","kind":"unsupported"}\n')
sys.stderr.buffer.write(b'{"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"AXScrollArea"}\n')
sys.stderr.buffer.write(b'{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role",')
sys.stderr.flush()
sys.stderr.buffer.write(b'"ancestry_class":"verified_directory_window_ancestor"}')
sys.stderr.flush()
"#,
        );
        let response = provider
            .call("session.close", json!({}), Duration::from_secs(3))
            .await
            .unwrap();
        assert_eq!(contract::parse(&response).unwrap()["result"], json!({}));
        let exit = provider.shutdown().await;
        let report = serde_json::to_value(complete_stderr(&exit).await).unwrap();
        assert_eq!(report["stderr_eof"], true);
        assert_eq!(
            report["stderr_diagnostics"],
            json!([
                {"stage":"directory.AXMinimized.read","kind":"unsupported"},
                {"stage":"directory.AXRole.classification","kind":"unexpected_role","role_class":"AXScrollArea"},
                {"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":"verified_directory_window_ancestor"}
            ])
        );
        assert!(!report.to_string().contains("private arbitrary error"));
    }

    #[tokio::test]
    async fn failed_stdout_does_not_discard_later_stderr() {
        let mut provider = fake(
            r#"import sys
sys.stdin.readline()
print('{"stage":"directory.AXRole.read","kind":"no_value"}', flush=True)
sys.stdin.read()
print('{"stage":"directory.AXSize.type","kind":"invalid_property_type"}', file=sys.stderr, flush=True)
"#,
        );
        let error = provider
            .call("permission.status", json!({}), Duration::from_secs(3))
            .await
            .unwrap_err();
        assert_eq!(error, "invalid response envelope/ID");
        let exit = provider.shutdown().await;
        let report = serde_json::to_value(complete_stderr(&exit).await).unwrap();
        assert_eq!(report["stderr_eof"], true);
        assert_eq!(
            report["stderr_diagnostics"],
            json!([{"stage":"directory.AXSize.type","kind":"invalid_property_type"}])
        );
    }

    async fn completed_report(id: u64) -> Reap {
        tokio::time::timeout(Duration::from_secs(4), async {
            loop {
                if let Some(record) = reaps().into_iter().find(|record| record.report_id == id && record.finished) {
                    return record;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }).await.expect("final stderr report did not arrive")
    }

    async fn complete_stderr(exit: &Exit) -> StderrReport {
        if exit.stderr_state == "pending" {
            let record = completed_report(exit.report_id.expect("pending must have an ID")).await;
            assert_eq!(record.stderr_state, "complete", "ordinary Child stderr must be fully collected");
            record.stderr
        } else {
            assert_eq!(exit.stderr_state, "complete", "ordinary Child stderr must be fully collected");
            exit.stderr.clone()
        }
    }

    #[tokio::test]
    async fn delayed_drain_finishes_in_background_after_child_exit() {
        let mut command = Command::new("/usr/bin/python3");
        command.args(["-u", "-c", r#"import sys
sys.stdin.readline()
print('bad', flush=True)
sys.stdin.read()
print('{"stage":"directory.AXSize.type","kind":"invalid_property_type"}', file=sys.stderr, flush=True)
"#]);
        let mut provider = Provider::command_with_drain_delay(command, Duration::from_millis(600)).unwrap();
        assert!(provider.call("permission.status", json!({}), Duration::from_secs(3)).await.is_err());
        let exit = provider.shutdown().await;
        assert_eq!(exit.mode, "normal_exit");
        assert_eq!(exit.stderr_state, "pending");
        assert!(!exit.stderr.stderr_eof);
        let report = completed_report(exit.report_id.expect("pending must be trackable")).await;
        assert!(report.child_reaped);
        assert_eq!(report.stderr_state, "complete");
        assert!(report.stderr.stderr_eof);
        assert_eq!(serde_json::to_value(report.stderr.stderr_diagnostics).unwrap(),
            json!([{"stage":"directory.AXSize.type","kind":"invalid_property_type"}]));
    }

    #[tokio::test]
    async fn inherited_stderr_writer_finishes_with_bounded_incomplete_report() {
        let mut provider = fake(r#"import os,sys,time
sys.stdin.readline()
if os.fork() == 0:
    os.closerange(3, 1024)  # keep only this fake's inherited stderr, not unrelated test pipes
    time.sleep(3.5)
    os._exit(0)
print('bad',flush=True)
sys.stdin.read()
print('{"stage":"directory.AXSize.type","kind":"invalid_property_type"}',file=sys.stderr,flush=True)
"#);
        assert!(provider.call("permission.status", json!({}), Duration::from_secs(3)).await.is_err());
        let started = Instant::now();
        let exit = provider.shutdown().await;
        assert!(started.elapsed() < Duration::from_secs(2), "foreground shutdown was not bounded");
        assert_eq!(exit.mode, "normal_exit");
        assert_eq!(exit.stderr_state, "pending");
        let report = completed_report(exit.report_id.expect("pending must be trackable")).await;
        assert!(report.child_reaped);
        assert_eq!(report.stderr_state, "incomplete");
        assert!(!report.stderr.stderr_eof);
        assert_eq!(serde_json::to_value(report.stderr.stderr_diagnostics).unwrap(),
            json!([{"stage":"directory.AXSize.type","kind":"invalid_property_type"}]));
    }

    #[tokio::test]
    async fn tracked_reap_reports_final_diagnostics_before_marking_finished() {
        let mut provider = fake(
            r#"import sys
sys.stdin.read()
print('{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":"application_ancestor"}', file=sys.stderr, flush=True)
"#,
        );
        let pid = provider.pid();
        let initial = provider.stderr.lock().unwrap().report();
        provider.input.take();
        let (report_id, reap) = provider.track_reap(initial);
        reap.await.unwrap();
        let report = reaps()
            .into_iter()
            .find(|report| report.pid == pid && report.report_id == report_id)
            .unwrap();
        assert!(report.finished);
        let json = serde_json::to_value(report).unwrap();
        assert_eq!(json["stderr_eof"], true);
        assert_eq!(
            json["stderr_diagnostics"],
            json!([{"stage":"directory.AXScrollArea.ancestry","kind":"unexpected_role","ancestry_class":"application_ancestor"}])
        );
    }
    #[tokio::test]
    async fn truncated_wrong_id_duplicate_keys_and_oversized_frames_retire_transport() {
        for code in ["import sys;sys.stdin.readline();sys.stdout.write('{');sys.stdout.flush()", "import sys;sys.stdin.readline();print('{\"jsonrpc\":\"2.0\",\"id\":\"wrong\",\"result\":{}}',flush=True)","import sys;sys.stdin.readline();print('x'*2097155,flush=True)","import sys;sys.stdin.readline();print('{\"id\":1,\"id\":2}',flush=True)"]{
   let mut p=fake(code);assert!(p.call("permission.status",json!({}),Duration::from_secs(2)).await.is_err());let _=p.shutdown().await;
  }
    }
    #[tokio::test]
    async fn deadlines_and_term_resistance_are_owned_and_reaped() {
        let mut p=fake("import sys,signal,time,json\nsignal.signal(signal.SIGTERM,signal.SIG_IGN)\nr=json.loads(sys.stdin.readline());print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{}}),flush=True);time.sleep(60)");
        assert!(p
            .call("permission.status", json!({}), Duration::from_secs(2))
            .await
            .is_ok());
        assert!(p
            .call("permission.status", json!({}), Duration::from_millis(150))
            .await
            .is_err());
        let exit = p
            .shutdown_budget(Duration::from_millis(80), Duration::from_millis(80))
            .await;
        assert_eq!(exit.mode, "force_killed");
    }
    #[tokio::test]
    async fn three_second_eof_wait_records_normal_and_terminated_separately() {
        // Leave process scheduling room around the real three-second budget.
        for (delay, expected) in [("2.5", "normal_exit"), ("3.5", "terminated")] {
            let mut p=fake(&format!("import sys,time,json\nr=json.loads(sys.stdin.readline());print(json.dumps({{'jsonrpc':'2.0','id':r['id'],'result':{{}}}}),flush=True)\nsys.stdin.read();time.sleep({delay})"));
            p.call("permission.status", json!({}), Duration::from_secs(3))
                .await
                .unwrap();
            let e = p.shutdown().await;
            assert_eq!(e.mode, expected);
        }
    }
}
