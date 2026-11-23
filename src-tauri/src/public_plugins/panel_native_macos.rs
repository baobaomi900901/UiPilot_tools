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
        .replace("/*__PANEL_CONTEXT_ACTIONS__*/", &shared)
}
type Receive = unsafe extern "C" fn(*mut c_void, u32, *const u8, usize);
type Dispatch =
    unsafe extern "C" fn(*mut c_void, u32, *const u8, usize, *mut c_void, Option<Receive>) -> bool;
extern "C" {
    fn uipilot_panel_create(script: *const u8, count: usize) -> *mut c_void;
    fn uipilot_panel_choose_receiver(port: *mut c_void, bytes: *const u8, len: usize, context: *mut c_void, complete: unsafe extern "C" fn(*mut c_void, i32)) -> bool;
    fn uipilot_panel_image_changed(port: *mut c_void);
    fn uipilot_panel_share_snapshot(port: *mut c_void, request: *const u8, len: usize, context: *mut c_void, complete: unsafe extern "C" fn(*mut c_void, *const u8, usize)) -> bool;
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
    fn uipilot_panel_history_changed(signal: *mut c_void);
    fn uipilot_panel_close(port: *mut c_void);
}

pub(super) struct NativeMediaProof {
    // A future audited native implementation must own the exact WK instance.
    view: NonNull<c_void>,
    instance: std::rc::Weak<()>,
    guard: super::webview_audio_guard::WebViewGuardHandle,
}
struct Endpoint {
    host: Arc<ManagementState>,
    doc: Document,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Ack {
    session_epoch: String,
    request_id: String,
}

impl Endpoint {
    fn message(&self, op: u32, bytes: &[u8]) -> Option<(u32, Vec<u8>)> {
        // The native transport executes HISTORY_LIST on a bounded worker and
        // rechecks HISTORY_CURRENT on the main thread before resolving the promise.
        if op == 6 {
            let query = std::str::from_utf8(bytes).ok()?;
            let result = match self.host.panel_history(&self.doc, query) {
                Ok(snapshot) => serde_json::json!({"snapshot":snapshot}),
                Err(error) => serde_json::json!({"error":error.code()}),
            };
            return Some((1, serde_json::to_vec(&result).ok()?));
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
                    match history.copy(id, &current) {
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
        if op == 22 {
            let result = self.host.panel_runtime.get().and_then(std::sync::Weak::upgrade)
                .ok_or("PanelRequestUnavailableError").and_then(|runtime| {
                    let input = serde_json::from_slice(bytes).map_err(|_|"InvalidPanelRequestError")?;
                    runtime.panel_action(&self.doc,input)
                });
            let reply = match result { Ok(data) => serde_json::json!({"data":data}), Err(error) => serde_json::json!({"error":error}) };
            return Some((1,serde_json::to_vec(&reply).ok()?));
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
            10 if bytes == b"keys.take" && panels.attached_entry(&self.doc).is_some() => {
                Some((1, serde_json::to_vec(&panels.take_key(&self.doc)).ok()?))
            }
            21 => Some((1,serde_json::to_vec(&(panels.action_enabled(&self.doc) &&
                self.host.panel_runtime.get().and_then(std::sync::Weak::upgrade).is_some_and(|r|r.available()))).ok()?)),
            23 => {
                #[derive(Deserialize)]
                #[serde(rename_all="camelCase",deny_unknown_fields)]
                struct Scope {request_id:String,image_id:Option<String>}
                let scope: Scope = serde_json::from_slice(bytes).ok()?;
                let current = panels.settled(&self.doc,&scope.request_id) && scope.image_id.is_none_or(|id|
                    panels.images(&self.doc).is_some_and(|images| images.matches(&id)));
                Some((1,serde_json::to_vec(&current).ok()?))
            }
            18 => Some((1, serde_json::to_vec(&panels.images(&self.doc).map(|images| images.owner.clone())).ok()?)),
            19 => Some((1, serde_json::to_vec(&panels.images(&self.doc)?.event()?).ok()?)),
            17 => {
                let request = std::str::from_utf8(bytes).ok()?;
                let revision = panels.receiver_revision(&self.doc)?;
                if !panels.settled(&self.doc, request) { return None; }
                self.host.shares.lock().ok()?.ready_failed(revision, &self.doc, request);
                Some((1, b"true".to_vec()))
            }
            16 => Some((1, serde_json::to_vec(&panels.can_share(&self.doc)).ok()?)),
            13 => Some((1, serde_json::to_vec(&panels.receiver_revision(&self.doc).is_some()).ok()?)),
            14 => {
                let request = std::str::from_utf8(bytes).ok()?;
                let revision = panels.receiver_revision(&self.doc)?;
                if !panels.settled(&self.doc, request) { return None; }
                let delivery = self.host.shares.lock().ok()?.claim_settled(revision, &self.doc, request, std::time::Instant::now());
                Some((1, serde_json::to_vec(&delivery).ok()?))
            }
            15 => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Received { request_id: String, transfer_id: String, accepted: bool }
                let input: Received = serde_json::from_slice(bytes).ok()?;
                let revision = panels.receiver_revision(&self.doc)?;
                if !panels.settled(&self.doc, &input.request_id) { return None; }
                let id = input.transfer_id.parse::<u64>().ok()?;
                if id.to_string() != input.transfer_id { return None; }
                self.host.shares.lock().ok()?.received(id, revision, &self.doc, &input.request_id, input.accepted, std::time::Instant::now())?;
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
unsafe extern "C" fn dispatch(
    context: *mut c_void,
    op: u32,
    bytes: *const u8,
    len: usize,
    target: *mut c_void,
    receive: Option<Receive>,
) -> bool {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        if context.is_null()
            || len > match op { 11 => 4096, 22 => 65_792, _ => 2048 }
            || (len > 0 && bytes.is_null())
        {
            return false;
        }
        // Main-thread callbacks borrow the port owner. Background reads hold their own retained Arc.
        let endpoint = unsafe { &*context.cast::<Endpoint>() };
        let input = if len == 0 {
            &[][..]
        } else {
            unsafe { std::slice::from_raw_parts(bytes, len) }
        };
        let Some((mime, result)) = endpoint.message(op, input) else {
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

unsafe extern "C" fn retain_endpoint(context: *mut c_void) {
    unsafe {
        Arc::increment_strong_count(context.cast::<Endpoint>());
    }
}
unsafe extern "C" fn release_endpoint(context: *mut c_void) {
    unsafe {
        Arc::decrement_strong_count(context.cast::<Endpoint>());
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
    pub(super) fn open(
        &mut self,
        host: Arc<ManagementState>,
        doc: Document,
        proof: &NativeMediaProof,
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
        let endpoint = self.endpoint.insert(Arc::new(Endpoint { host, doc }));
        let opened = unsafe {
            uipilot_panel_open(
                self.port.as_ptr(),
                Arc::as_ptr(endpoint).cast_mut().cast(),
                dispatch,
                retain_endpoint,
                release_endpoint,
                entry.as_ptr(),
                entry.len(),
            )
        };
        if opened {
            if let Ok(history) = endpoint.host.history_scope(&endpoint.doc) {
                if let Some(signal) =
                    NonNull::new(unsafe { uipilot_panel_history_signal(self.port.as_ptr()) })
                {
                    let signal = HistorySignal(signal);
                    let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || signal.notify());
                    history.watch(&wake);
                    self.history_wake = Some(wake);
                }
            }
        }
        opened
    }
    /// Called by the trusted chooser controller on an explicit share action.
    /// No page-to-host message initiates a transfer.
    pub(super) async fn choose_share(&self, root: std::path::PathBuf) -> Option<super::share_macos::Opening> {
        type Response = tokio::sync::oneshot::Sender<Option<super::share_macos::Payload>>;
        unsafe extern "C" fn complete(context: *mut c_void, bytes: *const u8, len: usize) {
            let sender = unsafe { Box::from_raw(context.cast::<Response>()) };
            let value = if bytes.is_null() || len > 65536 { None } else {
                serde_json::from_slice(unsafe { std::slice::from_raw_parts(bytes, len) }).ok()
            };
            let _ = sender.send(value);
        }
        let endpoint = self.endpoint.as_ref()?;
        let host = endpoint.host.clone();
        let doc = endpoint.doc.clone();
        let epoch = host.epoch().ok()?;
        let request = host.panels.lock().ok()?.share_request(&doc)?.to_owned();
        let (sender, reply) = tokio::sync::oneshot::channel::<Option<super::share_macos::Payload>>();
        let context = Box::into_raw(Box::new(sender));
        if !unsafe { uipilot_panel_share_snapshot(self.port.as_ptr(), request.as_ptr(), request.len(), context.cast(), complete) } {
            drop(unsafe { Box::from_raw(context) });
            return None;
        }
        let payload = tokio::time::timeout(std::time::Duration::from_secs(2), reply).await.ok()?.ok()??;
        struct Selection {
            host: Arc<ManagementState>,
            source: Document,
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
            let (root, epoch, doc, request) = (root.clone(), epoch.clone(), doc.clone(), request.clone());
            tauri::async_runtime::spawn_blocking(move || {
                let choice = host.begin_document_share(&root, &epoch, &doc, &request, payload).ok()?;
                Some(Selection { host, source:doc, choice })
            }).await.ok()??
        };
        unsafe extern "C" fn selected(context: *mut c_void, row: i32) {
            let sender = unsafe { Box::from_raw(context.cast::<tokio::sync::oneshot::Sender<i32>>()) };
            let _ = sender.send(row);
        }
        let json = serde_json::to_vec(&selection.choice).ok()?;
        let (sender, reply) = tokio::sync::oneshot::channel::<i32>();
        let context = Box::into_raw(Box::new(sender));
        if !unsafe { uipilot_panel_choose_receiver(self.port.as_ptr(), json.as_ptr(), json.len(), context.cast(), selected) } {
            drop(unsafe { Box::from_raw(context) });
            return None;
        }
        let index = usize::try_from(reply.await.ok()?).ok()?;
        tauri::async_runtime::spawn_blocking(move || {
            let (plugin, receiver) = selection.choice.receiver(index)?;
            selection.host.select_share_receiver(&root, &epoch, selection.choice.id(), &doc, &request, plugin, receiver).ok()
        }).await.ok()?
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
    pub(super) fn replace_image(&self, image: crate::macos_launcher_image_session::ConfirmedImage) -> bool {
        let Some(endpoint) = &self.endpoint else { return false };
        let Some(images) = endpoint.host.panels.lock().ok().and_then(|panels| panels.images(&endpoint.doc)) else { return false };
        if images.replace(Some(image)).is_none() { return false; }
        unsafe { uipilot_panel_image_changed(self.port.as_ptr()); }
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
    fn reference_clipboard_panel_lists_only_its_granted_document_history() {
        use crate::clipboard_history::{with_sample_panel_history, PanelHistory};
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
            let attach = |epoch, granted| {
                let mut content = PanelContent::read(
                    &package,
                    false,
                    &PublicPluginHost::current(PublicPlatform::Windows),
                )
                .unwrap();
                assert_eq!(content.plugin_id, plugin);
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
            let denied = attach(2, false);
            assert_eq!(list(&allowed, "")["error"], "ExpiredPanelSession");
            assert_eq!(list(&denied, "")["error"], "PermissionDenied");
        });
    }
}
