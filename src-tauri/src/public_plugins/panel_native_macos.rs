//! Main-thread WK transport for the candidate. A media proof constructor is
//! intentionally absent until native mute, readback and observation are verified.
use super::{management_macos::ManagementState, share_macos::Document};
use objc2::MainThreadMarker;
use serde::Deserialize;
use std::{ffi::c_void, panic::AssertUnwindSafe, ptr::NonNull, rc::Rc, sync::Arc};

fn script() -> String {
    let shared = [
        include_str!("panel_action_json.js"),
        include_str!("../panel_image_bridge.js"),
        include_str!("../../../src/context-actions-ui.js"),
        include_str!("../../../src/panel-context-actions.js"),
    ]
    .join("\n")
    .replace("export function", "function");
    include_str!("../../macos-plugin-panel/bootstrap.js")
        .replace("/*__MACOS_THEME__*/", include_str!("../../macos-plugin-panel/theme.js"))
        .replace("/*__PANEL_CONTEXT_ACTIONS__*/", &shared)
        .replace("/*__PANEL_SPEECH__*/",include_str!("../panel_effects.js"))
}
type Receive = unsafe extern "C" fn(*mut c_void, u32, *const u8, usize);
type Dispatch =
    unsafe extern "C" fn(*mut c_void, u32, *const u8, usize, *mut c_void, Option<Receive>) -> bool;
extern "C" {
    fn uipilot_panel_create(script: *const u8, count: usize) -> *mut c_void;
    fn uipilot_panel_choose_receiver(
        port: *mut c_void,
        bytes: *const u8,
        len: usize,
        context: *mut c_void,
        complete: unsafe extern "C" fn(*mut c_void, i32),
    ) -> bool;
    fn uipilot_panel_image_changed(port: *mut c_void);
    fn uipilot_panel_share_snapshot(
        port: *mut c_void,
        request: *const u8,
        len: usize,
        context: *mut c_void,
        complete: unsafe extern "C" fn(*mut c_void, *const u8, usize),
    ) -> bool;
    fn uipilot_panel_view(port: *mut c_void) -> *mut c_void;
    fn uipilot_panel_open(
        port: *mut c_void,
        context: *mut c_void,
        dispatch: Dispatch,
        hold: unsafe extern "C" fn(*mut c_void),
        release: unsafe extern "C" fn(*mut c_void),
        entry: *const u8,
        count: usize,
    ) -> bool;
    fn uipilot_panel_wake_keys(port: *mut c_void, focus: bool) -> bool;
    fn uipilot_panel_wake(port: *mut c_void);
    fn uipilot_panel_history_signal(port: *mut c_void) -> *mut c_void;
    fn uipilot_panel_release_signal(signal: *mut c_void);
    fn uipilot_panel_speech_event(signal:*mut c_void,bytes:*const u8,len:usize);
    fn uipilot_panel_history_changed(signal: *mut c_void);
    fn uipilot_panel_close(port: *mut c_void);
}

pub(super) struct NativeMediaProof {
    // A future audited native implementation must own the exact WK instance.
    view: NonNull<c_void>,
    instance: std::rc::Weak<()>,
    guard: super::webview_audio_guard::WebViewGuardHandle,
}
type OpenTarget =
    Arc<dyn Fn(super::launcher_runtime_macos::panel::TargetInitialization) -> bool + Send + Sync>;
struct ShareRoute {
    root: std::path::PathBuf,
    ui: Box<dyn ShareUi>,
    open: OpenTarget,
}
#[cfg(all(test,feature="macos-plugin-runtime-acceptance"))]
pub(super) fn history_copy_reply(
    host: &Arc<ManagementState>,
    doc: &Document,
    id: &str,
) -> serde_json::Value {
    let endpoint = Endpoint {
        share: None,
        host: host.clone(),
        doc: doc.clone(),
    };
    serde_json::from_slice(&endpoint.message(12, id.as_bytes()).unwrap().1).unwrap()
}
#[cfg(all(test,feature="macos-plugin-runtime-acceptance"))]
pub(super) fn history_operation_reply(host:&Arc<ManagementState>,doc:&Document,op:u32,body:&[u8])->serde_json::Value {
    let endpoint=Endpoint{share:None,host:host.clone(),doc:doc.clone()};
    serde_json::from_slice(&endpoint.message(op,body).unwrap().1).unwrap()
}
struct Endpoint {
    share: Option<ShareRoute>,
    host: Arc<ManagementState>,
    doc: Document,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ack {
    session_epoch: String,
    request_id: String,
}

trait ShareUi: Send + Sync {
    fn snapshot(
        &self,
        request: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<super::share_macos::Payload>>>;
    fn select(
        &self,
        choice: &super::share_macos::Choice,
    ) -> Option<tokio::sync::oneshot::Receiver<i32>>;
}
impl ShareUi for HistorySignal {
    fn snapshot(
        &self,
        request: &str,
    ) -> Option<tokio::sync::oneshot::Receiver<Option<super::share_macos::Payload>>> {
        type Response = tokio::sync::oneshot::Sender<Option<super::share_macos::Payload>>;
        unsafe extern "C" fn complete(context: *mut c_void, bytes: *const u8, len: usize) {
            let sender = unsafe { Box::from_raw(context.cast::<Response>()) };
            let value = if bytes.is_null() || len > 65536 {
                None
            } else {
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(bytes, len) }).ok()
            };
            let _ = sender.send(value);
        }
        let (sender, reply) =
            tokio::sync::oneshot::channel::<Option<super::share_macos::Payload>>();
        let context = Box::into_raw(Box::new(sender));
        if !unsafe {
            uipilot_panel_share_snapshot(
                self.0.as_ptr(),
                request.as_ptr(),
                request.len(),
                context.cast(),
                complete,
            )
        } {
            drop(unsafe { Box::from_raw(context) });
            return None;
        }
        Some(reply)
    }
    fn select(
        &self,
        choice: &super::share_macos::Choice,
    ) -> Option<tokio::sync::oneshot::Receiver<i32>> {
        unsafe extern "C" fn selected(context: *mut c_void, row: i32) {
            let sender =
                unsafe { Box::from_raw(context.cast::<tokio::sync::oneshot::Sender<i32>>()) };
            let _ = sender.send(row);
        }
        let json = serde_json::to_vec(choice).ok()?;
        let (sender, reply) = tokio::sync::oneshot::channel::<i32>();
        let context = Box::into_raw(Box::new(sender));
        if !unsafe {
            uipilot_panel_choose_receiver(
                self.0.as_ptr(),
                json.as_ptr(),
                json.len(),
                context.cast(),
                selected,
            )
        } {
            drop(unsafe { Box::from_raw(context) });
            return None;
        }
        Some(reply)
    }
}
impl Endpoint {
    /// The menu posts only its current request. The native chooser owns destination selection.
    async fn choose_share(
        &self,
        route: &ShareRoute,
        requested: &str,
    ) -> Option<super::share_macos::Opening> {
        let root = route.root.clone();
        let host = self.host.clone();
        let doc = self.doc.clone();
        let epoch = host.epoch().ok()?;
        let request = host.panels.lock().ok()?.share_request(&doc)?.to_owned();
        if request != requested {
            return None;
        }
        let reply = route.ui.snapshot(&request)?;
        let payload = tokio::time::timeout(std::time::Duration::from_secs(2), reply)
            .await
            .ok()?
            .ok()??;
        struct Selection {
            host: Arc<ManagementState>,
            source: super::share_macos::Source,
            choice: super::share_macos::Choice,
        }
        impl Drop for Selection {
            fn drop(&mut self) {
                if let Ok(mut shares) = self.host.shares.lock() {
                    shares.abandon_chooser(self.choice.id(), &self.source);
                }
            }
        }
        let selection = {
            let (root, epoch) = (root.clone(), epoch.clone());
            tauri::async_runtime::spawn_blocking(move || {
                let source = super::share_macos::Source::Panel { doc, request };
                let choice = host.begin_share(&root, &epoch, &source, payload, false).ok()?;
                Some(Selection {
                    host,
                    source,
                    choice,
                })
            })
            .await
            .ok()??
        };
        let reply = route.ui.select(&selection.choice)?;
        let index = usize::try_from(reply.await.ok()?).ok()?;
        tauri::async_runtime::spawn_blocking(move || {
            let (plugin, receiver) = selection.choice.receiver(index)?;
            selection
                .host
                .select_share_receiver(
                    &root,
                    &epoch,
                    selection.choice.id(),
                    &selection.source,
                    plugin,
                    receiver,
                )
                .ok()
        })
        .await
        .ok()?
    }

    fn clipboard_write(&self,text:&str,write:impl FnOnce(&str,&mut dyn FnMut()->bool)->Result<crate::clipboard_history::HostCopyOutcome,crate::clipboard_history::HostCopyError>) -> Result<(), &'static str> {
        let admitted=|| match self.host.panel_clipboard_scope(&self.doc)? {
            (true,true)=>Ok(()), _=>Err("PermissionDenied")
        };
        admitted()?;
        if text.is_empty() || text.len()>16384 || text.contains('\0') {return Err("InvalidPanelText");}
        write(text,&mut ||admitted().is_ok()).map(|_|()).map_err(|_|admitted().err().unwrap_or("ClipboardWriteFailed"))
    }
    fn message(&self, op: u32, bytes: &[u8]) -> Option<(u32, Vec<u8>)> {
        // The native transport executes HISTORY_LIST on a bounded worker and
        // rechecks HISTORY_CURRENT on the main thread before resolving the promise.
        if op == 35 {
            let declared=self.host.panels.lock().ok()?.speech_declared(&self.doc)?;
            return Some((1,serde_json::to_vec(&declared).ok()?));
        }
        if op == 36 {
            let result=(||->Result<serde_json::Value,&'static str>{
                #[derive(Deserialize)]
                #[serde(tag="operation",content="input",rename_all="camelCase",deny_unknown_fields)]
                enum Request{Voices,State,Play(crate::panel_effects::SpeechPlay),Stop(crate::panel_effects::SpeechStop)}
                let request:Request=serde_json::from_slice(bytes).map_err(|_|"InvalidPanelText")?;
                let owner=self.host.panels.lock().map_err(|_|"ExpiredPanelSession")?.speech_owner(&self.doc)?;
                let service=crate::panel_effects::PanelSpeech::global();
                tauri::async_runtime::block_on(async {
                    let value=match request {
                        Request::Voices=>serde_json::to_value(service.voices(owner).await.map_err(|e|e.code())?),
                        Request::State=>serde_json::to_value(service.state(owner).await.map_err(|e|e.code())?),
                        Request::Play(input)=>serde_json::to_value(service.play(owner,input).await.map_err(|e|e.code())?),
                        Request::Stop(input)=>serde_json::to_value(service.stop(owner,input).await.map_err(|e|e.code())?),
                    }; value.map_err(|_|"SpeechFailed")
                })
            })();
            let reply=match result {Ok(value)=>serde_json::json!({"data":value}),Err(error)=>serde_json::json!({"error":error})};
            return Some((1,serde_json::to_vec(&reply).ok()?));
        }
        if op == 33 || op == 34 {
            let scope=|| self.host.panels.lock().ok()?.clipboard(&self.doc).ok();
            let result=if op==33 {
                serde_json::json!(scope()?.0)
            } else {
                let text=std::str::from_utf8(bytes).ok()?;
                let result=self.clipboard_write(text, |text,admit|crate::clipboard_history::copy_host_text(text,admit));
                match result {Ok(())=>serde_json::json!({}), Err(name)=>serde_json::json!({"error":name})}
            };
            return Some((1,serde_json::to_vec(&result).ok()?));
        }
        if op == 45 && bytes.is_empty() {
            self.host.panels.lock().ok()?.content_enter(&self.doc, true);
            return Some((1,b"true".to_vec()));
        }
        if matches!(op,42|43|44) {
            use super::panel_document_macos::HistoryPaste;
            #[derive(Deserialize)]
            #[serde(rename_all="camelCase",deny_unknown_fields)]
            struct Input { id: String, route_sequence: String }
            let handle = || -> Result<serde_json::Value, &'static str> {
                let port = self.host.history_paste.get().ok_or("PasteTargetUnavailable")?;
                if op == 43 {
                    let sequence = std::str::from_utf8(bytes).map_err(|_| "PermissionDenied")?;
                    let key = sequence.parse::<u64>().map_err(|_| "PermissionDenied")?;
                    if key == 0 || key.to_string() != sequence { return Err("PermissionDenied"); }
                    let mut paste = self.host.panels.lock().map_err(|_|"ExpiredPanelSession")?.observe_paste(&self.doc,key).ok_or("ExpiredPanelSession")?;
                    let outcome = paste.selected.then(|| {
                        let (reply, outcome) = std::sync::mpsc::channel();
                        paste.publication = Some(reply);
                        outcome
                    });
                    port.deliver(paste);
                    if let Some(outcome) = outcome {
                        // This operation is dispatched on the private port worker. The
                        // native task drops its sender on every early exit.
                        outcome.recv().map_err(|_| "PasteTargetUnavailable")??;
                    }
                    return Ok(serde_json::Value::Null);
                }
                let (id,key,history,lease,authority) = if op == 44 {
                    #[derive(Deserialize)]
                    #[serde(rename_all="camelCase",deny_unknown_fields)]
                    struct Selected { id:String, request_id:String }
                    let input:Selected=serde_json::from_slice(bytes).map_err(|_|"PermissionDenied")?;
                    let (key,history,lease,authority)=self.host.panels.lock().map_err(|_|"ExpiredPanelSession")?
                        .claim_content_enter(&self.doc,&input.request_id)?;
                    (input.id,key,history,lease,authority)
                } else {
                    let input: Input = serde_json::from_slice(bytes).map_err(|_|"PermissionDenied")?;
                    let key = input.route_sequence.parse::<u64>().map_err(|_|"PermissionDenied")?;
                    if key == 0 || key.to_string() != input.route_sequence { return Err("PermissionDenied"); }
                    let (history, lease, authority) = self.host.panels.lock().map_err(|_|"ExpiredPanelSession")?.claim_paste(&self.doc,key)?;
                    (input.id,key,history,lease,authority)
                };
                let prepared = history.prepare_paste(&id,authority).map_err(|e|e.code())
                    .and_then(|text| Ok((text, port.target().ok_or("PasteTargetUnavailable")?)));
                let (payload, show) = match prepared {
                    Ok(ready) => ready,
                    Err(error) => {
                        self.host.panels.lock().map_err(|_|"ExpiredPanelSession")?.cancel_paste(&self.doc,key,&lease);
                        return Err(error);
                    }
                };
                let paste = HistoryPaste {show,payload,lease,history,record_id:id,selected:op==44,publication:None};
                if !self.host.panels.lock().map_err(|_|"ExpiredPanelSession")?.stage_paste(&self.doc,key,paste) {return Err("ExpiredPanelSession");}
                if op == 44 { Ok(serde_json::json!({"outcome":"admitted","sequence":key.to_string()})) }
                else { Ok(serde_json::json!({"outcome":"admitted"})) }
            };
            let response=handle().unwrap_or_else(|error|serde_json::json!({"error":error}));
            return Some((1,serde_json::to_vec(&response).ok()?));
        }
        if op == 6 {
            let query = std::str::from_utf8(bytes).ok()?;
            let result = match self.host.panel_history(&self.doc, query) {
                Ok(snapshot) => serde_json::json!({"snapshot":snapshot}),
                Err(error) => serde_json::json!({"error":error.code()}),
            };
            return Some((1, serde_json::to_vec(&result).ok()?));
        }
        if op == 39 {
            use super::window_document_macos::StorageOperation;
            use super::storage_document::PluginStorageError;
            let op: StorageOperation = serde_json::from_slice(bytes).ok()?;
            let mutable = !matches!(&op, StorageOperation::Get { .. });
            let scope = self.host.panels.lock().ok()?.storage(&self.doc, mutable);
            let result = scope.and_then(|store| op.apply(&store).map_err(|e| match e {
                PluginStorageError::InvalidScope => "ExpiredWindowSessionError",
                PluginStorageError::InvalidKey => "InvalidKey",
                PluginStorageError::InvalidValue => "InvalidValue",
                PluginStorageError::QuotaExceeded => "QuotaExceeded",
                _ => "Storage",
            }));
            let reply = match result {
                Ok(value) => serde_json::json!({"data":value}),
                Err(error) => serde_json::json!({"error":error}),
            };
            return Some((1, serde_json::to_vec(&reply).ok()?));
        }
        if op == 41 {
            let epoch = self.host.panels.lock().ok()?.host_control_epoch(&self.doc)?;
            return Some((1, epoch.to_string().into_bytes()));
        }
        if op == 40 { return self.host.panels.lock().ok()?.attached_entry(&self.doc).map(|_| (1,b"true".to_vec())); }
        if matches!(op, 37 | 38) {
            let id = std::str::from_utf8(bytes).ok()?;
            if (op == 38 && !id.is_empty()) || id.len() > 2048 { return None; }
            let scope = self.host.panels.lock().ok()?.mutable_history(&self.doc);
            let result = scope.and_then(|(scope, doc)| scope.mutate(&doc, (op == 37).then_some(id)));
            let reply = match result {
                Ok(()) => serde_json::json!({}),
                Err(error) => serde_json::json!({"error":error.code()}),
            };
            return Some((1, serde_json::to_vec(&reply).ok()?));
        }
        if op == 12 {
            let id = std::str::from_utf8(bytes).ok()?;
            let result = match self.host.history_scope(&self.doc) {
                Err(error) => serde_json::json!({"error":error.code()}),
                Ok(history) => {
                    let current = || {
                        self.host
                            .history_scope(&self.doc)
                            .is_ok_and(|h| Arc::ptr_eq(&h, &history))
                    };
                    let copied = if history.needs_bound_copy() {
                        let bound = self.host.panels.lock().ok()?.mutable_history(&self.doc);
                        match bound {
                            Ok((scope,doc)) if Arc::ptr_eq(&scope,&history) => history.copy_bound(id,&doc),
                            _ => Err(crate::clipboard_history::ClipboardHistoryPasteError::ExpiredPanelSession),
                        }
                    } else {history.copy(id,&current)};
                    match copied {
                        Ok(()) => serde_json::json!({"outcome":"copied"}),
                        Err(error) => serde_json::json!({"error":error.code()}),
                    }
                }
            };
            return Some((1, serde_json::to_vec(&result).ok()?));
        }
        if op == 7 {
            let result = self.host.history_scope(&self.doc).err().map(|e| e.code());
            return Some((1, serde_json::to_vec(&result).ok()?));
        }
        if op == 24 {
            let request = std::str::from_utf8(bytes).ok()?;
            let route = self.share.as_ref()?;
            let epoch = self.host.epoch().ok()?;
            let theme = self
                .host
                .panels
                .lock()
                .ok()?
                .source_theme(&self.doc, request)?;
            let runtime = self.host.panel_runtime.get()?.upgrade()?;
            let opened = tauri::async_runtime::block_on(self.choose_share(route, request));
            let handled = match opened {
                Some(target) => runtime
                    .initialize_share_target(&route.root, &epoch, target, theme)
                    .is_some_and(|target| (route.open)(target)),
                None => true,
            };
            return Some((1, serde_json::to_vec(&handled).ok()?));
        }
        if op == 22 {
            let result = self
                .host
                .panel_runtime
                .get()
                .and_then(std::sync::Weak::upgrade)
                .ok_or("PanelRequestUnavailableError")
                .and_then(|runtime| {
                    let input =
                        serde_json::from_slice(bytes).map_err(|_| "InvalidPanelRequestError")?;
                    runtime.panel_action(&self.doc, input)
                });
            let reply = match result {
                Ok(data) => serde_json::json!({"data":data}),
                Err(error) => serde_json::json!({"error":error}),
            };
            return Some((1, serde_json::to_vec(&reply).ok()?));
        }
        if op == 20 {
            let images = self.host.panels.lock().ok()?.images(&self.doc)?;
            images.replace(None)?;
            return Some((1, b"true".to_vec()));
        }
        if op == 11 {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Status {
                sequence: String,
                status: crate::panel_status::PanelStatus,
            }
            let input: Status = serde_json::from_slice(bytes).ok()?;
            let event =
                self.host
                    .panels
                    .lock()
                    .ok()?
                    .status(&self.doc, &input.sequence, input.status)?;
            return (self.host.panel_status.get()?)(event).then(|| (1, b"true".to_vec()));
        }
        let mut panels = self.host.panels.lock().ok()?;
        match op {
            1 => {
                let response = panels.resource(&self.doc, std::str::from_utf8(bytes).ok()?)?;
                let mime = match response.headers()["content-type"].to_str().ok()? {
                    "text/html" => 2,
                    "text/javascript" => 3,
                    "text/css" => 4,
                    _ => return None,
                };
                Some((mime, response.into_body()))
            }
            2 if bytes == b"ready" && panels.ready(&self.doc) => Some((1, b"true".to_vec())),
            3 if bytes == b"take" && panels.attached_entry(&self.doc).is_some() => {
                Some((1, serde_json::to_vec(&panels.take_update(&self.doc)).ok()?))
            }
            4 => {
                let ack: Ack = serde_json::from_slice(bytes).ok()?;
                panels
                    .acknowledge(&self.doc, &ack.session_epoch, &ack.request_id)
                    .then(|| (1, b"true".to_vec()))
            }
            8 => Some((1, serde_json::to_vec(&panels.needs_keys(&self.doc)?).ok()?)),
            9 if bytes == b"keys.ready" && panels.key_receiver(&self.doc) => {
                Some((1, b"true".to_vec()))
            }
            26 => {
                #[derive(Deserialize)]
                #[serde(rename_all="camelCase",deny_unknown_fields)]
                struct Completed { request_id:String,route_sequence:String }
                let value:Completed=serde_json::from_slice(bytes).ok()?;
                panels.finish_key(&self.doc,&value.request_id,&value.route_sequence).then(||(1,b"true".to_vec()))
            }
            10 if bytes == b"keys.take" && panels.attached_entry(&self.doc).is_some() => {
                Some((1, serde_json::to_vec(&panels.take_key(&self.doc)).ok()?))
            }
            25 => Some((
                1,
                serde_json::to_vec(
                    &(self.share.is_some()
                        && panels.can_share(&self.doc)
                        && self
                            .host
                            .panel_runtime
                            .get()
                            .and_then(std::sync::Weak::upgrade)
                            .is_some_and(|r| r.available())),
                )
                .ok()?,
            )),
            21 => Some((
                1,
                serde_json::to_vec(
                    &(panels.action_enabled(&self.doc)
                        && self
                            .host
                            .panel_runtime
                            .get()
                            .and_then(std::sync::Weak::upgrade)
                            .is_some_and(|r| r.available())),
                )
                .ok()?,
            )),
            23 => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Scope {
                    request_id: String,
                    image_id: Option<String>,
                }
                let scope: Scope = serde_json::from_slice(bytes).ok()?;
                let current = panels.settled(&self.doc, &scope.request_id)
                    && scope.image_id.is_none_or(|id| {
                        panels
                            .images(&self.doc)
                            .is_some_and(|images| images.matches(&id))
                    });
                Some((1, serde_json::to_vec(&current).ok()?))
            }
            18 => Some((
                1,
                serde_json::to_vec(&panels.images(&self.doc).map(|images| images.owner.clone()))
                    .ok()?,
            )),
            19 => Some((
                1,
                serde_json::to_vec(&panels.images(&self.doc)?.event()?).ok()?,
            )),
            17 => {
                let request = std::str::from_utf8(bytes).ok()?;
                let revision = panels.receiver_revision(&self.doc)?;
                if !panels.settled(&self.doc, request) {
                    return None;
                }
                self.host
                    .shares
                    .lock()
                    .ok()?
                    .ready_failed(revision, &self.doc, request);
                Some((1, b"true".to_vec()))
            }
            16 => Some((1, serde_json::to_vec(&panels.can_share(&self.doc)).ok()?)),
            13 => Some((
                1,
                serde_json::to_vec(&panels.receiver_revision(&self.doc).is_some()).ok()?,
            )),
            14 => {
                let request = std::str::from_utf8(bytes).ok()?;
                let revision = panels.receiver_revision(&self.doc)?;
                if !panels.settled(&self.doc, request) {
                    return None;
                }
                let delivery = self.host.shares.lock().ok()?.claim_settled(
                    revision,
                    &self.doc,
                    request,
                    std::time::Instant::now(),
                );
                Some((1, serde_json::to_vec(&delivery).ok()?))
            }
            15 => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Received {
                    request_id: String,
                    transfer_id: String,
                    accepted: bool,
                }
                let input: Received = serde_json::from_slice(bytes).ok()?;
                let revision = panels.receiver_revision(&self.doc)?;
                if !panels.settled(&self.doc, &input.request_id) {
                    return None;
                }
                let id = input.transfer_id.parse::<u64>().ok()?;
                if id.to_string() != input.transfer_id {
                    return None;
                }
                self.host.shares.lock().ok()?.received(
                    id,
                    revision,
                    &self.doc,
                    &input.request_id,
                    input.accepted,
                    std::time::Instant::now(),
                )?;
                Some((1, b"true".to_vec()))
            }
            5 => {
                panels.close_document(&self.doc);
                self.host.shares.lock().ok()?.document_closed(&self.doc);
                Some((1, vec![]))
            }
            _ => None,
        }
    }
}
#[path = "window_native_macos.rs"]
pub(super) mod window;
trait PrivateEndpoint: Send + Sync {
    fn limit(op:u32)->usize;
    fn route(&self,op:u32,input:&[u8])->Option<(u32,Vec<u8>)>;
}
impl PrivateEndpoint for Endpoint {
    fn limit(op:u32)->usize {match op {11=>4096,22=>65_792,34=>16_384,36=>100_000,39=>super::storage_document::limits::VALUE_FRAME,_=>2048}}
    fn route(&self,op:u32,input:&[u8])->Option<(u32,Vec<u8>)>{self.message(op,input)}
}
unsafe extern "C" fn dispatch<E:PrivateEndpoint>(
    context: *mut c_void,
    op: u32,
    bytes: *const u8,
    len: usize,
    target: *mut c_void,
    receive: Option<Receive>,
) -> bool {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        if context.is_null()
            || len > E::limit(op)
            || (len > 0 && bytes.is_null())
        {
            return false;
        }
        // Main-thread callbacks borrow the port owner. Background reads hold their own retained Arc.
        let endpoint = unsafe { &*context.cast::<E>() };
        let input = if len == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(bytes, len) }
        };
        let Some((mime, result)) = endpoint.route(op, input) else {
            return false;
        };
        if op == 5 {
            return true;
        }
        let Some(receive) = receive else { return false };
        if target.is_null() {
            return false;
        }
        unsafe {
            receive(target, mime, result.as_ptr(), result.len());
        }
        true
    }))
    .unwrap_or(false)
}

unsafe extern "C" fn retain_endpoint<E:PrivateEndpoint>(context: *mut c_void) {
    unsafe {
        Arc::increment_strong_count(context.cast::<E>());
    }
}
unsafe extern "C" fn release_endpoint<E:PrivateEndpoint>(context: *mut c_void) {
    unsafe {
        Arc::decrement_strong_count(context.cast::<E>());
    }
}
// The retained native holder contains only a weak view reference and marshals
// every access to AppKit onto the main queue.
struct HistorySignal(NonNull<c_void>);
unsafe impl Send for HistorySignal {}
unsafe impl Sync for HistorySignal {}
impl HistorySignal {
    fn notify(&self) {
        unsafe { uipilot_panel_history_changed(self.0.as_ptr()) };
    }
}
impl Drop for HistorySignal {
    fn drop(&mut self) {
        unsafe { uipilot_panel_release_signal(self.0.as_ptr()) };
    }
}

pub(super) struct PrivatePanel {
    port: NonNull<c_void>,
    endpoint: Option<Arc<Endpoint>>,
    history_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    instance: Rc<()>,
}
pub(in crate::public_plugins) struct PanelDestination {
    authority:Arc<super::webview_audio_guard::WebViewGuardAuthority>,
    guard:super::webview_audio_guard::WebViewGuardHandle,
    pub(in crate::public_plugins) session:u64,
}
impl PanelDestination {
    #[cfg(all(test,feature="macos-plugin-runtime-acceptance"))]
    pub(super) fn for_test(authority: Arc<super::webview_audio_guard::WebViewGuardAuthority>,
        guard: super::webview_audio_guard::WebViewGuardHandle, session: u64) -> Self {
        Self { authority, guard, session }
    }
    pub(in crate::public_plugins) fn binding(&self)->(Arc<super::webview_audio_guard::WebViewGuardAuthority>, super::webview_audio_guard::WebViewGuardHandle) {
        (self.authority.clone(),self.guard.clone())
    }
    pub(in crate::public_plugins) fn current(&self,plugin:&str)->bool{
        self.authority.guarded_content(&self.guard,plugin,self.session)
    }
}
impl PrivatePanel {
    pub(super) fn inert(_: MainThreadMarker) -> Option<Self> {
        let script = script();
        let port = NonNull::new(unsafe { uipilot_panel_create(script.as_ptr(), script.len()) })?;
        Some(Self {
            port,
            endpoint: None,
            history_wake: None,
            instance: Rc::new(()),
        })
    }
    pub(in crate::public_plugins) fn open_launcher(
        &mut self, host:Arc<ManagementState>,runtime:&super::launcher_runtime_macos::LauncherRuntime,root:&std::path::Path,
        ticket:super::launcher_runtime_macos::panel::launcher::PanelLaunch,session:u64,
        authority:Arc<super::webview_audio_guard::WebViewGuardAuthority>,proof:&NativeMediaProof,
    )->Option<super::launcher_runtime_macos::panel::launcher::PanelIdentity>{
        if self.endpoint.is_some() || !proof.instance.ptr_eq(&Rc::downgrade(&self.instance)) ||
            unsafe{uipilot_panel_view(self.port.as_ptr())}!=proof.view.as_ptr(){return None;}
        let (doc,identity)=runtime.mount_panel(root,ticket,&PanelDestination{authority,guard:proof.guard.clone(),session})?;
        if self.open(host.clone(),doc.clone(),proof,None){return Some(identity);}
        if let Ok(mut panels)=host.panels.lock(){panels.close_document(&doc);}
        None
    }
    /// Called only by the explicit host selection gesture with an attested view.
    /// Capture runs on a worker; opening still requires the same native proof.
    pub(super) fn selection_job(&self,proof:&NativeMediaProof,runtime:Arc<super::launcher_runtime_macos::LauncherRuntime>,root:std::path::PathBuf,
        theme:super::request_contract::PluginInvocationTheme)->Option<impl FnOnce()->Result<super::launcher_runtime_macos::selection::Initialization,&'static str>+Send+'static>{
        if self.endpoint.is_some() || !proof.instance.ptr_eq(&Rc::downgrade(&self.instance)) ||
            unsafe{uipilot_panel_view(self.port.as_ptr())}!=proof.view.as_ptr(){return None;}
        let capture=runtime.begin_selection(&root,super::launcher_runtime_macos::selection::AxTarget::bind).ok()?;
        Some(move ||runtime.finish_selection(capture,theme))
    }
    pub(super) fn open_selected(&mut self,host:Arc<ManagementState>,runtime:&super::launcher_runtime_macos::LauncherRuntime,init:super::launcher_runtime_macos::selection::Initialization,
        session:u64,authority:Arc<super::webview_audio_guard::WebViewGuardAuthority>,proof:&NativeMediaProof,
        share_target:Option<(std::path::PathBuf,OpenTarget)>)->bool{
        if self.endpoint.is_some() || !proof.instance.ptr_eq(&Rc::downgrade(&self.instance)) ||
            unsafe{uipilot_panel_view(self.port.as_ptr())}!=proof.view.as_ptr(){return false;}
        let Some(doc)=runtime.attach_selected_translation(init,session,authority,proof.guard.clone()) else{return false;};
        if self.open(host.clone(),doc.clone(),proof,share_target){return true;}
        if let Ok(mut panels)=host.panels.lock(){panels.close_document(&doc);}
        false
    }
    pub(super) fn open(
        &mut self,
        host: Arc<ManagementState>,
        doc: Document,
        proof: &NativeMediaProof,
        share_target: Option<(std::path::PathBuf, OpenTarget)>,
    ) -> bool {
        if !proof.instance.ptr_eq(&Rc::downgrade(&self.instance))
            || self.endpoint.is_some()
            || unsafe { uipilot_panel_view(self.port.as_ptr()) } != proof.view.as_ptr()
        {
            return false;
        }
        let entry = host
            .panels
            .lock()
            .ok()
            .and_then(|panels| panels.guarded_entry(&doc, &proof.guard).map(str::to_owned));
        let Some(entry) = entry else { return false };
        let share = share_target.and_then(|(root, open)| {
            NonNull::new(unsafe { uipilot_panel_history_signal(self.port.as_ptr()) }).map(
                |signal| ShareRoute {
                    root,
                    open,
                    ui: Box::new(HistorySignal(signal)),
                },
            )
        });
        let endpoint = self
            .endpoint
            .insert(Arc::new(Endpoint { host, doc, share }));
        let opened = unsafe {
            uipilot_panel_open(
                self.port.as_ptr(),
                Arc::as_ptr(endpoint).cast_mut().cast(),
                dispatch::<Endpoint>,
                retain_endpoint::<Endpoint>,
                release_endpoint::<Endpoint>,
                entry.as_ptr(),
                entry.len(),
            )
        };
        if opened {
            if let Some(pointer)=NonNull::new(unsafe{uipilot_panel_history_signal(self.port.as_ptr())}){
                let signal=Arc::new(HistorySignal(pointer));
                let callback=Arc::new(move |state| {
                    if let Ok(bytes)=serde_json::to_vec(&state){unsafe{uipilot_panel_speech_event(signal.0.as_ptr(),bytes.as_ptr(),bytes.len())};}
                });
                if let Ok(panels)=endpoint.host.panels.lock(){panels.watch_speech(&endpoint.doc,callback);}
            }
            let pending = endpoint.host.panels.lock().ok().and_then(|panels| panels.pending_history(&endpoint.doc));
            let history = endpoint.host.history_scope(&endpoint.doc).ok();
            if history.is_some() || pending.is_some() {
                if let Some(signal) =
                    NonNull::new(unsafe { uipilot_panel_history_signal(self.port.as_ptr()) })
                {
                    let signal = HistorySignal(signal);
                    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || signal.notify());
                    if let Some(scope) = history { scope.watch(&wake); }
                    else if let Some(panel) = pending { panel.watch(&wake); }
                    self.history_wake = Some(wake);
                }
            }
        }
        opened
    }
    pub(super) fn route_key(&self, input: super::panel_keys::HostKeyEnqueueInput) -> bool {
        let Some(endpoint) = &self.endpoint else {
            return false;
        };
        let focus = endpoint
            .host
            .panels
            .lock()
            .ok()
            .and_then(|mut panels| panels.queue_key(&endpoint.doc, input));
        let Some(focus) = focus else { return false };
        if unsafe { uipilot_panel_wake_keys(self.port.as_ptr(), focus) } {
            return true;
        }
        if let Ok(mut panels) = endpoint.host.panels.lock() {
            panels.close_document(&endpoint.doc);
        }
        false
    }
    pub(super) fn replace_image(
        &self,
        image: crate::macos_launcher_image_session::ConfirmedImage,
    ) -> bool {
        let Some(endpoint) = &self.endpoint else {
            return false;
        };
        let Some(images) = endpoint
            .host
            .panels
            .lock()
            .ok()
            .and_then(|panels| panels.images(&endpoint.doc))
        else {
            return false;
        };
        if images.replace(Some(image)).is_none() {
            return false;
        }
        unsafe {
            uipilot_panel_image_changed(self.port.as_ptr());
        }
        true
    }
    pub(super) fn wake(&self) {
        unsafe {
            uipilot_panel_wake(self.port.as_ptr());
        }
    }
}
impl Drop for PrivatePanel {
    fn drop(&mut self) {
        unsafe {
            uipilot_panel_close(self.port.as_ptr());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{PublicPlatform, PublicPluginHost};
    use crate::public_plugins::{
        package_macos::PanelContent,
        request_contract::{PluginInvocationTheme, PluginRequestContext},
        webview_audio_guard::{
            complete_bootstrap, NativeNavigation, WebViewGuardAuthority, WebViewGuardError,
            WebViewGuardOwner,
        },
    };
    use std::path::Path;
    struct Navigation;
    impl NativeNavigation for Navigation {
        fn navigate(&mut self) -> Result<(), WebViewGuardError> {
            Ok(())
        }
    }

    #[test]
    fn menu_choice_cold_starts_only_the_selected_plugin_and_claims_after_ack() {
        use crate::public_plugins::{
            launcher_runtime_macos::LauncherRuntime,
            lifecycle_macos::tests::Temp,
            share_macos::{Choice, Payload},
        };
        use serde_json::{json, Value};
        use tokio::sync::oneshot;
        struct Ui;
        impl ShareUi for Ui {
            fn snapshot(&self, request: &str) -> Option<oneshot::Receiver<Option<Payload>>> {
                assert_eq!(request, "public-request-00000000000000aa");
                let (tx, rx) = oneshot::channel();
                assert!(tx
                    .send(Some(
                        serde_json::from_value(json!({"type":"text/plain","text":"  编辑\n🙂  "}))
                            .unwrap()
                    ))
                    .is_ok());
                Some(rx)
            }
            fn select(&self, choice: &Choice) -> Option<oneshot::Receiver<i32>> {
                let rows = serde_json::to_value(choice).unwrap();
                assert_eq!(rows["receivers"].as_array().unwrap().len(), 1);
                assert_eq!(rows["receivers"][0]["pluginId"], "org.example.share-receiver");
                assert!(!rows.to_string().contains("编辑"));
                let (tx, rx) = oneshot::channel();
                tx.send(0).unwrap();
                Some(rx)
            }
        }
        let temp = Temp::new();
        let root = temp.root();
        let host = Arc::new(ManagementState::default());
        let _runtime = LauncherRuntime::local_service(host.clone());
        let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/public-plugins/com.uipilot.demo-panel/package");
        for slug in ["share-source", "share-receiver"] {
            let package = root.join(slug);
            std::fs::create_dir_all(package.join("dist")).unwrap();
            let mut manifest: Value = serde_json::from_slice(&std::fs::read(example.join("plugin.json")).unwrap()).unwrap();
            manifest["pluginId"] = json!(format!("org.example.{slug}"));
            manifest["command"]["defaultName"] = json!(slug);
            manifest["minimumHostVersion"] = json!("0.22.0");
            manifest["share"] = if slug == "share-source" { json!({"version":1,"source":true}) }
                else { json!({"version":1,"receivers":[{"id":"receive","title":"接收文字","commandId":"default","types":["text/plain"],"maxBytes":8192}]}) };
            std::fs::write(package.join("plugin.json"), serde_json::to_vec(&manifest).unwrap()).unwrap();
            for asset in ["dist/runtime.js", "dist/panel.html"] {
                std::fs::copy(example.join(asset), package.join(asset)).unwrap();
            }
            let verified = PanelContent::released_fixture(
                &package,
                false,
                &PublicPluginHost::current(PublicPlatform::Windows),
            ).unwrap();
            host.with(root, |m| {
                m.seed_candidate_panel(verified);
                Ok(())
            })
            .unwrap();
        }
        let authority = Arc::new(WebViewGuardAuthority::default());
        let make_guard = |authority: &Arc<WebViewGuardAuthority>, plugin: &str, epoch| {
            let guard = authority
                .issue(WebViewGuardOwner::Content {
                    label: format!("isolated-{epoch}"),
                    plugin_id: plugin.into(),
                    session_generation: epoch,
                })
                .unwrap();
            complete_bootstrap(authority, &guard, &mut Navigation).unwrap();
            guard
        };
        let request = "public-request-00000000000000aa";
        let ctx = PluginRequestContext {
            plugin_id: "org.example.share-source".into(),
            plugin_generation: 1,
            request_id: request.into(),
        };
        let doc = host
            .attach_guarded_panel(
                root,
                &host.epoch().unwrap(),
                &ctx,
                2,
                5,
                authority.clone(),
                make_guard(&authority, &ctx.plugin_id, 5),
                None,
                None,
            )
            .unwrap();
        {
            let mut panels = host.panels.lock().unwrap();
            assert!(panels.key_receiver(&doc) && panels.ready(&doc));
            assert!(panels.queue_update(
                &doc,
                &ctx,
                String::new(),
                PluginInvocationTheme::Light,
                "2026-11-24T00:00:00Z".into(),
                json!({})
            ));
            panels.take_update(&doc).unwrap();
            assert!(panels.acknowledge(&doc, "5", request));
        }
        let opened = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let target_opened = opened.clone();
        let host2 = host.clone();
        let source = Endpoint {
            host,
            doc,
            share: Some(ShareRoute {
                root: root.to_owned(),
                ui: Box::new(Ui),
                open: Arc::new(move |launch| {
                    assert_eq!(launch.context.plugin_id, "org.example.share-receiver");
                    assert_eq!(launch.data["echo"], "");
                    let request = launch.context.request_id.clone();
                    let guard = make_guard(&authority, "org.example.share-receiver", 6);
                    let doc = launch.attach(6, authority.clone(), guard, None).unwrap();
                    let target = Endpoint {
                        host: host2.clone(),
                        doc,
                        share: None,
                    };
                    assert!(target.message(14, request.as_bytes()).is_none());
                    target.message(9, b"keys.ready");
                    target.message(2, b"ready").unwrap();
                    let update: Value =
                        serde_json::from_slice(&target.message(3, b"take").unwrap().1).unwrap();
                    assert_eq!(update["theme"], "light");
                    target
                        .message(
                            4,
                            &serde_json::to_vec(&json!({"requestId":request,"sessionEpoch":"6"}))
                                .unwrap(),
                        )
                        .unwrap();
                    let event: Value =
                        serde_json::from_slice(&target.message(14, request.as_bytes()).unwrap().1)
                            .unwrap();
                    assert_eq!(event["payload"]["text"], "  编辑\n🙂  ");
                    target.message(15,&serde_json::to_vec(&json!({"requestId":request,"transferId":event["transferId"],"accepted":true})).unwrap()).unwrap();
                    assert_eq!(target.message(14, request.as_bytes()).unwrap().1, b"null");
                    target_opened.store(true, std::sync::atomic::Ordering::Release);
                    true
                }),
            }),
        };
        assert!(source.message(24, b"stale").is_none());
        assert_eq!(source.message(25, b"").unwrap().1, b"true");
        assert_eq!(source.message(24, request.as_bytes()).unwrap().1, b"true");
        assert!(opened.load(std::sync::atomic::Ordering::Acquire));
    }

    #[test]
    fn released_notes_document_reads_writes_and_reopens_its_private_store() {
        use crate::public_plugins::{launcher_runtime_macos::LauncherRuntime, lifecycle_macos::tests::Temp};
        use serde_json::{json, Value};
        let temp = Temp::new();
        let root = temp.root();
        let host = Arc::new(ManagementState::default());
        let _runtime = LauncherRuntime::local_service(host.clone());
        let id = "com.uipilot.notes";
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/public-plugins").join(id).join("package").canonicalize().unwrap();
        let package = PanelContent::released_fixture(&path, false, &PublicPluginHost::current(PublicPlatform::Windows)).unwrap();
        host.with(root, |m| { m.seed_candidate_panel(package); Ok(()) }).unwrap();
        let authority = Arc::new(WebViewGuardAuthority::default());
        let attach = |session| {
            let guard = authority.issue(WebViewGuardOwner::Content {label:"notes-test".into(),plugin_id:id.into(),session_generation:session}).unwrap();
            complete_bootstrap(&authority,&guard,&mut Navigation).unwrap();
            let ctx = PluginRequestContext {plugin_id:id.into(),plugin_generation:1,request_id:"public-request-0000000000000001".into()};
            let doc = host.attach_guarded_panel(root, &host.epoch().unwrap(), &ctx, 1, session, authority.clone(), guard, None, None).unwrap();
            Endpoint { host:host.clone(),doc,share:None }
        };
        let call = |end:&Endpoint, op:Value| -> Value {
            serde_json::from_slice(&end.message(39,&serde_json::to_vec(&op).unwrap()).unwrap().1).unwrap()
        };
        let get = json!({"operation":"get","key":"notes.entries"});
        let notes = json!([{"title":"测试", "content":"  正文🙂\n"}]);
        let set = json!({"operation":"set","key":"notes.entries","value":notes});
        let first = attach(1);
        assert_eq!(call(&first,get.clone()),json!({"data":null}));
        assert_eq!(call(&first,set.clone())["error"],"ExpiredWindowSessionError");
        assert!(host.panels.lock().unwrap().key_receiver(&first.doc));
        assert!(host.panels.lock().unwrap().ready(&first.doc));
        assert_eq!(call(&first,set),json!({"data":null}));
        let reopened = attach(2);
        assert_eq!(call(&reopened,get.clone())["data"],notes);
        let remove=json!({"operation":"remove","key":"notes.entries"});
        assert_eq!(call(&first,remove.clone())["error"],"ExpiredWindowSessionError");
        assert!(host.panels.lock().unwrap().key_receiver(&reopened.doc));
        assert!(host.panels.lock().unwrap().ready(&reopened.doc));
        assert_eq!(call(&reopened,remove),json!({"data":null}));
        assert_eq!(call(&reopened,get),json!({"data":null}));
    }

    #[test]
    fn fixed_document_messages_use_the_private_port_and_retire_only_their_own_instance() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/public-plugins/com.uipilot.demo-panel/package")
            .canonicalize()
            .unwrap();
        let host = Arc::new(ManagementState::default());
        let authority = Arc::new(WebViewGuardAuthority::default());
        let attach = |epoch| {
            let assets = PanelContent::read(
                &root,
                false,
                &PublicPluginHost::current(PublicPlatform::Windows),
            )
            .unwrap();
            let guard = authority
                .issue(WebViewGuardOwner::Content {
                    label: "fixed".into(),
                    plugin_id: assets.plugin_id.clone(),
                    session_generation: epoch,
                })
                .unwrap();
            complete_bootstrap(&authority, &guard, &mut Navigation).unwrap();
            let doc = host
                .panels
                .lock()
                .unwrap()
                .attach(assets, epoch, 3, 4, authority.clone(), guard)
                .unwrap();
            Endpoint {
                share: None,
                host: host.clone(),
                doc,
            }
        };
        let first = attach(1);
        let active = attach(2);
        assert!(first.message(2, b"ready").is_none());
        first.message(5, b"").unwrap();
        assert_eq!(active.message(1, b"dist/panel.css").unwrap().0, 4);
        assert!(active.message(1, b"dist/runtime.js").is_none());
        assert!(active.message(2, b"ready").is_none());
        assert!(active.message(9, b"keys.ready").is_some());
        assert!(active.message(2, b"ready").is_some());
        assert_eq!(active.message(3, b"take").unwrap().1, b"null");
        let reports = Arc::new(std::sync::Mutex::new(Vec::new()));
        let received = reports.clone();
        assert!(host.register_panel_status(Arc::new(move |event| {
            received.lock().unwrap().push(event);
            true
        })));
        let status = br#"{"sequence":"2","status":{"message":"saved","tone":"success"}}"#;
        assert!(active.message(11, status).is_some());
        assert!(active.message(11, status).is_none());
        assert!(first.message(11, status).is_none());
        assert_eq!(reports.lock().unwrap()[0].session_epoch, "2");
        assert_eq!(reports.lock().unwrap()[0].status.message, "saved");
        let ctx = PluginRequestContext {
            plugin_id: "com.uipilot.demo-panel".into(),
            plugin_generation: 3,
            request_id: "public-request-0000000000000001".into(),
        };
        assert!(host.panels.lock().unwrap().queue_update(
            &active.doc,
            &ctx,
            "示例".into(),
            PluginInvocationTheme::Dark,
            "2026-11-24T00:00:00Z".into(),
            serde_json::json!({"id":"local"})
        ));
        let update: serde_json::Value =
            serde_json::from_slice(&active.message(3, b"take").unwrap().1).unwrap();
        assert_eq!(update["input"], "示例");
        let ack =
            serde_json::to_vec(&serde_json::json!({"sessionEpoch":"2","requestId":ctx.request_id}))
                .unwrap();
        assert!(active.message(4, &ack).is_some());
        assert!(active.message(4, &ack).is_none());
        let chord = |seq, key: &str| {
            serde_json::from_value(serde_json::json!({
            "clientSequence":seq,"declaration":key,"key":key,"ctrlKey":false,"metaKey":false,"shiftKey":false,"altKey":false
        })).unwrap()
        };
        {
            let mut panels = host.panels.lock().unwrap();
            assert!(panels.queue_key(&active.doc, chord(1, "Enter")).is_none());
            assert!(panels
                .queue_key(&active.doc, chord(1, "ArrowDown"))
                .is_some());
            assert!(panels
                .queue_key(&active.doc, chord(1, "ArrowDown"))
                .is_none());
        }
        let key: serde_json::Value =
            serde_json::from_slice(&active.message(10, b"keys.take").unwrap().1).unwrap();
        assert_eq!(key["event"]["key"], "ArrowDown");
        assert_eq!(key["event"]["routeSequence"], "1");
        assert_eq!(key["event"]["sessionEpoch"], "2");
        assert!(host
            .panels
            .lock()
            .unwrap()
            .queue_key(&active.doc, chord(3, "ArrowDown"))
            .is_none());
        assert!(active.message(1, b"dist/panel.css").is_none());
        active.message(5, b"").unwrap();
        assert!(active.message(1, b"dist/panel.html").is_none());
    }
    #[test]
    fn explicit_panel_copy_rechecks_document_and_grant_at_the_write_boundary() {
        let host=Arc::new(ManagementState::default());
        let authority=Arc::new(WebViewGuardAuthority::default());
        let path=Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/public-plugins/com.uipilot.translate/package").canonicalize().unwrap();
        let attach=|epoch,grant|{
            let mut content=PanelContent::read(&path,false,&PublicPluginHost::current(PublicPlatform::Windows)).unwrap();
            assert!(content.clipboard_declared);
            content.clipboard_granted=grant;
            let guard=authority.issue(WebViewGuardOwner::Content{label:"translate".into(),plugin_id:content.plugin_id.clone(),session_generation:epoch}).unwrap();
            complete_bootstrap(&authority,&guard,&mut Navigation).unwrap();
            let doc=host.panels.lock().unwrap().attach(content,epoch,1,1,authority.clone(),guard).unwrap();
            Endpoint{share:None,host:host.clone(),doc}
        };
        let denied=attach(1,false);
        assert_eq!(denied.clipboard_write("test",|_,_|panic!()),Err("PermissionDenied"));
        let active=attach(2,true);
        let text="🙂".repeat(4096);
        active.clipboard_write(&text,|value,admit|{
            assert_eq!(value,text);assert!(admit());Ok(crate::clipboard_history::HostCopyOutcome::Accepted)
        }).unwrap();
        assert_eq!(active.clipboard_write(&(text+"x"),|_,_|panic!()),Err("InvalidPanelText"));
        assert_eq!(active.clipboard_write("final",|_,admit|{
            host.panels.lock().unwrap().inventory_changed(2);
            assert!(!admit());
            Err(crate::clipboard_history::HostCopyError::PermissionDenied)
        }),Err("ExpiredPanelSession"));
    }

    #[test]
    #[ignore = "synthetic mixed history and unique named AppKit pasteboard only"]
    fn reference_panel_scoped_file_history() {
        use crate::clipboard_history::{
            grant_qa_history_copy, with_sample_panel_history, MixedHistory, PanelHistory,
            PrivatePngBoard,
        };
        use serde_json::{json, Value};
        let plugin = "com.uipilot.clipboard-history";
        let package = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/public-plugins")
            .join(plugin)
            .join("package")
            .canonicalize()
            .unwrap();
        let host = Arc::new(ManagementState::default());
        let authority = Arc::new(WebViewGuardAuthority::default());
        with_sample_panel_history(plugin, |root, service| {
            let board = PrivatePngBoard::new();
            let owner = MixedHistory::open_qa_owner(service, root, plugin).unwrap();

            assert!(
                PanelHistory::bind_mixed_qa(service, root, "com.test.unrelated", &owner, &board)
                    .is_none()
            );
            let _revoke_copy = grant_qa_history_copy(service, root, plugin);
            let attach = |epoch, id: &str, selected: &Arc<MixedHistory>| {
                let mut content = PanelContent::read(
                    &package,
                    false,
                    &PublicPluginHost::current(PublicPlatform::Windows),
                )
                .unwrap();
                content.plugin_id = id.to_owned();
                content.history =
                    PanelHistory::bind_mixed_qa(service, root, id, selected, &board).map(Arc::new);
                let guard = authority
                    .issue(WebViewGuardOwner::Content {
                        label: "test".into(),
                        plugin_id: id.into(),
                        session_generation: epoch,
                    })
                    .unwrap();
                complete_bootstrap(&authority, &guard, &mut Navigation).unwrap();
                let mut panels = host.panels.lock().unwrap();
                let doc = panels
                    .attach(content, epoch, 1, 1, authority.clone(), guard)
                    .unwrap();
                panels.key_receiver(&doc);
                assert!(panels.ready(&doc));
                Endpoint {
                    share: None,
                    host: host.clone(),
                    doc,
                }
            };
            let invoke = |end: &Endpoint, op, q: &str| -> Value {
                serde_json::from_slice(&end.message(op, q.as_bytes()).unwrap().1).unwrap()
            };
            let current = attach(1, plugin, &owner);
            use crate::clipboard_history::FileScope;
            use std::fs;
            let files = FileScope::new();
            let folder = files.root().join("parent-only-token");
            fs::create_dir(&folder).unwrap();
            let first = folder.join("first %23中文.txt");
            let second = folder.join("second.Md");
            fs::write(&first, []).unwrap();
            fs::write(&second, []).unwrap();
            let directory = folder.join("directory");
            fs::create_dir(&directory).unwrap();
            let paths = [first.as_path(), second.as_path(), first.as_path(), directory.as_path()];
            assert!(board.replace_fixture_files(&paths));
            assert!(!owner.capture_files_qa(&board, board.count(), "t1"));
            assert!(owner.bind_files_qa(&files));
            let now = board.count();
            assert!(!owner.capture_files_qa(&board, now - 1, "t1"));
            assert!(owner.capture_files_qa(&board, now, "t1"));
            let before = invoke(&current, 6, "");
            let row = &before["snapshot"]["entries"][0];
            assert_eq!(
                *row,
                json!({"id":"2","kind":"files","capturedAt":"t1","firstFileName":"first %23中文.txt","fileCount":4,"available":true})
            );
            let basename_reply = invoke(&current, 6, "OND.M");
            assert_eq!(basename_reply["snapshot"]["entries"], json!([row]));
            let parent_reply = invoke(&current, 6, "parent-only-token");
            assert_eq!(parent_reply["snapshot"]["entries"], json!([]));
            assert!(!before.to_string().contains("parent-only-token"));
            let moved = folder.join("temporarily-away");
            fs::rename(&second, &moved).unwrap();
            let after_rename = invoke(&current, 6, "");
            assert_eq!(invoke(&current, 12, "2")["error"], "RecordUnavailable");
            assert_eq!(board.count(), now);
            assert_eq!(after_rename["snapshot"]["entries"][0]["available"], false);
            std::os::unix::fs::symlink(&first, &second).unwrap();
            assert!(!owner.capture_files_qa(&board, now, "bad"));
            fs::remove_file(&second).unwrap();
            fs::write(&second, []).unwrap();
            assert_eq!(
                invoke(&current, 6, "")["snapshot"]["entries"][0]["available"],
                false
            );
            fs::remove_file(&second).unwrap();
            fs::rename(&moved, &second).unwrap();
            let after_restore = invoke(&current, 6, "");
            assert_eq!(after_restore, before);
            assert_eq!(
                after_rename["snapshot"]["revision"],
                before["snapshot"]["revision"]
            );
            assert!(owner.capture_files_qa(&board, now, "duplicate"));
            assert_eq!(invoke(&current, 6, ""), before);
            let copy_reply = invoke(&current, 12, "2");
            assert_eq!(copy_reply, json!({"outcome":"copied"}));
            assert!(board.copied_files_match(&[(&first, false), (&second, false), (&first, false), (&directory, true)]));
            assert!(!owner.capture_files_qa(&board,board.count(),"own-feedback"));
            let never_seen = folder.join("missing");
            assert!(board.replace_fixture_files(&[&never_seen]));
            assert!(owner.capture_files_qa(&board, board.count(), "t2"));
            fs::write(&never_seen, []).unwrap();
            assert_eq!(
                invoke(&current, 6, "missing")["snapshot"]["entries"][0]["available"],
                false
            );
            assert!(owner.capture_files_qa(&board, board.count(), "t3"));
            let both = invoke(&current, 6, "missing");
            let rows = both["snapshot"]["entries"].as_array().unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0]["available"], true);
            assert_eq!(rows[1]["available"], false);
            assert_ne!(rows[0]["id"], rows[1]["id"]);
            assert_eq!(invoke(&current, 37, "3"), json!({}));
            assert_eq!(invoke(&current, 38, ""), json!({}));
            assert_eq!(invoke(&current, 6, "")["snapshot"]["entries"], json!([]));
            crate::clipboard_history::revoke_qa_history_read(service, plugin);
            assert!(!owner.capture_files_qa(&board, board.count(), "late"));
        });
    }

    #[test]
    #[ignore = "synthetic mixed history and unique named AppKit pasteboard only"]
    fn reference_panel_mixed_history_lists_copies_and_mutates_one_authorized_store() {
        use crate::clipboard_history::{grant_qa_history_copy,with_sample_panel_history,MixedHistory,PanelHistory,PrivatePngBoard};
        use serde_json::{json,Value};
        let plugin="com.uipilot.clipboard-history";
        let package=Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/public-plugins")
            .join(plugin).join("package").canonicalize().unwrap();
        let host=Arc::new(ManagementState::default());
        let authority=Arc::new(WebViewGuardAuthority::default());
        with_sample_panel_history(plugin,|root,service|{
            let board=PrivatePngBoard::new();
            let owner=MixedHistory::open_qa_owner(service,root,plugin).unwrap();
            let neighbor=MixedHistory::open_qa_owner(service,root,"com.test.unrelated").unwrap();
            assert!(PanelHistory::bind_mixed_qa(service,root,"com.test.unrelated",&owner,&board).is_none());
            let revoke_copy=grant_qa_history_copy(service,root,plugin);
            let attach=|epoch,id:&str,selected:&Arc<MixedHistory>|{
                let mut content=PanelContent::read(&package,false,&PublicPluginHost::current(PublicPlatform::Windows)).unwrap();
                content.plugin_id=id.to_owned();
                content.history=PanelHistory::bind_mixed_qa(service,root,id,selected,&board).map(Arc::new);
                let guard=authority.issue(WebViewGuardOwner::Content{label:"test".into(),plugin_id:id.into(),session_generation:epoch}).unwrap();
                complete_bootstrap(&authority,&guard,&mut Navigation).unwrap();
                let mut panels=host.panels.lock().unwrap();
                let doc=panels.attach(content,epoch,1,1,authority.clone(),guard).unwrap();
                panels.key_receiver(&doc);
                assert!(panels.ready(&doc));
                Endpoint{share:None,host:host.clone(),doc}
            };
            let invoke=|end:&Endpoint,op,q:&str|->Value{serde_json::from_slice(&end.message(op,q.as_bytes()).unwrap().1).unwrap()};
            let current=attach(1,plugin,&owner);
            let scope=host.history_scope(&current.doc).unwrap();
            let revisions=Arc::new(std::sync::Mutex::new(Vec::new()));
            let log=revisions.clone();
            let weak=Arc::downgrade(&scope);
            let watch:Arc<dyn Fn()+Send+Sync>=Arc::new(move||{
                // A synchronous list here also checks callbacks release the store and admission locks.
                log.lock().unwrap().push(weak.upgrade().unwrap().list("").unwrap().revision);
            });
            scope.watch(&watch);
            assert_eq!(invoke(&current,6,"")["snapshot"]["revision"],"1");
            let mut small=Vec::new();
            for seed in 1..=49u32 {
                let mut n=seed;
                let rgba=image::RgbaImage::from_fn(150,150,|_,_|{
                    n^=n<<13;n^=n>>17;n^=n<<5;image::Rgba(n.to_le_bytes())
                });
                let mut encoded=std::io::Cursor::new(Vec::new());
                rgba.write_to(&mut encoded,image::ImageFormat::Png).unwrap();
                if seed==1 {small=encoded.get_ref().clone()}
                assert!(owner.capture_png_qa(encoded.get_ref(),"2026-11-24T00:00:00Z"));
            }
            let reply=current.message(6,b"").unwrap().1;
            assert!(reply.len()<2*1024*1024);
            let page:Value=serde_json::from_slice(&reply).unwrap();
            let rows=page["snapshot"]["entries"].as_array().unwrap();
            assert_eq!(rows.len(),50);
            assert_eq!(rows.iter().filter(|r|r["kind"]=="image").count(),49);
            assert_eq!(rows.last().unwrap()["id"],"1");
            let found=invoke(&current,6,"DISTINGUISHABLE");
            assert_eq!(found["snapshot"]["entries"].as_array().unwrap().len(),1);
            assert_eq!(found["snapshot"]["entries"][0]["kind"],"text");
            assert_eq!(invoke(&current,12,"1"),json!({"outcome":"copied"}));
            assert_eq!(board.copied_text().unwrap(),format!("{} distinguishable match","sample ".repeat(100)));
            assert!(board.copied_png().is_none());
            assert_eq!(invoke(&current,12,"2"),json!({"outcome":"copied"}));
            assert_eq!(image::load_from_memory(&board.copied_png().unwrap()).unwrap().into_rgba8(),
                image::load_from_memory(&small).unwrap().into_rgba8());
            assert!(board.has_single_copy_item());
            let count=board.count();
            revoke_copy();
            assert_eq!(invoke(&current,12,"1")["error"],"PermissionDenied");
            assert_eq!(board.count(),count);
            assert_eq!(invoke(&current,37,"2"),json!({}));
            assert_eq!(invoke(&current,37,"2"),json!({}));
            assert_eq!(invoke(&current,6,"")["snapshot"]["entries"].as_array().unwrap().len(),49);
            assert_eq!(invoke(&current,38,""),json!({}));
            assert_eq!(invoke(&current,6,"")["snapshot"],json!({"entries":[],"revision":"52"}));
            assert_eq!(*revisions.lock().unwrap(),(2..=52).map(|n|n.to_string()).collect::<Vec<_>>());
            drop(scope);
            host.panels.lock().unwrap().close_document(&current.doc);
            let other=attach(2,"com.test.unrelated",&neighbor);
            assert_eq!(invoke(&current,37,"1")["error"],"ExpiredPanelSession");
            assert_eq!(invoke(&other,6,"private other")["snapshot"]["entries"][0]["id"],"1");
            assert_eq!(invoke(&other,12,"1")["error"],"PermissionDenied");
            host.panels.lock().unwrap().close_document(&other.doc);
            drop(owner);
            let reopened_owner=MixedHistory::open_qa_owner(service,root,plugin).unwrap();
            let reopened=attach(3,plugin,&reopened_owner);
            assert_eq!(invoke(&reopened,6,"")["snapshot"],json!({"entries":[],"revision":"52"}));
            crate::clipboard_history::revoke_qa_history_read(service, plugin);
            for (op,arg) in [(6,""),(12,"1"),(37,"1"),(38,"")] {
                assert_eq!(invoke(&reopened,op,arg)["error"],"PermissionDenied");
            }
        });
    }

    #[test]
    #[ignore = "explicit QA: unique named pasteboard and synthetic image records only"]
    fn reference_clipboard_panel_copies_reopened_png_to_private_board() {
        use crate::clipboard_history::{
            grant_qa_history_copy, seed_panel_png_qa, with_sample_panel_history, PanelHistory, PrivatePngBoard,
        };
        let plugin = "com.uipilot.clipboard-history";
        let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/public-plugins")
            .join(plugin).join("package").canonicalize().unwrap();
        let host = Arc::new(ManagementState::default());
        let authority = Arc::new(WebViewGuardAuthority::default());
        with_sample_panel_history(plugin, |root, service| {
            seed_panel_png_qa(root,plugin,2);
            let board = PrivatePngBoard::new();
            let attach = |epoch, id: &str| {
                let mut content = PanelContent::read(&package,false,&PublicPluginHost::current(PublicPlatform::Windows)).unwrap();
                content.plugin_id = id.to_owned();
                content.history = PanelHistory::bind_png_copy_qa(service,root,id,&board).map(Arc::new);
                let guard=authority.issue(WebViewGuardOwner::Content { label:"test".into(),plugin_id:id.into(),session_generation:epoch }).unwrap();
                complete_bootstrap(&authority,&guard,&mut Navigation).unwrap();
                let mut panels=host.panels.lock().unwrap();
                let doc=panels.attach(content,epoch,1,1,authority.clone(),guard).unwrap();
                panels.key_receiver(&doc);
                assert!(panels.ready(&doc));
                Endpoint {share:None,host:host.clone(),doc}
            };
            let invoke=|end:&Endpoint,id:&str|->serde_json::Value {
                serde_json::from_slice(&end.message(12,id.as_bytes()).unwrap().1).unwrap()
            };
            let sentinel = b"synthetic prior pasteboard content";
            assert!(board.replace_fixture_png(sentinel));
            let before = board.count();
            let readonly = attach(1,plugin);
            assert_eq!(invoke(&readonly,"1")["error"],"PermissionDenied");
            let revoke = grant_qa_history_copy(service,root,plugin);
            assert_eq!(invoke(&readonly,"1")["error"],"PermissionDenied");
            host.panels.lock().unwrap().close_document(&readonly.doc);
            let current = attach(2,plugin);
            assert_eq!(invoke(&readonly,"1")["error"],"ExpiredPanelSession");
            assert_eq!(invoke(&current,"99")["error"],"RecordNotFound");
            assert_eq!(board.count(),before);
            assert_eq!(board.copied_png().unwrap(),sentinel);
            assert_eq!(invoke(&current,"1"),serde_json::json!({"outcome":"copied"}));
            let first=board.copied_png().unwrap();
            let rgba=image::load_from_memory(&first).unwrap().into_rgba8();
            assert_eq!(rgba.dimensions(),(257,2));
            assert!(rgba.pixels().all(|pixel|pixel.0 == [34,68,17,127]));
            assert!(board.has_single_copy_item());
            assert!(board.appkit_reads_image());
            assert!(board.suppressed_as_feedback());
            assert_eq!(invoke(&current,"2")["outcome"],"copied");
            let second=board.copied_png().unwrap();
            assert_ne!(second,first);
            let after=board.count();
            revoke();
            assert_eq!(invoke(&current,"1")["error"],"PermissionDenied");
            let _retire_other=grant_qa_history_copy(service,root,"com.test.unrelated");
            host.panels.lock().unwrap().close_document(&current.doc);
            let other=attach(3,"com.test.unrelated");
            assert_eq!(invoke(&other,"1")["error"],"RecordNotFound");
            assert_eq!(board.count(),after);
            assert_eq!(board.copied_png().unwrap(),second);
        });
    }

    #[test]
    fn reference_clipboard_panel_lists_fifty_reopened_private_pngs_within_native_reply_limit() {
        use crate::clipboard_history::{seed_panel_png_qa, with_sample_panel_history, PanelHistory};
        let plugin = "com.uipilot.clipboard-history";
        let package = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/public-plugins").join(plugin).join("package").canonicalize().unwrap();
        let host = Arc::new(ManagementState::default());
        let authority = Arc::new(WebViewGuardAuthority::default());
        with_sample_panel_history(plugin, |root, service| {
            seed_panel_png_qa(root,plugin,50);
            let attach = |epoch, id: &str| {
                let mut content = PanelContent::read(&package, false,
                    &PublicPluginHost::current(PublicPlatform::Windows)).unwrap();
                content.plugin_id = id.to_owned();
                content.history = PanelHistory::bind_png_qa(service, root, id).map(Arc::new);
                let guard = authority.issue(WebViewGuardOwner::Content {
                    label: "test".into(), plugin_id:id.into(), session_generation:epoch,
                }).unwrap();
                complete_bootstrap(&authority, &guard, &mut Navigation).unwrap();
                let doc = host.panels.lock().unwrap()
                    .attach(content,epoch,1,1,authority.clone(),guard).unwrap();
                Endpoint {share:None,host:host.clone(),doc}
            };
            let current = attach(1,plugin);
            let reply = current.message(6,b"").unwrap().1;
            assert!(reply.len() < 2*1024*1024);
            let snapshot: serde_json::Value = serde_json::from_slice(&reply).unwrap();
            let rows = snapshot["snapshot"]["entries"].as_array().unwrap();
            assert_eq!(rows.len(),50);
            assert_eq!(snapshot["snapshot"]["revision"],"50");
            for row in rows {
                assert_eq!(row["kind"],"image");
                assert_eq!(row.as_object().unwrap().len(),6);
                assert!(row["previewDataUrl"].as_str().unwrap().len() <= 32*1024+22);
            }
            // An escaped 120-scalar text preview costs less than the per-image budget.
            let mut mixed = snapshot.clone();
            mixed["snapshot"]["entries"][0] = serde_json::json!({
                "kind":"text","id":u64::MAX.to_string(),"capturedAt":"2026-11-24T00:00:00Z",
                "textPreview":"\u{0001}".repeat(120)
            });
            assert_eq!(mixed["snapshot"]["entries"].as_array().unwrap().len(),50);
            assert!(serde_json::to_vec(&mixed).unwrap().len() < 2*1024*1024);
            assert_eq!(rows.last().unwrap(), &serde_json::from_str::<serde_json::Value>(
                include_str!("../../../src/test-fixtures/macos-history-image-summary.json")).unwrap());
            let list = |end:&Endpoint, query:&str|->serde_json::Value {
                serde_json::from_slice(&end.message(6,query.as_bytes()).unwrap().1).unwrap()
            };
            assert_eq!(list(&current,"  ")["snapshot"]["entries"].as_array().unwrap().len(),50);
            assert_eq!(list(&current,"image")["snapshot"]["entries"],serde_json::json!([]));
            assert_eq!(list(&current,&"图".repeat(513))["error"],"InvalidQuery");
            let other = attach(2,"com.test.unrelated");
            assert_eq!(list(&other,"")["snapshot"]["entries"],serde_json::json!([]));
            assert_eq!(list(&current,"")["error"],"ExpiredPanelSession");
            let ungranted = attach(3,"com.test.no-history-grant");
            assert_eq!(list(&ungranted,"")["error"],"PermissionDenied");
        });
    }

    #[test]
    fn reference_clipboard_panel_lists_only_its_granted_document_history() {
        use crate::clipboard_history::{with_sample_panel_history, PanelHistory};
        struct Delivery(std::sync::Mutex<Vec<String>>, std::sync::atomic::AtomicBool);
        impl super::super::panel_document_macos::HistoryPastePort for Delivery {
            fn target(&self)->Option<u64>{Some(17)}
            fn deliver(&self, paste:super::super::panel_document_macos::HistoryPaste){
                if let Some(reply) = paste.publication {
                    if self.1.swap(false, std::sync::atomic::Ordering::AcqRel) {
                        let _ = reply.send(Err("ClipboardWriteFailed"));
                        return;
                    }
                    let _ = reply.send(Ok(()));
                }
                assert_eq!(paste.show,17);
                assert!(paste.lease.valid() && paste.history.current());
                match paste.payload {super::super::panel_document_macos::PastePayload::Text(text)=>self.0.lock().unwrap().push(text),#[cfg(feature="macos-plugin-runtime-acceptance")] _=>panic!("legacy text fixture")}
            }
        }
        let plugin = "com.uipilot.clipboard-history";
        let package = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/public-plugins")
            .join(plugin)
            .join("package")
            .canonicalize()
            .unwrap();
        let host = Arc::new(ManagementState::default());
        let authority = Arc::new(WebViewGuardAuthority::default());
        let delivery=Arc::new(Delivery(Default::default(), Default::default()));
        assert!(host.history_paste.set(delivery.clone()).is_ok());
        with_sample_panel_history(plugin, |root, service| {
            let attach = |epoch, granted| {
                let mut content = PanelContent::read(
                    &package,
                    false,
                    &PublicPluginHost::current(PublicPlatform::Windows),
                )
                .unwrap();
                assert_eq!(content.plugin_id, plugin);
                // Exercise both the legacy routed key and normal content Enter.
                content.history_paste = granted;
                if granted {content.host_keys.push(super::super::manifest::PanelHostKeyDeclaration::Enter);}
                if granted {
                    content.history = Some(Arc::new(
                        PanelHistory::bind(service, root, plugin, false).unwrap(),
                    ));
                }
                let guard = authority
                    .issue(WebViewGuardOwner::Content {
                        label: "test".into(),
                        plugin_id: plugin.into(),
                        session_generation: epoch,
                    })
                    .unwrap();
                complete_bootstrap(&authority, &guard, &mut Navigation).unwrap();
                let doc = host
                    .panels
                    .lock()
                    .unwrap()
                    .attach(content, epoch, 1, 1, authority.clone(), guard)
                    .unwrap();
                Endpoint {
                    share: None,
                    host: host.clone(),
                    doc,
                }
            };
            let list = |end: &Endpoint, query: &str| -> serde_json::Value {
                serde_json::from_slice(&end.message(6, query.as_bytes()).unwrap().1).unwrap()
            };
            let allowed = attach(1, true);
            let summary = list(&allowed, "DISTINGUISHABLE");
            assert_eq!(summary["snapshot"]["revision"], "1");
            let entries = summary["snapshot"]["entries"].as_array().unwrap();
            assert_eq!(entries.len(), 1);
            assert!(entries[0].get("text").is_none());
            assert!(!entries[0]["textPreview"]
                .as_str()
                .unwrap()
                .contains("distinguishable"));
            assert_eq!(
                list(&allowed, "private other")["snapshot"]["entries"],
                serde_json::json!([])
            );
            assert_eq!(list(&allowed, &"字".repeat(513))["error"], "InvalidQuery");
            assert!(host.panels.lock().unwrap().key_receiver(&allowed.doc));
            assert!(host.panels.lock().unwrap().ready(&allowed.doc));
            let ctx = PluginRequestContext {plugin_id:plugin.into(), plugin_generation:1, request_id:"public-request-0000000000000001".into()};
            assert!(host.panels.lock().unwrap().queue_update(&allowed.doc,&ctx,"".into(),PluginInvocationTheme::Dark,
                "2026-11-24T00:00:00Z".into(),serde_json::Value::Null));
            assert!(allowed.message(3,b"take").is_some());
            assert!(allowed.message(4,&serde_json::to_vec(&serde_json::json!({"sessionEpoch":"1","requestId":ctx.request_id})).unwrap()).is_some());
            let payload=serde_json::to_vec(&serde_json::json!({"id":entries[0]["id"],"routeSequence":"1"})).unwrap();
            let reply=|op, input:&[u8]|->serde_json::Value{serde_json::from_slice(&allowed.message(op,input).unwrap().1).unwrap()};
            assert_eq!(reply(42,&payload)["error"],"ExpiredPanelSession");
            let enter=serde_json::from_value(serde_json::json!({"clientSequence":1,"declaration":"Enter","key":"Enter",
                "ctrlKey":false,"metaKey":false,"shiftKey":false,"altKey":false})).unwrap();
            assert!(host.panels.lock().unwrap().queue_key(&allowed.doc,enter).is_some());
            assert!(allowed.message(10,b"keys.take").is_some());
            assert_eq!(reply(42,br#"{"id":"999","routeSequence":"1"}"#)["error"],"RecordNotFound");
            assert_eq!(reply(42,&payload)["outcome"],"admitted");
            assert_eq!(reply(42,&payload)["error"],"ExpiredPanelSession");
            assert!(delivery.0.lock().unwrap().is_empty());
            assert!(reply(43,b"1").is_null());
            assert_eq!(delivery.0.lock().unwrap().as_slice(),[format!("{} distinguishable match","sample ".repeat(100))]);
            assert_eq!(reply(43,b"1")["error"],"ExpiredPanelSession");
            assert!(host.panels.lock().unwrap().finish_key(&allowed.doc,&ctx.request_id,"1"));
            let selected=serde_json::to_vec(&serde_json::json!({"requestId":ctx.request_id,"id":entries[0]["id"]})).unwrap();
            assert_eq!(reply(44,&selected)["error"],"ExpiredPanelSession");
            assert_eq!(reply(45,b""),true);
            assert_eq!(reply(44,br#"{"requestId":"old","id":"1"}"#)["error"],"ExpiredPanelSession");
            assert_eq!(reply(42,br#"{"id":"1","routeSequence":"2"}"#)["error"],"ExpiredPanelSession");
            let admitted=reply(44,&selected);
            assert_eq!(admitted,serde_json::json!({"outcome":"admitted","sequence":"2"}));
            assert_eq!(reply(44,&selected)["error"],"ExpiredPanelSession");
            delivery.1.store(true, std::sync::atomic::Ordering::Release);
            assert_eq!(reply(43,b"2")["error"],"ClipboardWriteFailed");
            assert_eq!(delivery.0.lock().unwrap().len(),1);
            assert_eq!(reply(45,b""),true);
            assert_eq!(reply(44,&selected)["sequence"],"3");
            assert!(reply(43,b"3").is_null());
            assert_eq!(delivery.0.lock().unwrap().len(),2);
            assert_eq!(reply(43,b"2")["error"],"ExpiredPanelSession");
            assert_eq!(reply(45,b""),true);
            host.panels.lock().unwrap().content_enter(&allowed.doc,false);
            assert_eq!(reply(44,&selected)["error"],"ExpiredPanelSession");
            let (queued, old_doc) = host.panels.lock().unwrap().mutable_history(&allowed.doc).unwrap();
            host.panels.lock().unwrap().close_document(&allowed.doc);
            let replacement = attach(3, true);
            assert_eq!(queued.mutate(&old_doc, None), Err(crate::clipboard_history::ClipboardHistoryBridgeError::ExpiredPanelSession));
            assert_eq!(list(&replacement, "")["snapshot"]["revision"], "1");
            let denied = attach(2, false);
            assert_eq!(list(&allowed, "")["error"], "ExpiredPanelSession");
            assert_eq!(list(&denied, "")["error"], "PermissionDenied");
        });
    }
}

#[cfg(all(test, feature = "macos-plugin-runtime-acceptance"))]
#[path = "cef_templates_action_tests.rs"]
mod cef_templates_action_tests;

#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
#[path="cef_launcher_panel_macos.rs"]
pub(crate) mod cef_launcher;
