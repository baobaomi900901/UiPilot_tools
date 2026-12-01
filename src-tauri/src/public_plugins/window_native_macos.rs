//! The independent Window shares native resource, navigation, frame checks and
//! media proof with the Panel, with a distinct origin and an exact Window port.
use super::*;
use crate::public_plugins::{
    file_open::FileOpenError,
    window_document_macos::{StorageOperation, WindowDocument},
};
use serde_json::json;
use std::{os::unix::ffi::OsStringExt, path::PathBuf};
extern "C" {
    fn uipilot_window_timer_changed(signal:*mut c_void);
    fn uipilot_window_document_closed(signal:*mut c_void);
    fn uipilot_window_create(script: *const u8, len: usize) -> *mut c_void;
    fn uipilot_window_pick_text(
        signal: *mut c_void,
        context: *mut c_void,
        complete: unsafe extern "C" fn(*mut c_void, i32, *const u8, usize),
    ) -> bool;
    fn uipilot_window_finish_picker(signal: *mut c_void, focus: bool);
}
pub(super) trait Picker: Send + Sync {
    fn choose(&self) -> Result<Option<PathBuf>, FileOpenError>;
    fn finish(&self, focus: bool);
}
impl Picker for HistorySignal {
    fn choose(&self) -> Result<Option<PathBuf>, FileOpenError> {
        type Reply = Result<Option<PathBuf>, FileOpenError>;
        unsafe extern "C" fn complete(
            context: *mut c_void,
            status: i32,
            bytes: *const u8,
            len: usize,
        ) {
            let tx = unsafe { Box::from_raw(context.cast::<std::sync::mpsc::Sender<Reply>>()) };
            let result = match status {
                0 => Ok(None),
                1 if !bytes.is_null() && len > 0 && len < libc::PATH_MAX as usize => {
                    let raw = unsafe { std::slice::from_raw_parts(bytes, len) };
                    Ok(Some(PathBuf::from(std::ffi::OsString::from_vec(
                        raw.to_vec(),
                    ))))
                }
                _ => Err(FileOpenError::FileOpenFailedError),
            };
            let _ = tx.send(result);
        }
        let (tx, rx) = std::sync::mpsc::channel::<Reply>();
        let context = Box::into_raw(Box::new(tx));
        if !unsafe { uipilot_window_pick_text(self.0.as_ptr(), context.cast(), complete) } {
            drop(unsafe { Box::from_raw(context) });
            return Err(FileOpenError::FileOpenFailedError);
        }
        rx.recv().map_err(|_| FileOpenError::FileOpenFailedError)?
    }
    fn finish(&self, focus: bool) {
        unsafe { uipilot_window_finish_picker(self.0.as_ptr(), focus) };
    }
}
struct WindowEndpoint {
    host: Arc<ManagementState>,
    doc: Arc<WindowDocument>,
    picker: Box<dyn Picker>,
}
#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
pub(super) fn basic_renderer_call(host:Arc<ManagementState>,doc:Arc<WindowDocument>,op:u32,data:&[u8])->Option<String>{
    struct NoPicker;
    impl Picker for NoPicker {
        fn choose(&self)->Result<Option<PathBuf>,FileOpenError>{Err(FileOpenError::FileOpenFailedError)}
        fn finish(&self,_:bool){}
    }
    if !matches!(op,3|4|28|30|32) || data.len()>WindowEndpoint::limit(op){return None;}
    let (kind,bytes)=WindowEndpoint{host,doc,picker:Box::new(NoPicker)}.route(op,data)?;
    (kind==1).then(||String::from_utf8(bytes).ok()).flatten()
}
#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
pub(super) fn renderer_open_file(host:Arc<ManagementState>,doc:Arc<WindowDocument>,request:&str,picker:Box<dyn Picker>) -> Option<String> {
    if request.len()>WindowEndpoint::limit(29) {return None;}
    let (kind,bytes) = WindowEndpoint {host,doc,picker}.route(29,request.as_bytes())?;
    (kind==1).then(||String::from_utf8(bytes).ok()).flatten()
}
impl PrivateEndpoint for WindowEndpoint {
    fn limit(op: u32) -> usize {
        match op {
            28 => crate::public_plugins::storage_document::limits::VALUE_FRAME,
            30 => 65_792,
            32 => 4096,
            _ => 1024,
        }
    }
    fn route(&self, op: u32, input: &[u8]) -> Option<(u32, Vec<u8>)> {
        if op == 5 {
            self.doc.close();
            return Some((1, vec![]));
        }
        if !self.doc.current() {
            return None;
        }
        let reply = match op {
            1 => {
                let (mime, bytes) = self.doc.resource(std::str::from_utf8(input).ok()?)?;
                return Some((
                    match mime {
                        "text/html" => 2,
                        "text/javascript" => 3,
                        "text/css" => 4,
                        _ => return None,
                    },
                    bytes.to_vec(),
                ));
            }
            3 => serde_json::to_value(self.doc.take()?).ok()?,
            4 if self.doc.acknowledge(std::str::from_utf8(input).ok()?) => json!(true),
            27 => json!({"title":self.doc.content.title,"files":self.doc.content.files_declared,"actions":self.doc.content.actions && self.host.panel_runtime.get().and_then(std::sync::Weak::upgrade).is_some_and(|r|r.available())}),
            28 => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase", deny_unknown_fields)]
                struct Call {
                    request_id: String,
                    op: StorageOperation,
                }
                let call: Call = serde_json::from_slice(input).ok()?;
                match self.doc.storage(&call.request_id, call.op) {
                    Ok(value) => json!({"data":value}),
                    Err(error) => json!({"error":error}),
                }
            }
            29 => {
                let request = std::str::from_utf8(input).ok()?;
                let result = self.doc.open_text(
                    request,
                    &self.host.file_pickers,
                    || self.picker.choose(),
                    |focus| self.picker.finish(focus),
                );
                match result {
                    Ok(value) => json!({"data":value}),
                    Err(error) => json!({"error":error}),
                }
            }
            30 => {
                let runtime = self.host.panel_runtime.get().and_then(std::sync::Weak::upgrade)?;
                let action = serde_json::from_slice::<serde_json::Value>(input).ok()
                    .filter(|v|v.as_object().is_some_and(|o| o.len()==3 && o.contains_key("requestId") && o.contains_key("action") && o.contains_key("payload")))
                    .and_then(|v|serde_json::from_value(v).ok()).ok_or("InvalidWindowRequestError");
                match action.and_then(|action|runtime.window_action(&self.doc, action)) {
                    Ok(data) => json!({"data":data}), Err(error) => json!({"error":error}),
                }
            }
            31 => json!(true),
            32 => {
                #[derive(Deserialize)]
                #[serde(rename_all="camelCase",deny_unknown_fields)]
                struct TimerRequest {request_id:String, op:crate::public_plugins::timer_macos::TimerCall}
                let result=serde_json::from_slice::<TimerRequest>(input).map_err(|_|"InvalidTimerInput")
                    .and_then(|r|self.doc.timer(&r.request_id,r.op,self.host.timers.get().map(Arc::as_ref)));
                match result {Ok(state)=>json!({"data":state}), Err(error)=>json!({"error":error})}
            }
            _ => return None,
        };
        Some((1, serde_json::to_vec(&reply).ok()?))
    }
}
impl HistorySignal {
    fn timer_changed(&self) { unsafe { uipilot_window_timer_changed(self.0.as_ptr()) } }
    fn close_window(&self) { unsafe { uipilot_window_document_closed(self.0.as_ptr()) } }
}
pub(in crate::public_plugins) struct PrivateWindow {
    port: NonNull<c_void>,
    endpoint: Option<Arc<WindowEndpoint>>,
    instance: Rc<()>,
    lifetime: Arc<()>,
}
/// Worker-safe reservation derived from the native view's own media proof.
#[derive(Clone)]
pub(in crate::public_plugins) struct WindowDestination {
    authority: Arc<crate::public_plugins::webview_audio_guard::WebViewGuardAuthority>,
    guard: crate::public_plugins::webview_audio_guard::WebViewGuardHandle,
    session: u64,
    alive: std::sync::Weak<()>,
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    channel: Option<Arc<std::os::unix::net::UnixStream>>,
}
impl WindowDestination {
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    pub(in crate::public_plugins) fn for_authenticated_renderer(
        authority:Arc<crate::public_plugins::webview_audio_guard::WebViewGuardAuthority>,
        guard:crate::public_plugins::webview_audio_guard::WebViewGuardHandle,session:u64,alive:&Arc<()>,channel:std::os::unix::net::UnixStream,
    )->Self {Self{authority,guard,session,alive:Arc::downgrade(alive),channel:Some(Arc::new(channel))}}

    #[cfg(test)]
    pub(in crate::public_plugins) fn for_test(
        authority: Arc<crate::public_plugins::webview_audio_guard::WebViewGuardAuthority>,
        guard: crate::public_plugins::webview_audio_guard::WebViewGuardHandle, session: u64, alive: &Arc<()>,
    ) -> Self { Self { authority, guard, session, alive: Arc::downgrade(alive),#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]channel:None } }

    pub(in crate::public_plugins) fn current(&self, plugin: &str) -> bool {
        #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
        if self.channel.as_ref().is_some_and(|pipe|!super::cef_launcher::peer_live(pipe)) {return false;}
        self.alive.upgrade().is_some() && self.authority.guarded_content(&self.guard, plugin, self.session)
    }
    pub(in crate::public_plugins) fn matches(&self, session:u64, authority:&Arc<crate::public_plugins::webview_audio_guard::WebViewGuardAuthority>,
        guard:&crate::public_plugins::webview_audio_guard::WebViewGuardHandle) -> bool {
        self.session == session && Arc::ptr_eq(&self.authority,authority) && self.guard == *guard && Arc::ptr_eq(&self.guard.instance(),&guard.instance())
    }
}
impl PrivateWindow {
    pub(in crate::public_plugins) fn inert(_: MainThreadMarker) -> Option<Self> {
        let script = include_str!("../../macos-plugin-panel/window.js")
            .replace("/*__MACOS_THEME__*/", include_str!("../../macos-plugin-panel/theme.js"))
            .replace("/*__WINDOW_JSON__*/", include_str!("panel_action_json.js"));
        let port = NonNull::new(unsafe { uipilot_window_create(script.as_ptr(), script.len()) })?;
        Some(Self {
            port,
            endpoint: None,
            instance: Rc::new(()),
            lifetime: Arc::new(()),
        })
    }
    pub(in crate::public_plugins) fn destination(&self, session:u64,
        authority:Arc<crate::public_plugins::webview_audio_guard::WebViewGuardAuthority>,
        proof:&NativeMediaProof) -> Option<WindowDestination> {
        if self.endpoint.is_some() || !proof.instance.ptr_eq(&Rc::downgrade(&self.instance))
            || unsafe { uipilot_panel_view(self.port.as_ptr()) } != proof.view.as_ptr() { return None; }
        Some(WindowDestination { authority, guard: proof.guard.clone(), session,
            alive: Arc::downgrade(&self.lifetime),#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]channel:None })
    }
    /// Reserve on the main thread; only the returned job may initialize this submitted command.
    pub(in crate::public_plugins) fn prepare_submission(
        &self, ticket:crate::public_plugins::launcher_runtime_macos::panel::WindowLaunch,
        runtime:Arc<crate::public_plugins::launcher_runtime_macos::LauncherRuntime>, root:PathBuf,
        session:u64, authority:Arc<crate::public_plugins::webview_audio_guard::WebViewGuardAuthority>,
        proof:&NativeMediaProof,
    ) -> Option<impl FnOnce() -> Option<crate::public_plugins::launcher_runtime_macos::panel::WindowInitialization> + Send + 'static> {
        let destination = self.destination(session,authority,proof)?;
        Some(move || ticket.initialize(&runtime,&root,&destination))
    }
    pub(in crate::public_plugins) fn open_initialized(&mut self, host:Arc<ManagementState>, initialization:crate::public_plugins::launcher_runtime_macos::panel::WindowInitialization,
        session:u64, authority:Arc<crate::public_plugins::webview_audio_guard::WebViewGuardAuthority>, proof:&NativeMediaProof) -> bool {
        if self.endpoint.is_some() || !proof.instance.ptr_eq(&Rc::downgrade(&self.instance))
            || unsafe { uipilot_panel_view(self.port.as_ptr()) } != proof.view.as_ptr() { return false; }
        let Some(doc) = initialization.attach(session,authority,proof.guard.clone()) else { return false; };
        if self.open(host,doc.clone(),proof) { return true; }
        doc.close(); false
    }
    fn open(
        &mut self,
        host: Arc<ManagementState>,
        doc: Arc<WindowDocument>,
        proof: &NativeMediaProof,
    ) -> bool {
        if self.endpoint.is_some()
            || !proof.instance.ptr_eq(&Rc::downgrade(&self.instance))
            || unsafe { uipilot_panel_view(self.port.as_ptr()) } != proof.view.as_ptr()
            || !doc.guarded(&proof.guard)
        {
            return false;
        }
        let Some(signal) =
            NonNull::new(unsafe { uipilot_panel_history_signal(self.port.as_ptr()) }).map(HistorySignal)
        else {
            return false;
        };
        let Some(retirement) = NonNull::new(unsafe { uipilot_panel_history_signal(self.port.as_ptr()) }).map(HistorySignal) else { return false };
        if !doc.notify_on_close(Box::new(move || retirement.close_window())) { return false; }
        let Some(timer)=NonNull::new(unsafe{uipilot_panel_history_signal(self.port.as_ptr())}).map(HistorySignal) else{return false};
        if doc.timer_signal.set(Box::new(move ||timer.timer_changed())).is_err(){return false;}
        let entry = doc.content.entry.clone();
        let end = self.endpoint.insert(Arc::new(WindowEndpoint {
            host,
            doc,
            picker: Box::new(signal),
        }));
        unsafe {
            uipilot_panel_open(
                self.port.as_ptr(),
                Arc::as_ptr(end).cast_mut().cast(),
                dispatch::<WindowEndpoint>,
                retain_endpoint::<WindowEndpoint>,
                release_endpoint::<WindowEndpoint>,
                entry.as_ptr(),
                entry.len(),
            )
        }
    }
}
impl Drop for PrivateWindow {
    fn drop(&mut self) {
        unsafe { uipilot_panel_close(self.port.as_ptr()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_plugins::{
        lifecycle_macos::tests::Temp,
        manifest::{PublicPlatform, PublicPluginHost},
        package_macos::PanelContent,
        request_contract::{PluginInvocationTheme, PluginRequestContext},
        webview_audio_guard::{
            complete_bootstrap, NativeNavigation, WebViewGuardAuthority, WebViewGuardError,
            WebViewGuardOwner,
        },
        window_document_macos::WindowUpdate,
    };
    use serde_json::Value;
    use std::{
        fs,
        path::Path,
        sync::atomic::{AtomicU64, Ordering},
    };
    #[cfg(all(feature="macos-plugin-signed-presentation", not(feature="macos-plugin-local-qa")))]
    mod action_only { include!("window_action_only_signed_tests.rs"); }

    struct Navigation;
    impl NativeNavigation for Navigation {
        fn navigate(&mut self) -> Result<(), WebViewGuardError> {
            Ok(())
        }
    }
    struct FakePicker {
        path: Option<PathBuf>,
        choose: Arc<dyn Fn() + Send + Sync>,
        focus: Arc<AtomicU64>,
    }
    impl Picker for FakePicker {
        fn choose(&self) -> Result<Option<PathBuf>, FileOpenError> {
            (self.choose)();
            Ok(self.path.clone())
        }
        fn finish(&self, focus: bool) {
            if focus {
                self.focus.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    #[test]
    fn file_window_requires_consent_and_keeps_the_request_bound_to_its_document() {
        use crate::public_plugins::{
            launcher_runtime_macos::LauncherRuntime,
            management_macos::SourceKind,
            manifest::PublicPermission::{FilesOpenText, UiWindow},
        };
        use std::io::Write;
        let temp = Temp::new();
        let root = temp.root();
        let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let fixtures = repository.join("tests/fixtures/public-plugins/macos-window/json-workbench");
        let assets = repository.join("examples/public-plugins/com.uipilot.demo-json-workbench/package/dist");
        let archive = root.join("workbench.uipilot-plugin");
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(fixtures.join("plugin.json")).unwrap()).unwrap();
        manifest["supportedPlatforms"] = json!(["windows", "macos"]);
        let os = PublicPluginHost::current(PublicPlatform::Macos);
        let accepts = |m: &Value| {
            crate::manifest::parse_manifest_profile(&serde_json::to_vec(m).unwrap(), &os, true).is_ok()
        };
        assert!(accepts(&manifest));
        let mut actions_only = manifest.clone();
        actions_only["permissions"] = json!(["ui.window"]);
        assert_eq!(accepts(&actions_only), cfg!(any(feature="macos-plugin-local-qa", feature="macos-plugin-signed-presentation")));
        for (pointer, replacement) in [
            ("/supportedPlatforms", json!(["windows"])),
            (
                "/permissions",
                json!(["ui.window", "files.openText", "notifications.publish"]),
            ),
            (
                "/permissions",
                json!(["ui.window", "files.openText", "timer.control"]),
            ),
            (
                "/permissions",
                json!(["ui.window", "files.openText", "network.https"]),
            ),
            ("/window/runtimeActions", json!(false)),
            ("/command/activationMode", json!("live")),
        ] {
            let mut changed = manifest.clone();
            *changed.pointer_mut(pointer).unwrap() = replacement;
            assert!(!accepts(&changed), "{pointer}");
        }
        let mut writer = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        for (name, bytes) in [
            ("plugin.json", serde_json::to_vec(&manifest).unwrap()),
            (
                "dist/window.html",
                fs::read(fixtures.join("window.html")).unwrap(),
            ),
            (
                "dist/window.js",
                fs::read(assets.join("window.js")).unwrap(),
            ),
            (
                "dist/window.css",
                fs::read(assets.join("window.css")).unwrap(),
            ),
            (
                "dist/runtime.js",
                fs::read(assets.join("runtime.js")).unwrap(),
            ),
        ] {
            // The four published assets are byte-for-byte Windows bccecb13.
            let frozen_hash = match name {
                "dist/runtime.js" => {
                    Some("5b49ea0b8d17d5c26047b72bf2276a50c646f4cf7a3bf0ef78a01a57db450bde")
                }
                "dist/window.js" => {
                    Some("e0280ba6bb6ee1b63d3aad89c081c9822ad5e46f07d9f32276f2cf0eab514faf")
                }
                "dist/window.css" => {
                    Some("ed77558a6dd141d8dfa1e8ba9d4505b820458fa186b9e257f1f7d762d9b4354d")
                }
                "dist/window.html" => {
                    Some("7d182bdcfda5dabae4c1fbdf52c6f5b6680ae6cc92e667452a7b1f884afbcd7e")
                }
                _ => None,
            };
            if let Some(hash) = frozen_hash {
                use sha2::Digest;
                assert_eq!(
                    format!("{:x}", sha2::Sha256::digest(&bytes)),
                    hash,
                    "{name}"
                );
            }
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&bytes).unwrap();
        }
        writer.finish().unwrap();
        let prepare = |manager: &mut crate::public_plugins::management_macos::Management| {
            let revision = manager.list()?.revision;
            let selection = manager.reserve(SourceKind::Archive, &revision)?;
            manager.selected(selection, Some(&archive))
        };
        let host = ManagementState::default();
        host.with(root, |m| {
            assert!(prepare(m).is_err());
            Ok(())
        })
        .unwrap();
        host.enable_signed_network_candidate();
        host.with(root, |m| {
            #[cfg(all(feature="macos-plugin-signed-presentation", not(feature="macos-plugin-local-qa")))]
            m.use_signed_window_test_profile();
            let cancel = prepare(m)?.unwrap();
            assert_eq!(cancel.required_permissions, vec![UiWindow, FilesOpenText]);
            m.cancel(&cancel.token)?;
            let denied = prepare(m)?.unwrap();
            assert!(m
                .commit(&denied.token, &denied.expected_revision, vec![UiWindow])
                .is_err());
            assert!(m.list()?.plugins.is_empty());
            let p = prepare(m)?.unwrap();
            m.commit(&p.token, &p.expected_revision, p.required_permissions)?;
            Ok(())
        })
        .unwrap();
        drop(host);
        fs::remove_file(&archive).unwrap();
        let id = "com.uipilot.json-workbench";
        let host = Arc::new(ManagementState::default());
        host.enable_signed_network_candidate();
        let registry = crate::result_registry::ResultRegistries::default().main().clone();
        registry.on_show("1".into());
        let registry_for_restart = registry.clone();
        let invocation = std::cell::Cell::new(1);
        let runtime = LauncherRuntime::local_service_with_registry(host.clone(), registry, std::time::Duration::from_secs(30));
        runtime.begin_invocation(1);
        let rows = host
            .launcher_entries(root, "/json-workbench", true)
            .unwrap();
        assert!(matches!(
            rows[0].activation,
            crate::model::LauncherResultActivation::UnavailablePlugin { .. }
        ));
        assert!(host
            .exact_runtime_command(root, &host.epoch().unwrap(), "json-workbench")
            .unwrap().is_none());
        let sequence = std::cell::Cell::new(0);
        let ticket = || {
            sequence.set(sequence.get()+1);
            match runtime.route(root,invocation.get(),sequence.get(),"/json-workbench",PluginInvocationTheme::Light,true,None).unwrap() {
                crate::public_plugins::launcher_runtime_macos::Route::Window(ticket) => ticket,
                _ => panic!("expected installed Window command"),
            }
        };
        let session = |n: u64| {
            let authority = Arc::new(WebViewGuardAuthority::default());
            let guard = authority
                .issue(WebViewGuardOwner::Content {
                    label: format!("fixture-{n}"),
                    plugin_id: id.into(),
                    session_generation: n,
                })
                .unwrap();
            complete_bootstrap(&authority, &guard, &mut Navigation).unwrap();
            let live = Arc::new(());
            let destination = WindowDestination { guard:guard.clone(), authority:authority.clone(), session:n, alive:Arc::downgrade(&live),#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]channel:None };
            let old = ticket();
            let active = ticket();
            assert!(old.initialize(&runtime,root,&destination).is_none());
            let init = active.initialize(&runtime,root,&destination).unwrap();
            let other_authority = Arc::new(WebViewGuardAuthority::default());
            let other_guard = other_authority.issue(WebViewGuardOwner::Content {
                label:format!("fixture-{n}"),plugin_id:id.into(),session_generation:n,
            }).unwrap();
            complete_bootstrap(&other_authority,&other_guard,&mut Navigation).unwrap();
            assert!(!destination.matches(n,&other_authority,&other_guard));
            let doc = init.attach(n, authority, guard).unwrap();
            let update = doc.take().unwrap();
            assert!(doc.acknowledge(&update.request_id));
            doc
        };
        let doc = session(1);
        {
            let authority = Arc::new(WebViewGuardAuthority::default());
            let guard = authority.issue(WebViewGuardOwner::Content {label:"delayed-window".into(),
                plugin_id:id.into(),session_generation:9}).unwrap();
            complete_bootstrap(&authority,&guard,&mut Navigation).unwrap();
            let life = Arc::new(());
            let destination = WindowDestination {guard:guard.clone(),authority:authority.clone(),session:9,alive:Arc::downgrade(&life),#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]channel:None};
            let pending = ticket().initialize(&runtime,root,&destination).unwrap();
            let retire = runtime.clone();
            crate::public_plugins::window_document_macos::BEFORE_WINDOW_SWAP.with(|hook|
                hook.replace(Some(Box::new(move || retire.invalidate_current()))));
            assert!(pending.attach(9,authority,guard).is_none());
            assert!(doc.current());
            assert!(Arc::ptr_eq(&host.windows.lock().unwrap().document(id).unwrap(),&doc));
            invocation.set(2);
            registry_for_restart.on_show("2".into());
            runtime.begin_invocation(2);
        }
        assert!(doc.content.files_granted);
        #[cfg(any(feature="macos-plugin-signed-presentation", feature="macos-plugin-local-qa"))]
        {
            let file = root.join("selected.json");
            fs::write(&file, b"[1]").unwrap();
            let picker = || Box::new(FakePicker {
                path: Some(file.clone()), choose: Arc::new(|| {}), focus: Default::default(),
            }) as Box<dyn Picker>;
            let reply = |rid| serde_json::from_str::<Value>(
                &renderer_open_file(host.clone(), doc.clone(), rid, picker()).unwrap()).unwrap();
            assert_eq!(reply("wrong-request")["error"], "ExpiredWindowSessionError");
            let imported = reply(&doc.context.request_id);
            assert_eq!(imported["data"], json!({"name":"selected.json","text":"[1]","byteLength":3}));
            let body = serde_json::to_vec(&json!({"requestId":doc.context.request_id,
                "action":"format","payload":{"text":imported["data"]["text"]}})).unwrap();
            let formatted = basic_renderer_call(host.clone(), doc.clone(), 30, &body).unwrap();
            assert_eq!(serde_json::from_str::<Value>(&formatted).unwrap()["data"]["formatted"], "[\n  1\n]");
        }

        assert!(doc.resource("dist/runtime.js").is_none());
        assert_eq!(
            doc.resource("dist/window.html").unwrap().1,
            fs::read(fixtures.join("window.html")).unwrap()
        );
        assert_eq!(
            runtime
                .window_action(
                    &doc,
                    serde_json::from_value(json!({"requestId":doc.context.request_id,
            "action":"format","payload":{"text":"[1]"}}))
                    .unwrap()
                )
                .unwrap()["formatted"],
            "[\n  1\n]"
        );
        for (permission, granted) in [(FilesOpenText, false), (UiWindow, false)] {
            host.with(root, |m| {
                let rev = m.list()?.revision;
                m.permission(id, permission, granted, &rev)?;
                Ok(())
            })
            .unwrap();
            if permission == FilesOpenText {
                assert!(!doc.current());
                let denied = session(2);
                assert!(!denied.content.files_granted);
                assert!(denied
                    .open_text(
                        &denied.context.request_id,
                        &host.file_pickers,
                        || panic!("no picker"),
                        |_| {}
                    )
                    .is_err());
            }
        }
        let rev = host
            .with(root, |m| m.list())
            .unwrap()
            .revision
            .parse()
            .unwrap();
        assert!(runtime
            .initialize_window(
                root,
                &host.epoch().unwrap(),
                id,
                "default",
                rev,
                "",
                PluginInvocationTheme::Light,
                1
            )
            .is_none());
    }

    #[test]
    fn isolated_window_resources_storage_picker_and_replacement_use_the_same_owner() {
        let temp = Temp::new();
        let root = temp.root();
        let project = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let package = root.join("workbench");
        fs::create_dir_all(package.join("dist")).unwrap();
        let fixtures = project.join("tests/fixtures/public-plugins/macos-window/json-workbench");
        fs::copy(fixtures.join("plugin.json"), package.join("plugin.json")).unwrap();
        fs::copy(
            fixtures.join("window.html"),
            package.join("dist/window.html"),
        )
        .unwrap();
        for name in ["runtime.js", "window.js", "window.css"] {
            fs::copy(
                project
                    .join("examples/public-plugins/com.uipilot.demo-json-workbench/package/dist")
                    .join(name),
                package.join("dist").join(name),
            )
            .unwrap();
        }
        let sealed = PanelContent::released_fixture(
            &package,
            false,
            &PublicPluginHost {
                platform: PublicPlatform::Windows,
                version: [0, 22, 0],
                api_version: 1,
            },
        )
        .unwrap();
        let host = Arc::new(ManagementState::default());
        host.with(root, |m| {
            m.seed_candidate_panel(sealed);
            Ok(())
        })
        .unwrap();
        #[cfg(feature="macos-plugin-runtime-acceptance")]
        let _runtime = crate::public_plugins::launcher_runtime_macos::LauncherRuntime::local_service(host.clone());
        fs::remove_dir_all(&package).unwrap();
        let context = PluginRequestContext {
            plugin_id: "com.uipilot.json-workbench".into(),
            plugin_generation: 1,
            request_id: "public-request-0000000000000001".into(),
        };
        let authority = Arc::new(WebViewGuardAuthority::default());
        let attach = |session: u64| {
            let guard = authority
                .issue(WebViewGuardOwner::Content {
                    label: format!("fixture-{session}"),
                    plugin_id: context.plugin_id.clone(),
                    session_generation: session,
                })
                .unwrap();
            complete_bootstrap(&authority, &guard, &mut Navigation).unwrap();
            let update = WindowUpdate {
                request_id: context.request_id.clone(),
                input: "selected".into(),
                platform: "macos",
                theme: PluginInvocationTheme::Light,
                instance_number: 1,
                invoked_at: "2026-11-24T00:00:00Z".into(),
                data: json!({"ok":true}),
            };
            host.attach_guarded_window(
                root,
                &host.epoch().unwrap(),
                &context,
                1,
                session,
                authority.clone(),
                guard,
                update,
            )
            .unwrap()
        };
        let doc = attach(1);
        let file = root.join("chosen.json");
        fs::write(&file, "\u{feff}  文本🙂\n").unwrap();
        let focus = Arc::new(AtomicU64::new(0));
        let endpoint =
            |doc: Arc<WindowDocument>, path, choose: Arc<dyn Fn() + Send + Sync>| WindowEndpoint {
                host: host.clone(),
                doc,
                picker: Box::new(FakePicker {
                    path,
                    choose,
                    focus: focus.clone(),
                }),
            };
        let first = endpoint(doc.clone(), Some(file.clone()), Arc::new(|| {}));
        let call = |end: &WindowEndpoint, op, bytes: &[u8]| {
            serde_json::from_slice::<Value>(&end.route(op, bytes).unwrap().1).unwrap()
        };
        let get = serde_json::to_vec(
            &json!({"requestId":context.request_id,"op":{"operation":"get","key":"draft"}}),
        )
        .unwrap();
        let set=serde_json::to_vec(&json!({"requestId":context.request_id,"op":{"operation":"set","key":"draft","value":"私有值"}})).unwrap();
        assert_eq!(first.route(1, b"dist/window.html").unwrap().0, 2);
        assert!(first.route(1, b"dist/runtime.js").is_none());
        assert_eq!(call(&first, 28, &get)["data"], Value::Null);
        assert_eq!(call(&first, 28, &set)["error"], "ExpiredWindowSessionError");
        assert_eq!(call(&first, 3, b"")["instanceNumber"], 1);
        assert!(first.route(4, b"stale").is_none());
        assert_eq!(call(&first, 4, context.request_id.as_bytes()), true);
        assert_eq!(call(&first, 28, &set)["data"], Value::Null);
        #[cfg(feature="macos-plugin-runtime-acceptance")]
        {
            assert_eq!(call(&first,27,b"")["actions"], true);
            let run = |action,payload| call(&first,30,&serde_json::to_vec(&json!({"requestId":context.request_id,"action":action,"payload":payload})).unwrap());
            assert_eq!(run("format",json!({"text":"[1]"}))["data"]["formatted"],"[\n  1\n]");
            assert_eq!(run("save",json!({"text":"原文🙂","expectedRevision":0}))["data"]["revision"],1);
            assert_eq!(run("save",json!({"text":"迟到","expectedRevision":0}))["data"]["code"],"revision-conflict");
        }
        let selected = call(&first, 29, context.request_id.as_bytes());
        assert_eq!(
            selected["data"],
            json!({"name":"chosen.json","text":"  文本🙂\n","byteLength":16})
        );
        assert!(!selected.to_string().contains(root.to_str().unwrap()));
        assert_eq!(focus.load(Ordering::Relaxed), 1);
        let replaced = endpoint(attach(2), None, Arc::new(|| {}));
        assert!(first.route(28, &get).is_none());
        assert_eq!(call(&replaced, 28, &get)["data"], "私有值");
        call(&replaced, 3, b"");
        call(&replaced, 4, context.request_id.as_bytes());
        assert_eq!(
            call(&replaced, 29, context.request_id.as_bytes())["data"],
            Value::Null
        );
        let doc2 = replaced.doc.clone();
        let retire = doc2.clone();
        let stale = endpoint(doc2, Some(file), Arc::new(move || retire.close()));
        assert_eq!(
            call(&stale, 29, context.request_id.as_bytes())["error"],
            "ExpiredWindowSessionError"
        );
        assert_eq!(focus.load(Ordering::Relaxed), 2);
        #[cfg(feature="macos-plugin-runtime-acceptance")]
        {
            let init = _runtime.initialize_window(root,&host.epoch().unwrap(),&context.plugin_id,"default",1,"",PluginInvocationTheme::Light,1).unwrap();
            let guard = authority.issue(WebViewGuardOwner::Content {label:"reopened".into(),plugin_id:context.plugin_id.clone(),session_generation:3}).unwrap();
            complete_bootstrap(&authority,&guard,&mut Navigation).unwrap();
            let reopened = init.attach(3,authority.clone(),guard).unwrap();
            let update = reopened.take().unwrap();
            assert_eq!(update.data["text"],"原文🙂");
            assert_eq!(update.data["revision"],1);
            assert!(reopened.acknowledge(&update.request_id));
        }
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    #[test]
    fn separate_windows_can_run_while_one_handler_is_in_flight() {
        use crate::public_plugins::{launcher_runtime_macos::LauncherRuntime,window_document_macos::StorageOperation};
        use std::time::{Duration,Instant};
        let temp=Temp::new();
        let root=temp.root();
        let host=Arc::new(ManagementState::default());
        let runtime=LauncherRuntime::local_service(host.clone());
        let authority=Arc::new(WebViewGuardAuthority::default());
        let profile=PublicPluginHost {platform:PublicPlatform::Windows,version:[0,22,0],api_version:1};
        let ids=["com.test.window-a","com.test.window-b"];
        for id in ids {
            let pkg=root.join(id);
            fs::create_dir_all(pkg.join("dist")).unwrap();
            let mut manifest:Value=serde_json::from_str(include_str!("../../../tests/fixtures/public-plugins/macos-window/json-workbench/plugin.json")).unwrap();
            manifest["pluginId"]=json!(id);
            manifest["command"]["defaultName"]=json!(id.rsplit('.').next().unwrap());
            manifest["permissions"].as_array_mut().unwrap().push(json!("clipboard.write"));
            fs::write(pkg.join("plugin.json"),manifest.to_string()).unwrap();
            fs::write(pkg.join("dist/window.html"),"<html></html>").unwrap();
            fs::write(pkg.join("dist/runtime.js"),r#"
                export async function onCommand(i){return {requestId:i.requestId,data:null}}
                export async function onWindowAction(i,api){
                    if(i.action==='hold') { await api.storage.set('started',true); while(true){} }
                    if(i.action==='wait') {
                        await api.storage.set('started',true);
                        while(!await api.storage.get('release')) {
                            const start=Date.now(); while(Date.now()-start<10){}
                        }
                    }
                    await api.storage.set('last',i.payload);
                    return {requestId:i.requestId,data:i.payload}
                }
            "#).unwrap();
            let sealed=PanelContent::released_fixture(&pkg,false,&profile).unwrap();
            host.with(root,|m| {m.seed_candidate_panel(sealed);Ok(())}).unwrap();
        }
        let open=|id:&str,session| {
            let init=runtime.initialize_window(root,&host.epoch().unwrap(),id,"default",2,"",PluginInvocationTheme::Dark,1).unwrap();
            let guard=authority.issue(WebViewGuardOwner::Content {label:format!("window-{session}"),plugin_id:id.into(),session_generation:session}).unwrap();
            complete_bootstrap(&authority,&guard,&mut Navigation).unwrap();
            let doc=init.attach(session,authority.clone(),guard).unwrap();
            let update=doc.take().unwrap();
            assert!(doc.acknowledge(&update.request_id));
            doc
        };
        let a=open(ids[0],1);
        let b=open(ids[1],2);
        let closed_a=Arc::new(AtomicU64::new(0));
        let closed_b=Arc::new(AtomicU64::new(0));
        for (doc, counter) in [(&a,closed_a.clone()), (&b,closed_b.clone())] {
            assert!(doc.notify_on_close(Box::new(move || {counter.fetch_add(1,Ordering::Relaxed);})));
        }
        let action=|doc:&WindowDocument,name:&str| runtime.window_action(doc,serde_json::from_value(json!({
            "requestId":doc.context.request_id,"action":name,"payload":"界面"
        })).unwrap());
        std::thread::scope(|scope| {
            let in_flight=scope.spawn(||action(&a,"hold"));
            let until=Instant::now()+Duration::from_secs(4);
            while a.storage(&a.context.request_id,StorageOperation::Get{key:"started".into()}).unwrap()!=json!(true) {
                assert!(Instant::now()<until && !in_flight.is_finished());
                std::thread::yield_now();
            }
            assert_eq!(action(&a,"echo"),Err("WindowRequestBusyError"));
            host.reset_page(); // Hiding the main launcher retires its request owners only.
            assert_eq!(action(&b,"echo"),Ok(json!("界面")));
            assert!(!in_flight.is_finished());
            let other = scope.spawn(|| action(&b,"wait"));
            let until=Instant::now()+Duration::from_secs(4);
            while b.storage(&b.context.request_id,StorageOperation::Get{key:"started".into()}).unwrap()!=json!(true) {
                assert!(Instant::now()<until && !other.is_finished());
                std::thread::yield_now();
            }
            host.with(root,|manager|{
                let revision=manager.list()?.revision;
                let revoked=manager.permission(ids[0],crate::manifest::PublicPermission::ClipboardWrite,false,&revision)?;
                let granted=manager.permission(ids[0],crate::manifest::PublicPermission::ClipboardWrite,true,&revoked.revision)?;
                let disabled=manager.enabled(ids[0],false,&granted.revision)?;
                manager.remove(ids[0],&disabled.revision)?;
                Ok(())
            }).unwrap();
            assert_eq!(in_flight.join().unwrap(),Err("WindowRequestCancelledError"));
            assert!(!a.current());
            assert!(a.storage(&a.context.request_id,StorageOperation::Get{key:"started".into()}).is_err());
            assert_eq!(closed_a.load(Ordering::Relaxed),1);
            assert_eq!(closed_b.load(Ordering::Relaxed),0);
            assert!(!other.is_finished());
            b.storage(&b.context.request_id, StorageOperation::Set{key:"release".into(),value:json!(true)}).unwrap();
            assert_eq!(other.join().unwrap(),Ok(json!("界面")));
            assert_eq!(action(&b,"echo"),Ok(json!("界面")));
        });
        // An untrusted inventory still retires every document and native callback.
        fs::write(root.join("plugin-management-v1/inventory/com.uipilot.inventory/plugins.json"),b"{}").unwrap();
        assert!(host.with(root,|m|m.list()).is_err());
        assert!(!b.current());
        assert_eq!(closed_b.load(Ordering::Relaxed),1);

    }

    #[cfg(feature="macos-plugin-runtime-acceptance")]
    #[test]
    fn released_pomodoro_survives_window_close_and_claims_once_after_a_continuous_clock_jump() {
        use crate::public_plugins::{launcher_runtime_macos::LauncherRuntime,notifications_macos::Notifications,timer_macos::Timers,timers::Clock};
        struct Time(AtomicU64);
        impl Clock for Time {fn now_ms(&self)->u64{self.0.load(Ordering::Acquire)}}
        let temp=Temp::new();
        let root=temp.root();
        let host=Arc::new(ManagementState::default());
        let events=Arc::new(std::sync::Mutex::new(Vec::new()));
        let observed=events.clone();
        let notices=Notifications::new(Arc::new(crate::macos_messages::Messages::load(root)),move |_,_,text|observed.lock().unwrap().push(text.to_owned()));
        assert!(host.notifications.set(notices.clone()).is_ok());
        let clock=Arc::new(Time(AtomicU64::new(10_000)));
        let timers=Timers::new(clock.clone(),notices);
        struct Speaker(std::sync::mpsc::Sender<bool>);
        impl crate::public_plugins::timer_audio_macos::Output for Speaker {
            fn start(&mut self,bytes:&[u8])->bool{
                assert_eq!(bytes,include_bytes!("../../../examples/public-plugins/com.uipilot.pomodoro/package/assets/sounds/timer-alarm.wav"));
                self.0.send(true).unwrap();
                true
            }
            fn stop(&mut self){self.0.send(false).unwrap();}
        }
        let (send,receive)=std::sync::mpsc::channel();
        timers.attach_output(Box::new(Speaker(send)));
        assert!(host.register_timers(timers.clone()));
        let runtime=LauncherRuntime::local_service(host.clone());
        #[cfg(not(any(feature = "macos-plugin-local-qa", feature = "macos-plugin-signed-presentation")))]
        {
            let pkg=Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("examples/public-plugins/com.uipilot.pomodoro/package");
            let sealed=PanelContent::released_fixture(&pkg,false,&PublicPluginHost{platform:PublicPlatform::Windows,version:[0,22,0],api_version:1}).unwrap();
            host.with(root,|m|{m.seed_candidate_panel(sealed);Ok(())}).unwrap();
        }
        #[cfg(any(feature = "macos-plugin-local-qa", feature = "macos-plugin-signed-presentation"))]
        {
            use crate::public_plugins::management_macos::SourceKind;
            host.enable_signed_network_candidate();
            let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/launcher-local-qa/pomodoro-1.2.0-local-qa.uipilot-plugin");
            let preview = host.with(root, |m| {
                #[cfg(all(feature="macos-plugin-signed-presentation",not(feature="macos-plugin-local-qa")))]
                m.use_signed_window_test_profile();
                let revision = m.list()?.revision;
                let selection = m.reserve(SourceKind::Archive, &revision)?;
                m.selected(selection, Some(&fixture))
            }).unwrap().unwrap();
            host.commit_install(root,host.epoch().unwrap(),&preview.token,&preview.expected_revision,preview.required_permissions).unwrap();
        }
        let authority=Arc::new(WebViewGuardAuthority::default());
        let id="com.uipilot.pomodoro";
        let open=|session|{
            let revision = host.with(root, |m| m.list()).unwrap().revision.parse().unwrap();
            let init=runtime.initialize_window(root,&host.epoch().unwrap(),id,"default",revision,"离线计时完成",PluginInvocationTheme::Dark,1).unwrap();
            let guard=authority.issue(WebViewGuardOwner::Content{label:format!("pomodoro-{session}"),plugin_id:id.into(),session_generation:session}).unwrap();
            complete_bootstrap(&authority,&guard,&mut Navigation).unwrap();
            let doc=init.attach(session,authority.clone(),guard).unwrap();
            assert!(doc.resource("assets/sounds/timer-alarm.wav").is_none());
            let update=doc.take().unwrap();
            assert_eq!(update.data["completionMessage"],"离线计时完成");
            let endpoint=WindowEndpoint{host:host.clone(),doc,picker:Box::new(FakePicker{path:None,choose:Arc::new(||{}),focus:Default::default()})};
            (endpoint,update.request_id)
        };
        let (first,rid)=open(1);
        let timer=|end:&WindowEndpoint,rid:&str,op:Value|{
            let bytes=serde_json::to_vec(&json!({"requestId":rid,"op":op})).unwrap();
            serde_json::from_slice::<Value>(&end.route(32,&bytes).unwrap().1).unwrap()
        };
        let start=json!({"operation":"start","input":{"durationMs":600_000,"completionMessage":"离线计时完成"}});
        assert_eq!(timer(&first,"stale-request",json!({"operation":"getState"}))["error"],"ExpiredWindowSessionError");
        assert_eq!(timer(&first,&rid,json!({"operation":"getState"}))["data"]["phase"],"idle");
        assert_eq!(timer(&first,&rid,start.clone())["error"],"ExpiredWindowSessionError");
        assert!(first.doc.acknowledge(&rid));
        assert_eq!(timer(&first,&rid,start)["data"]["phase"],"running");
        host.with(root, |manager| manager.favorite(id, "default", true)).unwrap();
        assert!(first.doc.current());
        clock.0.fetch_add(60_000,Ordering::AcqRel);
        assert_eq!(timer(&first,&rid,json!({"operation":"stop"}))["data"]["remainingMs"],540_000);
        assert_eq!(timer(&first,&rid,json!({"operation":"start"}))["data"]["phase"],"running");
        first.doc.close();
        clock.0.fetch_add(3_600_000,Ordering::AcqRel);
        timers.wake_test(); timers.wake_test();
        assert_eq!(*events.lock().unwrap(),vec!["离线计时完成".to_owned()]);
        assert!(receive.recv_timeout(std::time::Duration::from_secs(2)).unwrap());
        timers.focus(true);
        assert!(!receive.recv_timeout(std::time::Duration::from_secs(2)).unwrap());
        let (second,rid)=open(2);
        assert_eq!(timer(&second,&rid,json!({"operation":"getState"}))["data"]["phase"],"fired");
        assert!(second.doc.acknowledge(&rid));
        assert_eq!(timer(&second,&rid,json!({"operation":"reset"}))["data"]["phase"],"idle");
        #[cfg(any(feature = "macos-plugin-local-qa", feature = "macos-plugin-signed-presentation"))]
        for (n, permission) in [
            crate::manifest::PublicPermission::TimerControl,
            crate::manifest::PublicPermission::NotificationsPublish,
            crate::manifest::PublicPermission::UiWindow,
        ].into_iter().enumerate() {
            let (window, rid) = open(10 + n as u64);
            assert!(window.doc.acknowledge(&rid));
            assert_eq!(timer(&window, &rid, json!({"operation":"start","input":{"durationMs":600_000,"completionMessage":"cancelled"}}))["data"]["phase"], "running");
            host.with(root, |m| {
                let revision = m.list()?.revision;
                let disabled = m.permission(id, permission, false, &revision)?;
                m.permission(id, permission, true, &disabled.revision)?;
                Ok(())
            }).unwrap();
            assert!(!window.doc.current());
            clock.0.fetch_add(600_001, Ordering::AcqRel);
            timers.wake_test();
            assert_eq!(events.lock().unwrap().len(), 1);
        }
        timers.shutdown();
    }

}
