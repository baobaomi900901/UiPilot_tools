//! Private native document state. Plugin input cannot construct a callback identity.
//! No native WK bootstrap may attach here until it can enforce the media contract.
use super::{
    package_macos::PanelContent,
    package_rules::canonical_relative_path,
    request_contract::{PluginInvocationTheme, PluginPanelUpdate, PluginRequestContext},
    share_macos::Document,
    webview_audio_guard::{WebViewGuardAuthority, WebViewGuardHandle},
};
use std::sync::Arc;
use tauri::http::Response;

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src data:; connect-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; worker-src 'none'; base-uri 'none'; form-action 'none'";

enum UpdateState {
    Waiting,
    Queued(PluginPanelUpdate),
    Delivered(String),
    Acknowledged(String),
}

struct Attached {
    content: PanelContent,
    identity: Document,
    authority: Arc<WebViewGuardAuthority>,
    guard: WebViewGuardHandle,
    epoch: u64,
    generation: u64,
    revision: u64,
    ready: bool,
    update: UpdateState,
}

#[derive(Default)]
pub(super) struct PanelDocuments {
    active: Option<Attached>,
}

impl PanelDocuments {
    pub(super) fn attach(
        &mut self,
        content: PanelContent,
        epoch: u64,
        generation: u64,
        revision: u64,
        authority: Arc<WebViewGuardAuthority>,
        guard: WebViewGuardHandle,
    ) -> Option<Document> {
        if !authority.guarded_content(&guard, &content.plugin_id, epoch) {
            return None;
        }
        if self.active.as_ref().is_some_and(|doc| doc.guard == guard) {
            return None;
        }
        self.close();
        let identity = Document::attached(content.plugin_id.clone(), "default".into(), epoch);
        self.active = Some(Attached {
            content,
            identity: identity.clone(),
            ready: false,
            update: UpdateState::Waiting,
            guard,
            authority,
            epoch,
            generation,
            revision,
        });
        Some(identity)
    }

    pub(super) fn inventory_changed(&mut self, revision: u64) {
        if self
            .active
            .as_ref()
            .is_some_and(|doc| doc.revision != revision)
        {
            self.close();
        }
    }

    pub(super) fn close(&mut self) {
        if let Some(doc) = self.active.take() {
            doc.authority.revoke(&doc.guard);
        }
    }

    fn current(&self, caller: &Document) -> bool {
        self.active.as_ref().is_some_and(|doc| {
            doc.identity.same(caller)
                && doc
                    .authority
                    .guarded_content(&doc.guard, &doc.content.plugin_id, doc.epoch)
        })
    }

    pub(super) fn history(&self, caller: &Document) -> Result<Arc<crate::clipboard_history::PanelHistory>, crate::clipboard_history::ClipboardHistoryBridgeError> {
        use crate::clipboard_history::ClipboardHistoryBridgeError as Error;
        if !self.current(caller) { return Err(Error::ExpiredPanelSession); }
        self.active.as_ref().and_then(|doc| doc.content.history.clone()).filter(|scope| scope.current()).ok_or(Error::PermissionDenied)
    }
    pub(super) fn close_document(&mut self, doc: &Document) {
        if self.active.as_ref().is_some_and(|current| current.identity.same(doc)) { self.close(); }
    }
    pub(super) fn guarded_entry(&self, doc: &Document, proof: &WebViewGuardHandle) -> Option<&str> {
        let attached = self.active.as_ref()?;
        if attached.guard != *proof || !Arc::ptr_eq(&attached.guard.instance(), &proof.instance()) { return None; }
        self.attached_entry(doc)
    }
    pub(super) fn attached_entry(&self, doc: &Document) -> Option<&str> {
        if !self.current(doc) { return None; }
        Some(&self.active.as_ref()?.content.entry)
    }
    pub(super) fn ready(&mut self, caller: &Document) -> bool {
        if !self.current(caller) {
            return false;
        }
        let Some(doc) = self.active.as_mut() else {
            return false;
        };
        !std::mem::replace(&mut doc.ready, true)
    }

    pub(super) fn queue_update(
        &mut self,
        target: &Document,
        context: &PluginRequestContext,
        input: String,
        theme: PluginInvocationTheme,
        invoked_at: String,
        data: serde_json::Value,
    ) -> bool {
        if !self.current(target)
            || !context.valid_shape()
            || !super::content_json::valid_json(&data)
        {
            return false;
        }
        let Some(doc) = self.active.as_mut() else {
            return false;
        };
        if context.plugin_id != doc.content.plugin_id || context.plugin_generation != doc.generation
        {
            return false;
        }
        doc.update = UpdateState::Queued(PluginPanelUpdate {
            request_id: context.request_id.clone(),
            input,
            platform: "macos",
            theme,
            invoked_at,
            session_epoch: doc.epoch.to_string(),
            data,
        });
        true
    }

    /// Called from the native callback for this document, never from a global event bus.
    pub(super) fn take_update(&mut self, caller: &Document) -> Option<PluginPanelUpdate> {
        if !self.current(caller) {
            return None;
        }
        let doc = self.active.as_mut()?;
        if !doc.ready || !matches!(doc.update, UpdateState::Queued(_)) {
            return None;
        }
        let UpdateState::Queued(value) = std::mem::replace(&mut doc.update, UpdateState::Waiting)
        else {
            return None;
        };
        doc.update = UpdateState::Delivered(value.request_id.clone());
        Some(value)
    }

    pub(super) fn acknowledge(&mut self, caller: &Document, epoch: &str, request: &str) -> bool {
        if !self.current(caller) {
            return false;
        }
        let Some(doc) = self.active.as_mut() else {
            return false;
        };
        if doc.epoch.to_string() != epoch
            || !matches!(&doc.update, UpdateState::Delivered(id) if id == request)
        {
            return false;
        }
        doc.update = UpdateState::Acknowledged(request.to_owned());
        true
    }

    pub(super) fn settled(&self, caller: &Document, request: &str) -> bool {
        self.current(caller)
            && self.active.as_ref().is_some_and(
                |doc| matches!(&doc.update, UpdateState::Acknowledged(id) if id == request),
            )
    }

    // Path is an already-decoded relative package path supplied by the native handler.
    pub(super) fn resource(&self, caller: &Document, path: &str) -> Option<Response<Vec<u8>>> {
        if !self.current(caller) {
            return None;
        }
        let doc = self.active.as_ref()?;
        let (mime, bytes) = doc.content.resource(&canonical_relative_path(path).ok()?)?;
        Response::builder()
            .header("content-type", mime)
            .header("content-security-policy", CSP)
            .header("cache-control", "no-store")
            .header("x-content-type-options", "nosniff")
            .body(bytes.to_vec())
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::{PublicPlatform, PublicPluginHost};
    use crate::public_plugins::webview_audio_guard::{
        complete_bootstrap, NativeNavigation, WebViewGuardError, WebViewGuardOwner,
    };

    struct SyntheticNavigation;
    impl NativeNavigation for SyntheticNavigation {
        fn navigate(&mut self) -> Result<(), WebViewGuardError> {
            Ok(())
        }
    }
    fn content() -> PanelContent {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/public-plugins/com.uipilot.demo-panel/package")
            .canonicalize()
            .unwrap();
        PanelContent::read(
            &path,
            false,
            &PublicPluginHost::current(PublicPlatform::Windows),
        )
        .unwrap()
    }
    #[test]
    fn document_resources_follow_the_native_instance_guard_and_inventory() {
        let mut panels = PanelDocuments::default();
        let auth = Arc::new(WebViewGuardAuthority::default());
        let owner = |epoch| WebViewGuardOwner::Content {
            label: "test-panel".into(),
            plugin_id: "com.uipilot.demo-panel".into(),
            session_generation: epoch,
        };
        let first = auth.issue(owner(1)).unwrap();
        assert!(panels
            .attach(content(), 1, 3, 4, auth.clone(), first.clone())
            .is_none());
        complete_bootstrap(&auth, &first, &mut SyntheticNavigation).unwrap();
        let doc = panels
            .attach(content(), 1, 3, 4, auth.clone(), first.clone())
            .unwrap();
        let file = panels.resource(&doc, "dist/panel.html").unwrap();
        assert_eq!(file.headers()["content-security-policy"], CSP);
        assert_eq!(file.headers()["content-type"], "text/html");
        assert!(panels.resource(&doc, "dist/runtime.js").is_none());
        let guessed = Document::attached("com.uipilot.demo-panel".into(), "default".into(), 1);
        assert!(panels.resource(&guessed, "dist/panel.html").is_none());
        assert!(panels
            .attach(content(), 1, 3, 4, auth.clone(), first.clone())
            .is_none());
        let ctx = |suffix| PluginRequestContext {
            plugin_id: "com.uipilot.demo-panel".into(),
            plugin_generation: 3,
            request_id: format!("public-request-{suffix:016x}"),
        };
        let enqueue = |panels: &mut PanelDocuments, id| {
            panels.queue_update(
                &doc,
                &ctx(id),
                "测试".into(),
                PluginInvocationTheme::Light,
                "2026-11-24T00:00:00Z".into(),
                serde_json::json!({"selection":"synthetic"}),
            )
        };
        assert!(enqueue(&mut panels, 1));
        assert!(panels.take_update(&doc).is_none());
        assert!(!panels.ready(&guessed));
        assert!(panels.ready(&doc));
        assert!(!panels.ready(&doc));
        assert!(panels.take_update(&guessed).is_none());
        let first_update = panels.take_update(&doc).unwrap();
        assert_eq!(
            serde_json::to_value(&first_update).unwrap()["sessionEpoch"],
            "1"
        );
        assert!(panels.take_update(&doc).is_none());
        assert!(enqueue(&mut panels, 2));
        assert!(!panels.acknowledge(&doc, "1", &first_update.request_id));
        let latest = panels.take_update(&doc).unwrap();
        assert!(!panels.acknowledge(&guessed, "1", &latest.request_id));
        assert!(!panels.acknowledge(&doc, "2", &latest.request_id));
        assert!(panels.acknowledge(&doc, "1", &latest.request_id));
        assert!(panels.settled(&doc, &latest.request_id));
        assert!(!panels.acknowledge(&doc, "1", &latest.request_id));
        auth.observe_instance_unmuted(&first.instance());
        assert!(panels.resource(&doc, "dist/panel.html").is_none());
        assert!(!panels.settled(&doc, &latest.request_id));
        let next = auth.issue(owner(2)).unwrap();
        complete_bootstrap(&auth, &next, &mut SyntheticNavigation).unwrap();
        let second = panels
            .attach(content(), 2, 3, 4, auth.clone(), next)
            .unwrap();
        assert!(panels.resource(&doc, "dist/panel.html").is_none());
        panels.inventory_changed(4);
        assert!(panels.resource(&second, "dist/panel.js").is_some());
        panels.inventory_changed(5);
        assert!(panels.resource(&second, "dist/panel.js").is_none());
    }
}
