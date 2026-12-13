#[path = "macos_placement.rs"]
mod placement;

#[path = "macos_command_hotkeys.rs"]
pub(crate) mod command_hotkeys;

#[path = "macos_hotkey.rs"]
pub(crate) mod hotkey;

#[path = "macos_selection_hotkey.rs"]
pub(crate) mod selection_hotkey;

#[path = "macos_window_spaces.rs"]
mod window_spaces;

use objc2::{rc::Retained, MainThreadMarker};
use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
use std::{sync::Mutex, time::Duration};
use tauri_plugin_global_shortcut::Builder as ShortcutBuilder;
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager, WebviewWindow,
};

use crate::{
    host_capabilities::require_main,
    settings::{SettingsStore, ThemePreference},
};

const OPEN_LAUNCHER_TITLE: &str = "打开主界面";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum ShowTarget {
    #[default]
    Launcher,
    Settings,
}

#[derive(Default)]
struct Presentation {
    ready: bool,
    pending: bool,
    target: ShowTarget,
    quitting: bool,
    invocation: u64,
    visible: Option<u64>,
    preparing: Option<u64>,
    focused: Option<u64>,
    recording: Option<u64>,
    recording_epoch: u64,
    settings_pin: Option<u64>,
    return_application: Option<Retained<NSRunningApplication>>,
}

impl Presentation {
    fn request_show(&mut self) -> Option<u64> {
        self.request_target(ShowTarget::Launcher)
    }

    fn request_target(&mut self, target: ShowTarget) -> Option<u64> {
        if self.quitting { return None; }
        self.target = target;
        if !self.ready {
            self.pending = true;
            return None;
        }
        self.pending = false;
        self.invocation = self.invocation.checked_add(1)?;
        Some(self.invocation)
    }

    fn mark_ready(&mut self) -> Option<u64> {
        self.ready = true;
        if self.pending { self.request_target(self.target) } else { None }
    }
    fn begin_present(&mut self, id: u64, wait_for_paint: bool) -> bool {
        if self.quitting || self.invocation != id { return false; }
        self.settings_pin = None;
        self.visible = (!wait_for_paint).then_some(id);
        self.preparing = wait_for_paint.then_some(id);
        self.focused = None;
        self.recording = None;
        true
    }

    fn owns(&self, id: u64) -> bool {
        !self.quitting && self.visible == Some(id) && self.invocation == id
    }

    fn awaiting_paint(&self, id: u64) -> bool {
        !self.quitting && self.invocation == id && self.preparing == Some(id)
    }

    fn finish_paint(&mut self, id: u64) -> bool {
        if !self.awaiting_paint(id) { return false; }
        self.preparing = None;
        self.visible = Some(id);
        true
    }

    fn set_recording(&mut self, id: u64, armed: bool) -> bool {
        if !self.owns(id) { return false; }
        self.recording_epoch = self.recording_epoch.wrapping_add(1);
        self.recording = armed.then_some(id);
        true
    }

    fn recording_owner(&self) -> Option<u64> {
        self.recording.filter(|id| self.owns(*id))
    }

    fn set_settings_pin(&mut self, id: u64, active: bool, pinned: bool) -> bool {
        if !(self.owns(id) || (active && self.target == ShowTarget::Settings && self.awaiting_paint(id))) { return false; }
        self.settings_pin = (active && pinned).then_some(id);
        true
    }

    fn launcher_on_top(&self, id: u64) -> bool {
        self.target == ShowTarget::Launcher || self.settings_pin == Some(id)
    }

    fn should_hide_on_blur(&self, id: u64) -> bool {
        self.owns(id) && self.settings_pin != Some(id)
    }

    fn observe_focus(&mut self) {
        if let Some(id) = self.visible.filter(|id| self.owns(*id)) {
            self.focused = Some(id);
        }
    }

    fn just_dismissed(&self, id: u64) -> bool {
        !self.quitting && self.invocation == id && self.visible.is_none() && self.preparing.is_none()
    }

    fn retire(&mut self, id: u64) {
        if self.visible == Some(id) || self.preparing == Some(id) {
            self.return_application = None;
            self.settings_pin = None;
            self.visible = None;
            self.preparing = None;
            self.focused = None;
            self.recording = None;
        }
    }

}

pub(crate) fn show(app: &AppHandle) {
    show_target(app, ShowTarget::Launcher);
}

fn show_target(app: &AppHandle, target: ShowTarget) {
    #[cfg(all(feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
    if crate::macos_screenshot::busy(app) { return; }
    let state = app.state::<Mutex<Presentation>>();
    let id = state.lock().expect("presentation state").request_target(target);
    if let Some(id) = id { schedule_show(app, id); }
}

fn schedule_show(app: &AppHandle, id: u64) {
    let handle = app.clone();
    if let Err(error) = app.run_on_main_thread(move || present(&handle, id)) {
        eprintln!("UiPilot: could not schedule the launcher: {error}");
    }
}

// Position and focus operations are serialized on the application main thread.
fn position_on_active_display(window: &WebviewWindow) -> tauri::Result<()> {
    use placement::{changes, cursor_point, logical_rect, place, Change, Rect};
    let position = window.outer_position()?;
    let size = window.outer_size()?;
    // Tao scales the global window origin by this window's backingScaleFactor.
    let Some(current) = logical_rect(position.x as f64, position.y as f64,
        size.width as f64, size.height as f64, window.scale_factor()?) else { return Ok(()); };
    let logical_area = |monitor: &tauri::Monitor| -> Option<Rect> {
        let area = monitor.work_area();
        logical_rect(area.position.x as f64, area.position.y as f64,
            area.size.width as f64, area.size.height as f64, monitor.scale_factor())
    };
    let areas: Vec<_> = window.available_monitors()?.iter().filter_map(logical_area).collect();
    let primary = window.primary_monitor()?;
    // Tao 0.35.3 cursor_position uses PRIMARY scale, while monitor_from_point
    // passes its input directly to CGDisplayBounds (desktop logical points).
    let pointer = primary.as_ref().filter(|monitor| monitor.scale_factor().is_finite() && monitor.scale_factor() > 0.0)
        .and_then(|monitor| window.cursor_position().ok().and_then(|point| {
            cursor_point(point.x, point.y, monitor.scale_factor()).and_then(|(x, y)| window.monitor_from_point(x, y).ok().flatten())
        }));
    let preferred = pointer.as_ref().and_then(logical_area)
        .or_else(|| primary.as_ref().and_then(logical_area));
    let fallback = preferred.and_then(|area| areas.iter().position(|candidate| *candidate == area)).unwrap_or(0);
    let desired = window.app_handle().config().app.windows.iter().find(|w| w.label == "main")
        .map(|config| (config.width, config.height)).unwrap_or((current.width, current.height));
    let Some(target) = place(current, desired, &areas, fallback) else { return Ok(()); };
    // Resize can move AppKit's top-left. The shared plan always restores it
    // AFTER resize, even if the pre-resize position was already correct.
    for change in changes(current, target) {
        match change {
            Change::Resize(width, height) => window.set_size(tauri::LogicalSize::new(width, height))?,
            Change::Move(x, y) => window.set_position(tauri::LogicalPosition::new(x, y))?,
        }
    }
    Ok(())
}

pub(crate) fn visible_invocation(app: &AppHandle) -> Option<u64> {
    let state = app.try_state::<Mutex<Presentation>>()?;
    let presentation = state.lock().ok()?;
    presentation.visible.filter(|id|presentation.owns(*id))
}

pub(crate) fn main_invocation_current(app: &AppHandle, id: u64) -> bool {
    app.state::<Mutex<Presentation>>().lock().expect("presentation state").owns(id)
}

// A queued blur or application completion can only hide its own presentation.
pub(crate) fn hide_if_current(app: &AppHandle, id: u64) -> Result<(), ()> {
    let state = app.state::<Mutex<Presentation>>();
    let preparing = {
        let p = state.lock().expect("presentation state");
        if !p.owns(id) && !p.awaiting_paint(id) { return Ok(()); }
        p.awaiting_paint(id)
    };
    let window = app.get_webview_window("main").ok_or(())?;
    crate::macos_plugin_management::hide_page(app);
    if !preparing { window.hide().map_err(|_| ())?; }
    finish_hidden(app, id, &window)
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
pub(crate) fn hide_history_paste_if_current(
    app: &AppHandle, id: u64, authorize: impl FnOnce(&dyn Fn() -> bool) -> bool,
) -> Result<(), ()> {
    let window = app.get_webview_window("main").ok_or(())?;
    // Only the native hide runs under the publication and document leases. Its
    // Focused(false) handler schedules a later focus check. Page retirement
    // revokes the document lease itself and must run after the gate returns.
    complete_authorized_hide(
        authorize,
        || main_invocation_current(app, id) && window.hide().is_ok(),
        || {
            crate::macos_plugin_management::hide_page(app);
            finish_hidden(app, id, &window)
        },
    )
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
fn complete_authorized_hide(
    authorize: impl FnOnce(&dyn Fn() -> bool) -> bool,
    hide: impl Fn() -> bool,
    retire: impl FnOnce() -> Result<(), ()>,
) -> Result<(), ()> {
    if !authorize(&hide) { return Err(()); }
    retire()
}

#[cfg(all(test, feature = "macos-plugin-runtime-acceptance"))]
#[test]
fn history_paste_hide_runs_native_effect_under_grant_then_retires_without_reentering_it() {
    let grant = std::sync::Mutex::new(true);
    let focused_callback = std::cell::Cell::new(false);
    let hides = std::cell::Cell::new(0);
    let simulate = || complete_authorized_hide(
        |hide| { let live = grant.lock().unwrap(); *live && hide() },
        || {
            assert!(grant.try_lock().is_err());
            focused_callback.set(true);
            hides.set(hides.get() + 1);
            true
        },
        || {
            assert!(focused_callback.replace(false));
            *grant.try_lock().expect("retirement runs after hide returned") = false;
            Ok(())
        },
    );
    assert!(simulate().is_ok());
    assert!(simulate().is_err());
    assert_eq!(hides.get(), 1);
    assert!(!focused_callback.get());
}

fn finish_hidden(app: &AppHandle, id: u64, window: &tauri::WebviewWindow) -> Result<(), ()> {
    app.state::<Mutex<Presentation>>().lock().expect("presentation state").retire(id);
    selection_hotkey::discard(app,id);
    crate::macos_apps::end_invocation(app);
    window.emit("launcher://hidden", ()).map_err(|_| ())
}

#[cfg(all(feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
pub(crate) fn restore_launcher(app: &AppHandle, id: u64) {
    if main_invocation_current(app, id) {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.show().and_then(|_| window.set_focus());
        }
    }
}

pub(crate) fn after_management_dialog(app: &AppHandle) {
    let owner = app.state::<Mutex<Presentation>>().lock().expect("presentation state").focused;
    if let Some(id) = owner { recheck_focus(app, id, Duration::from_millis(70)); }
}

fn recheck_focus(app: &AppHandle, id: u64, delay: Duration) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(delay).await;
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            #[cfg(all(feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
            if crate::macos_screenshot::busy(&handle) { return; }
            let state = handle.state::<Mutex<Presentation>>();
            if !state.lock().expect("presentation state").owns(id) { return; }
            let Some(window) = handle.get_webview_window("main") else { return; };
            if window.is_focused().unwrap_or(false) {
                state.lock().expect("presentation state").observe_focus();
            } else {
                #[cfg(feature="macos-plugin-local-qa")]
                if crate::local_launcher_smoke::locked_ipc() { return; }
                if !state.lock().expect("presentation state").should_hide_on_blur(id) { return; }
                if crate::macos_plugin_management::dialog_active() { return; }
                #[cfg(feature = "macos-find-preview")]
                if crate::macos_find_host::owns_main_blur(&handle) { return; }
                if hide_if_current(&handle, id).is_err() {
                    eprintln!("UiPilot: could not hide unfocused invocation {id}");
                }
            }
        });
    });
}

fn configure_launcher_spaces(window: &WebviewWindow) -> tauri::Result<()> {
    let _main_thread = objc2::MainThreadMarker::new()
        .ok_or_else(|| std::io::Error::other("launcher space configuration requires the main thread"))?;
    let native = window.ns_window()?.cast::<objc2_app_kit::NSWindow>();
    // SAFETY: Tauri owns this NSWindow; present runs on the main thread and the
    // borrow ends before any asynchronous work or window destruction can run.
    let native = unsafe { native.as_ref() }
        .ok_or_else(|| std::io::Error::other("missing launcher NSWindow"))?;
    native.setCollectionBehavior(window_spaces::launcher_behavior(native.collectionBehavior()));
    Ok(())
}

fn present(app: &AppHandle, id: u64) {
    let Some(window) = app.get_webview_window("main") else { return; };
    let state = app.state::<Mutex<Presentation>>();
    let target = state.lock().expect("presentation state").target;
    let mut event = serde_json::json!({
        "invocationId": id.to_string(), "target": target, "notice": null
    });
    if let Some(feature) = command_hotkeys::language_entry_for(app, id) {
        event["macLanguageEntry"] = feature.into();
    } else if let Some(entry) = command_hotkeys::entry_for(app, id) {
        event["commandEntry"] = serde_json::json!(entry);
    } else if selection_hotkey::pending_for(app, id) {
        event["macLanguageEntry"] = "translate".into();
        event["macSelectionGesture"] = true.into();
    }
    let prepare = event.get("commandEntry").is_none()
        && !window.is_visible().unwrap_or(true);
    let front = NSWorkspace::sharedWorkspace().frontmostApplication();
    let host = NSRunningApplication::currentApplication();
    {
        let mut presentation = state.lock().expect("presentation state");
        if !presentation.begin_present(id, prepare) { return; }
        // A repeated invocation while we own focus keeps the external app from the first show.
        if front.as_deref() != Some(&*host) {
            presentation.return_application = front;
        }
    }
    crate::macos_apps::prepare_paste_target(app, id);
    if let Err(error) = position_on_active_display(&window) {
        eprintln!("UiPilot: could not position launcher: {error}");
    }
    if prepare {
        // Paint the translation page before revealing it. The AX capture can only
        // be claimed by a visible invocation, so announce its availability in reveal.
        if let Some(fields) = event.as_object_mut() { fields.remove("macSelectionGesture"); }
        crate::macos_apps::begin_invocation(app, id);
        if window.emit("launcher://prepare", event).is_err() {
            let _ = hide_if_current(app, id);
            return;
        }
        // A dead or reloading web process must not leave a pending reveal armed.
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let app = handle.clone();
            let _ = handle.run_on_main_thread(move || {
                if app.state::<Mutex<Presentation>>().lock().expect("presentation state").awaiting_paint(id) {
                    let _ = hide_if_current(&app, id);
                }
            });
        });
    } else {
        reveal(&window, id, Some(event));
    }
}

// Only a prepared invocation can consume the WebKit completion. A superseding
// activation, cancellation or close may have retired it while WebKit painted.
#[tauri::command]
fn launcher_hidden_painted(window: WebviewWindow, invocation_id: String) -> Result<(), &'static str> {
    require_main(&window)?;
    let id = invocation_id.parse::<u64>().map_err(|_| "staleRequest")?;
    if id.to_string() != invocation_id { return Err("staleRequest"); }
    let main = window.clone();
    window.with_webview(move |native| {
        let state = main.state::<Mutex<Presentation>>();
        if !state.lock().expect("presentation state").awaiting_paint(id) { return; }
        // Wry supplies the main thread's WKWebView. Its snapshot includes pending
        // screen updates even when animation frames are suspended in a hidden window.
        let mtm = MainThreadMarker::new().expect("WKWebView main thread");
        let view = unsafe { &*native.inner().cast::<objc2_web_kit::WKWebView>() };
        let config = unsafe { objc2_web_kit::WKSnapshotConfiguration::new(mtm) };
        unsafe { config.setSnapshotWidth(Some(&objc2_foundation::NSNumber::numberWithInt(1))) };
        let done = block2::RcBlock::new(move |image: *mut objc2_app_kit::NSImage, error: *mut objc2_foundation::NSError| {
            let app = main.app_handle();
            if !app.state::<Mutex<Presentation>>().lock().expect("presentation state").finish_paint(id) { return; }
            if image.is_null() || !error.is_null() {
                let _ = hide_if_current(app, id);
                return;
            }
            #[cfg(all(feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
            if crate::macos_screenshot::busy(app) {
                let _ = hide_if_current(app, id);
                return;
            }
            reveal(&main, id, None);
        });
        unsafe { view.takeSnapshotWithConfiguration_completionHandler(Some(&config), &done) };
    }).map_err(|_| "windowFailed")
}

fn reveal(window: &WebviewWindow, id: u64, shown: Option<serde_json::Value>) {
    let app = window.app_handle();
    // Window level alone cannot cross into another application's full-screen Space.
    let on_top = app.state::<Mutex<Presentation>>().lock().expect("presentation state").launcher_on_top(id);
    let result = configure_launcher_spaces(window).and_then(|_| window.set_always_on_top(on_top)).and_then(|_| window.unminimize()).and_then(|_| window.show()).and_then(|_| window.set_focus()).and_then(|_| {
        if let Some(event) = shown {
            crate::macos_apps::begin_invocation(app, id);
            window.emit_to(tauri::EventTarget::webview_window("main"), "launcher://shown", event)?;
        } else if selection_hotkey::pending_for(app, id) {
            window.emit_to(tauri::EventTarget::webview_window("main"), "launcher://shown", serde_json::json!({
                "invocationId": id.to_string(), "target": "launcher", "notice": null,
                "macLanguageEntry": "translate", "macSelectionGesture": true
            }))?;
        }
        Ok(())
    });
    if let Err(error) = result {
        eprintln!("UiPilot: could not show launcher: {error}");
        let _ = hide_if_current(app, id);
        return;
    }
    if window.is_focused().unwrap_or(false) {
        app.state::<Mutex<Presentation>>().lock().expect("presentation state").observe_focus();
    }
    // set_focus can accept a request before AppKit reports the key window.
    recheck_focus(app, id, Duration::from_millis(600));
}

#[tauri::command]
fn load_settings(window: WebviewWindow) -> Result<serde_json::Value, &'static str> {
    require_main(&window)?;
    let app = window.app_handle();
    let snapshot = app.state::<SettingsStore>().snapshot();
    let pending = {
        let state = app.state::<Mutex<Presentation>>();
        let mut state = state.lock().expect("presentation state");
        if !state.ready {
            eprintln!("[UiPilot] main frontend ready");
        }
        state.mark_ready()
    };
    if let Some(id) = pending { schedule_show(app, id); }
    let screenshot_path = snapshot.screenshot_save_directory.clone().or_else(|| app.path().desktop_dir().ok());
    #[cfg(feature = "macos-screenshot-preview")]
    let screenshot_hotkey_status = hotkey::screenshot_shortcut::status(app, snapshot.screenshot_hotkey.as_deref());
    #[cfg(not(feature = "macos-screenshot-preview"))]
    let screenshot_hotkey_status = "unset";
    Ok(serde_json::json!({
        "hotkey": snapshot.hotkey, "autostart": snapshot.autostart, "theme": snapshot.theme,
        "webSearchEngine": snapshot.web_search_engine, "filePreviewEnabled": snapshot.file_preview_enabled,
        "screenshotHotkey": snapshot.screenshot_hotkey, "screenshotHotkeyStatus": screenshot_hotkey_status,
        "screenshotSaveDirectory": snapshot.screenshot_save_directory, "screenshotSaveDirectoryPath": screenshot_path
    }))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeUpdate { theme: ThemePreference }

#[tauri::command]
fn set_theme_preference(window: WebviewWindow, preference: ThemeUpdate) -> Result<(), &'static str> {
    require_main(&window)?;
    let revision = window.app_handle().state::<SettingsStore>().set_theme_preference_with_revision(preference.theme)
        .map_err(|_| "settingsFailed")?;
    if let Some(find) = window.app_handle().get_webview_window("find") {
        find.emit_to("find", "find://theme-changed", serde_json::json!({
            "themeRevision": revision.to_string(), "theme": preference.theme
        })).map_err(|_| "windowFailed")?;
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct WebSearchUpdate { engine: crate::settings::WebSearchEngine }

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginItemUpdate { enabled: bool }

fn require_login_main(window: &WebviewWindow) -> Result<(), &'static str> {
    require_main(window)?;
    login_item_available(cfg!(feature = "macos-login-item-preview"))
}

fn login_item_available(enabled: bool) -> Result<(), &'static str> {
    enabled.then_some(()).ok_or("loginItemUnavailable")
}

async fn login_main<T: Send + 'static>(window: &WebviewWindow,
    operation: impl FnOnce(objc2::MainThreadMarker) -> T + Send + 'static,
) -> Result<T, &'static str> {
    let (send, receive) = tokio::sync::oneshot::channel();
    window.run_on_main_thread(move || {
        let result = objc2::MainThreadMarker::new().map(operation).ok_or("loginItemUnavailable");
        let _ = send.send(result);
    }).map_err(|_| "loginItemUnavailable")?;
    receive.await.map_err(|_| "loginItemUnavailable")?
}

#[tauri::command]
async fn get_macos_login_item(window: WebviewWindow) -> Result<crate::macos_login_item::Snapshot, &'static str> {
    require_login_main(&window)?;
    login_main(&window, crate::macos_login_item::read_native).await
}

#[tauri::command]
async fn set_macos_login_item(window: WebviewWindow, input: LoginItemUpdate) -> Result<crate::macos_login_item::Mutation, &'static str> {
    require_login_main(&window)?;
    login_main(&window, move |mtm| crate::macos_login_item::set_native(mtm, input.enabled)).await
}

#[tauri::command]
async fn open_macos_login_item_settings(window: WebviewWindow) -> Result<(), &'static str> {
    require_login_main(&window)?;
    login_main(&window, crate::macos_login_item::open_settings_native).await?
        .map_err(|_| "loginItemUnavailable")
}

#[tauri::command]
fn set_web_search_engine(window: WebviewWindow, preference: WebSearchUpdate) -> Result<(), &'static str> {
    require_main(&window)?;
    window.state::<SettingsStore>().set_web_search_engine(preference.engine)
        .map_err(|_| "settingsFailed")
}

// Settings pins belong to the current presentation; late IPC cannot pin a later show.
#[tauri::command]
async fn set_settings_pinned(window: WebviewWindow, active: bool, pinned: bool, invocation_id: String) -> Result<(), &'static str> {
    require_main(&window)?;
    let id = invocation_id.parse::<u64>().map_err(|_| "staleRequest")?;
    if id.to_string() != invocation_id { return Err("staleRequest"); }
    let app = window.app_handle().clone();
    let (send, receive) = tokio::sync::oneshot::channel();
    window.run_on_main_thread(move || {
        let result = (|| {
            let state = app.state::<Mutex<Presentation>>();
            {
                let mut presentation = state.lock().expect("presentation state");
                if presentation.awaiting_paint(id) {
                    // The reveal applies this level immediately before showing the prepared page.
                    return presentation.set_settings_pin(id, active, pinned).then_some(()).ok_or("staleRequest");
                }
                if !presentation.owns(id) { return Err("staleRequest"); }
            }
            let window = app.get_webview_window("main").ok_or("windowFailed")?;
            window.set_always_on_top(!active || pinned).map_err(|_| "windowFailed")?;
            if !state.lock().expect("presentation state").set_settings_pin(id, active, pinned) { return Err("staleRequest"); }
            if !active || !pinned { recheck_focus(&app, id, Duration::from_millis(70)); }
            Ok(())
        })();
        let _ = send.send(result);
    }).map_err(|_| "windowFailed")?;
    receive.await.map_err(|_| "windowFailed")?
}

#[tauri::command]
async fn hide_launcher(window: WebviewWindow, invocation_id: String, return_focus: Option<bool>) -> Result<(), &'static str> {
    require_main(&window)?;
    let id = invocation_id.parse::<u64>().map_err(|_| "windowFailed")?;
    let app = window.app_handle().clone();
    let (send, receive) = tokio::sync::oneshot::channel();
    window.run_on_main_thread(move || {
        let result = if return_focus == Some(true) {
            dismiss_launcher(&app, id)
        } else {
            hide_if_current(&app, id)
        };
        let _ = send.send(result);
    }).map_err(|_| "windowFailed")?;
    receive.await.map_err(|_| "windowFailed")?.map_err(|_| "windowFailed")
}

// Only an explicit dismissal may return focus. Blur, screenshot and paste have their own owners.
fn dismiss_launcher(app: &AppHandle, id: u64) -> Result<(), ()> {
    let main_thread = MainThreadMarker::new().ok_or(())?;
    let state = app.state::<Mutex<Presentation>>();
    let original = {
        let presentation = state.lock().expect("presentation state");
        if !presentation.owns(id) { return Ok(()); }
        presentation.return_application.clone()
    };
    let host = NSRunningApplication::currentApplication();
    let workspace = NSWorkspace::sharedWorkspace();
    let should_return = workspace.frontmostApplication().as_deref() == Some(&*host)
        && app.get_webview_window("main").is_some_and(|window| window.is_focused().unwrap_or(false));
    hide_if_current(app, id)?;
    if let Some(original) = original {
        if should_return && state.lock().expect("presentation state").just_dismissed(id)
            && !original.isTerminated() && workspace.frontmostApplication().as_deref() == Some(&*host)
        {
            NSApplication::sharedApplication(main_thread).yieldActivationToApplication(&original);
            if !original.activateFromApplication_options(&host, NSApplicationActivationOptions::empty()) {
                eprintln!("UiPilot: macOS declined launcher focus return");
            }
        }
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct FavoriteInput { feature: crate::settings::BuiltinFeature, favorite: bool }

#[tauri::command]
fn set_builtin_feature_favorite(window: WebviewWindow, input: FavoriteInput) -> Result<(), &'static str> {
    require_main(&window)?;
    if !favorite_feature_available(input.feature) { return Err("invalidCaller"); }
    window.state::<SettingsStore>().set_builtin_feature_favorite(input.feature, input.favorite)
        .map_err(|_| "settingsFailed")
}

fn favorite_feature_available(feature: crate::settings::BuiltinFeature) -> bool {
    use crate::settings::BuiltinFeature;
    matches!(feature, BuiltinFeature::Kill | BuiltinFeature::WebSearch | BuiltinFeature::Quicklinks | BuiltinFeature::Ocr | BuiltinFeature::Translate)
        || (feature == BuiltinFeature::Find && crate::host_capabilities::mac_find_enabled())
        || (feature == BuiltinFeature::Screenshot && crate::host_capabilities::mac_screenshot_enabled())
}

fn stop_services(app: &AppHandle) {
    if let Some(management) = app.try_state::<std::sync::Arc<crate::macos_plugin_management::ManagementState>>() {
        if let Some(owner) = management.history_owner.get() { owner.stop(); }
    }
    hotkey::stop(app);
}

pub(crate) fn tray_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let open = MenuItem::with_id(app, "show", OPEN_LAUNCHER_TITLE, true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "打开设置", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &settings, &quit])?;
    app.manage(hotkey::ShowMenu(open));
    Ok(menu)
}

pub(crate) fn tray_menu_action(app: &AppHandle, id: &str) {
    match id {
        "show" => show(app),
        "settings" => show_target(app, ShowTarget::Settings),
        "quit" => {
            app.state::<Mutex<Presentation>>().lock().expect("presentation state").quitting = true;
            crate::macos_apps::end_invocation(app);
            crate::macos_plugin_management::reset(app);
            stop_services(app);
            app.exit(0);
        }
        _ => {}
    }
}

fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(feature="macos-plugin-local-qa")]
    if let Some(ident)=crate::local_launcher_smoke::identifier() {
        let dir=app.path().app_data_dir()?;
        if dir.file_name().and_then(|s|s.to_str())!=Some(ident) || !dir.is_dir() {
            return Err("Isolated launcher directory unavailable".into());
        }
    }
    #[cfg(feature="macos-plugin-local-qa")]
    crate::local_window_timing::enable_from_profile(&app.path().app_data_dir()?);
    app.set_activation_policy(tauri::ActivationPolicy::Accessory);
    let settings = SettingsStore::load(&app.path().app_data_dir()?)?;
    app.manage(settings);
    let messages=std::sync::Arc::new(crate::macos_messages::Messages::load(&app.path().app_data_dir()?));
    app.manage(messages.clone());
    let credentials = std::sync::Arc::new(crate::credentials::macos::Store::for_host(
        app.path().app_data_dir()?,
        &app.path().home_dir()?,
        &app.config().identifier,
    ));
    app.manage(credentials.clone());
    let startup_credentials = credentials.clone();
    let ocr_credentials = credentials.clone();
    if !app.state::<std::sync::Arc<crate::public_plugins::management_macos::ManagementState>>()
        .register_baidu(std::sync::Arc::new(move |retire| ocr_credentials.prepare_baidu_ocr(retire))) {
        return Err("OCR credential service already registered".into());
    }
    if !app.state::<std::sync::Arc<crate::public_plugins::management_macos::ManagementState>>()
        .register_youdao(std::sync::Arc::new(move |input, retire| credentials.prepare_youdao(input, retire))) {
        return Err("credential service already registered".into());
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    {
        let app_handle = app.handle().clone();
        extern "C" { fn uipilot_panel_bind_main_webview(view:*mut std::ffi::c_void); }
        if let Some(main) = app.get_webview_window("main") {
            main.with_webview(|webview| unsafe { uipilot_panel_bind_main_webview(webview.inner()); })?;
        }
        let publish = std::sync::Arc::new(move |event| tauri::Emitter::emit_to(&app_handle,"main","uipilot-plugin-panel-status",event).is_ok());
        if !app.state::<std::sync::Arc<crate::public_plugins::management_macos::ManagementState>>().register_panel_status(publish) {
            return Err("Panel status receiver already registered".into());
        }
    }
    app.manage(selection_hotkey::Binding::default());
    crate::macos_apps::setup(app);
    let app_handle=app.handle().clone();
    let notifications=crate::public_plugins::notifications_macos::Notifications::new(messages,move |event,name,text| {
        #[cfg(feature="macos-plugin-local-qa")]
        let diagnostic=crate::local_launcher_smoke::active();
        #[cfg(not(feature="macos-plugin-local-qa"))]
        let diagnostic=false;
        if !diagnostic {crate::macos_messages::present(name,text);}
        let _=tauri::Emitter::emit_to(&app_handle,"main","message-center://state-changed",event);
    });
    let plugins=app.state::<std::sync::Arc<crate::public_plugins::management_macos::ManagementState>>();
    let runtime = plugins.panel_runtime.get().and_then(std::sync::Weak::upgrade);
    if runtime.as_ref().is_some_and(|r| r.available()) && notifications.start() {
        if !plugins.register_notifications(notifications.clone()) {
            notifications.shutdown();
        } else if runtime.as_ref().is_some_and(|r| r.presentation_services_available()) {
            if let Some(timers) = crate::public_plugins::timer_macos::Timers::native(notifications) {
                let _ = plugins.inner().register_timers(timers);
            }
        }
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    if plugins.panel_runtime.get().and_then(std::sync::Weak::upgrade).is_some_and(|r| r.available()) {
        // Capture eligibility must be known before the first launcher steals focus.
        // A locked or invalid inventory leaves that invocation without a paste target.
        if let Ok(root) = app.path().app_data_dir() {
            let _ = plugins.warm_paste_inventory(&root);
        }
    }
    #[cfg(feature = "macos-find-preview")]
    if crate::host_capabilities::mac_find_enabled() { crate::macos_find_host::setup(app)?; }
    #[cfg(feature="macos-plugin-local-qa")]
    if crate::local_launcher_smoke::active() {
        crate::local_launcher_smoke::start(app.handle().clone());
        return Ok(());
    }
    let official = std::sync::Arc::new(crate::public_plugins::management_macos::OfficialPlugins::new(
        app.state::<std::sync::Arc<crate::public_plugins::management_macos::ManagementState>>().inner().clone(),
        app.path().app_data_dir()?,
    ));
    crate::updates::UpdateService::start(app.handle(), &official);
    let menu = tray_menu(app.handle())?;
    if let Err(error) = app.handle().plugin(ShortcutBuilder::new().with_handler(|app, shortcut, event| {
        #[cfg(feature = "macos-screenshot-preview")]
        if hotkey::screenshot_shortcut::pressed(app, shortcut, event.state) { return; }
        if !command_hotkeys::handle(app, shortcut, event.state) { hotkey::on_pressed(app, shortcut, event.state); }
    }).build()) {
        eprintln!("UiPilot: global shortcut service unavailable: {error}");
    }
    hotkey::initialize(app.handle());
    #[cfg(feature = "macos-screenshot-preview")]
    hotkey::screenshot_shortcut::initialize(app.handle());
    command_hotkeys::setup(app.handle());
    let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-macos@2x.png"))?;
    TrayIconBuilder::with_id("launcher")
        .icon(tray_icon)
        .icon_as_template(true)
        .tooltip(if cfg!(feature="macos-update-fixture") { "UiPilot 更新验收" } else { "UiPilot" })
        .menu(&menu)
        .on_menu_event(|app, event| tray_menu_action(app, event.id().as_ref()))
        .build(app)?;
    if cfg!(feature="macos-update-fixture") {
        show_target(app.handle(), ShowTarget::Settings);
        return Ok(());
    }
    show(app.handle());
    // Never block the launcher on a login Keychain prompt. The user can retry from settings.
    tauri::async_runtime::spawn_blocking(move || {
        if startup_credentials.startup_unlock().is_err() {
            eprintln!("UiPilot: service credentials require attention in settings");
        }
    });
    Ok(())
}

#[cfg(not(feature = "macos-g0-validator"))]
pub(crate) fn local_navigation_allowed(
    label: &str, _parent: &str, url: &tauri::Url, config: &tauri::Config,
) -> bool {
    #[cfg(feature = "macos-screenshot-preview")]
    if crate::host_capabilities::screenshot_page(label, url, config)
        || crate::host_capabilities::pin_editor_page(label, _parent, url, config) {
        return true;
    }
    crate::host_capabilities::trusted_page(label, url, config)
}

#[cfg(not(feature = "macos-g0-validator"))]
pub(crate) fn local_navigation_plugin() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    tauri::plugin::Builder::<tauri::Wry, ()>::new("local-navigation")
        .on_navigation(|webview, url| {
            let parent = webview.window();
            local_navigation_allowed(webview.label(), parent.label(), url, webview.app_handle().config())
        })
        .build()
}

#[cfg(not(feature = "macos-g0-validator"))]
pub fn run() {
    #[cfg(feature = "macos-update-adhoc")]
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--adhoc-update-preflight")) {
        std::process::exit(if crate::updates::distribution_check() { 0 } else { 3 });
    }
    let context = tauri::generate_context!();
    #[cfg(feature="macos-update-fixture")]
    if std::env::args_os().skip(1).eq([std::ffi::OsString::from(crate::updates::fixture::FLAG)]) {
        crate::updates::fixture::run(context);
    }
    #[cfg(feature = "macos-plugin-local-qa")]
    let context = {
        let mut context = context;
        context.config_mut().identifier = crate::local_launcher_smoke::identifier().unwrap_or("com.uipilot.launcher.local-qa").into();
        if crate::local_launcher_smoke::active() {
            for window in &mut context.config_mut().app.windows {window.incognito=true;}
        }
        context
    };
    let builder = tauri::Builder::default()
        .register_uri_scheme_protocol("uipilot-public-plugin", |ctx, request| {
            let app = ctx.app_handle();
            let bytes = (ctx.webview_label() == "main" && request.method() == tauri::http::Method::GET
                && request.uri().authority().is_some_and(|a| a.as_str() == "localhost")
                && request.uri().query().is_none()).then(|| {
                    app.try_state::<std::sync::Arc<crate::public_plugins::management_macos::ManagementState>>()?
                        .package_icon(&app.path().app_data_dir().ok()?, request.uri().path())
                }).flatten();
            tauri::http::Response::builder().status(if bytes.is_some() { 200 } else { 404 })
                .header("Content-Type", "image/png").header("Cache-Control", "no-store")
                .header("X-Content-Type-Options", "nosniff").body(bytes.unwrap_or_default()).unwrap()
        });
    #[cfg(feature = "macos-screenshot-preview")]
    let builder = builder.manage(crate::macos_screenshot::Controller::default())
        .manage(crate::macos_screenshot_hotkeys::ScreenshotHotkeys::default())
        .register_uri_scheme_protocol("mac-shot-frame", |context, request| {
            crate::macos_screenshot::serve_frame(context.app_handle(), context.webview_label(), request)
        });
    builder
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show(app)))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(crate::webview_reload_guard::init())
        .plugin(local_navigation_plugin())
        .manage(command_hotkeys::Registry::default())
        .manage(hotkey::LauncherHotkey::default())
        .manage(Mutex::new(Presentation::default()))
        .manage(crate::process_launcher::ProcessLauncher::default())
        .manage(crate::macos_launcher_image_session::Images::default())
        .manage(std::sync::Arc::new(crate::public_plugins::management_macos::ManagementState::native()))
        .invoke_handler(tauri::generate_handler![
            crate::updates::service::update_status,
            crate::updates::service::update_action,
            crate::macos_plugin_management::prepare_official_plugin_update,
            selection_hotkey::mac_builtin_take_selection,
            #[cfg(not(feature = "macos-g0-validator"))] crate::macos_builtin_language_services::mac_builtin_language_copy,
            #[cfg(not(feature = "macos-g0-validator"))] crate::macos_builtin_language_services::mac_builtin_ocr,
            #[cfg(not(feature = "macos-g0-validator"))] crate::macos_builtin_language_services::mac_builtin_translate,
            #[cfg(not(feature = "macos-g0-validator"))] crate::macos_home_browser::mac_home_list,
            #[cfg(not(feature = "macos-g0-validator"))] crate::macos_home_browser::mac_home_artwork,
            #[cfg(not(feature = "macos-g0-validator"))] crate::macos_home_browser::mac_home_open,
            crate::macos_builtin_management::list_macos_builtin_features,
            crate::macos_builtin_management::set_macos_builtin_enabled,
            #[cfg(feature="macos-plugin-runtime-acceptance")]
            crate::macos_plugin_management::folder::manage_macos_history_folder,
            crate::macos_plugin_management::list_macos_plugins,
            crate::macos_plugin_management::prepare_macos_plugin_install,
            crate::macos_plugin_management::commit_macos_plugin_install,
            crate::macos_plugin_management::cancel_macos_plugin_install,
            crate::macos_plugin_management::set_macos_plugin_enabled,
            crate::macos_plugin_management::set_macos_plugin_permission,
            crate::macos_plugin_management::save_macos_plugin_settings,
            crate::macos_plugin_management::purge_macos_plugin,
            crate::macos_plugin_management::change_macos_plugin_secret,
            crate::macos_messages::get_message_summary,
            crate::macos_messages::open_message_center,
            crate::macos_messages::read_message_center,
            crate::macos_messages::clear_messages,
            crate::macos_plugin_management::get_macos_plugin_diagnostics,
            crate::macos_plugin_management::copy_macos_plugin_diagnostics,
            crate::macos_plugin_management::get_macos_plugin_secret_status,
            crate::macos_launcher_image_session::list_macos_launcher_image_commands,
            crate::credentials::macos::unlock_macos_credentials,
            crate::credentials::macos::list_credentials,
            crate::credentials::macos::add_credential,
            crate::credentials::macos::delete_credential,
            crate::credentials::macos::set_credential_enabled,
            crate::credentials::macos::save_credential,
            crate::macos_launcher_image_session::import_macos_launcher_image,
            crate::macos_launcher_image_session::clear_macos_launcher_image,
            crate::macos_plugin_management::save_macos_plugin_command,
            crate::macos_plugin_management::set_plugin_favorite,
            crate::macos_plugin_management::remove_macos_plugin,
            crate::host_capabilities::get_host_capabilities, load_settings, launcher_hidden_painted, set_theme_preference,
            command_hotkeys::resolve_public_plugin_command_entry,
            hide_launcher, set_settings_pinned, set_web_search_engine, hotkey::save_hotkey, hotkey::set_hotkey_recording, hotkey::get_launcher_hotkey_status, hotkey::get_translation_selection_settings, hotkey::set_translation_selection_hotkey,
            get_macos_login_item, set_macos_login_item, open_macos_login_item_settings,
            #[cfg(feature="macos-plugin-runtime-acceptance")] crate::macos_apps::launcher_panel::commit_plugin_window_transfer,
            #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))] crate::macos_panel_sharing::mac_builtin_share_begin,
            #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))] crate::macos_panel_sharing::mac_builtin_share_take_translation,
            #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))] crate::macos_panel_sharing::plugin_share_state,
            #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))] crate::macos_panel_sharing::plugin_share_select,
            #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))] crate::macos_panel_sharing::plugin_share_end,
            #[cfg(feature="macos-plugin-runtime-acceptance")] crate::macos_apps::launcher_panel::open_plugin_panel,
            #[cfg(feature="macos-plugin-runtime-acceptance")] crate::macos_apps::launcher_panel::plugin_panel_focus_host_input_ack,
            #[cfg(feature="macos-plugin-runtime-acceptance")] crate::macos_apps::launcher_panel::plugin_panel_host_key_enqueue,
            #[cfg(feature="macos-plugin-runtime-acceptance")] crate::macos_apps::launcher_panel::set_plugin_panel_bounds,
            #[cfg(feature="macos-plugin-runtime-acceptance")] crate::macos_apps::launcher_panel::submit_plugin_panel,
            #[cfg(feature="macos-plugin-runtime-acceptance")] crate::macos_apps::launcher_panel::open_plugin_panel_actions,
            #[cfg(feature="macos-plugin-runtime-acceptance")] crate::macos_apps::launcher_panel::close_plugin_panel,
            crate::macos_apps::search_apps, crate::macos_apps::execute_result,
            crate::macos_apps::execute_result_action,crate::macos_apps::retire_result_actions,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::start_screenshot,
            #[cfg(feature = "macos-screenshot-preview")] hotkey::screenshot_shortcut::set_screenshot_hotkey,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::mac_shot_info,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::mac_shot_ready,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::mac_shot_select,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::mac_shot_span,
            #[cfg(feature = "macos-screenshot-elements")] crate::macos_screenshot::mac_shot_probe,
            #[cfg(feature = "macos-screenshot-elements")] crate::macos_screenshot::mac_shot_window,
            #[cfg(feature = "macos-screenshot-elements")] crate::macos_screenshot::mac_shot_preview_painted,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::mac_shot_output,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::mac_shot_frame,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::mac_shot_typing,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::mac_shot_output_edited,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::pin::mac_pin_edit_info,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::pin::mac_pin_edit_ready,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::pin::mac_pin_edit_chrome,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::pin::mac_pin_edit_frame,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::pin::mac_pin_edit_typing,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::pin::mac_pin_edit_output,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::pin::mac_pin_edit_cancel,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::mac_shot_cancel,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::select_screenshot_save_directory,
            #[cfg(feature = "macos-screenshot-preview")] crate::macos_screenshot::set_screenshot_save_directory,
            set_builtin_feature_favorite,
            crate::process_launcher::list_launcher_processes, crate::process_launcher::list_launcher_process_icons,
            crate::process_launcher::stop_launcher_process,
            crate::macos_quicklinks::list_quicklinks, crate::macos_quicklinks::save_quicklink,
            crate::macos_quicklinks::delete_quicklink, crate::macos_quicklinks::choose_quicklink_icon,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::open_find_window,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::prepare_find_initialization,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::commit_find_ready,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::get_find_ready_status,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::set_find_pinned,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::set_find_preview_preference,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::hide_find_window,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::search_files,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::load_find_thumbnail,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::cancel_find_query,
            #[cfg(feature = "macos-find-preview")] crate::macos_find_host::open_find_document,
            #[cfg(all(feature = "macos-find-preview", not(feature = "macos-find-system-qa")))]
            crate::macos_find_host::get_find_documents_access,
            #[cfg(all(feature = "macos-find-preview", not(feature = "macos-find-system-qa")))]
            crate::macos_find_host::grant_find_documents_access,
            #[cfg(all(feature = "macos-find-preview", not(feature = "macos-find-system-qa")))]
            crate::macos_find_host::revoke_find_documents_access,
        ])
        .on_window_event(|window, event| {
            #[cfg(feature = "macos-screenshot-preview")]
            if crate::macos_screenshot::window_event(window, event) { return; }
            #[cfg(feature = "macos-find-preview")]
            if crate::macos_find_host::on_window_event(window, event) { return; }
            if window.label() != "main" { return; }
            let state = window.state::<Mutex<Presentation>>();
            match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    let guard = state.lock().expect("presentation state");
                    if guard.quitting { drop(guard); crate::macos_plugin_management::reset(window.app_handle()); return; }
                    let visible = guard.visible.or(guard.preparing);
                    drop(guard);
                    api.prevent_close();
                    if let Some(id) = visible { let _ = hide_if_current(window.app_handle(), id); }
                }
                tauri::WindowEvent::Focused(true) => {
                    if let Some(t)=window.state::<std::sync::Arc<crate::public_plugins::management_macos::ManagementState>>().timers.get(){t.focus(true);}
                    state.lock().expect("presentation state").observe_focus();
                }
                tauri::WindowEvent::Focused(false) => {
                    if let Some(t)=window.state::<std::sync::Arc<crate::public_plugins::management_macos::ManagementState>>().timers.get(){t.focus(false);}
                    let id = state.lock().expect("presentation state").focused;
                    if let Some(id) = id {
                        recheck_focus(window.app_handle(), id, Duration::from_millis(70));
                    }
                }
                _ => {}
            }
        })
        .setup(setup)
        .build(context)
        .expect("failed to start UiPilot")
        .run(|app, event| {
            match event {
                #[cfg(feature="macos-plugin-local-qa")]
                tauri::RunEvent::Exit if crate::local_launcher_smoke::active() => crate::local_launcher_smoke::finish(),
                tauri::RunEvent::Reopen { .. } => show(app),
                tauri::RunEvent::ExitRequested { code, api, .. } => {
                    #[cfg(feature = "macos-screenshot-preview")]
                    crate::macos_screenshot::shutdown(app);
                    crate::macos_apps::end_invocation(app);
                    if let Some(t)=app.state::<std::sync::Arc<crate::public_plugins::management_macos::ManagementState>>().timers.get(){t.shutdown();}
                    if let Some(n)=app.state::<std::sync::Arc<crate::public_plugins::management_macos::ManagementState>>().notifications.get(){n.shutdown();}
                    #[cfg(not(feature = "macos-find-preview"))]
                    let _ = (code, &api);
                    app.state::<Mutex<Presentation>>().lock().expect("presentation state").quitting = true;
                    #[cfg(feature = "macos-find-preview")]
                    crate::macos_find_host::shutdown(app, code, &api);
                    crate::macos_plugin_management::reset(app);
                    stop_services(app);
                    app.remove_tray_by_id("launcher");
                }
                _ => {}
            }
        });
}

#[cfg(test)]
mod platform_bootstrap {
    use super::*;
    #[test]
    fn favorite_writes_only_allow_shipped_mac_features() {
        use crate::settings::BuiltinFeature;
        assert!(favorite_feature_available(BuiltinFeature::WebSearch));
        assert_eq!(favorite_feature_available(BuiltinFeature::Find), crate::host_capabilities::mac_find_enabled());
        assert!(favorite_feature_available(BuiltinFeature::Quicklinks));
        assert_eq!(favorite_feature_available(BuiltinFeature::Screenshot), crate::host_capabilities::mac_screenshot_enabled());
        for invalid in [r#"{"feature":"webSearch","favorite":"true"}"#, r#"{"feature":"webSearch","favorite":true,"url":"https://example.test"}"#] {
            assert!(serde_json::from_str::<FavoriteInput>(invalid).is_err());
        }
    }
    #[test]
    fn login_item_gate_and_update_are_explicit() {
        assert_eq!(login_item_available(false), Err("loginItemUnavailable"));
        assert_eq!(login_item_available(true), Ok(()));
        for invalid in [r#"{}"#, r#"{"enabled":"true"}"#, r#"{"enabled":true,"bundle":"other"}"#] {
            assert!(serde_json::from_str::<LoginItemUpdate>(invalid).is_err());
        }
        assert!(serde_json::from_str::<LoginItemUpdate>(r#"{"enabled":true}"#).unwrap().enabled);
    }
    #[test]
    fn web_engine_update_is_strict_and_preserves_other_settings() {
        for invalid in [r#"{"engine":"https://other.test"}"#, r#"{"engine":"bing","url":"https://other.test"}"#] {
            assert!(serde_json::from_str::<WebSearchUpdate>(invalid).is_err());
        }
        let dir = std::env::temp_dir().canonicalize().unwrap()
            .join(format!("uipilot-mac-web-settings-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, br#"{"hotkey":"Alt+Space","autostart":true,"futureSetting":[1,2]}"#).unwrap();
        let store = SettingsStore::load(&dir).unwrap();
        let update = serde_json::from_str::<WebSearchUpdate>(r#"{"engine":"google"}"#).unwrap();
        store.set_web_search_engine(update.engine).unwrap();
        let data: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(data["autostart"], true);
        assert_eq!(data["futureSetting"], serde_json::json!([1,2]));
        assert_eq!(SettingsStore::load(&dir).unwrap().snapshot().web_search_engine, crate::settings::WebSearchEngine::Google);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn queued_tray_settings_survives_readiness_and_an_ordinary_show_returns_to_launcher() {
        let mut state = Presentation::default();
        assert_eq!(state.request_show(), None);
        assert_eq!(state.request_target(ShowTarget::Settings), None);
        let settings = state.mark_ready().unwrap();
        assert_eq!(state.target, ShowTarget::Settings);
        assert!(state.begin_present(settings, true));
        assert!(state.set_settings_pin(settings, true, false));
        assert!(!state.launcher_on_top(settings));
        assert!(state.finish_paint(settings));
        let launcher = state.request_show().unwrap();
        assert!(state.begin_present(launcher, true));
        assert_eq!(state.target, ShowTarget::Launcher);
        assert!(state.launcher_on_top(launcher));
        assert!(!state.set_settings_pin(settings, true, true));
    }

    #[test]
    fn startup_coalesces_early_show_and_quit_refuses_new_invocations() {
        let mut state = Presentation::default();
        assert_eq!(state.request_show(), None);
        assert_eq!(state.request_show(), None);
        assert!(state.pending);
        assert_eq!(state.mark_ready(), Some(1));
        assert_eq!(state.mark_ready(), None);
        assert!(!state.pending);
        state.quitting = true;
        assert_eq!(state.request_show(), None);
        assert_eq!(state.invocation, 1);
    }
    #[test]
    fn saved_autostart_and_unknown_fields_survive_a_theme_only_write() {
        use std::fs;
        let dir = std::env::temp_dir().canonicalize().unwrap()
            .join(format!("uipilot-mac-settings-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("settings.json");
        fs::write(&path, br#"{"hotkey":"Alt+Space","autostart":true,"futureSetting":[1,2]}"#).unwrap();
        let store = SettingsStore::load(&dir).unwrap();
        store.set_theme_preference_with_revision(ThemePreference::Dark).unwrap();
        let data: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(data["autostart"], true);
        assert_eq!(data["futureSetting"], serde_json::json!([1,2]));
        assert_eq!(SettingsStore::load(&dir).unwrap().snapshot().theme, ThemePreference::Dark);
        fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    #[test]
    fn hidden_reveal_only_accepts_the_latest_active_paint_once() {
        let mut state = Presentation { ready: true, ..Presentation::default() };
        let first = state.request_show().unwrap();
        assert!(state.begin_present(first, true));
        assert!(!state.owns(first));
        let second = state.request_show().unwrap();
        assert!(!state.finish_paint(first));
        assert!(state.begin_present(second, true));
        assert!(!state.finish_paint(first));
        assert!(state.finish_paint(second));
        assert!(state.owns(second));
        assert!(!state.finish_paint(second));
        let cancelled = state.request_show().unwrap();
        assert!(state.begin_present(cancelled, true));
        state.retire(cancelled);
        assert!(!state.finish_paint(cancelled));
        let last = state.request_show().unwrap();
        assert!(state.begin_present(last, true));
        state.quitting = true;
        assert!(!state.finish_paint(last));
    }

    #[test]
    fn settings_pin_blocks_blur_until_unpinned_or_leaving_settings() {
        let mut state = Presentation { ready: true, ..Presentation::default() };
        let id = state.request_show().unwrap();
        assert!(state.begin_present(id, false));
        state.observe_focus();
        assert!(state.should_hide_on_blur(id));
        assert!(state.set_settings_pin(id, true, true));
        assert!(!state.should_hide_on_blur(id));
        assert!(state.owns(id));
        assert!(state.set_settings_pin(id, true, false));
        assert!(state.should_hide_on_blur(id));
        assert!(state.set_settings_pin(id, true, true));
        assert!(state.set_settings_pin(id, false, true));
        assert!(state.should_hide_on_blur(id));
    }

    #[test]
    fn settings_pin_is_retired_and_old_updates_cannot_change_a_new_presentation() {
        let mut state = Presentation { ready: true, ..Presentation::default() };
        let old = state.request_show().unwrap();
        assert!(state.begin_present(old, false));
        assert!(state.set_settings_pin(old, true, true));
        state.retire(old);
        assert_eq!(state.settings_pin, None);
        let new = state.request_show().unwrap();
        assert!(state.begin_present(new, false));
        assert!(!state.set_settings_pin(old, true, true));
        assert!(state.should_hide_on_blur(new));
        assert!(state.set_settings_pin(new, true, true));
        assert!(!state.set_settings_pin(old, false, false));
        assert!(!state.should_hide_on_blur(new));
        let next = state.request_show().unwrap();
        assert!(state.begin_present(next, false));
        assert_eq!(state.settings_pin, None);
        assert!(state.should_hide_on_blur(next));
        state.quitting = true;
        assert!(!state.set_settings_pin(next, true, true));
        assert!(!state.should_hide_on_blur(next));
    }

    #[test]
    fn older_blur_and_completion_cannot_hide_new_or_pending_invocation() {
        let mut state = Presentation { ready: true, ..Presentation::default() };
        let first = state.request_show().unwrap();
        assert!(state.begin_present(first, false));
        state.observe_focus();
        let blur = state.focused.unwrap();
        let second = state.request_show().unwrap();
        assert!(!state.owns(blur));
        assert!(!state.begin_present(first, false));
        assert!(state.begin_present(second, false));
        state.retire(first);
        assert!(state.owns(second));
        state.retire(second);
        let retry = state.request_show().unwrap();
        assert!(state.begin_present(retry, false));
        state.quitting = true;
        assert!(!state.owns(retry));
        assert_eq!(state.request_show(), None);
    }
    #[test]
    fn focus_return_is_limited_to_the_invocation_that_just_closed() {
        let mut state = Presentation { ready: true, ..Presentation::default() };
        let first = state.request_show().unwrap();
        assert!(state.begin_present(first, false));
        assert!(!state.just_dismissed(first));
        state.retire(first);
        assert!(state.just_dismissed(first));
        let second = state.request_show().unwrap();
        assert!(!state.just_dismissed(first));
        assert!(state.begin_present(second, false));
        state.retire(first);
        assert!(!state.just_dismissed(second));
        state.retire(second);
        state.quitting = true;
        assert!(!state.just_dismissed(second));
    }
    #[test]
    fn old_recording_arm_and_release_cannot_modify_a_later_session() {
        let mut state = Presentation { ready: true, ..Presentation::default() };
        let a = state.request_show().unwrap();
        assert!(state.begin_present(a, false));
        assert!(state.set_recording(a, true));
        state.retire(a);
        assert!(!state.set_recording(a, true));
        let b = state.request_show().unwrap();
        assert!(state.begin_present(b, false));
        assert!(!state.set_recording(a, true));
        assert_eq!(state.recording_owner(), None);
        assert!(state.set_recording(b, true));
        assert!(!state.set_recording(a, false));
        assert_eq!(state.recording_owner(), Some(b));
        state.quitting = true;
        assert_eq!(state.recording_owner(), None);
    }
    #[test]
    fn active_monitor_placement_handles_removed_displays_and_negative_origins() {
        use placement::{place, Rect};
        let area = Rect { x: -1400., y: 0., width: 1400., height: 900. };
        let current = Rect { x: 2300., y: 100., width: 720., height: 480. };
        assert_eq!(place(current, (720.,480.), &[area], 0).unwrap().x, -1060.);
        let current = Rect { x: -1300., ..current };
        assert_eq!(place(current, (720.,480.), &[area], 0).unwrap().x, -1300.);
        let tiny = Rect { x: 0., width: 640., ..area };
        assert_eq!(place(current, (720.,480.), &[tiny], 0).unwrap().x, 0.);
    }
}
