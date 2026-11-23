//! Main-thread WK transport for the candidate. A media proof constructor is
//! intentionally absent until native mute, readback and observation are verified.
use super::{management_macos::ManagementState, share_macos::Document};
use objc2::MainThreadMarker;
use serde::Deserialize;
use std::{ffi::c_void, panic::AssertUnwindSafe, ptr::NonNull, rc::Rc, sync::Arc};

const SCRIPT: &[u8] = include_bytes!("../../macos-plugin-panel/bootstrap.js");
type Receive = unsafe extern "C" fn(*mut c_void, u32, *const u8, usize);
type Dispatch =
    unsafe extern "C" fn(*mut c_void, u32, *const u8, usize, *mut c_void, Option<Receive>) -> bool;
extern "C" {
    fn uipilot_panel_create(script: *const u8, count: usize) -> *mut c_void;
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
        if op == 7 {
            let result = self.host.history_scope(&self.doc).err().map(|e| e.code());
            return Some((1, serde_json::to_vec(&result).ok()?));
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
            5 => {
                panels.close_document(&self.doc);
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
        if context.is_null() || len > 2048 || (len > 0 && bytes.is_null()) {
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
        let port = NonNull::new(unsafe { uipilot_panel_create(SCRIPT.as_ptr(), SCRIPT.len()) })?;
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
        assert!(active.message(2, b"ready").is_some());
        assert_eq!(active.message(3, b"take").unwrap().1, b"null");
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
                    content.history =
                        Some(Arc::new(PanelHistory::bind(service, root, plugin).unwrap()));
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
