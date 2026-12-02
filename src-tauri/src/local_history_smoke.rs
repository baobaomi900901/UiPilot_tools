//! Exact launcher-smoke mode. The owned named board is never supplied through IPC.
use super::{enter, evaluate, input, stage, wait, ManagementState};
use crate::public_plugins::panel_native_macos::cef_launcher::{smoke_business_panel_painted, smoke_history_key};
use objc2_app_kit::NSPasteboard;
use objc2_foundation::NSString;
use serde_json::Value;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{AppHandle, Manager, WebviewWindow};

const SAMPLE: &str = "UiPilot private clipboard history sample";
static NAME: OnceLock<String> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());
static LISTED: AtomicBool = AtomicBool::new(false);
static KEY_DONE: AtomicBool = AtomicBool::new(false);
static TARGET_REJECTED: AtomicBool = AtomicBool::new(false);
static COPIED: AtomicBool = AtomicBool::new(false);

pub(crate) fn selected() -> bool {
    super::active() && matches!(std::env::var("UIPILOT_CLIPBOARD_HISTORY_SMOKE").as_deref(), Ok("1" | "read"))
}
pub(crate) fn access() -> MutexGuard<'static, ()> { LOCK.lock().unwrap() }

pub(crate) fn create_board() -> Option<String> {
    if !selected() { return None; }
    let _access = access();
    let name = NSPasteboard::pasteboardWithUniqueName().name().to_string();
    NAME.set(name.clone()).ok()?;
    Some(name)
}

fn with_board(action: impl FnOnce(&NSPasteboard) -> bool) -> bool {
    let Some(name) = NAME.get() else { return false };
    let _access = access();
    action(&NSPasteboard::pasteboardWithName(&NSString::from_str(name)))
}

pub(super) fn release(app: &AppHandle) {
    let host = app.state::<Arc<ManagementState>>();
    if let (Some(owner), Some(root)) = (host.history_owner.get(), super::ROOT.get()) {
        owner.update(root, Default::default());
        if owner.drained() {
            with_board(|board| {
                // This process created the unique board. The collector already drained.
                unsafe { let _: () = objc2::msg_send![board, releaseGlobally]; }
                true
            });
        }
    }
}

pub(crate) fn observe(body: &str, reply: Option<&str>) {
    if body.starts_with("history.list\n") {
        let result = reply.and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        let entries = result.as_ref().and_then(|v| v.pointer("/snapshot/entries")).and_then(Value::as_array);
        println!("{}", serde_json::json!({
            "historyListCount": entries.map(Vec::len),
            "historyListError": result.as_ref().and_then(|v| v.get("error")).and_then(Value::as_str),
        }));
        if result.as_ref().and_then(|v|v.pointer("/snapshot/entries/0/textPreview")).and_then(Value::as_str) == Some(SAMPLE) {
            LISTED.store(true, Ordering::Release);
        }
    } else if body.starts_with("keys.done\n") && reply.is_some() {
        KEY_DONE.store(true, Ordering::Release);
    } else if body.starts_with("history.pasteSelected\n") {
        let result = reply.and_then(|raw| serde_json::from_str::<Value>(raw).ok());
        if result.as_ref().and_then(|v| v.get("error")).and_then(Value::as_str) == Some("PasteTargetUnavailable") {
            TARGET_REJECTED.store(true, Ordering::Release);
        }
    } else if body.starts_with("history.copy\n") && reply == Some("{\"outcome\":\"copied\"}") {
        COPIED.store(true, Ordering::Release);
    }
}

pub(super) fn drive(app: &AppHandle, main: &WebviewWindow, show: impl Fn() -> bool) -> Result<(), &'static str> {
    let read_only = super::locked_ipc() && std::env::var("UIPILOT_CLIPBOARD_HISTORY_SMOKE").as_deref() == Ok("read");
    if super::locked_ipc() && !read_only { return Err("historyNeedsFocusedSession"); }
    let host = app.state::<Arc<ManagementState>>();
    let owner = host.history_owner.get().ok_or("historyCollector")?;
    let root = super::ROOT.get().ok_or("historyRoot")?;
    if !owner.drained() || owner.current(root).is_none() { return Err("historyCollector"); }
    let text = NSString::from_str("public.utf8-plain-text");
    if !with_board(|board| {
        board.clearContents();
        board.setString_forType(&NSString::from_str(SAMPLE), &text)
    }) { return Err("historyPrivateInput"); }
    if !show() || !input(main, "launcher-query-", "/clipboard-history")
        || !wait(||evaluate(main,"return document.querySelector('[role=option][aria-selected=true]')?.textContent.includes('clipboard-history')===true"))
        || !enter(main,"launcher-query-") { return Err("historyLauncher"); }
    if !wait(|| LISTED.load(Ordering::Acquire)) { return Err("historyExpectedRecord"); }
    if !wait(|| smoke_business_panel_painted(app)) { return Err("historyPaint"); }
    if !read_only && !wait(|| evaluate(main,"return document.activeElement?.matches('input[id^=launcher-panel-suffix-]')===true")) {
        return Err("historySuffixFocus");
    }
    stage("historyOriginalPanelListAndPaint");
    if read_only {
        stage("historyLockedReadOnly");
        return Ok(());
    }
    if !smoke_history_key(app,false) || !wait(|| KEY_DONE.load(Ordering::Acquire)) {return Err("historyContentFocus");}
    if !smoke_history_key(app,true) {return Err("historyEnter");}
    if std::env::var_os("UIPILOT_QA_BUSINESS_ARCHIVES").is_some() {
        if !wait(|| TARGET_REJECTED.load(Ordering::Acquire)) || !smoke_business_panel_painted(app) {
            return Err("historyEnterTargetUnavailable");
        }
        stage("historyListEnterWithoutTargetKeepsPanel");
        return Ok(());
    }
    if !wait(|| COPIED.load(Ordering::Acquire)) {return Err("historyEnterCopy");}
    if !with_board(|board| {
        let own = NSString::from_str("com.uipilot.history-copy");
        board.stringForType(&text).is_some_and(|value|value.to_string()==SAMPLE)
            && board.pasteboardItems().is_some_and(|items|items.len()==1 && items.objectAtIndex(0).types().iter().any(|kind|kind==own))
    }) {return Err("historyPrivateBoardOutput");}
    stage("historyFocusedEnterCopiedOnPrivateBoard");
    Ok(())
}
