//! Installed Panel and Window presentation on Mac. Each document has a separately
//! attested Browser, anonymous socket and pixel file. No page chooses a path.
#[path = "cef_window_picker_macos.rs"]
mod window_picker;
#[path = "cef_storage_macos.rs"]
mod storage_wire;
#[path = "cef_share_macos.rs"]
mod launcher_share;
pub(crate) use launcher_share::{share_builtin_begin, share_take_translation, share_state, share_select, share_end};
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
    io::Write,
    net::Shutdown,
    os::fd::AsRawFd,
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
unsafe extern "C" {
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
    fn uipilot_cef_window_present(handle: *mut c_void) -> bool;
    fn uipilot_cef_trace_visible(handle:*mut c_void, request:u64);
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

pub(super) use crate::public_plugins::cef_renderer_macos::peer_live;
use crate::public_plugins::cef_renderer_macos::{Browser,RendererLauncher,RendererSpare,PREWARM_KEYS,receive_packet};
#[cfg(feature="macos-plugin-local-qa")]
#[path = "cef_renderer_local_macos.rs"]
mod local_renderer;
#[cfg(feature="macos-plugin-local-qa")]
#[path = "cef_launcher_diagnostics_macos.rs"]
mod diagnostics;
#[cfg(feature="macos-plugin-local-qa")]
pub(crate) use diagnostics::*;
#[cfg(feature="macos-plugin-local-qa")]
use diagnostics::smoke_stage;
#[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
fn smoke_stage(_: &str) {}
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
    fn entry(&self) -> Option<String> {
        match self {
            Self::Panel(endpoint) => endpoint.host.panels.lock().ok()?.attached_entry(&endpoint.doc).map(str::to_owned),
            Self::Window(_, document) => Some(document.content.entry.clone()),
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
    #[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
    profile: u8,
    shutdown: UnixStream,
    stopped: AtomicBool,
    sender: std::sync::mpsc::SyncSender<Value>,
    focus: Mutex<Option<(u64, std::sync::mpsc::SyncSender<bool>)>>,
    focus_seq: AtomicU64,
    #[cfg(feature="macos-plugin-local-qa")]
    diagnostics: diagnostics::Observations,
    image_dirty: AtomicBool,
    menu_ticket: Mutex<Option<String>>,
    share_hidden: AtomicBool,
    hide: Mutex<Option<(u64,std::time::Instant,bool)>>,
}
#[cfg(any(test,feature="macos-plugin-signed-presentation"))]
fn signed_document_operation(window:bool, body:&str)->bool {
    let op=body.split_once('\n').map_or(body,|(op,_)|op);
    if matches!(op,"take"|"storage"|"storage.begin"|"storage.chunk"|"storage.commit"|"storage.read"|"storage.abort") {return true;}
    if window {return matches!(op, "ack" | "timer" | "action");}
    history_operation(body).is_some() || body.starts_with('{') || matches!(op,"ready"|"keys.ready"|"keys.take"|"keys.done"|"status"|"host.focus"|
        "actions.ready"|"actions.submit"|"actions.restore"|"host.hide.admit"|"host.hide.observed"|"host.hide.commit")
}
// Flags were selected from the current installed manifest, delivered by the
// authenticated Browser, and fixed for the lifetime of this document.
#[cfg(any(test,feature="macos-plugin-signed-presentation"))]
fn signed_provider_operation(flags: u8, body: &str) -> bool {
    let op = body.split_once('\n').map_or(body, |(op, _)| op);
    const TEXT_PANEL_FLAGS: u8 = 1 | 2 | 4 | 8 | 32 | 64;
    if flags != 55 && flags & !TEXT_PANEL_FLAGS != 0 { return false; }
    match op {
        "action" => flags & 2 != 0,
        "clipboard.write" => flags & 4 != 0,
        "speech" => flags & 8 != 0,
        "image.take" | "image.clear" => flags == 55,
        "share.begin" => flags & 32 != 0,
        "share.claim" | "share.received" | "share.failed" => flags & 64 != 0,
        _ => false,
    }
}

#[cfg(test)]
#[test]
fn signed_offline_panel_methods_require_their_individual_capability() {
    assert!(signed_provider_operation(4, "clipboard.write\ntext"));
    assert!(!signed_provider_operation(4, "speech\n{}"));
    assert!(signed_provider_operation(8, "speech\n{}"));
    assert!(!signed_provider_operation(8, "clipboard.write\ntext"));
    assert!(!signed_provider_operation(31, "clipboard.write\ntext"));
    assert!(signed_provider_operation(3, "action\n{}"));
    assert!(signed_provider_operation(32, "share.begin\n{}"));
    assert!(!signed_provider_operation(32, "share.claim\n{}"));
    assert!(signed_provider_operation(64, "share.received\n{}"));
    assert!(!signed_provider_operation(64, "share.begin\n{}"));
    for op in ["speech\n{}", "image.take", "clipboard.write\ntext"] {
        assert!(!signed_provider_operation(99, op));
    }
}

#[cfg(test)]
#[test]
fn signed_provider_methods_follow_the_authenticated_document_profile() {
    for op in ["action\n{}", "clipboard.write\ntext", "share.begin\n{}"] {
        assert!(signed_provider_operation(55, op) && signed_provider_operation(110, op));
        assert!(!signed_provider_operation(1, op));
    }
    assert!(signed_provider_operation(55, "image.take"));
    assert!(!signed_provider_operation(110, "image.take"));
    assert!(signed_provider_operation(110, "share.claim\n{}"));
    assert!(!signed_provider_operation(55, "share.claim\n{}"));
    assert!(signed_provider_operation(110, "speech\n{}"));
    assert!(!signed_provider_operation(55, "speech\n{}"));
    for flags in [0, 1, 55, 110] {
        assert!(!signed_provider_operation(flags, "action.extra\n{}"));
        assert!(!signed_provider_operation(flags, "network.fetch\n{}"));
    }
}

fn history_operation(body: &str) -> Option<(u32, &str)> {
    if body == "history.clear" { return Some((38, "")); }
    let (name, input) = body.split_once('\n')?;
    let op = match name {
        "history.list" => 6,
        "history.copy" => 12,
        "history.paste" => 42,
        "history.pasteSelected" => 44,
        "history.pasteObserved" => 43,
        "history.remove" => 37,
        _ => return None,
    };
    Some((op, input))
}

fn dispatch_history(ep: &Endpoint, op: u32, input: &str, current: impl Fn() -> bool) -> Option<String> {
    if !current() { return None; }
    if input.len() > Endpoint::limit(op) { return None; }
    if matches!(op, 42 | 43 | 44) && !ep.host.history_paste_role_available() {
        ep.host.panels.lock().ok()?.close_document(&ep.doc);
        return Some(json!({"error":"PermissionDenied"}).to_string());
    }
    let (kind, result) = ep.route(op, input.as_bytes())?;
    let (scope_kind, scope) = ep.route(7, &[])?;
    if scope_kind != 1 || !current() { return None; }
    if scope != b"null" {
        let error: String = serde_json::from_slice(&scope).ok()?;
        return Some(json!({"error":error}).to_string());
    }
    (kind == 1 && result.len() <= 2 * 1024 * 1024)
        .then(|| String::from_utf8(result).ok()).flatten()
}

#[cfg(test)]
pub(in crate::public_plugins) fn history_wire_reply(host:&Arc<ManagementState>,doc:&Document,body:&str)->Option<Value> {
    let (op, data) = history_operation(body)?;
    let endpoint = Endpoint { share: None, host: host.clone(), doc: doc.clone() };
    let result = dispatch_history(&endpoint, op, data, || host.panels.lock().is_ok_and(|p| p.attached_entry(doc).is_some()))?;
    serde_json::from_str(&result).ok()
}

#[test]
fn signed_panel_history_wire_whitelists_only_document_operations() {
    for body in ["history.list\nneedle", "history.copy\n1", "history.remove\n1", "history.clear", "history.paste\n{}", "history.pasteObserved\n1"] {
        assert!(signed_document_operation(false, body));
        assert!(!signed_document_operation(true, body));
    }
    for body in ["history.pasteExtra\n1", "history.pasteObserved", "history.copy", "history.clear\nunexpected", "history.listOther\n", "history"] {
        assert!(!signed_document_operation(false, body));
    }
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
        #[cfg(feature="macos-plugin-local-qa")]
        self.diagnostics.focus_ack(req);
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
        #[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
        {
            let window = matches!(&self.endpoint, DocumentPort::Window(..));
            if !signed_document_operation(window, body) && (window || !signed_provider_operation(self.profile, body)) {
                return None;
            }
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
            return dispatch_history(ep, op, input, || self.current());
        }
        if body.starts_with("host.hide.") {return self.hide_control(body);}
        if let Some(ticket) = body.strip_prefix("actions.ready\n") {
            if self.menu_ticket.lock().ok()?.as_deref() != Some(ticket) { return None; }
            #[cfg(feature="macos-plugin-local-qa")]
            self.diagnostics.menu_ready(true);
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
        let (kind, out) = if op == 14 {
            launcher_share::claim(self, ep, data.as_bytes())?
        } else {
            ep.route(op, data.as_bytes())?
        };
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
        .is_some_and(|mut packet| {
            if packet["op"] == "shellClosed" && active.endpoint.shell().is_some() {
                active.stop();
                return true;
            }
            let native_enter = packet.as_object_mut().and_then(|p| p.remove("contentEnter")).is_some_and(|v|v==true);
            let content_key = native_enter && packet["op"]=="key" && packet["key"]==13 && packet["repeat"]==false;
            if let DocumentPort::Panel(ep) = &active.endpoint {
                if content_key || packet["op"]=="blur" {
                    if let Ok(mut panels)=ep.host.panels.lock() {panels.content_enter(&ep.doc, content_key);}
                }
            }
            let must_release = packet["op"] == "focus" || packet["op"] == "blur" || packet["op"] == "captureLost" ||
                (packet["op"] == "mouse" && packet["down"] == false);
            let sent = active.send(packet);
            if !sent && (must_release || content_key) {
                // The owning reader retires this document on EOF. Never leave
                // the renderer holding a button when its terminal event is lost.
                let _ = active.shutdown.shutdown(Shutdown::Both);
            }
            sent
        })
}
struct Owner {
    app: AppHandle,
    root: PathBuf,
    renderer: RendererLauncher,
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
        #[cfg(feature="macos-plugin-local-qa")]
        panel.diagnostics.menu_ready(false);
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



impl PanelPresentation for Owner {
    fn ready(&self) -> bool {
        self.runtime.available() && self.runtime.signed_surfaces().is_none_or(|roles| {
            roles & crate::public_plugins::package_macos::SIGNED_PANEL_ROLE != 0
        })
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
            let renderer = self.renderer.clone();
            self.warm.replenish(move || renderer.open(false));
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
        let entry = self.host.renderer_entry(&self.root, &command.plugin, crate::public_plugins::manifest::PublicOutputMode::Panel).ok()?;
        if entry != crate::public_plugins::cef_renderer_macos::default_entry(false) {
            return self.renderer.open_entry(false, flags, if command.images { epoch } else { 0 }, &entry).ok();
        }
        if flags == PREWARM_KEYS {
            self.warm.take().ok()?.filter(|browser| peer_live(browser.pipe()))
                .or_else(|| self.renderer.open(false))
        } else {
            self.renderer.open_profile(false, flags, if command.images { epoch } else { 0 }).ok()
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
        if !browser.checkout_valid() || !authority.admit_renderer_navigation(&guard) {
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
            writer: Mutex::new(browser.pipe().try_clone().ok()?),
            storage: Default::default(),
            file_pending: AtomicBool::new(false),
            #[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
            profile: browser.flags,
            shutdown: browser.pipe().try_clone().ok()?,
            stopped: AtomicBool::new(false),
            sender: tx,
            focus: Mutex::new(None),
            focus_seq: AtomicU64::new(0),
            #[cfg(feature="macos-plugin-local-qa")]
            diagnostics: Default::default(),
            image_dirty: AtomicBool::new(false),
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
            if state.endpoint.entry()?.as_str() != browser.entry { return None; }
            let mut rows = state.endpoint.assets()?;
            for row in &mut rows {
                let path = crate::public_plugins::cef_renderer_macos::wire_asset_path(row.get("path")?.as_str()?)?;
                row["path"] = Value::String(path);
            }
            smoke_stage("assets");
            if !browser.checkout_valid() || !state.write(json!({"op":"mount","resources":rows})) {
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
        let launcher = self.renderer.clone();
        std::thread::spawn(move || {
            let window = state.endpoint.shell().is_some();
            #[cfg(feature="macos-plugin-local-qa")]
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
                    fd: browser.pipe().as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                if unsafe { libc::poll(&mut poll, 1, 100) } == 0 {
                    continue;
                }
                let Some(packet) = receive_packet(browser.pipe()).ok() else {
                    break;
                };
                if packet["origin"] != state.origin {
                    break;
                }
                match packet["op"].as_str() {
                    Some("loaded") if !loaded => {
                        loaded = true;
                        #[cfg(feature="macos-plugin-local-qa")]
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
                        #[cfg(feature="macos-plugin-local-qa")]
                        diagnostics::before_call(window,body);
                        let value = state.dispatch(body);
                        #[cfg(feature="macos-plugin-local-qa")]
                        diagnostics::after_call(&state,window,body,value.as_deref());
                        let panel_ack = !window && !acknowledged && body.starts_with('{')
                            && value.as_deref() == Some("true");
                        if window && body.starts_with("ack\n") && value.as_deref() == Some("true") {
                            #[cfg(feature="macos-plugin-local-qa")]
                            if let Some(request)=timed_request.filter(|_| !acknowledged) {
                                crate::local_window_timing::event("updateAcknowledged",json!({"request":request}));
                            }
                            acknowledged = true;
                        }
                        if !state.send(json!({"op":"reply","id":sequence,"ok":value.is_some(),"value":value.unwrap_or_default()})){break;}
                        if panel_ack && state.current() {
                            acknowledged = true;
                            if let Some(pool) = spare.upgrade() {
                                let renderer = launcher.clone();
                                pool.replenish(move || renderer.open(false));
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
                                            #[cfg(feature="macos-plugin-local-qa")]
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
                        pool.replenish(move || launcher.open(false));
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
#[cfg(feature="macos-plugin-local-qa")]
pub(crate) fn probe() -> bool {
    let Some(renderer) = local_renderer::launcher() else {
        eprintln!("rendererProbe role=host stage=rendererPath");
        return false;
    };
    for independent in [false, true] {
        let role = if independent { "window" } else { "panel" };
        let browser = match renderer.open_checked(independent) {
            Ok(browser) => browser,
            Err(stage) => {
                eprintln!("rendererProbe role={role} stage={stage}");
                return false;
            }
        };
        if let Err(stage) = browser.close() {
            eprintln!("rendererProbe role={role} stage={stage}");
            return false;
        }
    }
    true
}

pub(crate) fn register(app: &AppHandle, runtime: Arc<LauncherRuntime>, host: Arc<ManagementState>) {
    #[cfg(feature="macos-plugin-local-qa")]
    if let Some(renderer) = local_renderer::launcher() {
        register_presenters(app, runtime, host, renderer);
    }
    #[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
    {
        // Bundle verification and both private CEF process handshakes can block.
        // The launcher and ordinary search remain available during discovery.
        let app = app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let Some(renderer) = crate::public_plugins::cef_renderer_signed_macos::launcher() else { return };
            let roles = register_presenters(&app, runtime, host.clone(), renderer);
            if roles != 0 {
                host.signed_renderer_roles.store(roles, Ordering::Release);
                if let Some(refresh) = host.hotkeys_changed.get() { refresh(); }
                let _ = tauri::Emitter::emit_to(&app, "main", "mac-plugin-presentation-ready", ());
            }
        });
    }
}

fn register_presenters(
    app: &AppHandle, runtime: Arc<LauncherRuntime>, host: Arc<ManagementState>, renderer: RendererLauncher,
) -> u8 {
    let Some(root) = app.path().app_data_dir().ok() else { return 0 };
    let panel = renderer.open(false).filter(Browser::checkout_valid);
    let window = renderer.open(true).filter(Browser::checkout_valid);
    if panel.is_none() && window.is_none() { return 0; }
    let panel_ready = panel.is_some();
    let owner = Arc::new(Owner {
        app: app.clone(),
        root,
        renderer,
        runtime,
        host,
        next: AtomicU64::new(1),
        warm: RendererSpare::from_optional(panel),
        active: Mutex::new(None),
        share_view: Default::default(),
    });
    use crate::public_plugins::package_macos::{SIGNED_PANEL_ROLE, SIGNED_WINDOW_ROLE};
    let mut roles = 0;
    if let Some(window) = window {
        let window_owner = WindowOwner {
            owner: owner.clone(),
            warm: RendererSpare::ready(window),
        };
        let transfers = WindowTransfers::new(Arc::new(window_owner));
        if app.manage(Arc::new(transfers)) {
            roles |= SIGNED_WINDOW_ROLE;
        }
    }
    if panel_ready && app.manage(owner.clone()) && app.manage(owner as Presenter) {
        roles |= SIGNED_PANEL_ROLE;
    }
    roles
}

struct WindowOwner {
    owner: Arc<Owner>,
    warm: Arc<RendererSpare<Browser>>,
}

// Start another authenticated Window blank after this reservation is shown or
// discarded. An already mounted document never goes back in the pool.
struct RefillWindowBlank {
    pool: std::sync::Weak<RendererSpare<Browser>>,
    launcher: RendererLauncher,
}
impl Drop for RefillWindowBlank {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.upgrade() {
            let launcher = self.launcher.clone();
            pool.replenish(move || launcher.open(true));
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
        self.owner.runtime.available() && self.owner.runtime.signed_surfaces().is_none_or(|roles| {
            roles & crate::public_plugins::package_macos::SIGNED_WINDOW_ROLE != 0
        })
    }
    fn reserve(&self, plugin: &str, window_flags: u8) -> Option<Box<dyn ReservedWindow>> {
        // A rapid reopen may arrive before the preceding reservation has
        // finished. Join the existing producer instead of starting a second one.
        let launcher = self.owner.renderer.clone();
        let entry = self.owner.host.renderer_entry(&self.owner.root, plugin, crate::public_plugins::manifest::PublicOutputMode::Window).ok()?;
        let browser = if entry != crate::public_plugins::cef_renderer_macos::default_entry(true) {
            launcher.open_entry(true, window_flags, 0, &entry).ok()?
        } else if window_flags == 0 {
            self.warm.replenish(move || launcher.open(true));
            self.warm.take().ok()??
        } else {
            launcher.open_profile(true, window_flags, 0).ok()?
        };
        let refill = RefillWindowBlank {
            pool: Arc::downgrade(&self.warm),
            launcher: self.owner.renderer.clone(),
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
        if !browser.checkout_valid() || !authority.admit_renderer_navigation(&guard) {
            return None;
        }
        let alive = Arc::new(());
        let destination = WindowDestination::for_authenticated_renderer(
            authority.clone(),
            guard.clone(),
            session,
            &alive,
            browser.pipe().try_clone().ok()?,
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
