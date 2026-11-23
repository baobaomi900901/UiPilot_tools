//! Explicit host-owned paste. All effects stay on the UI thread. A worker can
//! observe release of the fixed trigger keys, never the character being typed.
use super::{Error,LauncherRuntime};
use crate::public_plugins::result_action::{ExecuteResultActionRequest,ResultActionErrorCode as Code,ResultActionOutcome as Outcome};
use std::{ffi::c_void,path::PathBuf,sync::Arc,time::{Duration,Instant}};
use tauri::{Manager,WebviewWindow};

extern "C" {
    fn uipilot_paste_begin(show:u64,eligible:bool);
    fn uipilot_paste_end();
    fn uipilot_paste_keys_released()->bool;
    fn uipilot_paste_ready(show:u64,main:*mut c_void)->bool;
    fn uipilot_history_paste_write(show:u64,main:*mut c_void,bytes:*const u8,len:usize)->*mut c_void;
    fn uipilot_paste_write(show:u64,main:*mut c_void,bytes:*const u8,len:usize)->*mut c_void;
    fn uipilot_paste_finish_async(receipt:*mut c_void,context:*mut c_void,complete:unsafe extern "C" fn(*mut c_void,bool));
    fn uipilot_paste_release(receipt:*mut c_void);
}
pub(super) fn begin(id:u64,eligible:bool){unsafe{uipilot_paste_begin(id,eligible)}}
pub(super) fn end(){unsafe{uipilot_paste_end()}}
struct Receipt(*mut c_void);
impl Drop for Receipt {fn drop(&mut self){unsafe{uipilot_paste_release(self.0)}}}

fn transact<R>(
    ready:impl Fn()->bool, released:impl Fn()->bool, admit:&mut dyn FnMut()->bool,
    write:impl FnOnce()->Option<R>, hide:impl FnOnce()->bool, send:impl FnOnce(R)->bool,
)->Result<(),Code> {
    if !ready(){return Err(Code::PasteTargetUnavailable);}
    if !released(){return Err(Code::PasteInputBusy);}
    if !admit(){return Err(Code::StaleRequest);}
    let receipt=write().ok_or(Code::ClipboardWriteFailed)?;
    if !hide() || !send(receipt){return Err(Code::PasteFailed);}
    Ok(())
}

pub(super) async fn execute(window:WebviewWindow,runtime:Arc<LauncherRuntime>,root:PathBuf,request:ExecuteResultActionRequest,id:u64)->Result<Outcome,Error>{
    let (tx,rx)=tokio::sync::oneshot::channel();
    let main=window.clone();
    window.run_on_main_thread(move || {
        let ready=main.ns_window().is_ok_and(|ptr|unsafe{uipilot_paste_ready(id,ptr)});
        let _=tx.send(ready);
    }).map_err(|_|Error::unavailable())?;
    if !rx.await.map_err(|_|Error::unavailable())? {return Ok(Outcome::failed(Code::PasteTargetUnavailable,false));}
    let deadline=Instant::now()+Duration::from_millis(500);
    while !unsafe{uipilot_paste_keys_released()} {
        if Instant::now()>=deadline{return Ok(Outcome::failed(Code::PasteInputBusy,false));}
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
    let (tx,rx)=tokio::sync::oneshot::channel();
    let app=window.app_handle().clone();
    let (finished,completion)=tokio::sync::oneshot::channel::<bool>();
    unsafe extern "C" fn complete(context:*mut c_void,sent:bool){
        let sender=unsafe{Box::from_raw(context.cast::<tokio::sync::oneshot::Sender<bool>>())};
        let _=sender.send(sent);
    }
    window.run_on_main_thread(move ||{
        let outcome=runtime.execute_with_paste(&root,&request,|_,_|false,|_,_|false,|text,admit|{
            let main=app.get_webview_window("main").and_then(|w|w.ns_window().ok()).ok_or(Code::PasteTargetUnavailable)?;
            transact(||unsafe{uipilot_paste_ready(id,main)},||unsafe{uipilot_paste_keys_released()},admit,
                ||std::ptr::NonNull::new(unsafe{uipilot_paste_write(id,main,text.as_ptr(),text.len())}).map(|ptr|Receipt(ptr.as_ptr())),
                ||crate::macos_host::hide_if_current(&app,id).is_ok(),
                |receipt|{
                    let context=Box::into_raw(Box::new(finished)).cast();
                    unsafe{uipilot_paste_finish_async(receipt.0,context,complete)};
                    true
                })
        });
        let _=tx.send(outcome);
    }).map_err(|_|Error::unavailable())?;
    let outcome=rx.await.map_err(|_|Error::unavailable())?;
    if matches!(outcome,Outcome::PasteSent) && !completion.await.unwrap_or(false) {
        return Ok(Outcome::failed(Code::PasteFailed,true));
    }
    Ok(outcome)
}

pub(crate) struct PanelPaste(pub(crate) tauri::AppHandle);

impl crate::public_plugins::panel_document_macos::HistoryPastePort for PanelPaste {
    fn target(&self) -> Option<u64> {
        let app = self.0.clone();
        let (send, receive) = std::sync::mpsc::channel();
        self.0.run_on_main_thread(move || {
            let current = crate::macos_host::visible_invocation(&app).filter(|show| {
                app.get_webview_window("main").and_then(|window|window.ns_window().ok())
                    .is_some_and(|window| unsafe { uipilot_paste_ready(*show,window) })
            });
            let _ = send.send(current);
        }).ok()?;
        receive.recv_timeout(Duration::from_millis(500)).ok().flatten()
    }
    fn deliver(&self, paste: crate::public_plugins::panel_document_macos::HistoryPaste) {
        let handle = self.0.clone();
        tauri::async_runtime::spawn(async move {
            let deadline = Instant::now() + Duration::from_millis(500);
            while !unsafe { uipilot_paste_keys_released() } {
                if !paste.lease.valid() || Instant::now() >= deadline { return; }
                tokio::time::sleep(Duration::from_millis(8)).await;
            }
            let app = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                if !crate::macos_host::main_invocation_current(&app,paste.show) {return;}
                let Some(window) = app.get_webview_window("main").and_then(|w|w.ns_window().ok()) else {return};
                let receipt = paste.lease.with_current(|| {
                    if !paste.history.current() {return None;}
                    std::ptr::NonNull::new(unsafe {
                        uipilot_history_paste_write(paste.show, window, paste.text.as_ptr(), paste.text.len())
                    }).map(|ptr|Receipt(ptr.as_ptr()))
                }).flatten();
                let Some(receipt) = receipt else {return;};
                if crate::macos_host::hide_if_current(&app,paste.show).is_ok() {
                    type Completion = (Arc<crate::clipboard_history::PanelHistory>, String);
                    unsafe extern "C" fn finished(context: *mut c_void, sent: bool) {
                        let (history, id) = *unsafe {Box::from_raw(context.cast::<Completion>())};
                        if sent { tauri::async_runtime::spawn_blocking(move || history.paste_sent(&id)); }
                    }
                    let context = Box::into_raw(Box::new((paste.history,paste.record_id))).cast();
                    unsafe {uipilot_paste_finish_async(receipt.0,context,finished);}
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn explicitly_claims_once_then_writes_hides_and_submits_without_retry() {
        for (failure,expected,order) in [
            (0,Ok(()),"claim write hide send"), (1,Err(Code::PasteTargetUnavailable),""),
            (2,Err(Code::PasteInputBusy),""), (3,Err(Code::StaleRequest),"claim"),
            (4,Err(Code::ClipboardWriteFailed),"claim write"),
            (5,Err(Code::PasteFailed),"claim write hide"), (6,Err(Code::PasteFailed),"claim write hide send"),
        ]{
            let calls=RefCell::new(Vec::new());
            let step=|name,at|{calls.borrow_mut().push(name);failure!=at};
            let result=transact(||failure!=1,||failure!=2,&mut ||step("claim",3),||step("write",4).then_some(42),
                ||step("hide",5),|sequence|{assert_eq!(sequence,42);step("send",6)});
            assert_eq!(result,expected);
            assert_eq!(calls.into_inner().join(" "),order);
        }
    }
}
