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

pub(crate) const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src data:; connect-src 'none'; media-src 'none'; object-src 'none'; frame-src 'none'; worker-src 'none'; base-uri 'none'; form-action 'none'";

enum UpdateState {
    Waiting,
    Queued(PluginPanelUpdate),
    Delivered(String),
    Acknowledged(String),
}

pub(crate) enum PastePayload{
    Text(String),
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    Mixed(crate::clipboard_history::PreparedPaste),
}
pub(crate) struct HistoryPaste {
    pub(crate) selected: bool,
    pub(crate) publication: Option<std::sync::mpsc::Sender<Result<(), &'static str>>>,
    pub(crate) record_id: String,
    pub(crate) show: u64,
    pub(crate) payload: PastePayload,
    pub(crate) lease: crate::panel_effects::EffectLease,
    pub(crate) history: Arc<crate::clipboard_history::PanelHistory>,
}
pub(crate) trait HistoryPastePort: Send + Sync {
    fn target(&self) -> Option<u64>;
    fn deliver(&self, paste: HistoryPaste);
}
#[cfg(feature="macos-plugin-runtime-acceptance")]
use super::launcher_runtime_macos::panel::launcher::{PanelCommand,Submission};
use super::panel_keys::HOST_KEY_ACK_TIMEOUT;

struct RoutedPasteKey {
    sequence: u64,
    delivered: std::time::Instant,
    claimed: bool,
}

impl RoutedPasteKey {
    fn claim(&mut self, sequence: u64) -> bool {
        if self.sequence != sequence || self.claimed || self.delivered.elapsed() > HOST_KEY_ACK_TIMEOUT { return false; }
        self.claimed = true;
        true
    }
}

#[test]
fn history_paste_key_expires_from_host_delivery_and_cannot_be_claimed_twice() {
    let now = std::time::Instant::now();
    let mut old = RoutedPasteKey { sequence: 3, delivered: now - HOST_KEY_ACK_TIMEOUT, claimed: false };
    assert!(!old.claim(3));
    let mut current = RoutedPasteKey { sequence: 4, delivered: now, claimed: false };
    assert!(!current.claim(3));
    assert!(current.claim(4));
    assert!(!current.claim(4));
}

struct Attached {
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    launcher:Option<(PanelCommand,u64, std::sync::Weak<super::launcher_runtime_macos::panel::Permit>)>,
    content: PanelContent,
    speech: crate::panel_effects::SpeechOwner,
    speech_listener: Arc<std::sync::OnceLock<Arc<dyn Fn(crate::panel_effects::SpeechState)+Send+Sync>>>,
    images: Option<Arc<crate::macos_launcher_image_session::PanelImages>>,
    identity: Document,
    authority: Arc<WebViewGuardAuthority>,
    guard: WebViewGuardHandle,
    epoch: u64,
    generation: u64,
    revision: u64,
    ready: bool,
    key_ready: bool,
    status_sequence: u64,
    client_sequence: u64,
    route_sequence: u64,
    delivering_key: Option<(String,u64)>,
    paste_key: Option<RoutedPasteKey>,
    content_paste_key: Option<RoutedPasteKey>,
    pending_paste: Option<(u64, std::time::Instant, HistoryPaste)>,
    paste_lease: crate::panel_effects::EffectLease,
    theme: PluginInvocationTheme,
    action: Option<std::sync::Weak<super::launcher_runtime_macos::panel::Permit>>,
    keys: std::collections::VecDeque<(u64, super::panel_keys::HostKeyEnqueueInput)>,
    update: UpdateState,
}

impl Attached {
    fn retire_update(&mut self) {
        if let Some(action) = self.action.as_ref().and_then(|a| a.upgrade()) { action.cancel(); }
        self.keys.clear();
        self.paste_key = None;
        self.content_paste_key = None;
        self.pending_paste = None;
        self.paste_lease.revoke();
        self.paste_lease = crate::panel_effects::EffectLease::new();
        self.update = UpdateState::Waiting;
    }
}

#[derive(Default)]
pub(super) struct PanelDocuments {
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    last_launcher_session:u64,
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
        static NEXT_OWNER:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(1);
        let owner=NEXT_OWNER.fetch_update(std::sync::atomic::Ordering::Relaxed,std::sync::atomic::Ordering::Relaxed,|n|n.checked_add(1)).ok()?;
        self.close();
        let identity = Document::attached(content.plugin_id.clone(), "default".into(), epoch);
        let speech_listener=Arc::new(std::sync::OnceLock::<Arc<dyn Fn(crate::panel_effects::SpeechState)+Send+Sync>>::new());
        let listener=speech_listener.clone();
        let speech=crate::panel_effects::SpeechOwner {
            key:format!("mac-panel-speech-{owner}"),
            session:crate::panel_effects::EffectLease::new(),
            authorization:crate::panel_effects::EffectLease::new(),
            publish:Arc::new(move |state|{if let Some(callback)=listener.get(){callback(state);}}),
        };
        if !content.speech_granted {speech.authorization.revoke();}
        self.active = Some(Attached {speech,speech_listener,
            #[cfg(feature="macos-plugin-runtime-acceptance")] launcher:None,
            images: content.image_input.then(|| Arc::new(crate::macos_launcher_image_session::PanelImages::new(epoch))),
            content,
            identity: identity.clone(),
            ready: false,
            key_ready: false,
            status_sequence: 0,
            client_sequence: 0,
            route_sequence: 0, delivering_key:None, paste_key:None, content_paste_key:None, pending_paste:None, paste_lease:crate::panel_effects::EffectLease::new(),
            theme:PluginInvocationTheme::Dark, action:None,
            keys: Default::default(),
            update: UpdateState::Waiting,
            guard,
            authority,
            epoch,
            generation,
            revision,
        });
        Some(identity)
    }

    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn attach_launcher(&mut self, command:PanelCommand, content:PanelContent,session:u64,
        authority:Arc<WebViewGuardAuthority>,guard:WebViewGuardHandle)->Option<Document>{
        // Only an explicitly closed previous launcher page can be replaced.
        if self.active.is_some() || session<=self.last_launcher_session {return None;}
        let doc=self.attach(content,session,command.generation,command.revision,authority,guard)?;
        self.last_launcher_session=session;
        self.active.as_mut()?.launcher=Some((command,0,Default::default()));
        Some(doc)
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn adopt_share_target(&mut self, doc:&Document, command:PanelCommand, session:u64) -> bool {
        if !self.current(doc) || session <= self.last_launcher_session { return false; }
        let Some(active) = self.active.as_mut() else { return false; };
        if active.epoch!=session || active.generation!=command.generation || active.revision!=command.revision
            || active.content.plugin_id!=command.plugin || active.launcher.is_some() { return false; }
        active.launcher=Some((command,0,Default::default()));
        self.last_launcher_session=session;
        true
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn reserve_launcher_submission(&mut self,session:u64,intent:u64,input:&str)->Option<Submission>{
        let doc=self.active.as_ref()?.identity.clone();
        if !self.current(&doc){return None;}
        let active=self.active.as_mut()?;
        let (command,previous,run)=active.launcher.as_mut()?;
        if active.epoch!=session || intent<=*previous || (command.required && input.trim().is_empty()){return None;}
        if let Some(run)=run.upgrade(){run.cancel();}
        *previous=intent;
        let command=command.clone();
        active.retire_update();
        Some(Submission{doc,command,intent})
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn submission_current(&self,sub:&Submission)->bool{
        self.current(&sub.doc) && self.active.as_ref().and_then(|d|d.launcher.as_ref()).is_some_and(|(_,intent,_)|*intent==sub.intent)
    }
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(super) fn bind_launcher_submission(&mut self,sub:&Submission,permit:&Arc<super::launcher_runtime_macos::panel::Permit>)->bool{
        if !self.submission_current(sub){return false;}
        self.active.as_mut().unwrap().launcher.as_mut().unwrap().2=Arc::downgrade(permit);true
    }
    pub(super) fn active_for_update(&self) -> bool {
        self.active.as_ref().is_some_and(|doc| self.current(&doc.identity))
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
            #[cfg(feature="macos-plugin-runtime-acceptance")]
            if let Some(run)=doc.launcher.as_ref().and_then(|(_,_,w)|w.upgrade()){run.cancel();}
            if let Some(action) = doc.action.and_then(|a| a.upgrade()) { action.cancel(); }
            if let Some(storage) = doc.content.storage { storage.retire(); }
            doc.paste_lease.revoke();
            doc.speech.session.revoke();
            doc.authority.revoke(&doc.guard);
            if let Some(images) = doc.images {
                let notifications = images.close();
                if !notifications.is_empty() {
                    tauri::async_runtime::spawn_blocking(move || { for retire in notifications { retire(); } });
                }
            }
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

    pub(super) fn action_enabled(&self, caller: &Document) -> bool {
        self.current(caller) && self.active.as_ref().is_some_and(|doc| doc.content.runtime_actions)
    }
    pub(super) fn begin_action(&mut self, caller: &Document, request: &str, permit: &Arc<super::launcher_runtime_macos::panel::Permit>) -> Result<(String,u64,u64,PluginInvocationTheme), &'static str> {
        if !self.action_enabled(caller) { return Err("ExpiredPanelSession"); }
        let doc = self.active.as_mut().ok_or("ExpiredPanelSession")?;
        if !matches!(doc.update,UpdateState::Acknowledged(_)) || doc.delivering_key.is_some() { return Err("PanelRequestBusyError"); }
        if !matches!(&doc.update,UpdateState::Acknowledged(id) if id == request) { return Err("ExpiredPanelSession"); }
        if doc.action.as_ref().and_then(|a| a.upgrade()).is_some() { return Err("PanelRequestBusyError"); }
        doc.action = Some(Arc::downgrade(permit));
        Ok((doc.content.plugin_id.clone(),doc.generation,doc.revision,doc.theme))
    }
    pub(super) fn images(&self, caller: &Document) -> Option<Arc<crate::macos_launcher_image_session::PanelImages>> {
        if !self.current(caller) { return None; }
        self.active.as_ref()?.images.clone()
    }
    pub(super) fn speech_declared(&self,doc:&Document)->Option<bool>{
        self.current(doc).then(||self.active.as_ref().unwrap().content.speech_declared)
    }
    pub(super) fn watch_speech(&self,doc:&Document,callback:Arc<dyn Fn(crate::panel_effects::SpeechState)+Send+Sync>)->bool{
        self.current(doc) && self.active.as_ref().is_some_and(|a|a.content.speech_declared && a.speech_listener.set(callback).is_ok())
    }
    pub(super) fn speech_owner(&self,doc:&Document)->Result<crate::panel_effects::SpeechOwner,&'static str>{
        if !self.current(doc){return Err("ExpiredPanelSession");}
        let active=self.active.as_ref().ok_or("ExpiredPanelSession")?;
        if !active.content.speech_declared || !active.content.speech_granted {return Err("PermissionDenied");}
        Ok(active.speech.clone())
    }
    pub(super) fn clipboard(&self, caller: &Document) -> Result<(bool,bool), &'static str> {
        if !self.current(caller) {return Err("ExpiredPanelSession");}
        let content=&self.active.as_ref().ok_or("ExpiredPanelSession")?.content;
        Ok((content.clipboard_declared,content.clipboard_granted))
    }
    pub(super) fn pending_history(&self, caller: &Document) -> Option<Arc<crate::clipboard_history::macos_owner::PendingPanel>> {
        if !self.current(caller) {return None;}
        self.active.as_ref()?.content.pending_history.clone()
    }
    pub(super) fn history(&self, caller: &Document) -> Result<Arc<crate::clipboard_history::PanelHistory>, crate::clipboard_history::ClipboardHistoryBridgeError> {
        use crate::clipboard_history::ClipboardHistoryBridgeError as Error;
        if !self.current(caller) { return Err(Error::ExpiredPanelSession); }
        self.active.as_ref().and_then(|doc| doc.content.history.clone().or_else(|| doc.content.pending_history.as_ref()?.scope())).filter(|scope| scope.current()).ok_or(Error::PermissionDenied)
    }
    pub(super) fn storage(&self, caller: &Document, mutable: bool) -> Result<Arc<super::storage::WindowStorage>, &'static str> {
        if !self.current(caller) { return Err("ExpiredWindowSessionError"); }
        let doc = self.active.as_ref().ok_or("ExpiredWindowSessionError")?;
        if mutable && !doc.ready { return Err("ExpiredWindowSessionError"); }
        doc.content.storage.clone().ok_or("Storage")
    }
    pub(super) fn mutable_history(&self, caller: &Document) -> Result<(Arc<crate::clipboard_history::PanelHistory>, crate::panel_effects::EffectLease), crate::clipboard_history::ClipboardHistoryBridgeError> {
        let scope = self.history(caller)?;
        if !self.active.as_ref().is_some_and(|doc| doc.ready) {
            return Err(crate::clipboard_history::ClipboardHistoryBridgeError::ExpiredPanelSession);
        }
        Ok((scope, self.active.as_ref().unwrap().speech.session.clone()))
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
    pub(super) fn host_control_epoch(&self, caller: &Document) -> Option<u64> {
        if !self.current(caller) { return None; }
        let active = self.active.as_ref()?;
        active.ready.then_some(active.epoch)
    }
    pub(super) fn status(&mut self, caller: &Document, sequence: &str, status: crate::panel_status::PanelStatus) -> Option<crate::panel_status::PanelStatusEvent> {
        if !self.current(caller) || !status.valid() { return None; }
        let doc = self.active.as_mut()?;
        let n: u64 = sequence.parse().ok()?;
        if !doc.ready || n.to_string() != sequence || n <= doc.status_sequence { return None; }
        doc.status_sequence = n;
        Some(crate::panel_status::PanelStatusEvent { session_epoch:doc.epoch.to_string(), sequence:sequence.to_owned(), status })
    }
    pub(super) fn can_share(&self, caller: &Document) -> bool {
        self.current(caller) && self.active.as_ref().is_some_and(|doc| doc.content.share_source)
    }
    pub(super) fn source_theme(&self, caller: &Document, request:&str) -> Option<PluginInvocationTheme> {
        if self.share_request(caller)!=Some(request) {return None;}
        self.active.as_ref().map(|doc|doc.theme)
    }
    pub(super) fn share_request(&self, caller: &Document) -> Option<&str> {
        if !self.can_share(caller) { return None; }
        match &self.active.as_ref()?.update {
            UpdateState::Acknowledged(request) => Some(request),
            _ => None,
        }
    }
    pub(super) fn receiver_revision(&self, caller: &Document) -> Option<u64> {
        if !self.current(caller) { return None; }
        let doc = self.active.as_ref()?;
        doc.content.share_receiver.then_some(doc.revision)
    }

    pub(super) fn needs_keys(&self, caller: &Document) -> Option<bool> {
        if !self.current(caller) { return None; }
        Some(!self.active.as_ref()?.content.host_keys.is_empty())
    }
    pub(super) fn key_receiver(&mut self, caller: &Document) -> bool {
        if self.needs_keys(caller) != Some(true) { return false; }
        !std::mem::replace(&mut self.active.as_mut().unwrap().key_ready, true)
    }
    pub(super) fn queue_key(&mut self, caller: &Document, input: super::panel_keys::HostKeyEnqueueInput) -> Option<bool> {
        if !self.current(caller) || !input.valid_chord() { return None; }
        let doc = self.active.as_mut()?;
        if !doc.ready || !doc.key_ready || !matches!(doc.update, UpdateState::Acknowledged(_))
            || !doc.content.host_keys.contains(&input.declaration) || input.client_sequence <= doc.client_sequence { return None; }
        if doc.client_sequence.checked_add(1) != Some(input.client_sequence) || input.client_sequence == u64::MAX {
            self.close(); return None;
        }
        doc.client_sequence = input.client_sequence;
        if doc.keys.len() >= 8 { return None; }
        doc.route_sequence = doc.route_sequence.checked_add(1)?;
        doc.keys.push_back((doc.route_sequence,input));
        Some(doc.content.host_key_focus == super::manifest::PanelHostKeyFocus::Content)
    }
    pub(super) fn take_key(&mut self, caller: &Document) -> Option<serde_json::Value> {
        if !self.current(caller) { return None; }
        let doc = self.active.as_mut()?;
        let UpdateState::Acknowledged(request) = &doc.update else { return None };
        if doc.delivering_key.is_some() {return None;}
        let (seq,input) = doc.keys.pop_front()?;
        doc.paste_key = (input.declaration == super::manifest::PanelHostKeyDeclaration::Enter).then(|| RoutedPasteKey {
            sequence: seq, delivered: std::time::Instant::now(), claimed: false,
        });
        doc.delivering_key=Some((request.clone(),seq));
        Some(serde_json::json!({"requestId":request,"event":{"key":input.key,"ctrlKey":input.ctrl_key,"metaKey":input.meta_key,"shiftKey":input.shift_key,
            "altKey":input.alt_key,"sessionEpoch":doc.epoch.to_string(),"routeSequence":seq.to_string()}}))
    }
    /// Called only by AppKit's content-view key delivery, never by the page port.
    pub(super) fn content_enter(&mut self, caller: &Document, pressed: bool) {
        if !self.current(caller) {return;}
        let Some(doc) = self.active.as_mut() else {return;};
        doc.content_paste_key = None;
        // Losing focus or receiving a fresh physical Enter cancels an earlier
        // selection whose admission reply was never observed.
        if doc.pending_paste.as_ref().is_some_and(|(_, _, paste)| paste.selected) {
            doc.pending_paste = None;
        }
        if !pressed || !doc.content.history_paste || doc.pending_paste.is_some()
            || doc.delivering_key.is_some() || !matches!(doc.update, UpdateState::Acknowledged(_)) {return;}
        if let Some(sequence) = doc.route_sequence.checked_add(1) {
            doc.route_sequence = sequence;
            doc.content_paste_key = Some(RoutedPasteKey { sequence, delivered:std::time::Instant::now(), claimed:false });
        }
    }
    pub(super) fn claim_content_enter(&mut self, caller:&Document, request:&str)
        -> Result<(u64,Arc<crate::clipboard_history::PanelHistory>, crate::panel_effects::EffectLease,Option<crate::panel_effects::EffectLease>), &'static str> {
        let history = self.history(caller).map_err(|e| e.code())?;
        let doc = self.active.as_mut().ok_or("ExpiredPanelSession")?;
        if !doc.content.history_paste {return Err("PermissionDenied");}
        if !matches!(&doc.update, UpdateState::Acknowledged(id) if id==request) {return Err("ExpiredPanelSession");}
        let key = doc.content_paste_key.as_mut().ok_or("ExpiredPanelSession")?;
        if !key.claim(key.sequence) {return Err("ExpiredPanelSession");}
        Ok((key.sequence,history,doc.paste_lease.clone(),doc.content.paste_authority.clone()))
    }
    pub(super) fn claim_paste(&mut self, caller: &Document, sequence: u64) -> Result<(Arc<crate::clipboard_history::PanelHistory>, crate::panel_effects::EffectLease,Option<crate::panel_effects::EffectLease>), &'static str> {
        let history = self.history(caller).map_err(|e|e.code())?;
        let doc = self.active.as_mut().ok_or("ExpiredPanelSession")?;
        if !doc.content.history_paste {return Err("PermissionDenied");}
        if !doc.paste_key.as_mut().is_some_and(|key| key.claim(sequence)) { return Err("ExpiredPanelSession"); }
        Ok((history, doc.paste_lease.clone(),doc.content.paste_authority.clone()))
    }
    pub(super) fn cancel_paste(&mut self, caller:&Document, sequence:u64, lease:&crate::panel_effects::EffectLease) {
        if !self.current(caller) || !lease.valid() { return; }
        if let Some(doc) = self.active.as_mut() {
            if doc.delivering_key.as_ref().is_some_and(|(_, seq)| *seq == sequence) && doc.pending_paste.is_none() {
                if let Some(key) = doc.paste_key.as_mut().filter(|k| k.sequence == sequence) { key.claimed = false; }
            }
        }
    }
    pub(super) fn stage_paste(&mut self, caller: &Document, sequence:u64, paste:HistoryPaste) -> bool {
        if !self.current(caller) || !paste.lease.valid() || !paste.history.current() { return false; }
        let Some(doc) = self.active.as_mut() else {return false;};
        let routed = doc.delivering_key.as_ref().is_some_and(|(_,seq)|*seq == sequence);
        let key = if routed { doc.paste_key.as_ref() } else { doc.content_paste_key.as_ref() };
        if doc.pending_paste.is_some() || !key.is_some_and(|k| k.sequence == sequence && k.claimed
            && k.delivered.elapsed() <= HOST_KEY_ACK_TIMEOUT) { return false; }
        // The SDK acknowledges the admitted effect on its next turn, after the
        // asynchronous Enter handler may already have finished.
        doc.pending_paste = Some((sequence, std::time::Instant::now(), paste));
        true
    }
    pub(super) fn observe_paste(&mut self, caller: &Document, sequence:u64) -> Option<HistoryPaste> {
        if !self.current(caller) { return None; }
        let doc = self.active.as_mut()?;
        if doc.pending_paste.as_ref()?.0 != sequence {return None;}
        let (_, at, paste) = doc.pending_paste.take()?;
        (at.elapsed() <= HOST_KEY_ACK_TIMEOUT && paste.lease.valid() && paste.history.current()).then_some(paste)
    }
    pub(super) fn finish_key(&mut self, caller:&Document, request:&str, sequence:&str) -> bool {
        if !self.current(caller) {return false;}
        let Some(doc)=self.active.as_mut() else {return false};
        if !doc.delivering_key.as_ref().is_some_and(|(id,seq)|id==request && seq.to_string()==sequence) {return false;}
        doc.paste_key=None; doc.delivering_key=None; true
    }
    pub(super) fn ready(&mut self, caller: &Document) -> bool {
        if !self.current(caller) {
            return false;
        }
        let Some(doc) = self.active.as_mut() else {
            return false;
        };
        if !doc.content.host_keys.is_empty() && !doc.key_ready { return false; }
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
        doc.retire_update();
        doc.theme = theme;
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

    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    pub(super) fn renderer_assets(&self, doc:&Document) -> Option<Vec<serde_json::Value>> {
        self.attached_entry(doc)?;
        self.active.as_ref()?.content.renderer_paths().map(|p| self.renderer_resource(doc,p)).collect()
    }
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    pub(super) fn last_key_route(&self, doc:&Document)->Option<String> {
        self.current(doc).then(||self.active.as_ref().map(|row|row.route_sequence.to_string())).flatten()
    }
    /// Transfer a single validated response to the browser process. The package path
    /// is relative to this exact document and can never identify a host file.
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(super) fn renderer_resource(&self, caller: &Document, path: &str) -> Option<serde_json::Value> {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let response = self.resource(caller, path)?;
        let headers = response.headers();
        Some(serde_json::json!({
            "path": path,
            "mime": headers.get("content-type")?.to_str().ok()?,
            "policy": headers.get("content-security-policy")?.to_str().ok()?,
            "cache": headers.get("cache-control")?.to_str().ok()?,
            "options": headers.get("x-content-type-options")?.to_str().ok()?,
            "content": STANDARD.encode(response.body())
        }))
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
        assert!(!panels.ready(&doc));
        assert!(panels.key_receiver(&doc));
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
