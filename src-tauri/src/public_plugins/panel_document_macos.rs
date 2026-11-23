//! Private native document state. Plugin input cannot construct a callback identity.
//! No native WK bootstrap may attach here until it can enforce the media contract.
use super::{
    package_macos::PanelContent,
    package_rules::canonical_relative_path,
    share_macos::Document,
    webview_audio_guard::{WebViewGuardAuthority, WebViewGuardHandle},
};
use std::sync::Arc;
use tauri::http::Response;

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src data:; connect-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; worker-src 'none'; base-uri 'none'; form-action 'none'";

struct Attached {
    content: PanelContent,
    identity: Document,
    authority: Arc<WebViewGuardAuthority>,
    guard: WebViewGuardHandle,
    epoch: u64,
    revision: u64,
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
            guard,
            authority,
            epoch,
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

    // Path is an already-decoded relative package path supplied by the native handler.
    pub(super) fn resource(&self, caller: &Document, path: &str) -> Option<Response<Vec<u8>>> {
        let doc = self.active.as_ref()?;
        if !doc.identity.same(caller)
            || !doc
                .authority
                .guarded_content(&doc.guard, &doc.content.plugin_id, doc.epoch)
        {
            return None;
        }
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
            .attach(content(), 1, 4, auth.clone(), first.clone())
            .is_none());
        complete_bootstrap(&auth, &first, &mut SyntheticNavigation).unwrap();
        let doc = panels
            .attach(content(), 1, 4, auth.clone(), first.clone())
            .unwrap();
        let file = panels.resource(&doc, "dist/panel.html").unwrap();
        assert_eq!(file.headers()["content-security-policy"], CSP);
        assert_eq!(file.headers()["content-type"], "text/html");
        assert!(panels.resource(&doc, "dist/runtime.js").is_none());
        let guessed = Document::attached("com.uipilot.demo-panel".into(), "default".into(), 1);
        assert!(panels.resource(&guessed, "dist/panel.html").is_none());
        assert!(panels
            .attach(content(), 1, 4, auth.clone(), first.clone())
            .is_none());
        auth.observe_instance_unmuted(&first.instance());
        assert!(panels.resource(&doc, "dist/panel.html").is_none());
        let next = auth.issue(owner(2)).unwrap();
        complete_bootstrap(&auth, &next, &mut SyntheticNavigation).unwrap();
        let second = panels.attach(content(), 2, 4, auth.clone(), next).unwrap();
        assert!(panels.resource(&doc, "dist/panel.html").is_none());
        panels.inventory_changed(4);
        assert!(panels.resource(&second, "dist/panel.js").is_some());
        panels.inventory_changed(5);
        assert!(panels.resource(&second, "dist/panel.js").is_none());
    }
}
