//! Local acceptance host only. Each installed Panel has a separately attested
//! browser process, anonymous socket and pixel file. No page chooses a path.
#[path = "cef_window_picker_macos.rs"]
mod window_picker;
#[path = "cef_storage_macos.rs"]
mod storage_wire;
#[path = "cef_share_macos.rs"]
mod launcher_share;
pub(crate) use launcher_share::{share_state, share_select, share_end};
use super::window::WindowDestination;
use super::*;
use crate::macos_apps::launcher_panel::{Bounds, KeyOutcome, PanelPresentation, Presenter};
use crate::public_plugins::{
    launcher_runtime_macos::panel::{
        transfer::{ReservedWindow, WindowRenderer, WindowTransfers},
        WindowInitialization,
    },
    window_document_macos::WindowDocument,
};
use crate::public_plugins::{
    launcher_runtime_macos::{
        panel::launcher::{PanelIdentity, PanelLaunch},
        LauncherRuntime,
    },
    panel_keys::HostKeyEnqueueInput,
    webview_audio_guard::{WebViewGuardAuthority, WebViewGuardOwner},
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::{
    ffi::CString,
    fs::File,
    io::{Read, Write},
    net::Shutdown,
    os::fd::{AsRawFd, FromRawFd},
    os::unix::{ffi::OsStrExt, net::UnixStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
unsafe extern "C" {
    fn uipilot_renderer_panel_start(
        exe: *const i8,
        dir: *const i8,
        pixels: i32,
        independent: bool,
        pid: *mut i32,
        detail: *mut *const i8,
    ) -> i32;
    fn uipilot_cef_window_reserve(plugin:*const i8,generation:u64)->*mut c_void;
    fn uipilot_cef_window_release(reservation:*mut c_void);
    fn uipilot_cef_window_open(
        reservation:*mut c_void,
        title: *const i8,
        fd: i32,
        input: unsafe extern "C" fn(*const c_void, *const u8, usize) -> bool,
        owner: *const c_void,
        release: unsafe extern "C" fn(*const c_void),
    ) -> *mut c_void;
    fn uipilot_cef_smoke_painted(view:*mut c_void, panel_theme:bool) -> bool;
    fn uipilot_cef_window_present(handle: *mut c_void) -> bool;
    fn uipilot_cef_trace_visible(handle:*mut c_void, request:u64);
    fn uipilot_renderer_panel_stop(pid: i32) -> i32;
    fn uipilot_panel_view_mapping_size() -> usize;
    fn uipilot_panel_view_open(
        window: *mut c_void,
        fd: i32,
        input: unsafe extern "C" fn(*const c_void, *const u8, usize) -> bool,
        owner: *const c_void,
        release: unsafe extern "C" fn(*const c_void),
    ) -> *mut c_void;
    fn uipilot_panel_view_bounds(view: *mut c_void, x: f64, y: f64, w: f64, h: f64) -> bool;
    fn uipilot_panel_view_close(view: *mut c_void);
    fn uipilot_panel_view_share_hidden(view: *mut c_void, hidden: bool);
    fn uipilot_cef_panel_hide(view:*mut c_void,web:*mut c_void,epoch:u64,commit:bool,
        owner:*const c_void,reply:unsafe extern "C" fn(*const c_void,bool));
    fn uipilot_panel_view_focus(view: *mut c_void, target: *mut c_void) -> bool;
}

pub(super) fn peer_live(pipe: &UnixStream) -> bool {
    let mut event = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let status = unsafe { libc::poll(&mut event, 1, 0) };
    if status < 0 || event.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
        return false;
    }
    if event.revents & libc::POLLIN != 0 {
        let mut byte = 0u8;
        let n = unsafe {
            libc::recv(
                pipe.as_raw_fd(),
                (&mut byte as *mut u8).cast(),
                1,
                libc::MSG_PEEK | libc::MSG_DONTWAIT,
            )
        };
        if n == 0 {
            return false;
        }
    }
    true
}
// The default prewarmed panel declares host keys. Other SDK profiles are
// sent to a freshly attested blank browser before its renderer is created.
const PREWARM_KEYS: u8 = 1;
struct Browser {
    flags: u8,
    pid: i32,
    pipe: UnixStream,
    origin: String,
    pixels: File,
    _home: tempfile::TempDir,
}
impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.pipe.shutdown(Shutdown::Both);
        if self.pid > 0 {
            unsafe {
                uipilot_renderer_panel_stop(self.pid);
            }
        }
    }
}
fn receive(pipe: &UnixStream) -> Option<Value> {
    receive_packet(pipe).ok()
}

fn receive_packet(mut pipe: &UnixStream) -> Result<Value, &'static str> {
    let read_error = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => "eof",
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => "timeout",
        _ => "socketRead",
    };
    let mut size = [0u8; 4];
    pipe.read_exact(&mut size).map_err(read_error)?;
    let size = u32::from_be_bytes(size) as usize;
    // The private JSON envelope escapes the SDK's already bounded message.
    // The largest request is speech (100,000 bytes), plus JSON encoding.
    if !(1..=256 * 1024).contains(&size) { return Err("invalidLength"); }
    let mut bytes = vec![0; size];
    pipe.read_exact(&mut bytes).map_err(read_error)?;
    serde_json::from_slice(&bytes).map_err(|_| "invalidJson")
}
impl Browser {
    fn open(executable: &Path, independent: bool) -> Option<Self> {
        Self::open_checked(executable, independent).ok()
    }
    fn open_checked(executable: &Path, independent: bool) -> Result<Self, &'static str> {
        Self::open_profile(executable, independent, if independent { 0 } else { PREWARM_KEYS }, 0)
    }
    fn open_profile(executable: &Path, independent: bool, flags: u8, image_epoch: u64) -> Result<Self, &'static str> {
        let home = tempfile::tempdir().map_err(|_| "localSetup")?;
        let pixels = tempfile::tempfile_in(home.path()).map_err(|_| "localSetup")?;
        pixels
            .set_len(unsafe { uipilot_panel_view_mapping_size() } as u64)
            .map_err(|_| "localSetup")?;
        let fd = unsafe { libc::fcntl(pixels.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5) };
        if fd < 0 {
            return Err("localSetup");
        }
        let inherited = unsafe { File::from_raw_fd(fd) };
        let exe = CString::new(executable.as_os_str().as_bytes()).map_err(|_| "localSetup")?;
        let dir = CString::new(home.path().canonicalize().map_err(|_| "localSetup")?.as_os_str().as_bytes()).map_err(|_| "localSetup")?;
        let mut pid = -1;
        let mut detail = std::ptr::null();
        let fd = unsafe {
            uipilot_renderer_panel_start(
                exe.as_ptr(),
                dir.as_ptr(),
                inherited.as_raw_fd(),
                independent,
                &mut pid,
                &mut detail,
            )
        };
        if fd < 0 {
            return Err(match fd {
                -2 => "spawn", -3 => "launchGroup", -4 if !detail.is_null() => {
                    // The native verifier returns only static stage literals.
                    unsafe { std::ffi::CStr::from_ptr(detail) }.to_str().unwrap_or("attestation")
                }
                -4 => "attestation", -5 => "resume",
                _ => "socketSetup",
            });
        }
        let mut child = Self {
            flags,
            pid,
            pipe: unsafe { UnixStream::from_raw_fd(fd) },
            origin: String::new(),
            pixels,
            _home: home,
        };
        child
            .pipe
            .set_read_timeout(Some(Duration::from_secs(8)))
            .map_err(|_| "localSetup")?;
        child
            .pipe
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|_| "localSetup")?;
        child.pipe.write_all(&[flags]).and_then(|_| child.pipe.write_all(&image_epoch.to_be_bytes()))
            .map_err(|_| "sdkProfile")?;
        let blank = receive_packet(&child.pipe)?;
        let origin = blank["origin"].as_str().ok_or("blankMalformed")?;
        if blank.as_object().ok_or("blankMalformed")?.len() != 2
            || blank["op"] != "blank"
            || origin.len() != 36
            || !origin.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                }
            })
        {
            return Err("blankMalformed");
        }
        child.origin = origin.into();
        Ok(child)
    }
}
enum DocumentPort {
    Panel(Endpoint),
    Window(Arc<ManagementState>, Arc<WindowDocument>),
}
impl DocumentPort {
    fn current(&self) -> bool {
        match self {
            Self::Panel(ep) => ep
                .host
                .panels
                .lock()
                .is_ok_and(|p| p.attached_entry(&ep.doc).is_some()),
            Self::Window(_, doc) => doc.current(),
        }
    }
    fn close(&self) {
        match self {
            Self::Panel(ep) => {
                if let Ok(mut panels) = ep.host.panels.lock() {
                    panels.close_document(&ep.doc);
                }
                if let Ok(mut shares)=ep.host.shares.lock(){shares.document_closed(&ep.doc);}
            }
            Self::Window(_, doc) => doc.close(),
        }
    }
    fn assets(&self) -> Option<Vec<Value>> {
        match self {
        Self::Panel(ep)=>ep.host.panels.lock().ok()?.renderer_assets(&ep.doc),
        Self::Window(_,doc)=>doc.content.renderer_paths().map(|path|{
            let (mime,body)=doc.resource(path)?;
            Some(json!({"path":path,"mime":mime,"policy":crate::public_plugins::panel_document_macos::CSP,
                "cache":"no-store","options":"nosniff","content":STANDARD.encode(body)}))
        }).collect(),
    }
    }
    fn shell(&self) -> Option<&str> {
        match self {
            Self::Window(_, doc) => Some(&doc.content.title),
            _ => None,
        }
    }
}
struct Active {
    epoch: u64,
    endpoint: DocumentPort,
    app: AppHandle,
    view: AtomicUsize,
    origin: String,
    writer: Mutex<UnixStream>,
    storage: Mutex<storage_wire::Transfers>,
    file_pending: AtomicBool,
    shutdown: UnixStream,
    stopped: AtomicBool,
    sender: std::sync::mpsc::SyncSender<Value>,
    focus: Mutex<Option<(u64, std::sync::mpsc::SyncSender<bool>)>>,
    focus_seq: AtomicU64,
    smoke_focus_ack: AtomicU64,
    smoke_menu_ready: AtomicBool,
    image_dirty: AtomicBool,
    smoke_updates: AtomicU64,
    menu_ticket: Mutex<Option<String>>,
    share_hidden: AtomicBool,
    hide: Mutex<Option<(u64,std::time::Instant,bool)>>,
}
fn history_operation(body: &str) -> Option<(u32, &str)> {
    if body == "history.clear" { return Some((38, "")); }
    let (name, input) = body.split_once('\n')?;
    let op = match name {
        "history.list" => 6,
        "history.copy" => 12,
        "history.remove" => 37,
        _ => return None,
    };
    Some((op, input))
}

impl Active {
    fn current(&self) -> bool {
        !self.stopped.load(Ordering::Acquire)
            && peer_live(&self.shutdown)
            && self.endpoint.current()
    }
    fn send(&self, message: Value) -> bool {
        self.current() && self.sender.try_send(message).is_ok()
    }
    fn write(&self, mut message: Value) -> bool {
        message["origin"] = Value::String(self.origin.clone());
        let Ok(raw) = serde_json::to_vec(&message) else {
            return false;
        };
        if raw.len() > 8 * 1024 * 1024 {
            return false;
        }
        let Ok(mut pipe) = self.writer.lock() else {
            return false;
        };
        pipe.write_all(&(raw.len() as u32).to_be_bytes())
            .and_then(|_| pipe.write_all(&raw))
            .is_ok()
    }
    fn stop(&self) {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.shutdown.shutdown(Shutdown::Both);
        self.endpoint.close();
        if self.endpoint.shell().is_none() { launcher_share::retired(&self.app,self.epoch); }
        let view = self.view.swap(0, Ordering::SeqCst);
        if view != 0 {
            let _ = self.app.run_on_main_thread(move || unsafe {
                uipilot_panel_view_close(view as *mut c_void)
            });
        }
    }
    fn focus(self: &Arc<Self>) -> Option<String> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let owner = self.clone();
        self.app
            .get_webview_window("main")?
            .with_webview(move |webview| {
                let view = owner.view.load(Ordering::SeqCst);
                let ok = view != 0
                    && owner.current()
                    && unsafe { uipilot_panel_view_focus(view as *mut c_void, webview.inner()) };
                let _ = tx.try_send(ok);
            })
            .ok()?;
        if !rx.recv_timeout(Duration::from_secs(2)).ok()? {
            return None;
        }
        let req = self
            .focus_seq
            .fetch_add(1, Ordering::Relaxed)
            .checked_add(1)?;
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.focus.lock().ok()?.replace((req, tx));
        self.app
            .emit_to(
                "main",
                "uipilot-plugin-panel-focus-host-input",
                json!({"sessionEpoch":self.epoch.to_string(),"focusRequestId":req.to_string()}),
            )
            .ok()?;
        let focused = rx.recv_timeout(Duration::from_secs(2)).ok() == Some(true);
        self.focus.lock().ok()?.take();
        if !focused || !self.current() { return None; }
        if crate::local_launcher_smoke::active() {
            self.smoke_focus_ack.store(req, Ordering::Release);
        }
        Some("null".into())
    }
    fn launcher_hide(&self, owner:Arc<Self>,commit:bool)->Option<()> {
        unsafe extern "C" fn reply(context:*const c_void,ok:bool) {
            let sender=unsafe {Box::from_raw(context as *mut std::sync::mpsc::SyncSender<bool>)};
            let _=sender.try_send(ok);
        }
        let (sender,recv)=std::sync::mpsc::sync_channel(1);
        self.app.get_webview_window("main")?.with_webview(move |web| {
            let view=owner.view.load(Ordering::Acquire);
            if view==0 || !owner.current() {return;}
            unsafe {uipilot_cef_panel_hide(view as *mut c_void,web.inner(),owner.epoch,commit,
                Box::into_raw(Box::new(sender)).cast(),reply)};
        }).ok()?;
        (recv.recv_timeout(Duration::from_secs(2)).ok()? && self.current()).then_some(())
    }
    fn hide_control(self:&Arc<Self>,body:&str)->Option<String> {
        if body=="host.hide.admit" {
            self.launcher_hide(self.clone(),false)?;
            let mut pending=self.hide.lock().ok()?;
            if pending.is_some_and(|(_,at,_)|at.elapsed()<Duration::from_secs(30)) {
                return Some("null".into());
            }
            let ticket=self.focus_seq.fetch_update(Ordering::Relaxed,Ordering::Relaxed,|n|n.checked_add(1)).ok()?+1;
            *pending=Some((ticket,std::time::Instant::now(),false));
            return Some(format!("\"{ticket}\""));
        }
        let (op,value)=body.split_once('\n')?;
        let ticket=value.parse::<u64>().ok()?;
        let mut pending=self.hide.lock().ok()?;
        let Some((id,at,observed))=pending.as_mut() else {return Some("null".into())};
        if *id!=ticket || at.elapsed()>=Duration::from_secs(30) {return Some("null".into())}
        match op {
            "host.hide.observed" if !*observed=>{
                *observed=true;
                let owner=Arc::downgrade(self);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(500));
                    if let Some(owner)=owner.upgrade() {
                        let _=owner.hide_control(&format!("host.hide.commit\n{ticket}"));
                    }
                });
            }
            "host.hide.observed"=>{}
            "host.hide.commit" if *observed=>{
                pending.take();drop(pending);
                self.launcher_hide(self.clone(),true)?;
            }
            _=>return None
        }
        Some("null".into())
    }
    fn dispatch(self: &Arc<Self>, body: &str) -> Option<String> {
        if !self.current() {
            return None;
        }
        if body.starts_with("storage\n") || body.starts_with("storage.") {
            let result = self.storage.lock().ok()?.handle(body, |bytes| match &self.endpoint {
                DocumentPort::Panel(ep) => {
                    let (kind, value) = ep.route(39, bytes)?;
                    (kind == 1).then(|| String::from_utf8(value).ok()).flatten()
                }
                DocumentPort::Window(host, doc) =>
                    window::basic_renderer_call(host.clone(), doc.clone(), 28, bytes),
            });
            return self.current().then_some(result).flatten();
        }
        let ep = match &self.endpoint {
            DocumentPort::Panel(ep) => ep,
            DocumentPort::Window(host, doc) => {
                let (operation, data) = if body == "take" {
                    (3, "")
                } else if let Some(id) = body.strip_prefix("ack\n") {
                    (4, id)
                } else if let Some(call) = body.strip_prefix("action\n") {
                    (30, call)
                } else if let Some(call) = body.strip_prefix("timer\n") {
                    (32, call)
                } else {
                    return None;
                };
                return window::basic_renderer_call(
                    host.clone(),
                    doc.clone(),
                    operation,
                    data.as_bytes(),
                );
            }
        };
        if let Some(input) = body.strip_prefix("share.begin\n") {
            return launcher_share::begin(self,ep,input).map(|ok| ok.to_string());
        }
        if let Some(input) = body.strip_prefix("share.received\n") {
            return launcher_share::received(self,ep,input);
        }
        if let Some((op, input)) = history_operation(body) {
            if input.len() > Endpoint::limit(op) { return None; }
            let (kind, result) = ep.route(op, input.as_bytes())?;
            let (scope_kind, scope) = ep.route(7, &[])?;
            if scope_kind != 1 || !self.current() { return None; }
            if scope != b"null" {
                let error: String = serde_json::from_slice(&scope).ok()?;
                return Some(json!({"error":error}).to_string());
            }
            return (kind == 1 && result.len() <= 2 * 1024 * 1024)
                .then(|| String::from_utf8(result).ok()).flatten();
        }
        if body.starts_with("host.hide.") {return self.hide_control(body);}
        if let Some(ticket) = body.strip_prefix("actions.ready\n") {
            if self.menu_ticket.lock().ok()?.as_deref() != Some(ticket) { return None; }
            if crate::local_launcher_smoke::active() { self.smoke_menu_ready.store(true, Ordering::Release); }
            return Some("null".into());
        }
        if let Some(ticket) = body.strip_prefix("actions.submit\n").or_else(|| body.strip_prefix("actions.restore\n")) {
            let mut pending=self.menu_ticket.lock().ok()?;
            if pending.as_deref()!=Some(ticket) || !self.current() { return None; }
            pending.take();
            drop(pending);
            self.app.emit_to("main","uipilot-plugin-panel-actions-submit",
                json!({"sessionEpoch":self.epoch.to_string(),"ticket":ticket,"restore":body.starts_with("actions.restore\n")})).ok()?;
            return Some("null".into());
        }
        if let Some(action) = body.strip_prefix("action\n") {
            if action.len() > Endpoint::limit(22) { return None; }
            let input: Value = serde_json::from_str(action).ok()?;
            let scope = json!({"requestId":input.get("requestId")?.as_str()?,
                "imageId":input.get("imageId")});
            let (kind, reply) = ep.route(22, action.as_bytes())?;
            if kind != 1 || !self.current() { return None; }
            if reply != br#"{"error":"PanelRequestBusyError"}"# {
                let (_, current) = ep.route(23, &serde_json::to_vec(&scope).ok()?)?;
                if current != b"true" {
                    return Some(json!({"error":"PanelRequestCancelledError"}).to_string());
                }
            }
            return String::from_utf8(reply).ok();
        }
        if body == "host.focus" {
            return self.focus();
        }
        let (op, data) = match body {
            "keys.ready" => (9, body),
            "ready" => (2, body),
            "take" => (3, body),
            "keys.take" => (10, body),
            s if s.starts_with("keys.done\n") => (26, &s[10..]),
            s if s.starts_with("share.claim\n") => (14, &s["share.claim\n".len()..]),
            s if s.starts_with("share.failed\n") => (17, &s["share.failed\n".len()..]),
            "image.take" => (19, ""),
            "image.clear" => (20, ""),
            s if s.starts_with("clipboard.write\n") => (34, &s["clipboard.write\n".len()..]),
            s if s.starts_with("speech\n") => (36, &s["speech\n".len()..]),
            s if s.starts_with("status\n") => (11, &s[7..]),
            s if s.starts_with('{') => (4, s),
            _ => return None,
        };
        if data.len() > Endpoint::limit(op) {
            return None;
        }
        let (kind, out) = ep.route(op, data.as_bytes())?;
        if op == 2 && kind == 1 && out.as_slice() == b"true" {
            let preference = self.app.state::<crate::settings::SettingsStore>().snapshot().theme;
            let system = self.app.get_webview_window("main").and_then(|w| w.theme().ok());
            let theme = crate::macos_apps::runtime_theme(preference, system);
            return self.current().then(|| json!(theme).to_string());
        }
        (kind == 1 && self.current())
            .then(|| String::from_utf8(out).ok())
            .flatten()
    }
}
unsafe extern "C" fn input(owner: *const c_void, bytes: *const u8, len: usize) -> bool {
    if owner.is_null() || bytes.is_null() || len > 8192 {
        return false;
    }
    let active = unsafe { &*owner.cast::<Active>() };
    let input = unsafe { std::slice::from_raw_parts(bytes, len) };
    serde_json::from_slice::<Value>(input)
        .ok()
        .is_some_and(|packet| {
            if packet["op"] == "shellClosed" && active.endpoint.shell().is_some() {
                active.stop();
                return true;
            }
            let must_release = packet["op"] == "focus" || packet["op"] == "blur" || packet["op"] == "captureLost" ||
                (packet["op"] == "mouse" && packet["down"] == false);
            let sent = active.send(packet);
            if !sent && must_release {
                // The owning reader retires this document on EOF. Never leave
                // the renderer holding a button when its terminal event is lost.
                let _ = active.shutdown.shutdown(Shutdown::Both);
            }
            sent
        })
}
// Only unused, authenticated blank browsers can enter this slot. A document
// always consumes its browser, even if navigation or mounting subsequently fails.
enum SpareState<T> {
    Empty,
    Starting,
    Ready(T),
}

struct RendererSpare<T> {
    state: Mutex<SpareState<T>>,
    finished: std::sync::Condvar,
}

impl<T: Send + 'static> RendererSpare<T> {
    fn ready(value: T) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(SpareState::Ready(value)),
            finished: std::sync::Condvar::new(),
        })
    }

    fn take(&self) -> Result<Option<T>, ()> {
        self.take_with_timeout(Duration::from_secs(8))
    }

    fn take_with_timeout(&self, timeout: Duration) -> Result<Option<T>, ()> {
        let state = self.state.lock().map_err(|_| ())?;
        let (mut state, _) = self.finished.wait_timeout_while(state, timeout, |s| {
            matches!(s, SpareState::Starting)
        }).map_err(|_| ())?;
        // Leave the outstanding producer intact. A timed-out open must not
        // spawn a competing renderer or assign this blank to a stale ticket.
        if matches!(*state, SpareState::Starting) {
            return Err(());
        }
        match std::mem::replace(&mut *state, SpareState::Empty) {
            SpareState::Ready(value) => Ok(Some(value)),
            _ => Ok(None),
        }
    }

    fn replenish(self: &Arc<Self>, open: impl FnOnce() -> Option<T> + Send + 'static) {
        let Ok(mut state) = self.state.lock() else { return };
        if !matches!(*state, SpareState::Empty) {
            return;
        }
        *state = SpareState::Starting;
        let weak = Arc::downgrade(self);
        let job = std::thread::Builder::new().name("uipilot-renderer-spare".into()).spawn(move || {
            let browser = open();
            if let Some(pool) = weak.upgrade() {
                if let Ok(mut state) = pool.state.lock() {
                    *state = browser.map_or(SpareState::Empty, SpareState::Ready);
                    pool.finished.notify_all();
                }
            }
        });
        if job.is_err() {
            *state = SpareState::Empty;
            self.finished.notify_all();
        }
    }
}

struct Owner {
    app: AppHandle,
    root: PathBuf,
    exe: PathBuf,
    runtime: Arc<LauncherRuntime>,
    host: Arc<ManagementState>,
    next: AtomicU64,
    warm: Arc<RendererSpare<Browser>>,
    active: Mutex<Option<Arc<Active>>>,
    share_view: Mutex<Option<launcher_share::TransferView>>,
}
impl Owner {
    fn queue_actions(panel: &Active, source: &str, ticket: &str) -> bool {
        let session = panel.epoch;
        let Ok(mut pending) = panel.menu_ticket.lock() else { return false };
        panel.smoke_menu_ready.store(false, Ordering::Release);
        *pending = (source == "hostInput").then(|| ticket.to_owned());
        if panel.send(json!({"op":"actions","sessionEpoch":session.to_string(),"source":source,"ticket":ticket})) {
            smoke_stage("menuQueued");
            return true;
        }
        pending.take();
        false
    }

    fn get(&self, id: u64) -> Option<Arc<Active>> {
        self.active
            .lock()
            .ok()?
            .as_ref()
            .filter(|s| s.epoch == id)
            .cloned()
    }
}
unsafe extern "C" fn release_owner(p: *const c_void) {
    drop(unsafe { Arc::from_raw(p.cast::<Active>()) });
}

fn smoke_stage(point: &str) {
    if crate::local_launcher_smoke::active() { println!("{{\"rendererStage\":\"{point}\"}}"); }
}

impl PanelPresentation for Owner {
    fn ready(&self) -> bool {
        self.runtime.available()
    }
    fn open(&self, ticket: PanelLaunch) -> Option<PanelIdentity> {
        smoke_stage("open");
        if !self.ready() {
            return None;
        }
        let epoch = self
            .next
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_add(1))
            .ok()?;
        let command = &ticket.command;
        let browser = self.panel_browser(command, epoch)?;
        let opened = self.open_panel_document(epoch, ticket, browser);
        if opened.is_none() {
            let path = self.exe.clone();
            self.warm.replenish(move || Browser::open(&path, false));
        }
        opened
    }
    fn image_target(&self, session: u64) -> Option<Arc<crate::macos_launcher_image_session::PanelImages>> {
        let state = self.get(session)?;
        if !state.current() || state.share_hidden.load(Ordering::Acquire) { return None; }
        let DocumentPort::Panel(endpoint) = &state.endpoint else { return None };
        let target = endpoint.host.panels.lock().ok()?.images(&endpoint.doc);
        target
    }
    fn image_changed(&self, session: u64) -> bool {
        self.get(session).is_some_and(|state| {
            if !state.current() { return false; }
            if !state.send(json!({"op":"imageChanged"})) { state.image_dirty.store(true,Ordering::Release); }
            true
        })
    }
    fn current(&self, id: u64) -> bool {
        self.get(id).is_some_and(|s| s.current())
    }
    fn close(&self, id: u64) {
        let retired = self.active.lock().ok().and_then(|mut slot| {
            if slot.as_ref()?.epoch == id {
                slot.take()
            } else {
                None
            }
        });
        if let Some(s) = retired {
            s.stop();
        }
    }
    fn open_actions(&self, session: u64, source: &str, ticket: &str) -> bool {
        smoke_stage(if source == "hostInput" { "menuHostInput" } else { "menuContent" });
        let Some(panel) = self.get(session) else { return false };
        let view = panel.view.load(Ordering::Acquire) as *mut c_void;
        if view.is_null() || !panel.current() || !unsafe { uipilot_panel_view_focus(view, std::ptr::null_mut()) } {
            return false;
        }
        smoke_stage("menuNativeFocused");
        Self::queue_actions(&panel, source, ticket)
    }
    fn wake(&self, id: u64) -> bool {
        self.get(id).is_some_and(|s| s.send(json!({"op":"wake"})))
    }
    fn bounds(&self, id: u64, r: Bounds) -> bool {
        let Some(s) = self.get(id) else { return false };
        smoke_stage("bounds");
        let w = r.width.ceil() as u32;
        let h = r.height.ceil() as u32;
        if w > 2048 || h > 1536 || !s.send(json!({"op":"resize","width":w,"height":h})) {
            return false;
        }
        let app = self.app.clone();
        app.run_on_main_thread(move || {
            let view = s.view.load(Ordering::SeqCst);
            if view != 0
                && s.current()
                && !unsafe {
                    uipilot_panel_view_share_hidden(view as *mut c_void,s.share_hidden.load(Ordering::Acquire));
                    uipilot_panel_view_bounds(view as *mut c_void, r.x, r.y, r.width, r.height)
                }
            {
                s.stop();
            }
        })
        .is_ok()
    }
    fn key(&self, id: u64, key: HostKeyEnqueueInput) -> KeyOutcome {
        let Some(s) = self.get(id) else {
            return KeyOutcome::Noop;
        };
        let delivery = (|| {
            let mut panels = self.host.panels.lock().ok()?;
            let DocumentPort::Panel(ep) = &s.endpoint else {
                return None;
            };
            let focus = panels.queue_key(&ep.doc, key)?;
            Some((panels.last_key_route(&ep.doc)?, focus))
        })();
        let Some((route_sequence, focus)) = delivery else {
            return KeyOutcome::Noop;
        };
        if focus {
            let app = self.app.clone();
            if app
                .run_on_main_thread(move || {
                    let view = s.view.load(Ordering::SeqCst);
                    if !s.current()
                        || view == 0
                        || !unsafe {
                            uipilot_panel_view_focus(view as *mut c_void, std::ptr::null_mut())
                        }
                        || !s.send(json!({"op":"keys","focus":true}))
                    {
                        s.stop();
                    }
                })
                .is_err()
            {
                return KeyOutcome::Noop;
            }
        } else if !s.send(json!({"op":"keys","focus":false})) {
            return KeyOutcome::Noop;
        }
        KeyOutcome::Enqueued { route_sequence }
    }
    fn focus_ack(&self, id: u64, req: u64, focused: bool) {
        if let Some(s) = self.get(id) {
            if let Ok(mut slot) = s.focus.lock() {
                if slot.as_ref().is_some_and(|(n, _)| *n == req) {
                    let _ = slot.take().unwrap().1.try_send(focused);
                }
            }
        }
    }
}
impl Owner {
    fn panel_browser(&self, command:&crate::public_plugins::launcher_runtime_macos::panel::launcher::PanelCommand, epoch:u64) -> Option<Browser> {
        let flags = u8::from(!command.keys.is_empty())
            | (u8::from(command.runtime_actions) << 1)
            | (u8::from(command.clipboard) << 2)
            | (u8::from(command.speech) << 3)
            | (u8::from(command.images) << 4)
            | (u8::from(command.share_source) << 5)
            | (u8::from(command.share_receiver) << 6);
        if flags == PREWARM_KEYS {
            self.warm.take().ok()?.filter(|browser| peer_live(&browser.pipe))
                .or_else(|| Browser::open(&self.exe, false))
        } else {
            Browser::open_profile(&self.exe, false, flags, if command.images { epoch } else { 0 }).ok()
        }
    }
    fn open_panel_document(&self, epoch: u64, ticket: PanelLaunch, browser: Browser) -> Option<PanelIdentity> {
        let authority = Arc::new(WebViewGuardAuthority::default());
        let guard = authority
            .issue(WebViewGuardOwner::Content {
                label: format!("cef-panel-{epoch}"),
                plugin_id: ticket.command.plugin.clone(),
                session_generation: epoch,
            })
            .ok()?;
        // This phase transition is available only following the authenticated
        // CEF blank callback. WebKit native navigation proof remains separate.
        if !authority.admit_renderer_navigation(&guard) {
            return None;
        }
        let destination = PanelDestination {
            authority,
            guard,
            session: epoch,
        };
        let (doc, identity) = self.runtime.mount_panel(&self.root, ticket, &destination)?;
        smoke_stage("mounted");
        self.attach_browser(
            epoch,
            browser,
            None,
            DocumentPort::Panel(Endpoint {
                doc,
                host: self.host.clone(),
                share: None,
            }),
        )?;
        self.current(epoch).then_some(identity)
    }
    fn attach_browser(&self, epoch: u64, browser: Browser, reservation: Option<ShellReservation>, endpoint: DocumentPort) -> Option<()> {
        let (tx, rx) = std::sync::mpsc::sync_channel(32);
        let state = Arc::new(Active {
            epoch,
            endpoint,
            app: self.app.clone(),
            view: AtomicUsize::new(0),
            origin: browser.origin.clone(),
            writer: Mutex::new(browser.pipe.try_clone().ok()?),
            storage: Default::default(),
            file_pending: AtomicBool::new(false),
            shutdown: browser.pipe.try_clone().ok()?,
            stopped: AtomicBool::new(false),
            sender: tx,
            focus: Mutex::new(None),
            focus_seq: AtomicU64::new(0),
            smoke_focus_ack: AtomicU64::new(0),
            smoke_menu_ready: AtomicBool::new(false),
            image_dirty: AtomicBool::new(false),
            smoke_updates: AtomicU64::new(0),
            menu_ticket: Default::default(),
            share_hidden: AtomicBool::new(launcher_share::initial_hidden(self,epoch)),
            hide: Mutex::new(None),
        });
        let admitted = (|| {
            if let DocumentPort::Window(_, doc) = &state.endpoint {
                if doc.content.alarm.is_some() {
                    let weak = Arc::downgrade(&state);
                    doc.timer_signal.set(Box::new(move || {
                        if let Some(active) = weak.upgrade() {
                            active.send(json!({"op":"timerChanged"}));
                        }
                    })).ok()?;
                }
            }
            let rows = state.endpoint.assets()?;
            smoke_stage("assets");
            if !state.write(json!({"op":"mount","resources":rows})) {
                return None;
            }
            let pixels = browser.pixels.try_clone().ok()?;
            let (created, wait) = std::sync::mpsc::sync_channel(1);
            let owner = state.clone();
            let app = self.app.clone();
            self.app
                .run_on_main_thread(move || {
                    let view = app
                        .get_webview_window("main")
                        .and_then(|w| w.ns_window().ok())
                        .map_or(0, |win| {
                            if !owner.current() { return 0; }
                            let p = Arc::into_raw(owner.clone()).cast::<c_void>();
                            let view = unsafe {
                                match owner.endpoint.shell() {
                                    Some(title) => {
                                        CString::new(title).ok().map_or(std::ptr::null_mut(), |t| {
                                            uipilot_cef_window_open(
                                                reservation.as_ref().map_or(std::ptr::null_mut(),|r|r.handle as *mut c_void),
                                                t.as_ptr(),
                                                pixels.as_raw_fd(),
                                                input,
                                                p,
                                                release_owner,
                                            )
                                        })
                                    }
                                    None => uipilot_panel_view_open(
                                        win.cast(),
                                        pixels.as_raw_fd(),
                                        input,
                                        p,
                                        release_owner,
                                    ),
                                }
                            };
                            if view.is_null() {
                                unsafe { release_owner(p) };
                            }
                            view as usize
                        });
                    if view != 0 {
                        owner.view.store(view, Ordering::SeqCst);
                    }
                    if created.send(view != 0).is_err() && view != 0 {
                        let close = owner.view.swap(0, Ordering::SeqCst);
                        if close != 0 {
                            unsafe { uipilot_panel_view_close(close as *mut c_void) };
                        }
                    }
                })
                .ok()?;
            if !wait.recv_timeout(Duration::from_secs(2)).ok()? {
                return None;
            }
            if state.endpoint.shell().is_none() {
                let previous = {
                    let mut active = self.active.lock().ok()?;
                    if !state.current() || active.as_ref().is_some_and(|row| row.epoch >= epoch) {
                        return None;
                    }
                    active.replace(state.clone())
                };
                if let Some(old) = previous {
                    old.stop();
                }
            }
            Some(())
        })();
        if admitted.is_none() {
            state.stop();
            return None;
        }
        if let DocumentPort::Panel(ep) = &state.endpoint {
            let sender = state.sender.clone();
            if let Ok(panels) = ep.host.panels.lock() {
                panels.watch_speech(&ep.doc, Arc::new(move |value| {
                    // Avoid taking the document lock from a native speech callback.
                    let _ = sender.try_send(json!({"op":"speechState","state":value}));
                }));
            }
        }
        let worker = Arc::downgrade(&state);
        std::thread::spawn(move || loop {
            let Some(active) = worker.upgrade() else {
                break;
            };
            if !active.current() {
                active.stop();
                break;
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(packet) if !active.write(packet.clone()) => {
                    active.stop();
                    break;
                }
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => (),
                Err(_) => break,
            }
        });
        let (confirmed, result) = std::sync::mpsc::sync_channel(1);
        let state_for_wait = state.clone();
        let spare = Arc::downgrade(&self.warm);
        let executable = self.exe.clone();
        std::thread::spawn(move || {
            let window = state.endpoint.shell().is_some();
            let timed_request = match &state.endpoint {
                DocumentPort::Window(_, doc) if crate::local_window_timing::active() =>
                    crate::local_window_timing::number(&doc.context.request_id),
                _ => None,
            };
            // The watcher only sets a flag. It may run while history locks are
            // held, so all permission and document checks stay on the IPC reader.
            let history_changed = Arc::new(AtomicBool::new(false));
            let dirty = history_changed.clone();
            let watcher: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                dirty.store(true, Ordering::Release);
            });
            if let DocumentPort::Panel(ep) = &state.endpoint {
                if let Ok(scope) = ep.host.history_scope(&ep.doc) {
                    scope.watch(&watcher);
                } else if let Some(pending) = ep.host.panels.lock().ok()
                    .and_then(|panels| panels.pending_history(&ep.doc)) {
                    pending.watch(&watcher);
                }
            }
            let mut loaded = false;
            let mut acknowledged = false;
            let mut confirmed = Some(confirmed);
            let mut sequence = 0u64;
            loop {
                if !state.current() {
                    break;
                }
                if loaded && state.image_dirty.swap(false,Ordering::AcqRel)
                    && !state.send(json!({"op":"imageChanged"})) {
                    state.image_dirty.store(true,Ordering::Release);
                }
                if loaded && history_changed.swap(false, Ordering::AcqRel) {
                    if let DocumentPort::Panel(ep) = &state.endpoint {
                        if ep.host.history_scope(&ep.doc).is_ok() && !state.send(json!({"op":"historyChanged"})) {
                            history_changed.store(true, Ordering::Release);
                        }
                    }
                }
                let mut poll = libc::pollfd {
                    fd: browser.pipe.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                if unsafe { libc::poll(&mut poll, 1, 100) } == 0 {
                    continue;
                }
                let Some(packet) = receive(&browser.pipe) else {
                    break;
                };
                if packet["origin"] != state.origin {
                    break;
                }
                match packet["op"].as_str() {
                    Some("loaded") if !loaded => {
                        loaded = true;
                        if let Some(request)=timed_request {
                            crate::local_window_timing::event("documentLoaded",json!({"request":request}));
                        }
                        smoke_stage("loaded");
                    }
                    Some("call") if packet["id"].as_u64() == sequence.checked_add(1) => {
                        sequence += 1;
                        let Some(body) = packet["body"].as_str() else {
                            break;
                        };
                        if window && body.starts_with("file\n") {
                            if !window_picker::enqueue(&state, sequence, &body[5..]) { break; }
                            continue;
                        }
                        if window && body == "close" {
                            break;
                        }
                        if !window && crate::local_launcher_smoke::active() {
                            let stage = if body == "take" { "take" }
                                else if body.starts_with("storage\n") { "storage" }
                                else if body.starts_with('{') { "ack" } else { "bridge" };
                            crate::local_launcher_smoke::panel_timing(stage);
                        }
                        let value = state.dispatch(body);
                        if !window && crate::local_launcher_smoke::share::selected() {
                            if let Some((operation,_)) = body.split_once('\n') {
                                if matches!(operation, "share.begin" | "share.claim" | "share.received" | "share.failed" | "actions.ready") {
                                    println!("{{\"shareRendererOperation\":\"{operation}\",\"completed\":{}}}", value.is_some());
                                }
                            }
                        }
                        if window && crate::local_launcher_smoke::workbench::selected() {
                            crate::local_launcher_smoke::workbench::observe(body, value.as_deref());
                        }
                        if crate::local_launcher_smoke::storage::selected() {
                            crate::local_launcher_smoke::storage::observe(window, body, value.as_deref());
                        }
                        if !window && crate::local_launcher_smoke::providers::selected() { crate::local_launcher_smoke::providers::observe(body,value.as_deref()); }
                        if !window && crate::local_launcher_smoke::history::selected() {
                            crate::local_launcher_smoke::history::observe(body, value.as_deref());
                        }
                        if window && body.starts_with("timer\n") && crate::local_launcher_smoke::pomodoro::selected() {
                            crate::local_launcher_smoke::pomodoro::observe_timer(value.as_deref());
                        }
                        if crate::local_launcher_smoke::active() {
                            let op = match body { "keys.ready"|"ready"|"take" => body,
                                s if s.starts_with('{') || s.starts_with("ack\n") => "ack", _ => "other" };
                            println!("{{\"rendererCall\":\"{op}\",\"admitted\":{}}}",value.is_some());
                        }
                        if crate::local_launcher_smoke::active() && value.as_deref()==Some("true") &&
                            ((window && body.starts_with("ack\n")) || (!window && body.starts_with('{'))) {
                            state.smoke_updates.fetch_add(1, Ordering::Release);
                            if let Ok(mut rows)=SMOKE_ACKS.lock(){rows[window as usize]=Some(Arc::downgrade(&state));}
                        }
                        let panel_ack = !window && !acknowledged && body.starts_with('{')
                            && value.as_deref() == Some("true");
                        if window && body.starts_with("ack\n") && value.as_deref() == Some("true") {
                            if let Some(request)=timed_request.filter(|_| !acknowledged) {
                                crate::local_window_timing::event("updateAcknowledged",json!({"request":request}));
                            }
                            acknowledged = true;
                        }
                        if !state.send(json!({"op":"reply","id":sequence,"ok":value.is_some(),"value":value.unwrap_or_default()})){break;}
                        if panel_ack && state.current() {
                            acknowledged = true;
                            if let Some(pool) = spare.upgrade() {
                                let path = executable.clone();
                                pool.replenish(move || Browser::open(&path, false));
                            }
                        }
                    }
                    _ => break,
                }
                if loaded && (!window || acknowledged) && confirmed.is_some() {
                    if window {
                        let (tx, rx) = std::sync::mpsc::sync_channel(1);
                        let current = state.clone();
                        if state
                            .app
                            .run_on_main_thread(move || {
                                let view = current.view.load(Ordering::SeqCst);
                                let _ = tx.send(
                                    current.current()
                                        && view != 0
                                        && unsafe {
                                            let visible=uipilot_cef_window_present(view as *mut c_void);
                                            if let Some(request)=timed_request.filter(|_| visible) {
                                                uipilot_cef_trace_visible(view as *mut c_void,request);
                                            }
                                            visible
                                        },
                                );
                            })
                            .is_err()
                            || rx.recv_timeout(Duration::from_secs(2)).ok() != Some(true)
                        {
                            break;
                        }
                        if !state.send(json!({"op":"resize","width":600,"height":420})) {
                            break;
                        }
                    }
                    let _ = confirmed.take().unwrap().send(());
                }
            }
            state.stop();
            if !window {
                if !acknowledged {
                    if let Some(pool) = spare.upgrade() {
                        pool.replenish(move || Browser::open(&executable, false));
                    }
                }
                let _ = state.app.emit_to(
                    "main",
                    "uipilot-plugin-panel-reset",
                    json!({"sessionEpoch":epoch.to_string()}),
                );
            }
        });
        if result.recv_timeout(Duration::from_secs(8)).is_err() {
            state_for_wait.stop();
            return None;
        }
        state_for_wait.current().then_some(())
    }
}
fn renderer_path() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    Some(
        executable
            .parent()?
            .parent()?
            .join("Helpers/UiPilot Plugin Renderer.app/Contents/MacOS/UiPilot Plugin Renderer"),
    )
}

/// Reuse the production candidate's authenticated, isolated blank-page handshake.
/// The supervisor reaps only its private child group. No launcher or user store opens.
static SMOKE_ACKS:Mutex<[Option<std::sync::Weak<Active>>;2]>=Mutex::new([None,None]);
pub(crate) fn smoke_return_focus(app: &AppHandle) -> Option<u64> {
    if !crate::local_launcher_smoke::active() { return None; }
    let panel = SMOKE_ACKS.lock().ok()?[0].as_ref()?.upgrade()?;
    let expected = panel.focus_seq.load(Ordering::Acquire).checked_add(1)?;
    let on_main = panel.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let view = on_main.view.load(Ordering::Acquire) as *mut c_void;
        let sent = !view.is_null() && on_main.current()
            && unsafe { uipilot_panel_view_focus(view, std::ptr::null_mut()) }
            && on_main.send(json!({"op":"shortcut","key":70,"native":3,"mods":8}));
        let _ = tx.try_send(sent);
    }).ok()?;
    if !rx.recv_timeout(Duration::from_secs(2)).ok()? { return None; }
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while panel.current() && std::time::Instant::now() < deadline {
        if panel.smoke_focus_ack.load(Ordering::Acquire) == expected { return Some(panel.epoch); }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

pub(crate) fn smoke_suffix_arrow(app: &AppHandle, epoch: u64, right: bool) -> bool {
    if !crate::local_launcher_smoke::active() { return false; }
    let Some(panel) = SMOKE_ACKS.lock().ok().and_then(|acks| acks[0].as_ref()?.upgrade()) else { return false; };
    let Some(main) = app.get_webview_window("main") else { return false; };
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    main.with_webview(move |web| {
        unsafe extern "C" { fn uipilot_cef_smoke_suffix_arrow(view: *mut c_void, web: *mut c_void, right: bool) -> bool; }
        let view = panel.view.load(Ordering::Acquire) as *mut c_void;
        let sent = panel.epoch == epoch && panel.current() &&
            unsafe { uipilot_cef_smoke_suffix_arrow(view, web.inner(), right) };
        let _ = tx.try_send(sent);
    }).is_ok() && rx.recv_timeout(Duration::from_secs(2)).ok() == Some(true)
}

pub(crate) fn smoke_history_key(app: &AppHandle, content_enter: bool) -> bool {
    if !crate::local_launcher_smoke::history::selected() { return false; }
    let Some(panel) = SMOKE_ACKS.lock().ok().and_then(|rows| rows[0].as_ref()?.upgrade()) else { return false };
    let Some(main) = app.get_webview_window("main") else { return false };
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    main.with_webview(move |web| {
        unsafe extern "C" {
            fn uipilot_smoke_wk_key(web: *mut c_void, code: u16) -> bool;
            fn uipilot_cef_smoke_panel_key(view: *mut c_void, code: u16) -> bool;
        }
        let view = panel.view.load(Ordering::Acquire) as *mut c_void;
        let sent = panel.current() && !view.is_null() && unsafe {
            if content_enter { uipilot_cef_smoke_panel_key(view, 36) }
            else { uipilot_smoke_wk_key(web.inner(), 125) }
        };
        let _ = send.try_send(sent);
    }).is_ok() && receive.recv_timeout(Duration::from_secs(2)).ok() == Some(true)
}

pub(crate) fn smoke_menu_submit(app: &AppHandle, epoch: u64) -> bool {
    if !crate::local_launcher_smoke::active() { return false; }
    let Some(panel) = SMOKE_ACKS.lock().ok().and_then(|rows| rows[0].as_ref()?.upgrade()) else { return false };
    let Some(main) = app.get_webview_window("main") else { return false };
    let before = panel.smoke_updates.load(Ordering::Acquire);
    let owner = panel.clone();
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    if main.with_webview(move |web| {
        unsafe extern "C" { fn uipilot_smoke_wk_key(web: *mut c_void, code: u16) -> bool; }
        let sent = owner.epoch == epoch && owner.current() && unsafe { uipilot_smoke_wk_key(web.inner(), 40) };
        let _ = send.try_send(sent);
    }).is_err() || receive.recv_timeout(Duration::from_secs(2)).ok() != Some(true) { return false; }
    smoke_stage("menuKeyDeliveredToResponder");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut entered = false;
    while panel.current() && std::time::Instant::now() < deadline {
        let pending = panel.menu_ticket.lock().is_ok_and(|ticket| ticket.is_some());
        if !entered && pending && panel.smoke_menu_ready.load(Ordering::Acquire) {
            smoke_stage("menuDOMReady");
            let owner = panel.clone();
            let (send, receive) = std::sync::mpsc::sync_channel(1);
            if app.run_on_main_thread(move || {
                unsafe extern "C" { fn uipilot_cef_smoke_panel_key(view: *mut c_void, code: u16) -> bool; }
                let view = owner.view.load(Ordering::Acquire) as *mut c_void;
                let _ = send.try_send(owner.current() && unsafe { uipilot_cef_smoke_panel_key(view, 36) });
            }).is_err() || receive.recv_timeout(Duration::from_secs(2)).ok() != Some(true) { return false; }
            entered = true;
        } else if entered && !pending && panel.smoke_updates.load(Ordering::Acquire) > before {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Keyboard delivery goes through CEF so the SDK receives trusted Chromium events.
pub(crate) fn smoke_share_action(app: &AppHandle) -> bool {
    if !crate::local_launcher_smoke::share::selected() && !crate::local_launcher_smoke::providers::selected() { return false; }
    let Some(panel) = SMOKE_ACKS.lock().ok().and_then(|rows| rows[0].as_ref()?.upgrade()) else {
        return false;
    };
    let Some(host) = app.try_state::<Arc<Owner>>().map(|state| state.inner().clone()) else { return false; };
    let menu_panel = panel.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    if app.run_on_main_thread(move || {
        // The lock screen cannot grant AppKit key-window focus. Exercise the real
        // CEF menu and keyboard transport in this disposable smoke inventory.
        let opened = if crate::local_launcher_smoke::locked_ipc() {
            menu_panel.send(json!({"op":"focus"})) &&
                Owner::queue_actions(&menu_panel, "hostInput", "local-share-smoke")
        } else {
            host.open_actions(menu_panel.epoch, "hostInput", "local-share-smoke")
        };
        let _ = tx.try_send(opened);
    }).is_err() || rx.recv_timeout(Duration::from_secs(2)).ok() != Some(true) {
        return false;
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    while panel.current() && std::time::Instant::now() < deadline {
        if panel.smoke_menu_ready.load(Ordering::Acquire) {
            // The host-input menu orders Search, Share, then plugin actions.
            return panel.send(json!({"op":"key","key":40})) && panel.send(json!({"op":"key","key":13}));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

pub(crate) fn smoke_panel_escape(app: &AppHandle, epoch: u64) -> bool {
    if !crate::local_launcher_smoke::active() { return false; }
    let Some(panel) = SMOKE_ACKS.lock().ok().and_then(|rows| rows[0].as_ref()?.upgrade()) else { return false; };
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        unsafe extern "C" { fn uipilot_cef_smoke_panel_key(view: *mut c_void, code: u16) -> bool; }
        let view = panel.view.load(Ordering::Acquire) as *mut c_void;
        let sent = panel.epoch == epoch && panel.current() && !view.is_null() && unsafe {
            uipilot_panel_view_focus(view, std::ptr::null_mut()) && uipilot_cef_smoke_panel_key(view, 53)
        };
        let _ = send.try_send(sent);
    }).is_ok() && receive.recv_timeout(Duration::from_secs(2)).ok() == Some(true)
}

pub(crate) fn smoke_paint_state(app:&AppHandle, window:bool) {
    if !crate::local_launcher_smoke::active() {return;}
    let active=SMOKE_ACKS.lock().ok().and_then(|rows|rows[window as usize].as_ref()?.upgrade());
    let _=app.run_on_main_thread(move || {
        unsafe extern "C" {fn uipilot_cef_view_paint_state(view:*mut c_void) -> u32;}
        let bits=active.filter(|a|a.current()).map_or(0,|a| unsafe{
            uipilot_cef_view_paint_state(a.view.load(Ordering::Acquire) as *mut c_void)
        });
        println!("{{\"nativePaintState\":{bits}}}");
    });
}
pub(crate) fn smoke_painted(app:&AppHandle,window:bool)->bool {
    smoke_surface_painted(app, window, !window)
}

// Business panels can draw a sidebar or border at the top-left. Their page
// callback proves which data arrived; check the native layer for varied pixels.
pub(crate) fn smoke_workbench(app:&AppHandle,case:&str) -> bool {
    if !crate::local_launcher_smoke::workbench::selected() {return false;}
    let Some(state)=SMOKE_ACKS.lock().ok().and_then(|rows| rows[1].as_ref()?.upgrade()) else {return false;};
    if !matches!(&state.endpoint, DocumentPort::Window(_,doc) if doc.content.plugin_id=="com.uipilot.json-workbench") {return false;}
    if case=="cancel" {
        let (tx,rx)=std::sync::mpsc::sync_channel(1);
        return app.run_on_main_thread(move || {
            unsafe extern "C" {fn uipilot_cef_smoke_cancel_sheet(view:*mut c_void)->bool;}
            let view=state.view.load(Ordering::Acquire) as *mut c_void;
            let ok=state.current() && !view.is_null() && unsafe{uipilot_cef_smoke_cancel_sheet(view)};
            let _=tx.try_send(ok);
        }).is_ok() && rx.recv_timeout(Duration::from_secs(2)).ok()==Some(true);
    }
    matches!(case,"actions"|"import") && state.send(json!({"op":"smokeWorkbench","case":case}))
}

pub(crate) fn smoke_notes_storage(window: bool) -> bool {
    if !crate::local_launcher_smoke::storage::selected() { return false; }
    SMOKE_ACKS.lock().ok().and_then(|rows| rows[window as usize].as_ref()?.upgrade())
        .is_some_and(|doc| doc.send(json!({"op":"smokeNotesStorage"})))
}

pub(crate) fn smoke_provider_dom(translate: bool) -> bool {
    if !crate::local_launcher_smoke::providers::selected() { return false; }
    SMOKE_ACKS.lock().ok().and_then(|rows| rows[0].as_ref()?.upgrade())
        .is_some_and(|panel| panel.send(json!({"op":"smokeProviderDom","translate":translate})))
}

pub(crate) fn smoke_business_panel_painted(app: &AppHandle) -> bool {
    smoke_surface_painted(app, false, false)
}

fn smoke_surface_painted(app: &AppHandle, window: bool, require_canvas_at_origin: bool) -> bool {
    if !crate::local_launcher_smoke::active(){return false;}
    let active=SMOKE_ACKS.lock().ok().and_then(|rows|rows[window as usize].as_ref()?.upgrade());
    let Some(active)=active else{return false};
    let (send,recv)=std::sync::mpsc::sync_channel(1);
    let painted = app.run_on_main_thread(move ||{
        let view=active.view.load(Ordering::Acquire);
        let _=send.try_send(view!=0 && active.current() && unsafe{uipilot_cef_smoke_painted(view as *mut c_void,require_canvas_at_origin)});
    }).is_ok() && recv.recv_timeout(Duration::from_secs(2)).ok()==Some(true);
    if painted && !window { crate::local_launcher_smoke::panel_timing("opaquePaintObserved"); }
    painted
}

pub(crate) fn smoke_pomodoro_button(button: &str) -> bool {
    if !crate::local_launcher_smoke::pomodoro::selected() || !matches!(button, "start" | "pause" | "reset" | "shortStart") { return false; }
    let window = SMOKE_ACKS.lock().ok().and_then(|rows| rows[1].as_ref()?.upgrade());
    window.is_some_and(|s| matches!(&s.endpoint, DocumentPort::Window(_, d) if d.content.plugin_id == "com.uipilot.pomodoro")
        && s.send(json!({"op":"smokeTimerButton","button":button})))
}

pub(crate) fn smoke_visible_window(app: &AppHandle, after: u64, close: bool) -> Option<(u64, usize, bool)> {
    if !crate::local_launcher_smoke::active() { return None; }
    let window = SMOKE_ACKS.lock().ok()?[1].as_ref()?.upgrade()?;
    if window.epoch <= after { return None; }
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        unsafe extern "C" { fn uipilot_cef_smoke_visible_window(view: *mut c_void, close: bool) -> usize; }
        let view = window.view.load(Ordering::Acquire) as *mut c_void;
        let state = if !view.is_null() && window.current() {
            let shell = unsafe { uipilot_cef_smoke_visible_window(view, close) };
            (shell != 0).then(|| (window.epoch, shell, !close && unsafe { uipilot_cef_smoke_painted(view, false) }))
        } else { None };
        let _ = send.try_send(state);
    }).ok()?;
    receive.recv_timeout(Duration::from_secs(2)).ok()?
}

pub(crate) fn probe() -> bool {
    let Some(exe) = renderer_path() else {
        eprintln!("rendererProbe role=host stage=rendererPath");
        return false;
    };
    for independent in [false, true] {
        let role = if independent { "window" } else { "panel" };
        let mut browser = match Browser::open_checked(&exe, independent) {
            Ok(browser) => browser,
            Err(stage) => {
                eprintln!("rendererProbe role={role} stage={stage}");
                return false;
            }
        };
        let _ = browser.pipe.shutdown(Shutdown::Both);
        let pid = std::mem::replace(&mut browser.pid, -1);
        let stop = unsafe { uipilot_renderer_panel_stop(pid) };
        if stop != 0 {
            let stage = match stop {
                -1 => "stopGroup", -2 => "stopExit", -3 => "stopAlone", _ => "stopReap",
            };
            eprintln!("rendererProbe role={role} stage={stage}");
            return false;
        }
    }
    true
}

pub(crate) fn register(app: &AppHandle, runtime: Arc<LauncherRuntime>, host: Arc<ManagementState>) {
    let Some(root) = app.path().app_data_dir().ok() else {
        return;
    };
    let Some(exe) = renderer_path() else { return };
    // A missing or mismatched component must not advertise effective presentation.
    let Some(browser) = Browser::open(&exe, false) else {
        return;
    };
    let owner = Arc::new(Owner {
        app: app.clone(),
        root,
        exe,
        runtime,
        host,
        next: AtomicU64::new(1),
        warm: RendererSpare::ready(browser),
        active: Mutex::new(None),
        share_view: Default::default(),
    });
    if let Some(window) = Browser::open(&owner.exe, true) {
        app.manage(Arc::new(WindowTransfers::new(Arc::new(WindowOwner {
            owner: owner.clone(),
            warm: RendererSpare::ready(window),
        }))));
    }
    app.manage(owner.clone());
    app.manage(owner as Presenter);
}

struct WindowOwner {
    owner: Arc<Owner>,
    warm: Arc<RendererSpare<Browser>>,
}

// Start another authenticated Window blank after this reservation is shown or
// discarded. An already mounted document never goes back in the pool.
struct RefillWindowBlank {
    pool: std::sync::Weak<RendererSpare<Browser>>,
    executable: PathBuf,
}
impl Drop for RefillWindowBlank {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.upgrade() {
            let executable = self.executable.clone();
            pool.replenish(move || Browser::open(&executable, true));
        }
    }
}
struct WindowReservation {
    owner: Arc<Owner>,
    browser: Browser,
    destination: WindowDestination,
    authority: Arc<WebViewGuardAuthority>,
    guard: crate::public_plugins::webview_audio_guard::WebViewGuardHandle,
    session: u64,
    _alive: Arc<()>,
    _refill: RefillWindowBlank,
}
impl WindowRenderer for WindowOwner {
    fn ready(&self) -> bool {
        self.owner.runtime.available()
    }
    fn reserve(&self, plugin: &str, window_flags: u8) -> Option<Box<dyn ReservedWindow>> {
        // A rapid reopen may arrive before the preceding reservation has
        // finished. Join the existing producer instead of starting a second one.
        let executable = self.owner.exe.clone();
        let browser = if window_flags == 0 {
            self.warm.replenish(move || Browser::open(&executable, true));
            self.warm.take().ok()??
        } else {
            Browser::open_profile(&executable, true, window_flags, 0).ok()?
        };
        let refill = RefillWindowBlank {
            pool: Arc::downgrade(&self.warm),
            executable: self.owner.exe.clone(),
        };
        let session = self
            .owner
            .next
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_add(1))
            .ok()?;
        let authority = Arc::new(WebViewGuardAuthority::default());
        let guard = authority
            .issue(WebViewGuardOwner::Content {
                label: format!("cef-window-{session}"),
                plugin_id: plugin.into(),
                session_generation: session,
            })
            .ok()?;
        if !authority.admit_renderer_navigation(&guard) {
            return None;
        }
        let alive = Arc::new(());
        let destination = WindowDestination::for_authenticated_renderer(
            authority.clone(),
            guard.clone(),
            session,
            &alive,
            browser.pipe.try_clone().ok()?,
        );
        Some(Box::new(WindowReservation {
            owner: self.owner.clone(),
            browser,
            destination,
            authority,
            guard,
            session,
            _alive: alive,
            _refill: refill,
        }))
    }
}
// Keep the physical shell alive while the inventory swaps the exact document.
struct ShellReservation {app:AppHandle,handle:usize}
impl ShellReservation {
    fn acquire(app:&AppHandle,plugin:&str,generation:u64)->Option<Self> {
        let plugin=CString::new(plugin).ok()?;
        let (send,recv)=std::sync::mpsc::sync_channel(1);
        let main=app.clone();
        app.run_on_main_thread(move || {
            let handle=unsafe {uipilot_cef_window_reserve(plugin.as_ptr(),generation)} as usize;
            let _=send.send((handle!=0).then(||ShellReservation{app:main,handle}));
        }).ok()?;
        recv.recv_timeout(Duration::from_secs(2)).ok()?
    }
}
impl Drop for ShellReservation {
    fn drop(&mut self) {
        let handle=self.handle;
        let _=self.app.run_on_main_thread(move || unsafe {uipilot_cef_window_release(handle as *mut c_void)});
    }
}
impl ReservedWindow for WindowReservation {
    fn destination(&self) -> &WindowDestination {
        &self.destination
    }
    fn present(self: Box<Self>, init: WindowInitialization) -> bool {
        let (plugin,generation)=init.shell_owner();
        let Some(shell)=ShellReservation::acquire(&self.owner.app,plugin,generation) else {return false};
        let Some(doc) = init.attach(self.session, self.authority.clone(), self.guard.clone())
        else {
            return false;
        };
        let expected_flags = u8::from(doc.content.files_declared) | (u8::from(doc.content.actions) << 1);
        if self.browser.flags != expected_flags { doc.close(); return false; }
        self.owner
            .attach_browser(
                self.session,
                self.browser,
                Some(shell),
                DocumentPort::Window(self.owner.host.clone(), doc),
            )
            .is_some()
    }
}

#[cfg(test)]
mod panel_spare_tests {
    use super::RendererSpare;
    use std::sync::mpsc;

    #[test]
    fn window_checkout_never_uses_panel_blank_and_failed_refill_retries_on_demand() {
        let panel = RendererSpare::ready("panel");
        let window = RendererSpare::ready("window-1");
        assert_eq!(window.take().unwrap(), Some("window-1"));
        window.replenish(|| None);
        assert_eq!(window.take().unwrap(), None);
        window.replenish(|| Some("window-2"));
        assert_eq!(window.take().unwrap(), Some("window-2"));
        assert_eq!(panel.take().unwrap(), Some("panel"));
    }

    #[test]
    fn spare_is_fresh_single_use_and_coalesces_pending_refills() {
        let pool = RendererSpare::ready(1);
        assert_eq!(pool.take().unwrap(), Some(1));
        let (release, wait) = mpsc::channel();
        pool.replenish(move || wait.recv().ok());
        assert!(pool.take_with_timeout(std::time::Duration::ZERO).is_err());
        let waiter = pool.clone();
        let thread = std::thread::spawn(move || waiter.take());
        pool.replenish(|| panic!("duplicate blank build"));
        release.send(2).unwrap();
        assert_eq!(thread.join().unwrap(), Ok(Some(2)));
        assert_eq!(pool.take().unwrap(), None);
        pool.replenish(|| None);
        assert_eq!(pool.take().unwrap(), None);
        pool.replenish(|| Some(3));
        assert_eq!(pool.take().unwrap(), Some(3));
    }
}
