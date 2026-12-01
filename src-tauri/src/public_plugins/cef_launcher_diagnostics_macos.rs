//! Local QA page drivers and observations. This module is absent from signed and default builds.
use super::*;
unsafe extern "C" {
    fn uipilot_cef_smoke_painted(view: *mut c_void, panel_theme: bool) -> bool;
}
#[derive(Default)]
pub(super) struct Observations {
    focus_ack: AtomicU64,
    menu_ready: AtomicBool,
    updates: AtomicU64,
}
impl Observations {
    pub(super) fn focus_ack(&self, id: u64) {
        if crate::local_launcher_smoke::active() {
            self.focus_ack.store(id, Ordering::Release);
        }
    }
    pub(super) fn menu_ready(&self, ready: bool) {
        if crate::local_launcher_smoke::active() {
            self.menu_ready.store(ready, Ordering::Release);
        }
    }
}
pub(super) fn smoke_stage(point: &str) {
    if crate::local_launcher_smoke::active() {
        println!("{{\"rendererStage\":\"{point}\"}}");
    }
}
pub(super) fn before_call(window: bool, body: &str) {
    if !window && crate::local_launcher_smoke::active() {
        let stage = if body == "take" {
            "take"
        } else if body.starts_with("storage\n") {
            "storage"
        } else if body.starts_with('{') {
            "ack"
        } else {
            "bridge"
        };
        crate::local_launcher_smoke::panel_timing(stage);
    }
}
pub(super) fn after_call(state: &Arc<Active>, window: bool, body: &str, value: Option<&str>) {
    if !window && crate::local_launcher_smoke::share::selected() {
        if let Some((operation, _)) = body.split_once('\n') {
            if matches!(
                operation,
                "share.begin" | "share.claim" | "share.received" | "share.failed" | "actions.ready"
            ) {
                println!(
                    "{{\"shareRendererOperation\":\"{operation}\",\"completed\":{}}}",
                    value.is_some()
                );
            }
        }
    }
    if window && crate::local_launcher_smoke::workbench::selected() {
        crate::local_launcher_smoke::workbench::observe(body, value);
    }
    if crate::local_launcher_smoke::storage::selected() {
        crate::local_launcher_smoke::storage::observe(window, body, value);
    }
    if !window && crate::local_launcher_smoke::providers::selected() {
        crate::local_launcher_smoke::providers::observe(body, value);
    }
    if !window && crate::local_launcher_smoke::history::selected() {
        crate::local_launcher_smoke::history::observe(body, value);
    }
    if window && body.starts_with("timer\n") && crate::local_launcher_smoke::pomodoro::selected() {
        crate::local_launcher_smoke::pomodoro::observe_timer(value);
    }
    if crate::local_launcher_smoke::active() {
        let op = match body {
            "keys.ready" | "ready" | "take" => body,
            s if s.starts_with('{') || s.starts_with("ack\n") => "ack",
            _ => "other",
        };
        println!(
            "{{\"rendererCall\":\"{op}\",\"admitted\":{}}}",
            value.is_some()
        );
    }
    if crate::local_launcher_smoke::active()
        && value == Some("true")
        && ((window && body.starts_with("ack\n")) || (!window && body.starts_with('{')))
    {
        state.diagnostics.updates.fetch_add(1, Ordering::Release);
        if let Ok(mut rows) = SMOKE_ACKS.lock() {
            rows[window as usize] = Some(Arc::downgrade(state));
        }
    }
}
static SMOKE_ACKS: Mutex<[Option<std::sync::Weak<Active>>; 2]> = Mutex::new([None, None]);
pub(crate) fn smoke_return_focus(app: &AppHandle) -> Option<u64> {
    if !crate::local_launcher_smoke::active() {
        return None;
    }
    let panel = SMOKE_ACKS.lock().ok()?[0].as_ref()?.upgrade()?;
    let expected = panel.focus_seq.load(Ordering::Acquire).checked_add(1)?;
    let on_main = panel.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let view = on_main.view.load(Ordering::Acquire) as *mut c_void;
        let sent = !view.is_null()
            && on_main.current()
            && unsafe { uipilot_panel_view_focus(view, std::ptr::null_mut()) }
            && on_main.send(json!({"op":"shortcut","key":70,"native":3,"mods":8}));
        let _ = tx.try_send(sent);
    })
    .ok()?;
    if !rx.recv_timeout(Duration::from_secs(2)).ok()? {
        return None;
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while panel.current() && std::time::Instant::now() < deadline {
        if panel.diagnostics.focus_ack.load(Ordering::Acquire) == expected {
            return Some(panel.epoch);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

pub(crate) fn smoke_suffix_arrow(app: &AppHandle, epoch: u64, right: bool) -> bool {
    if !crate::local_launcher_smoke::active() {
        return false;
    }
    let Some(panel) = SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|acks| acks[0].as_ref()?.upgrade())
    else {
        return false;
    };
    let Some(main) = app.get_webview_window("main") else {
        return false;
    };
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    main.with_webview(move |web| {
        unsafe extern "C" {
            fn uipilot_cef_smoke_suffix_arrow(
                view: *mut c_void,
                web: *mut c_void,
                right: bool,
            ) -> bool;
        }
        let view = panel.view.load(Ordering::Acquire) as *mut c_void;
        let sent = panel.epoch == epoch
            && panel.current()
            && unsafe { uipilot_cef_smoke_suffix_arrow(view, web.inner(), right) };
        let _ = tx.try_send(sent);
    })
    .is_ok()
        && rx.recv_timeout(Duration::from_secs(2)).ok() == Some(true)
}

pub(crate) fn smoke_history_key(app: &AppHandle, content_enter: bool) -> bool {
    if !crate::local_launcher_smoke::history::selected() {
        return false;
    }
    let Some(panel) = SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|rows| rows[0].as_ref()?.upgrade())
    else {
        return false;
    };
    let Some(main) = app.get_webview_window("main") else {
        return false;
    };
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    main.with_webview(move |web| {
        unsafe extern "C" {
            fn uipilot_smoke_wk_key(web: *mut c_void, code: u16) -> bool;
            fn uipilot_cef_smoke_panel_key(view: *mut c_void, code: u16) -> bool;
        }
        let view = panel.view.load(Ordering::Acquire) as *mut c_void;
        let sent = panel.current()
            && !view.is_null()
            && unsafe {
                if content_enter {
                    uipilot_cef_smoke_panel_key(view, 36)
                } else {
                    uipilot_smoke_wk_key(web.inner(), 125)
                }
            };
        let _ = send.try_send(sent);
    })
    .is_ok()
        && receive.recv_timeout(Duration::from_secs(2)).ok() == Some(true)
}

pub(crate) fn smoke_menu_submit(app: &AppHandle, epoch: u64) -> bool {
    if !crate::local_launcher_smoke::active() {
        return false;
    }
    let Some(panel) = SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|rows| rows[0].as_ref()?.upgrade())
    else {
        return false;
    };
    let Some(main) = app.get_webview_window("main") else {
        return false;
    };
    let before = panel.diagnostics.updates.load(Ordering::Acquire);
    let owner = panel.clone();
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    if main
        .with_webview(move |web| {
            unsafe extern "C" {
                fn uipilot_smoke_wk_key(web: *mut c_void, code: u16) -> bool;
            }
            let sent = owner.epoch == epoch
                && owner.current()
                && unsafe { uipilot_smoke_wk_key(web.inner(), 40) };
            let _ = send.try_send(sent);
        })
        .is_err()
        || receive.recv_timeout(Duration::from_secs(2)).ok() != Some(true)
    {
        return false;
    }
    smoke_stage("menuKeyDeliveredToResponder");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut entered = false;
    while panel.current() && std::time::Instant::now() < deadline {
        let pending = panel
            .menu_ticket
            .lock()
            .is_ok_and(|ticket| ticket.is_some());
        if !entered && pending && panel.diagnostics.menu_ready.load(Ordering::Acquire) {
            smoke_stage("menuDOMReady");
            let owner = panel.clone();
            let (send, receive) = std::sync::mpsc::sync_channel(1);
            if app
                .run_on_main_thread(move || {
                    unsafe extern "C" {
                        fn uipilot_cef_smoke_panel_key(view: *mut c_void, code: u16) -> bool;
                    }
                    let view = owner.view.load(Ordering::Acquire) as *mut c_void;
                    let _ = send.try_send(
                        owner.current() && unsafe { uipilot_cef_smoke_panel_key(view, 36) },
                    );
                })
                .is_err()
                || receive.recv_timeout(Duration::from_secs(2)).ok() != Some(true)
            {
                return false;
            }
            entered = true;
        } else if entered && !pending && panel.diagnostics.updates.load(Ordering::Acquire) > before
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Keyboard delivery goes through CEF so the SDK receives trusted Chromium events.
pub(crate) fn smoke_share_action(app: &AppHandle) -> bool {
    if !crate::local_launcher_smoke::share::selected()
        && !crate::local_launcher_smoke::providers::selected()
    {
        return false;
    }
    let Some(panel) = SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|rows| rows[0].as_ref()?.upgrade())
    else {
        return false;
    };
    let Some(host) = app
        .try_state::<Arc<Owner>>()
        .map(|state| state.inner().clone())
    else {
        return false;
    };
    let menu_panel = panel.clone();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    if app
        .run_on_main_thread(move || {
            // The lock screen cannot grant AppKit key-window focus. Exercise the real
            // CEF menu and keyboard transport in this disposable smoke inventory.
            let opened = if crate::local_launcher_smoke::locked_ipc() {
                menu_panel.send(json!({"op":"focus"}))
                    && Owner::queue_actions(&menu_panel, "hostInput", "local-share-smoke")
            } else {
                host.open_actions(menu_panel.epoch, "hostInput", "local-share-smoke")
            };
            let _ = tx.try_send(opened);
        })
        .is_err()
        || rx.recv_timeout(Duration::from_secs(2)).ok() != Some(true)
    {
        return false;
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(4);
    while panel.current() && std::time::Instant::now() < deadline {
        if panel.diagnostics.menu_ready.load(Ordering::Acquire) {
            // The host-input menu orders Search, Share, then plugin actions.
            return panel.send(json!({"op":"key","key":40}))
                && panel.send(json!({"op":"key","key":13}));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

pub(crate) fn smoke_panel_escape(app: &AppHandle, epoch: u64) -> bool {
    if !crate::local_launcher_smoke::active() {
        return false;
    }
    let Some(panel) = SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|rows| rows[0].as_ref()?.upgrade())
    else {
        return false;
    };
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        unsafe extern "C" {
            fn uipilot_cef_smoke_panel_key(view: *mut c_void, code: u16) -> bool;
        }
        let view = panel.view.load(Ordering::Acquire) as *mut c_void;
        let sent = panel.epoch == epoch
            && panel.current()
            && !view.is_null()
            && unsafe {
                uipilot_panel_view_focus(view, std::ptr::null_mut())
                    && uipilot_cef_smoke_panel_key(view, 53)
            };
        let _ = send.try_send(sent);
    })
    .is_ok()
        && receive.recv_timeout(Duration::from_secs(2)).ok() == Some(true)
}

pub(crate) fn smoke_paint_state(app: &AppHandle, window: bool) {
    if !crate::local_launcher_smoke::active() {
        return;
    }
    let active = SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|rows| rows[window as usize].as_ref()?.upgrade());
    let _ = app.run_on_main_thread(move || {
        unsafe extern "C" {
            fn uipilot_cef_view_paint_state(view: *mut c_void) -> u32;
        }
        let bits = active.filter(|a| a.current()).map_or(0, |a| unsafe {
            uipilot_cef_view_paint_state(a.view.load(Ordering::Acquire) as *mut c_void)
        });
        println!("{{\"nativePaintState\":{bits}}}");
    });
}
pub(crate) fn smoke_painted(app: &AppHandle, window: bool) -> bool {
    smoke_surface_painted(app, window, !window)
}

// Business panels can draw a sidebar or border at the top-left. Their page
// callback proves which data arrived; check the native layer for varied pixels.
pub(crate) fn smoke_workbench(app: &AppHandle, case: &str) -> bool {
    if !crate::local_launcher_smoke::workbench::selected() {
        return false;
    }
    let Some(state) = SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|rows| rows[1].as_ref()?.upgrade())
    else {
        return false;
    };
    if !matches!(&state.endpoint, DocumentPort::Window(_,doc) if doc.content.plugin_id=="com.uipilot.json-workbench")
    {
        return false;
    }
    if case == "cancel" {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        return app
            .run_on_main_thread(move || {
                unsafe extern "C" {
                    fn uipilot_cef_smoke_cancel_sheet(view: *mut c_void) -> bool;
                }
                let view = state.view.load(Ordering::Acquire) as *mut c_void;
                let ok = state.current()
                    && !view.is_null()
                    && unsafe { uipilot_cef_smoke_cancel_sheet(view) };
                let _ = tx.try_send(ok);
            })
            .is_ok()
            && rx.recv_timeout(Duration::from_secs(2)).ok() == Some(true);
    }
    matches!(case, "actions" | "import") && state.send(json!({"op":"smokeWorkbench","case":case}))
}

pub(crate) fn smoke_notes_storage(window: bool) -> bool {
    if !crate::local_launcher_smoke::storage::selected() {
        return false;
    }
    SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|rows| rows[window as usize].as_ref()?.upgrade())
        .is_some_and(|doc| doc.send(json!({"op":"smokeNotesStorage"})))
}

pub(crate) fn smoke_provider_dom(translate: bool) -> bool {
    if !crate::local_launcher_smoke::providers::selected() {
        return false;
    }
    SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|rows| rows[0].as_ref()?.upgrade())
        .is_some_and(|panel| panel.send(json!({"op":"smokeProviderDom","translate":translate})))
}

pub(crate) fn smoke_business_panel_painted(app: &AppHandle) -> bool {
    smoke_surface_painted(app, false, false)
}

fn smoke_surface_painted(app: &AppHandle, window: bool, require_canvas_at_origin: bool) -> bool {
    if !crate::local_launcher_smoke::active() {
        return false;
    }
    let active = SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|rows| rows[window as usize].as_ref()?.upgrade());
    let Some(active) = active else { return false };
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    let painted = app
        .run_on_main_thread(move || {
            let view = active.view.load(Ordering::Acquire);
            let _ = send.try_send(
                view != 0
                    && active.current()
                    && unsafe {
                        uipilot_cef_smoke_painted(view as *mut c_void, require_canvas_at_origin)
                    },
            );
        })
        .is_ok()
        && recv.recv_timeout(Duration::from_secs(2)).ok() == Some(true);
    if painted && !window {
        crate::local_launcher_smoke::panel_timing("opaquePaintObserved");
    }
    painted
}

pub(crate) fn smoke_pomodoro_button(button: &str) -> bool {
    if !crate::local_launcher_smoke::pomodoro::selected()
        || !matches!(button, "start" | "pause" | "reset" | "shortStart")
    {
        return false;
    }
    let window = SMOKE_ACKS
        .lock()
        .ok()
        .and_then(|rows| rows[1].as_ref()?.upgrade());
    window.is_some_and(|s| matches!(&s.endpoint, DocumentPort::Window(_, d) if d.content.plugin_id == "com.uipilot.pomodoro")
        && s.send(json!({"op":"smokeTimerButton","button":button})))
}

pub(crate) fn smoke_visible_window(
    app: &AppHandle,
    after: u64,
    close: bool,
) -> Option<(u64, usize, bool)> {
    if !crate::local_launcher_smoke::active() {
        return None;
    }
    let window = SMOKE_ACKS.lock().ok()?[1].as_ref()?.upgrade()?;
    if window.epoch <= after {
        return None;
    }
    let (send, receive) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        unsafe extern "C" {
            fn uipilot_cef_smoke_visible_window(view: *mut c_void, close: bool) -> usize;
        }
        let view = window.view.load(Ordering::Acquire) as *mut c_void;
        let state = if !view.is_null() && window.current() {
            let shell = unsafe { uipilot_cef_smoke_visible_window(view, close) };
            (shell != 0).then(|| {
                (
                    window.epoch,
                    shell,
                    !close && unsafe { uipilot_cef_smoke_painted(view, false) },
                )
            })
        } else {
            None
        };
        let _ = send.try_send(state);
    })
    .ok()?;
    receive.recv_timeout(Duration::from_secs(2)).ok()?
}
