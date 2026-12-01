//! Main-launcher image ownership. Only the derived preview crosses the WebView boundary.
use super::macos_launcher_image::{ImportError, Snapshot};
use crate::public_plugins::{PluginImageInput, PluginRequestContext};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, Weak,
};
use tauri::{Manager, WebviewWindow};

#[derive(Default)]
pub(crate) struct Images(Mutex<State>);
#[derive(Default)]
struct State {
    owner: Option<String>,
    sequence: u64,
    displayed: Option<(String, OwnedImage)>,
    staged: Option<(String, OwnedImage)>,
    panel_import: u64,
}

type Retire = crate::credentials::macos::Retire;

struct OwnedImage {
    snapshot: Arc<Snapshot>,
    live: Arc<AtomicBool>,
    users: Vec<Weak<dyn Fn() + Send + Sync>>,
}
impl OwnedImage {
    fn retire(self, callbacks: &mut Vec<Retire>) {
        self.live.store(false, Ordering::Release);
        callbacks.extend(self.users.into_iter().filter_map(|entry| entry.upgrade()));
    }
}
fn retire(slot: Option<(String, OwnedImage)>, callbacks: &mut Vec<Retire>) {
    if let Some((_, image)) = slot {
        image.retire(callbacks);
    }
}
/// The SDK descriptor contains a request-scoped opaque ID. The renderer's preview ID never leaves the host.
pub(crate) struct OcrImage {
    image: Weak<Snapshot>,
    live: Arc<AtomicBool>,
    owner: PluginRequestContext,
    pub(crate) descriptor: PluginImageInput,
    request_live: AtomicBool,
    claimed: AtomicBool,
}
impl OcrImage {
    pub(crate) fn retire(&self) {
        self.request_live.store(false, Ordering::Release);
    }
    pub(crate) fn claim(
        &self,
        plugin: &str,
        generation: u64,
        request: &str,
        id: &str,
    ) -> Result<(), &'static str> {
        if self.descriptor.id != id
            || self.owner.plugin_id != plugin
            || self.owner.plugin_generation != generation
            || self.owner.request_id != request
            || !self.current()
        {
            return Err("expiredRequest");
        }
        if self.claimed.swap(true, Ordering::AcqRel) {
            return Err("serviceAlreadyUsed");
        }
        Ok(())
    }
    pub(crate) fn original(&self) -> Result<Vec<u8>, &'static str> {
        self.image
            .upgrade()
            .filter(|_| self.current())
            .map(|image| image.original.clone())
            .ok_or("expiredRequest")
    }
    pub(crate) fn current(&self) -> bool {
        self.live.load(Ordering::Acquire)
            && self.request_live.load(Ordering::Acquire)
            && self.image.strong_count() > 0
    }
}
impl Images {
    pub(crate) fn confirmed(&self, owner: &str, id: &str) -> Option<ConfirmedImage> {
        let state = self.0.lock().ok()?;
        if state.owner.as_deref() != Some(owner) { return None; }
        let (_, image) = state.displayed.as_ref().filter(|(shown,_)| shown == id)?;
        Some(ConfirmedImage(image.snapshot.clone()))
    }

    pub(crate) fn bind_ocr(
        &self,
        owner: &str,
        id: &str,
        context: &PluginRequestContext,
        retire: &Retire,
    ) -> Result<OcrImage, &'static str> {
        if !context.valid_shape() {
            return Err("expiredRequest");
        }
        let mut nonce = [0u8; 16];
        if unsafe { libc::getentropy(nonce.as_mut_ptr().cast(), nonce.len()) } != 0 {
            return Err("imageUnavailable");
        }
        let reference = format!("request-image-{:032x}", u128::from_be_bytes(nonce));
        let mut state = self.0.lock().map_err(|_| "expiredRequest")?;
        if state.owner.as_deref() != Some(owner) {
            return Err("expiredRequest");
        }
        let (_, image) = state
            .displayed
            .as_mut()
            .filter(|(shown, _)| shown == id)
            .ok_or("expiredRequest")?;
        image.users.retain(|user| user.strong_count() > 0);
        image.users.push(Arc::downgrade(retire));
        Ok(OcrImage {
            image: Arc::downgrade(&image.snapshot),
            live: image.live.clone(),
            owner: context.clone(),
            descriptor: PluginImageInput {
                id: reference,
                mime_type: "image/png".into(),
                width: image.snapshot.width,
                height: image.snapshot.height,
                byte_length: image.snapshot.original.len(),
            },
            request_live: true.into(),
            claimed: false.into(),
        })
    }

    #[cfg(test)]
    pub(crate) fn synthetic_display(&self, owner: u64) -> String {
        self.reset(Some(owner));
        let owner = owner.to_string();
        self.reserve(&owner, 1, None).unwrap();
        let image = crate::macos_launcher_image::normalize(include_bytes!("../../examples/public-plugins/com.uipilot.demo-panel/package/icon.png"), image::ImageFormat::Png).unwrap();
        let preview = self.finish(&owner, 1, image).unwrap();
        self.confirm(&owner, 1).unwrap();
        preview.id
    }

    pub(crate) fn reset(&self, owner: Option<u64>) {
        let mut callbacks = Vec::new();
        {
            let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
            retire(state.displayed.take(), &mut callbacks);
            retire(state.staged.take(), &mut callbacks);
            *state = State {
                owner: owner.map(|id| id.to_string()),
                ..Default::default()
            };
        }
        for callback in callbacks {
            callback();
        }
    }

    fn reserve(
        &self,
        owner: &str,
        sequence: u64,
        displayed: Option<&str>,
    ) -> Result<(), &'static str> {
        let mut callbacks = Vec::new();
        let mut state = self.0.lock().map_err(|_| "imageUnavailable")?;
        if state.owner.as_deref() != Some(owner) || sequence <= state.sequence {
            return Err("expiredImage");
        }
        if let Some(id) = displayed {
            if state.staged.as_ref().is_some_and(|x| x.0 == id) {
                retire(state.displayed.take(), &mut callbacks);
                state.displayed = state.staged.take();
            } else if !state.displayed.as_ref().is_some_and(|x| x.0 == id) {
                return Err("expiredImage");
            }
        } else {
            retire(state.displayed.take(), &mut callbacks);
        }
        retire(state.staged.take(), &mut callbacks);
        state.sequence = sequence;
        drop(state);
        for callback in callbacks {
            callback();
        }
        Ok(())
    }

    fn confirm(&self, owner: &str, sequence: u64) -> Result<(), &'static str> {
        let mut callbacks = Vec::new();
        let mut state = self.0.lock().map_err(|_| "imageUnavailable")?;
        if state.owner.as_deref() != Some(owner) || sequence != state.sequence {
            return Err("expiredImage");
        }
        let id = format!("launcher-image-{owner}-{sequence}");
        if state.staged.as_ref().is_some_and(|x| x.0 == id) {
            retire(state.displayed.take(), &mut callbacks);
            state.displayed = state.staged.take();
        }
        let current = state.displayed.as_ref().is_some_and(|x| x.0 == id);
        drop(state);
        for callback in callbacks {
            callback();
        }
        if current {
            Ok(())
        } else {
            Err("expiredImage")
        }
    }

    fn finish(&self, owner: &str, sequence: u64, image: Snapshot) -> Result<Preview, &'static str> {
        let mut state = self.0.lock().map_err(|_| "imageUnavailable")?;
        if state.owner.as_deref() != Some(owner) || sequence != state.sequence {
            return Err("expiredImage");
        }
        let preview = Preview::new(format!("launcher-image-{owner}-{sequence}"), &image);
        if state.staged.is_some() {
            return Err("expiredImage");
        }
        state.staged = Some((
            preview.id.clone(),
            OwnedImage {
                snapshot: Arc::new(image),
                live: Arc::new(true.into()),
                users: Vec::new(),
            },
        ));
        Ok(preview)
    }
}

pub(crate) struct ConfirmedImage(Arc<Snapshot>);

/// A Panel retains the exact normalized original and its paired preview after the launcher closes.
pub(crate) struct PanelImages {
    pub(crate) images: Images,
    pub(crate) owner: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PanelImageEvent {
    session_epoch: String,
    revision: String,
    image: Option<Preview>,
}
impl PanelImages {
    pub(crate) fn new(epoch: u64) -> Self {
        let images = Images::default();
        images.reset(Some(epoch));
        images.0.lock().unwrap().sequence = 1;
        Self { images, owner: epoch.to_string() }
    }
    fn reserve_import(&self, sequence: u64) -> Result<u64, &'static str> {
        let mut state = self.images.0.lock().map_err(|_| "imageUnavailable")?;
        if state.owner.as_ref() != Some(&self.owner) || sequence <= state.panel_import { return Err("expiredImage"); }
        state.panel_import = sequence;
        Ok(state.sequence)
    }
    pub(crate) fn replace(&self, image: Option<ConfirmedImage>) -> Option<()> {
        self.replace_current(image, None).map(drop)
    }
    fn replace_current(&self, image: Option<ConfirmedImage>, expected: Option<(u64,u64)>) -> Option<Option<Preview>> {
        let mut callbacks = Vec::new();
        let preview;
        {
            let mut state = self.images.0.lock().ok()?;
            if expected.is_some_and(|pair| pair != (state.panel_import, state.sequence)) { return None; }
            if state.owner.as_ref() != Some(&self.owner) { return None; }
            let revision = state.sequence.checked_add(1)?;
            retire(state.displayed.take(), &mut callbacks);
            state.sequence = revision;
            state.displayed = image.map(|image| (
                format!("panel-image-{}-{revision}", self.owner),
                OwnedImage {snapshot:image.0,live:Arc::new(true.into()),users:Vec::new()},
            ));
            preview = expected.and_then(|_| state.displayed.as_ref().map(|(id, image)| Preview::new(id.clone(), &image.snapshot)));
        }
        for retire in callbacks { retire(); }
        Some(preview)
    }
    pub(crate) fn matches(&self, id: &str) -> bool {
        self.images.0.lock().is_ok_and(|s| s.owner.as_ref() == Some(&self.owner) && s.displayed.as_ref().is_some_and(|(shown,_)| shown==id))
    }
    pub(crate) fn close(&self) -> Vec<Retire> {
        let mut callbacks = Vec::new();
        let mut state = self.images.0.lock().unwrap_or_else(|e| e.into_inner());
        state.owner = None;
        retire(state.displayed.take(), &mut callbacks);
        callbacks
    }
    pub(crate) fn event(&self) -> Option<PanelImageEvent> {
        let state = self.images.0.lock().ok()?;
        if state.owner.as_ref() != Some(&self.owner) { return None; }
        Some(PanelImageEvent {
            session_epoch:self.owner.clone(), revision:state.sequence.to_string(),
            image: state.displayed.as_ref().map(|(id,image)| Preview::new(id.clone(), &image.snapshot)),
        })
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    id: String,
    mime_type: &'static str,
    width: u32,
    height: u32,
    byte_length: usize,
    preview_data_url: String,
}

impl Preview {
    fn new(id: String, image: &Snapshot) -> Self {
        Self {
            id, mime_type:"image/png", width:image.width, height:image.height, byte_length:image.original.len(),
            preview_data_url:format!("data:image/png;base64,{}",base64::engine::general_purpose::STANDARD.encode(&image.preview)),
        }
    }
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ImageSource {
    Bytes { mime_type: String, bytes: Vec<u8> },
}

#[tauri::command]
pub(crate) async fn import_macos_launcher_image(
    window: WebviewWindow,
    invocation_id: String,
    sequence: u64,
    source: ImageSource,
    displayed_image_id: Option<String>,
    panel_epoch: Option<String>,
) -> Result<Preview, &'static str> {
    crate::host_capabilities::require_main(&window)?;
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    let panel = if let Some(epoch) = panel_epoch.as_ref() {
        let id = epoch.parse::<u64>().map_err(|_| "expiredImage")?;
        if id == 0 || &id.to_string() != epoch || displayed_image_id.is_some()
            || !crate::macos_host::visible_invocation(window.app_handle()).is_some_and(|v| v.to_string() == invocation_id) {
            return Err("expiredImage");
        }
        let presenter = window.try_state::<crate::macos_apps::launcher_panel::Presenter>().ok_or("expiredImage")?.inner().clone();
        let target = presenter.image_target(id).ok_or("expiredImage")?;
        let revision = target.reserve_import(sequence)?;
        Some((presenter, id, target, revision))
    } else { None };
    #[cfg(not(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation")))]
    if panel_epoch.is_some() { return Err("expiredImage"); }
    if panel_epoch.is_none() {
        window.state::<Images>().reserve(&invocation_id, sequence, displayed_image_id.as_deref())?;
    }
    let current = || {
        #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
        if let Some((presenter, id, target, _)) = &panel {
            return crate::macos_host::visible_invocation(window.app_handle()).is_some_and(|v| v.to_string() == invocation_id)
                && presenter.image_target(*id).is_some_and(|t| Arc::ptr_eq(&t,target));
        }
        window.state::<Images>().0.lock().is_ok_and(|s| s.owner.as_ref()==Some(&invocation_id) && s.sequence==sequence)
    };
    static DECODE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _permit = DECODE.lock().await;
    crate::host_capabilities::require_main(&window)?;
    if !current() { return Err("expiredImage"); }
    let image = tauri::async_runtime::spawn_blocking(move || match source {
        ImageSource::Bytes { mime_type, bytes } => {
            let format = match mime_type.as_str() {
                "image/png" => image::ImageFormat::Png,
                "image/jpeg" => image::ImageFormat::Jpeg,
                "image/bmp" | "image/x-ms-bmp" => image::ImageFormat::Bmp,
                _ => return Err(ImportError::Unsupported),
            };
            super::macos_launcher_image::normalize(&bytes, format)
        }
    })
    .await
    .map_err(|_| "imageUnavailable")?
    .map_err(|err| match err {
        ImportError::Changed => "expiredImage",
        ImportError::TooLarge => "imageTooLarge",
        ImportError::Unsupported => "unsupportedImage",
        ImportError::Invalid => "invalidImage",
    })?;
    crate::host_capabilities::require_main(&window)?;
    if !current() { return Err("expiredImage"); }
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    if let Some((presenter,id,target,revision)) = panel {
        let preview = target.replace_current(Some(ConfirmedImage(Arc::new(image))), Some((sequence,revision)))
            .flatten().ok_or("expiredImage")?;
        return presenter.image_changed(id).then_some(preview).ok_or("expiredImage");
    }
    window
        .state::<Images>()
        .finish(&invocation_id, sequence, image)
}

#[tauri::command]
pub(crate) async fn list_macos_launcher_image_commands(
    window: WebviewWindow,
    invocation_id: String,
    sequence: u64,
) -> Result<Vec<crate::public_plugins::management_macos::ImageCommand>, &'static str> {
    crate::host_capabilities::require_main(&window)?;
    let current = || window.state::<Images>().confirm(&invocation_id, sequence);
    current()?;
    let manager = window
        .state::<std::sync::Arc<crate::macos_plugin_management::ManagementState>>()
        .inner()
        .clone();
    let root = window
        .path()
        .app_data_dir()
        .map_err(|_| "imageUnavailable")?;
    let runtime_available = crate::macos_apps::plugin_main_results_available(&window);
    let credentials = window.state::<Arc<crate::credentials::macos::Store<crate::macos_keychain::NativeKeychain>>>().inner().clone();
    let panels_available = crate::macos_apps::panel_presentation_available(window.app_handle());
    let rows = tauri::async_runtime::spawn_blocking(move || {
        let mut rows = manager.installed_image_commands(&root, runtime_available)?;
        for row in rows.iter_mut().filter(|row| row.panel) { row.runnable &= panels_available; }
        if rows.iter().any(|row| row.baidu && row.disabled_reason.is_none()) {
            let disabled = credentials.baidu_ocr_disabled_reason();
            for row in rows.iter_mut().filter(|row| row.baidu && row.disabled_reason.is_none()) {
                row.disabled_reason = disabled;
                row.runnable &= disabled.is_none();
            }
        }
        Ok::<_, crate::public_plugins::management_macos::Error>(rows)
    })
            .await
            .map_err(|_| "imageUnavailable")?
            .map_err(|e| e.code())?;
    current()?;
    Ok(rows)
}

#[tauri::command]
pub(crate) fn clear_macos_launcher_image(
    window: WebviewWindow,
    invocation_id: String,
    sequence: u64,
) -> Result<(), &'static str> {
    crate::host_capabilities::require_main(&window)?;
    window
        .state::<Images>()
        .reserve(&invocation_id, sequence, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot(pixel: u8) -> Snapshot {
        Snapshot {
            width: 1,
            height: 1,
            original: vec![pixel],
            preview: vec![pixel],
        }
    }

    #[test]
    fn newer_paste_clear_and_retirement_each_invalidate_in_flight_panel_decode() {
        let panel = PanelImages::new(12);
        let next = || Some(ConfirmedImage(Arc::new(snapshot(7))));
        let first = panel.reserve_import(9).unwrap();
        let newer = panel.reserve_import(10).unwrap();
        assert!(panel.replace_current(next(), Some((9,first))).is_none());
        assert!(panel.replace_current(next(), Some((10,newer))).unwrap().is_some());
        let before_clear = panel.reserve_import(11).unwrap();
        panel.replace(None).unwrap();
        assert!(panel.replace_current(next(), Some((11,before_clear))).is_none());
        let before_close = panel.reserve_import(12).unwrap();
        panel.close();
        assert!(panel.replace_current(next(), Some((12,before_close))).is_none());
    }

    #[test]
    fn panel_handoff_keeps_the_paired_original_and_preview_under_new_ids() {
        let launcher = Images::default();
        let id = launcher.synthetic_display(9);
        let wrong = launcher.confirmed("8", &id);
        assert!(wrong.is_none());
        let snapshot = launcher.confirmed("9", &id).unwrap();
        let original = snapshot.0.original.clone();
        let preview = snapshot.0.preview.clone();
        let panel = PanelImages::new(12);
        panel.replace(Some(snapshot)).unwrap();
        launcher.reset(None);
        let event = panel.event().unwrap();
        let image = event.image.unwrap();
        assert_eq!(image.id, "panel-image-12-2");
        assert_eq!(image.preview_data_url, format!("data:image/png;base64,{}",base64::engine::general_purpose::STANDARD.encode(preview)));
        let context = PluginRequestContext { plugin_id:"com.uipilot.ocr".into(),plugin_generation:1,request_id:"public-request-0000000000000001".into() };
        let retire: Retire = Arc::new(||{});
        let binding = panel.images.bind_ocr(&panel.owner, &image.id, &context, &retire).unwrap();
        assert_ne!(binding.descriptor.id, image.id);
        assert_eq!(binding.original().unwrap(), original);
        assert_eq!(panel.close().len(),1);
        assert!(panel.event().is_none());
        assert!(binding.original().is_err());
    }

    #[test]
    fn replacement_clear_and_hidden_reject_old_work_and_release_the_original() {
        let images = Images::default();
        images.reset(Some(1));
        images.reserve("1", 1, None).unwrap();
        let a = images.finish("1", 1, snapshot(1)).unwrap();
        images.confirm("1", 1).unwrap();
        images.reserve("1", 2, Some(&a.id)).unwrap();
        let b = images.finish("1", 2, snapshot(2)).unwrap();
        // A later paste failed in WebKit. B's stale preview was never confirmed.
        assert_eq!(
            images
                .0
                .lock()
                .unwrap()
                .displayed
                .as_ref()
                .unwrap()
                .1
                .snapshot
                .original,
            [1]
        );
        images.reserve("1", 4, Some(&a.id)).unwrap();
        assert!(images.confirm("1", 2).is_err());
        assert!(images.reserve("1", 5, Some(&b.id)).is_err());
        let d = images.finish("1", 4, snapshot(4)).unwrap();
        // A new import can precede the confirmation IPC for a visible preview.
        images.reserve("1", 5, Some(&d.id)).unwrap();
        assert_eq!(
            images
                .0
                .lock()
                .unwrap()
                .displayed
                .as_ref()
                .unwrap()
                .1
                .snapshot
                .original,
            [4]
        );
        images.reserve("1", 6, None).unwrap();
        assert!(images.0.lock().unwrap().displayed.is_none());
        assert!(images.finish("1", 5, snapshot(5)).is_err());
        images.reset(None);
        images.reset(Some(2));
        assert!(images.confirm("1", 6).is_err());
        assert!(images.0.lock().unwrap().staged.is_none());
    }
}

#[cfg(test)]
mod ocr_tests {
    use super::*;
    use crate::public_plugins::{
        network::macos::{offline_broker, NetworkBinding},
        PluginRequestContext,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn clear_notifies_image_users_after_releasing_the_image_lock() {
        let images = Arc::new(Images::default());
        images.reset(Some(1));
        images.reserve("1", 1, None).unwrap();
        let preview = images
            .finish(
                "1",
                1,
                Snapshot {
                    width: 1,
                    height: 1,
                    original: vec![1],
                    preview: vec![2],
                },
            )
            .unwrap();
        images.confirm("1", 1).unwrap();
        let flag = Arc::new(AtomicBool::new(false));
        let observed = flag.clone();
        let controller = images.clone();
        let retire: Retire = Arc::new(move || {
            assert!(controller.0.try_lock().unwrap().displayed.is_none());
            observed.store(true, Ordering::Release);
        });
        let context = PluginRequestContext {
            plugin_id: "com.example.ocr".into(),
            plugin_generation: 1,
            request_id: "public-request-0000000000000001".into(),
        };
        let lease = images
            .bind_ocr("1", &preview.id, &context, &retire)
            .unwrap();
        images.reserve("1", 2, None).unwrap();
        assert!(flag.load(Ordering::Acquire));
        assert!(!lease.current());
    }

    #[tokio::test]
    async fn fixed_service_uploads_only_the_confirmed_original_with_its_exact_credential() {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "uipilot-private-ocr-service-{}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (prepare, disable) = crate::credentials::macos::synthetic_baidu(&root);
        let (broker, sent) = offline_broker(vec![
            (
                200,
                br#"{"access_token":"synthetic-ocr-token","expires_in":600,"scope":"brain_ocr"}"#
                    .to_vec(),
            ),
            (
                200,
                br#"{"words_result":[{"words":"one"},{"words":"two"}],"extra":"hidden"}"#.to_vec(),
            ),
        ]);
        let context = PluginRequestContext {
            plugin_id: "com.uipilot.qa-ocr".into(),
            plugin_generation: 1,
            request_id: "public-request-0000000000000001".into(),
        };
        let net = NetworkBinding::bind(
            broker,
            &context,
            1,
            &["aip.baidubce.com".into()],
            Instant::now() + Duration::from_secs(10),
            &[], None,
        )
        .unwrap();
        let cancel = net.clone();
        let retire: Retire = Arc::new(move || cancel.retire());
        let images = Images::default();
        images.reset(Some(3));
        images.reserve("3", 1, None).unwrap();
        let image = crate::macos_launcher_image::normalize(
            include_bytes!("../../examples/public-plugins/com.uipilot.demo-panel/package/icon.png"),
            image::ImageFormat::Png,
        )
        .unwrap();
        let original = image.original.clone();
        let preview = images.finish("3", 1, image).unwrap();
        assert!(images
            .bind_ocr("3", &preview.id, &context, &retire)
            .is_err());
        images.confirm("3", 1).unwrap();
        let binding = images
            .bind_ocr("3", &preview.id, &context, &retire)
            .unwrap();
        assert_eq!(
            net.recognize_image(&binding, "wrong", || panic!("wrong image"))
                .await,
            Err("expiredRequest")
        );
        assert_eq!(
            net.recognize_image(&binding, &preview.id, || panic!("preview handle"))
                .await,
            Err("expiredRequest")
        );
        let next_context = PluginRequestContext {
            request_id: "public-request-0000000000000002".into(),
            ..context.clone()
        };
        let second = images
            .bind_ocr("3", &preview.id, &next_context, &retire)
            .unwrap();
        assert_ne!(second.descriptor.id, binding.descriptor.id);
        assert_eq!(
            net.recognize_image(&second, &second.descriptor.id, || panic!("foreign context"))
                .await,
            Err("expiredRequest")
        );
        assert_eq!(
            net.recognize_image(&binding, &second.descriptor.id, || panic!(
                "foreign reference"
            ))
            .await,
            Err("expiredRequest")
        );
        let result = net
            .recognize_image(&binding, &binding.descriptor.id, || prepare(&retire))
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            serde_json::json!({"text":"one\ntwo","lines":["one","two"]})
        );
        let calls = sent();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].1, "/oauth/2.0/token");
        assert!(String::from_utf8_lossy(&calls[0].2).contains("client_secret=fixture-secret"));
        assert_eq!(
            calls[1].1,
            "/rest/2.0/ocr/v1/general_basic?access_token=synthetic-ocr-token"
        );
        let form =
            url::form_urlencoded::parse(&calls[1].2).collect::<std::collections::BTreeMap<_, _>>();
        assert_eq!(
            base64::engine::general_purpose::STANDARD
                .decode(form["image"].as_bytes())
                .unwrap(),
            original
        );
        assert_eq!(
            net.recognize_image(&binding, &binding.descriptor.id, || panic!(
                "duplicate claim"
            ))
            .await,
            Err("serviceAlreadyUsed")
        );
        binding.retire();
        assert!(!binding.current());
        assert!(second.current());
        second.claim(&next_context.plugin_id, next_context.plugin_generation, &next_context.request_id, &second.descriptor.id).unwrap();
        disable();
        assert_eq!(
            net.require_host("aip.baidubce.com"),
            Err(crate::public_plugins::network::PluginNetworkErrorCode::ExpiredRequest)
        );
        images.reset(None);
        assert!(!binding.current());
        assert!(binding.original().is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
