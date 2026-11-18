//! One owned child per explicit test session. No terminal Provider smoke.
use super::contract;
use serde::Serialize;
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[derive(Clone, Debug, Serialize)]
pub struct Reap {
    pub pid: u32,
    pub finished: bool,
    pub code: Option<i32>,
    pub signal: Option<i32>,
    pub mode: String,
}
fn registry() -> &'static Mutex<VecDeque<Reap>> {
    static R: std::sync::OnceLock<Mutex<VecDeque<Reap>>> = std::sync::OnceLock::new();
    R.get_or_init(|| Mutex::new(VecDeque::new()))
}
pub fn reaps() -> Vec<Reap> {
    registry().lock().unwrap().iter().cloned().collect()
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
}
#[derive(Clone, Debug, Serialize)]
pub struct Exit {
    pub mode: String,
    pub signal: Option<i32>,
    pub terminate_requested: bool,
    pub force_kill_requested: bool,
    pub code: Option<i32>,
    pub elapsed_ms: u128,
    pub stderr_bytes: u64,
    pub stderr_retained: usize,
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
        if reaps().iter().any(|r| !r.finished) {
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
    fn command(mut command: Command) -> Result<Self, String> {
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
            let mut bytes = [0; 2048];
            loop {
                match error.read(&mut bytes).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut s = stats.lock().unwrap();
                        s.total = s.total.saturating_add(n as u64);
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
        let value = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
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
        let value = contract::parse(&raw)?;
        let ping = &value["result"];
        exact(
            ping,
            &[
                "version",
                "protocol_version",
                "platform",
                "permission",
                "capabilities",
                "features",
            ],
        )?;
        if ping["version"] != "0.1.0"
            || ping["protocol_version"].as_u64() != Some(1)
            || ping["platform"] != "macos"
        {
            return Err("unsupported Provider protocol".into());
        }
        exact(&ping["permission"], &["trusted"])?;
        if !ping["permission"]["trusted"].is_boolean() {
            return Err("invalid permission DTO".into());
        }
        exact(&ping["features"], &["screenshot_probe_v1"])?;
        contract::validate(
            "feature",
            &serde_json::to_vec(&ping["features"]["screenshot_probe_v1"]).unwrap(),
        )?;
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
            json!({"ping_trusted":ping["permission"]["trusted"],"trusted":trusted,"protocol_version":1,"contract_revision":"g0-candidate-1","validation_stage":"g0_pending","strategy":"app_hit_test","pid":self.pid}),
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
        if mode == "reap_pending" {
            {
                let mut r = registry().lock().unwrap();
                while r.len() >= 8 {
                    r.pop_front();
                }
                r.push_back(Reap {
                    pid: self.pid,
                    finished: false,
                    code: None,
                    signal: None,
                    mode: "reap_pending".into(),
                });
            }
            let pid = self.pid;
            // Keep draining bounded stderr for the entire owned Child lifetime,
            // including the unusual delayed-reap path. No UI thread waits here.
            tokio::spawn(async move {
                let status = self.child.wait().await;
                {
                    let mut r = registry().lock().unwrap();
                    if let Some(v) = r.iter_mut().find(|v| v.pid == pid) {
                        v.finished = status.is_ok();
                        match status {
                            Ok(status) => {
                                v.code = status.code();
                                v.signal = status.signal();
                                v.mode = match status.signal() {
                                    Some(libc::SIGKILL) => "force_killed",
                                    Some(libc::SIGTERM) => "terminated",
                                    Some(_) => "signal_exit",
                                    None => "normal_exit",
                                }
                                .into();
                            }
                            Err(_) => v.mode = "wait_error".into(),
                        }
                    }
                }
                self.reader.abort();
                let _ = tokio::time::timeout(Duration::from_millis(250), &mut self.drain).await;
                self.drain.abort();
            });
        } else {
            self.reader.abort();
            let _ = tokio::time::timeout(Duration::from_millis(250), &mut self.drain).await;
            self.drain.abort();
        }
        let s = self.stderr.lock().unwrap();
        Exit {
            mode: mode.into(),
            signal,
            terminate_requested,
            force_kill_requested,
            code: status.and_then(|s| s.code()),
            elapsed_ms: start.elapsed().as_millis(),
            stderr_bytes: s.total,
            stderr_retained: s.tail.len(),
            pid: self.pid,
        }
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
            .find(|s| s["definition"] == "feature")
            .unwrap()["value"]
            .clone();
        for wrong in [false, true] {
            let mut f = feature.clone();
            if wrong {
                f["contract_revision"] = json!("wrong");
            }
            let ping = json!({"version":"0.1.0","protocol_version":1,"platform":"macos","permission":{"trusted":false},"capabilities":["system.ping","permission.status","apps.list","tree.open","session.close","screenshot.windows","screenshot.probe"],"features":{"screenshot_probe_v1":f}});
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
        assert!(exit.stderr_bytes >= 100000);
        assert_eq!(exit.stderr_retained, 8192);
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
