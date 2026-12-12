//! Guarded independent-window documents. Each plugin has one current content
//! document; replacing it retires its captured storage, picker and action facades.
use super::{
    file_open::{self, FileOpenError, OpenedText},
    package_macos::WindowContent,
    package_rules::canonical_relative_path,
    request_contract::{PluginInvocationTheme, PluginRequestContext},
    storage::WindowStorage,
    storage_document::PluginStorageError,
    webview_audio_guard::{WebViewGuardAuthority, WebViewGuardHandle},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WindowUpdate {
    pub(super) request_id: String,
    pub(super) input: String,
    pub(super) platform: &'static str,
    pub(super) theme: PluginInvocationTheme,
    pub(super) invoked_at: String,
    pub(super) instance_number: u8,
    pub(super) data: Value,
}
enum Phase {
    Prepared(WindowUpdate),
    Delivered,
    Active,
    Closed,
}
pub(super) struct WindowDocument {
    pub(super) content: WindowContent,
    pub(super) context: PluginRequestContext,
    pub(super) revision: u64,
    pub(super) theme: PluginInvocationTheme,
    session: u64,
    guard: WebViewGuardHandle,
    authority: Arc<WebViewGuardAuthority>,
    storage: Arc<WindowStorage>,
    phase: Mutex<Phase>,
    pub(super) timer_signal: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>>,
    on_close: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    action: Mutex<std::sync::Weak<super::launcher_runtime_macos::panel::Permit>>,
}
impl WindowDocument {
    pub(super) fn current(&self) -> bool {
        self.authority
            .guarded_content(&self.guard, &self.content.plugin_id, self.session)
            && self
                .phase
                .lock()
                .is_ok_and(|p| !matches!(*p, Phase::Closed))
    }
    pub(super) fn guarded(&self, handle: &WebViewGuardHandle) -> bool {
        self.guard == *handle
            && Arc::ptr_eq(&self.guard.instance(), &handle.instance())
            && self.current()
    }
    pub(super) fn active(&self) -> bool {
        self.current() && self.phase.lock().is_ok_and(|p| matches!(*p, Phase::Active))
    }
    pub(super) fn session(&self) -> u64 {
        self.session
    }
    pub(super) fn take(&self) -> Option<WindowUpdate> {
        if !self.current() {
            return None;
        }
        let mut phase = self.phase.lock().ok()?;
        if !matches!(*phase, Phase::Prepared(_)) {
            return None;
        }
        match std::mem::replace(&mut *phase, Phase::Delivered) {
            Phase::Prepared(update) => Some(update),
            _ => None,
        }
    }
    pub(super) fn acknowledge(&self, request: &str) -> bool {
        if self.context.request_id != request || !self.current() {
            return false;
        }
        let mut phase = self.phase.lock().unwrap();
        if !matches!(*phase, Phase::Delivered) {
            return false;
        }
        *phase = Phase::Active;
        true
    }
    pub(super) fn begin_action(&self, request: &str, permit: &Arc<super::launcher_runtime_macos::panel::Permit>) -> Result<(), &'static str> {
        let mut action = self.action.lock().map_err(|_| "ExpiredWindowSessionError")?;
        if !self.content.actions || !self.current() || self.context.request_id != request { return Err("ExpiredWindowSessionError"); }
        if !self.active() || action.upgrade().is_some() { return Err("WindowRequestBusyError"); }
        *action = Arc::downgrade(permit);
        Ok(())
    }
    pub(super) fn signal_timer(&self) {
        if self.current(){if let Some(signal)=self.timer_signal.get(){signal();}}
    }
    pub(super) fn timer(&self,request:&str,call:super::timer_macos::TimerCall,service:Option<&super::timer_macos::Timers>)->Result<super::timers::PluginTimerState,&'static str>{
        if request!=self.context.request_id || !self.authority.guarded_content(&self.guard,&self.content.plugin_id,self.session){return Err("ExpiredWindowSessionError");}
        let phase=self.phase.lock().map_err(|_|"ExpiredWindowSessionError")?;
        if matches!(*phase,Phase::Closed) || call.mutates() && !matches!(*phase,Phase::Active){return Err("ExpiredWindowSessionError");}
        let alarm=self.content.alarm.as_ref().ok_or("PermissionDenied")?;
        service.ok_or("TimerUnavailable")?.call(alarm,call)
    }
    pub(super) fn notify_on_close(&self, callback:Box<dyn FnOnce() + Send>) -> bool {
        let Ok(mut slot) = self.on_close.lock() else { return false; };
        if slot.is_some() || !self.current() { return false; }
        *slot=Some(callback); true
    }
    pub(super) fn close(&self) {
        *self.phase.lock().unwrap_or_else(|e| e.into_inner()) = Phase::Closed;
        if let Some(permit) = self.action.lock().ok().and_then(|a| a.upgrade()) { permit.cancel(); }
        self.authority.revoke(&self.guard);
        self.storage.retire();
        let notify = self.on_close.lock().ok().and_then(|mut f|f.take());
        if let Some(notify) = notify { notify(); }
    }
    pub(super) fn resource(&self, path: &str) -> Option<(&'static str, &[u8])> {
        self.current().then_some(())?;
        self.content.resource(&canonical_relative_path(path).ok()?)
    }
    pub(super) fn storage(
        &self,
        request: &str,
        op: StorageOperation,
    ) -> Result<Value, &'static str> {
        let allowed = || self.context.request_id == request && self.current();
        if !allowed() || !matches!(op, StorageOperation::Get { .. }) && !self.active() {
            return Err("ExpiredWindowSessionError");
        }
        let result = op.apply(&self.storage);
        if !allowed() {
            return Err("ExpiredWindowSessionError");
        }
        result.map_err(|e| match e {
            PluginStorageError::InvalidScope => "ExpiredWindowSessionError",
            PluginStorageError::InvalidKey => "InvalidKey",
            PluginStorageError::InvalidValue => "InvalidValue",
            PluginStorageError::QuotaExceeded => "QuotaExceeded",
            _ => "Storage",
        })
    }
    fn file_access(&self, request: &str) -> Result<(), FileOpenError> {
        if !self.active() || self.context.request_id != request {
            return Err(FileOpenError::ExpiredWindowSessionError);
        }
        if !self.content.files_declared || !self.content.files_granted {
            return Err(FileOpenError::FileOpenPermissionError);
        }
        Ok(())
    }
    pub(super) fn open_text(
        &self,
        request: &str,
        pickers: &FilePickers,
        choose: impl FnOnce() -> Result<Option<PathBuf>, FileOpenError>,
        finish: impl FnOnce(bool),
    ) -> Result<Option<OpenedText>, FileOpenError> {
        self.file_access(request)?;
        if pickers
            .0
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(FileOpenError::FileOpenBusyError);
        }
        struct Physical<'a>(&'a AtomicBool);
        impl Drop for Physical<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _physical = Physical(&pickers.0);
        let result=file_open::select_and_read(
            || self.file_access(request),
            choose,
            |path: &Path| file_open::read_selected(path),
            ||Ok(()),
        );
        finish(self.file_access(request).is_ok());
        self.file_access(request)?;
        result
    }
}
#[derive(Default)]
pub(super) struct FilePickers(AtomicBool);
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum StorageOperation {
    Get { key: String },
    Set { key: String, value: Value },
    Remove { key: String },
}
impl StorageOperation {
    pub(super) fn apply(self, store: &WindowStorage) -> Result<Value, PluginStorageError> {
        match self {
            StorageOperation::Get { key } => {
                store.get(&key).map(|v| v.unwrap_or(Value::Null))
            }
            StorageOperation::Set { key, value } => {
                store.set(&key, value).map(|_| Value::Null)
            }
            StorageOperation::Remove { key } => store.remove(&key).map(|_| Value::Null),
        }
    }
}
#[derive(Default)]
pub(super) struct WindowDocuments(BTreeMap<String, Arc<WindowDocument>>);
#[cfg(test)]
thread_local! {pub(super) static BEFORE_WINDOW_SWAP: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const {std::cell::RefCell::new(None)};}
impl WindowDocuments {
    pub(super) fn document(&self,id:&str)->Option<Arc<WindowDocument>>{self.0.get(id).cloned()}
    pub(super) fn attach(
        &mut self,
        content: WindowContent,
        storage: Arc<WindowStorage>,
        context: PluginRequestContext,
        revision: u64,
        session: u64,
        authority: Arc<WebViewGuardAuthority>,
        guard: WebViewGuardHandle,
        update: WindowUpdate,
    ) -> Option<Arc<WindowDocument>> {
        self.attach_if(content,storage,context,revision,session,authority,guard,update,|swap| {swap();true})
    }
    pub(super) fn attach_if(
        &mut self, content:WindowContent, storage:Arc<WindowStorage>, context:PluginRequestContext,
        revision:u64, session:u64, authority:Arc<WebViewGuardAuthority>, guard:WebViewGuardHandle,
        update:WindowUpdate, commit:impl FnOnce(&mut dyn FnMut()) -> bool,
    ) -> Option<Arc<WindowDocument>> {
        if !context.valid_shape()
            || context.plugin_id != content.plugin_id
            || update.request_id != context.request_id
            || !authority.guarded_content(&guard, &content.plugin_id, session)
            || !super::content_json::valid_json(&update.data)
        {
            return None;
        }
        let id = content.plugin_id.clone();
        if self.0.get(&id).is_some_and(|doc| doc.guarded(&guard)) {
            return None;
        }
        let doc = Arc::new(WindowDocument {
            theme: update.theme,
            content,
            storage,
            context,
            revision,
            session,
            authority,
            guard,
            phase: Mutex::new(Phase::Prepared(update)),
            action: Default::default(),
            on_close: Default::default(),
            timer_signal: Default::default(),
        });
        #[cfg(test)]
        BEFORE_WINDOW_SWAP.with(|hook| { if let Some(hook) = hook.take() { hook(); } });
        let mut old = None;
        if !commit(&mut || { old = self.0.insert(id.clone(), doc.clone()); }) { return None; }
        if let Some(old) = old { old.close(); }
        Some(doc)
    }
    pub(super) fn active_for_update(&self, plugin: Option<&str>) -> bool {
        // Closed documents can still be held by a delayed native callback.
        self.0.iter().any(|(id, doc)| doc.current()
            && (plugin.is_none_or(|plugin| plugin == id) || !doc.active()))
    }
    pub(super) fn inventory_changed(&mut self, revision: u64) {
        self.0.retain(|_, doc| {
            if doc.revision != revision && !doc.active() {
                doc.close();
                false
            } else {
                doc.current()
            }
        });
    }
    pub(super) fn close(&mut self) {
        for (_, doc) in std::mem::take(&mut self.0) {
            doc.close();
        }
    }
}
