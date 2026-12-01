//! Only AppKit's user-selected path reaches the existing Window import code.
use super::{window, Active, DocumentPort};
use crate::public_plugins::file_open::FileOpenError;
use serde_json::json;
use std::{
    ffi::{c_void, OsString},
    os::unix::ffi::OsStringExt,
    path::PathBuf,
    sync::{atomic::Ordering, mpsc, Arc},
};

type Selection = Result<Option<PathBuf>, FileOpenError>;
unsafe extern "C" {
    fn uipilot_cef_pick_text(
        view: *mut c_void,
        context: *mut c_void,
        complete: unsafe extern "C" fn(*mut c_void, i32, *const u8, usize),
    ) -> bool;
    fn uipilot_cef_finish_picker(view: *mut c_void, focus: bool);
}

struct NativePicker(Arc<Active>);

unsafe extern "C" fn selected(context: *mut c_void, status: i32, path: *const u8, len: usize) {
    let tx = unsafe { Box::from_raw(context.cast::<mpsc::Sender<Selection>>()) };
    let result = match status {
        0 => Ok(None),
        1 if !path.is_null() && (1..libc::PATH_MAX as usize).contains(&len) => {
            let bytes = unsafe { std::slice::from_raw_parts(path, len) };
            Ok(Some(PathBuf::from(OsString::from_vec(bytes.to_vec()))))
        }
        _ => Err(FileOpenError::FileOpenFailedError),
    };
    let _ = tx.send(result);
}

impl window::Picker for NativePicker {
    fn choose(&self) -> Selection {
        let (tx, rx) = mpsc::channel();
        let state = self.0.clone();
        self.0
            .app
            .run_on_main_thread(move || {
                let view = state.view.load(Ordering::Acquire) as *mut c_void;
                if view.is_null() || !state.current() {
                    return;
                }
                let context = Box::into_raw(Box::new(tx)).cast();
                if !unsafe { uipilot_cef_pick_text(view, context, selected) } {
                    // The native call takes ownership only when it starts the sheet.
                    unsafe {
                        selected(context, -1, std::ptr::null(), 0);
                    }
                }
            })
            .map_err(|_| FileOpenError::FileOpenFailedError)?;
        rx.recv()
            .map_err(|_| FileOpenError::ExpiredWindowSessionError)?
    }

    fn finish(&self, focus: bool) {
        let (tx, rx) = mpsc::channel();
        let state = self.0.clone();
        if self
            .0
            .app
            .run_on_main_thread(move || {
                let view = state.view.load(Ordering::Acquire) as *mut c_void;
                if !view.is_null() {
                    unsafe {
                        uipilot_cef_finish_picker(view, focus && state.current());
                    }
                }
                let _ = tx.send(());
            })
            .is_ok()
        {
            let _ = rx.recv();
        }
    }
}

pub(super) fn enqueue(state: &Arc<Active>, id: u64, request: &str) -> bool {
    let DocumentPort::Window(host, doc) = &state.endpoint else {
        return false;
    };
    if !state.current() || request.len() > 1024 {
        return false;
    }
    if state.file_pending.swap(true, Ordering::AcqRel) {
        return state.send(
            json!({"op":"reply","id":id,"ok":true,"value":r#"{"error":"FileOpenBusyError"}"#}),
        );
    }
    let (host, doc, state, request) =
        (host.clone(), doc.clone(), state.clone(), request.to_owned());
    std::thread::spawn(move || {
        let result =
            window::renderer_open_file(host, doc, &request, Box::new(NativePicker(state.clone())));
        state.file_pending.store(false, Ordering::Release);
        if state.current() && !state.send(json!({"op":"reply","id":id,"ok":result.is_some(),"value":result.unwrap_or_default()})) {state.stop();}
    });
    true
}
