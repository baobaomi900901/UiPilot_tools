use std::{
    collections::{HashMap, HashSet},
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
#[cfg(feature = "macos-screenshot-elements")]
use crate::macos_g0::screenshot as elements;
use crate::{host_capabilities, macos_capture::{self as native, Display}, result_registry::ResultRegistries, settings::{ManagedBuiltinFeature, SettingsStore, ThemePreference}};

#[path = "macos_screenshot/pin.rs"]
pub(crate) mod pin;
mod span;

const OVERLAY: &str = "macos-screenshot.html";
const PREFIX: &str = "mac-shot-";
const PERMISSION: &str = "请在「系统设置 → 隐私与安全性 → 屏幕与系统录音」允许 UiPilot 后重试。";
const UNAVAILABLE: &str = "截图未能启动，请重试。";
const LAYOUT: &str = "显示器配置已变化，请重新截图。";
const RETIRED: &str = "此截图会话已结束。";
const OVERLAY_TIMEOUT: &str = "截图遮罩等待超时，请重试。";
const OVERLAY_START: &str = "截图遮罩未能加载，请重试。";
const FRAME_DECODE: &str = "截图遮罩无法显示冻结画面，请重试。";

#[derive(Clone, Default)]
pub(crate) struct Controller(Arc<Mutex<Option<Session>>>);

struct Session {
    token: String,
    theme: ThemePreference,
    window_mode: bool,
    #[cfg(feature = "macos-screenshot-elements")]
    windows: Option<elements::FrozenWindows>,
    displays: Vec<Display>,
    frames: HashMap<u32, Arc<Vec<u8>>>,
    ready: HashSet<u32>,
    selection: Option<(u32, Pixels)>,
    span: Option<span::Span>,
    startup: watch::Sender<Startup>,
    cancel: CancellationToken,
    writing: bool,
    typing: bool,
    #[cfg(feature = "macos-screenshot-elements")]
    elements: Option<Arc<elements::Elements>>,
    #[cfg(feature = "macos-screenshot-elements")]
    hover: Hover,
}

#[cfg(feature = "macos-screenshot-elements")]
#[derive(Default)]
struct Hover {
    sequence: u64,
    movement: u64,
    shown: Option<Offer>,
    gesture: Gesture,
}

#[cfg(feature = "macos-screenshot-elements")]
struct Offer {
    sequence: u64,
    display: u32,
    hit: elements::Hit,
    painted: Option<f64>,
    published: std::time::Instant,
}

#[cfg(feature = "macos-screenshot-elements")]
#[derive(Default)]
enum Gesture {
    #[default]
    Idle,
    Pressed { display: u32, start: elements::Point, offer: Option<Offer> },
    Released { at: std::time::Instant, point: elements::Point, offer: Offer },
    Confirming,
}

#[cfg(feature = "macos-screenshot-elements")]
impl Hover {
    fn advance(&mut self) -> u64 {
        self.sequence += 1;
        self.sequence
    }

    fn clear(&mut self) {
        self.shown = None;
        self.gesture = Gesture::Idle;
        self.advance();
    }

    fn moved(&mut self, point: Option<elements::Point>) {
        self.movement += 1;
        if self.shown.as_ref().is_some_and(|offer| point.is_none_or(|point| !offer.hit.rect.contains(point))) {
            self.shown = None;
        }
    }

    fn acknowledge_paint(&mut self, display: u32, sequence: u64, time: f64) -> bool {
        let Some(offer) = self.shown.as_mut().filter(|offer|
            offer.sequence == sequence && offer.display == display && !offer.hit.lockable() && time.is_finite())
        else { return false; };
        offer.painted.get_or_insert(time);
        true
    }

    fn press(&mut self, display: u32, start: elements::Point, stamp: f64, now: std::time::Instant) {
        let offer = self.shown.take().filter(|offer| offer.display == display && offer.hit.rect.contains(start)
            && (offer.hit.lockable() || offer.painted.is_some_and(|painted| stamp >= painted)
                && now.duration_since(offer.published) <= Duration::from_millis(1500)));
        self.gesture = Gesture::Pressed { display, start, offer };
        self.advance();
    }

    fn drag(&mut self, display: u32, point: elements::Point) {
        if let Gesture::Pressed { display: owner, start, offer } = &mut self.gesture {
            if *owner != display || !within_click_slop(*start, point) {
                *offer = None;
            }
        }
    }

    fn release(&mut self, display: u32, point: elements::Point, at: std::time::Instant) {
        let prior = std::mem::take(&mut self.gesture);
        if let Gesture::Pressed { display: owner, start, offer: Some(offer) } = prior {
            if owner == display && within_click_slop(start, point) && offer.hit.rect.contains(point) {
                self.gesture = Gesture::Released { at, point, offer };
            }
        }
    }

    fn begin_hover(&mut self, now: std::time::Instant) -> Option<u64> {
        if matches!(self.gesture, Gesture::Released { at, .. } if now.duration_since(at) >= CLICK_HANDOFF) {
            self.gesture = Gesture::Idle;
        }
        matches!(self.gesture, Gesture::Idle).then(|| self.advance())
    }

    fn begin_confirmation(&mut self, display: u32, offer_id: u64, now: std::time::Instant)
        -> Option<(u64, elements::Point, elements::Hit)> {
        if !matches!(&self.gesture, Gesture::Released { at, offer, .. }
            if offer.display == display && offer.sequence == offer_id && now.duration_since(*at) < CLICK_HANDOFF)
        {
            return None;
        }
        let Gesture::Released { point, offer, .. } = std::mem::replace(&mut self.gesture, Gesture::Confirming)
            else { unreachable!() };
        Some((self.advance(), point, offer.hit))
    }

    fn finish_confirmation(&mut self, sequence: u64) -> bool {
        if self.sequence != sequence || !matches!(self.gesture, Gesture::Confirming) { return false; }
        self.gesture = Gesture::Idle;
        true
    }
}

#[cfg(feature = "macos-screenshot-elements")]
const CLICK_HANDOFF: Duration = Duration::from_millis(650);

#[cfg(feature = "macos-screenshot-elements")]
fn within_click_slop(start: elements::Point, end: elements::Point) -> bool {
    (end.x - start.x).hypot(end.y - start.y) < 3.
}

impl Session {
    fn label(&self, display: u32) -> String { format!("{PREFIX}{display}-{}", self.token) }

    fn display_for(&self, label: &str) -> Option<&Display> {
        self.displays.iter().find(|d| label == self.label(d.id))
    }

    fn presented(&self) -> bool { *self.startup.borrow() == Startup::Ready }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Startup { Waiting, Ready, Cancelled, Failed(&'static str) }

fn application_query_is_current<R: tauri::Runtime>(
    app: &impl Manager<R>, invocation: &str, sequence: u64,
) -> bool {
    // Mac startup installs Arc<ResultRegistries>. Windows manages a distinct bare value.
    app.try_state::<Arc<ResultRegistries>>().is_some_and(|registered| {
        registered.main().prepare_application_query_retirement(invocation, sequence)
            .ok().flatten().is_some()
    })
}

async fn wait_for_overlay(mut startup: watch::Receiver<Startup>, deadline: Duration) -> Result<(), String> {
    let result = tokio::time::timeout(deadline, startup.wait_for(|status| *status != Startup::Waiting))
        .await.map_err(|_| OVERLAY_TIMEOUT)?.map_err(|_| RETIRED)?;
    match *result {
        Startup::Ready => Ok(()),
        Startup::Failed(reason) => Err(reason.into()),
        Startup::Waiting => Err(OVERLAY_TIMEOUT.into()),
        Startup::Cancelled => Err(RETIRED.into()),
    }
}

fn label_token(label: &str) -> Option<&str> {
    let (_, token) = label.strip_prefix(PREFIX)?.split_once('-')?;
    (token.len() == 48 && token.bytes().all(|b| b.is_ascii_hexdigit())).then_some(token)
}

fn owned<'a>(session: &'a Option<Session>, token: &str) -> Result<&'a Session, String> {
    session.as_ref().filter(|s| s.token == token).ok_or_else(|| RETIRED.into())
}

async fn main_thread<R: Send + 'static>(
    app: &AppHandle, operation: impl FnOnce(AppHandle) -> R + Send + 'static,
) -> Result<R, String> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || { let _ = send.send(operation(handle)); })
        .map_err(|_| UNAVAILABLE.to_string())?;
    receive.await.map_err(|_| UNAVAILABLE.into())
}

// Like G0, intercept AppKit's local dispatch before WebKit's first responder.
thread_local! {
    static INPUT_MONITOR: std::cell::RefCell<Option<objc2::rc::Retained<objc2::runtime::AnyObject>>> =
        const { std::cell::RefCell::new(None) };
}

fn capture_owns_escape(active: bool, waiting: bool, event_window: Option<usize>, masks: &[usize]) -> bool {
    active && match event_window {
        Some(window) => masks.contains(&window),
        None => waiting,
    }
}

fn history_shortcut(character: &str, modifiers: objc2_app_kit::NSEventModifierFlags) -> Option<bool> {
    use objc2_app_kit::NSEventModifierFlags as Flags;
    (character.eq_ignore_ascii_case("z")
        && modifiers.contains(Flags::Command)
        && !modifiers.intersects(Flags::Option | Flags::Control))
        .then(|| modifiers.contains(Flags::Shift))
}

fn install_input_monitor(app: &AppHandle, token: String) -> bool {
    use objc2_app_kit::{NSApplication, NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSWindow};
    let app = app.clone();
    let block = block2::RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let e = unsafe { event.as_ref() };
        if e.r#type() != NSEventType::KeyDown {
            #[cfg(feature = "macos-screenshot-elements")]
            observe_screenshot_mouse(&app, &token, e);
            return event.as_ptr();
        }
        let main_modifiers = NSEventModifierFlags::Command | NSEventModifierFlags::Option
            | NSEventModifierFlags::Control | NSEventModifierFlags::Shift;
        let modifiers = e.modifierFlags();
        let escape = e.keyCode() == 53 && !modifiers.intersects(main_modifiers);
        let history = if modifiers.contains(NSEventModifierFlags::Command) {
            e.charactersIgnoringModifiers()
                .and_then(|character| history_shortcut(&character.to_string(), modifiers))
        } else { None };
        if !escape && history.is_none() { return event.as_ptr(); }
        let Some(main) = objc2::MainThreadMarker::new() else { return event.as_ptr(); };
        let ns_app = NSApplication::sharedApplication(main);
        let event_window = e.window(main).or_else(|| ns_app.keyWindow()).map(|w| &*w as *const NSWindow as usize);
        let (labels, waiting, selected_display) = {
            let state = app.state::<Controller>();
            let slot = state.0.lock().unwrap();
            let Some(session) = slot.as_ref().filter(|session|
                session.token == token && !session.writing && !session.typing && !session.cancel.is_cancelled())
            else { return event.as_ptr(); };
            let labels = session.displays.iter()
                .map(|display| (session.label(display.id), display.clone()))
                .collect::<Vec<_>>();
            let waiting = *session.startup.borrow() == Startup::Waiting;
            let selected_display = session.selection.map(|(id, _)| id);
            (labels, waiting, selected_display)
        };
        if let Some(redo) = history {
            // AppKit can dispatch Undo as a key equivalent before WebKit receives keydown.
            let Some((label, display)) = labels.iter().find(|(_, d)| Some(d.id) == selected_display)
                else { return event.as_ptr(); };
            let Some(window) = app.get_webview_window(label) else { return event.as_ptr(); };
            if !ns_app.isActive() || event_window.is_none()
                || window.ns_window().ok().map(|raw| raw as usize) != event_window
                || !native::overlay_verified(&window, display)
            {
                return event.as_ptr();
            }
            if e.isARepeat() || window.emit_to(tauri::EventTarget::webview_window(label), "mac-shot://history", redo).is_ok() {
                return std::ptr::null_mut();
            }
            return event.as_ptr();
        }
        let masks = labels.into_iter().filter_map(|(label, display)| {
            let window = app.get_webview_window(&label)?;
            if !native::overlay_verified(&window, &display) { return None; }
            Some(window.ns_window().ok()? as usize)
        }).collect::<Vec<_>>();
        if !capture_owns_escape(ns_app.isActive(), waiting, event_window, &masks)
            || !mark_cancelled(&app, &token) {
            return event.as_ptr();
        }
        let app = app.clone();
        let owner = token.clone();
        tauri::async_runtime::spawn(async move {
            let _ = main_thread(&app, move |app| close(&app, &owner, false)).await;
        });
        std::ptr::null_mut()
    });
    let mask = NSEventMask::KeyDown;
    #[cfg(feature = "macos-screenshot-elements")]
    let mask = mask | NSEventMask::MouseMoved | NSEventMask::LeftMouseDown | NSEventMask::LeftMouseDragged | NSEventMask::LeftMouseUp;
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) };
    let installed = monitor.is_some();
    INPUT_MONITOR.with_borrow_mut(|slot| *slot = monitor);
    installed
}

#[cfg(feature = "macos-screenshot-elements")]
fn observe_screenshot_mouse(app: &AppHandle, token: &str, event: &objc2_app_kit::NSEvent) {
    use objc2_app_kit::{NSEventType, NSWindow};
    let Some(main) = objc2::MainThreadMarker::new() else { return; };
    let state = app.state::<Controller>();
    let point = elements::event_point(event);
    if event.r#type() == NSEventType::MouseMoved {
        if let Some(session) = state.0.lock().unwrap().as_mut().filter(|s| s.token == token) {
            session.hover.moved(point);
        }
        return;
    }
    let origin = event.window(main).map(|window| &*window as *const NSWindow as usize);
    let (elements, labels) = {
        let slot = state.0.lock().unwrap();
        let Ok(session) = owned(&slot, token) else { return; };
        if !session.presented() || session.writing { return; }
        let Some(elements) = session.elements.clone() else { return; };
        let labels = session.displays.iter().map(|d| (d.id, session.label(d.id))).collect::<Vec<_>>();
        (elements, labels)
    };
    let sample = point.and_then(|point| {
        labels.into_iter().find_map(|(display, label)| {
            let window = app.get_webview_window(&label)?;
            (window.ns_window().ok().map(|raw| raw as usize) == origin
                && elements.intercepts(display, &window, point)).then_some((display, point))
        })
    });
    let mut slot = state.0.lock().unwrap();
    let Some(session) = slot.as_mut().filter(|s| s.token == token && s.presented() && !s.writing) else { return; };
    match (event.r#type(), sample) {
        (NSEventType::LeftMouseDown, Some((display, point))) => session.hover.press(display, point, event.timestamp(), std::time::Instant::now()),
        (NSEventType::LeftMouseDragged, Some((display, point))) => session.hover.drag(display, point),
        (NSEventType::LeftMouseUp, Some((display, point))) => session.hover.release(display, point, std::time::Instant::now()),
        (_, None) => session.hover.clear(),
        _ => {}
    }
}

fn mark_cancelled(app: &AppHandle, token: &str) -> bool {
    let state = app.state::<Controller>();
    let slot = state.0.lock().unwrap();
    let Some(session) = slot.as_ref().filter(|s| s.token == token && !s.writing) else { return false; };
    session.startup.send_replace(Startup::Cancelled);
    session.cancel.cancel();
    true
}

pub(crate) fn busy(app: &AppHandle) -> bool {
    app.state::<Controller>().0.lock().unwrap().is_some()
}

fn close(app: &AppHandle, token: &str, force: bool) {
    let state = app.state::<Controller>();
    let retired = {
        let mut slot = state.0.lock().unwrap();
        if slot.as_ref().is_none_or(|s| s.token != token || (s.writing && !force)) { return; }
        slot.take()
    };
    if let Some(session) = retired {
        session.cancel.cancel();
        INPUT_MONITOR.with_borrow_mut(|slot| {
            if let Some(monitor) = slot.take() {
                unsafe { objc2_app_kit::NSEvent::removeMonitor(&monitor); }
            }
        });
        #[cfg(feature = "macos-screenshot-elements")]
        if let Some(elements) = session.elements.as_ref().cloned() {
            tauri::async_runtime::spawn(async move { elements.close().await });
        }
        for display in &session.displays {
            if let Some(window) = app.get_webview_window(&session.label(display.id)) {
                let _ = window.destroy();
            }
        }
    }
}

pub(crate) fn shutdown(app: &AppHandle) {
    let token = app.state::<Controller>().0.lock().unwrap().as_ref().map(|s| s.token.clone());
    if let Some(token) = token { close(app, &token, true); }
}

pub(crate) fn window_event(window: &tauri::Window, event: &tauri::WindowEvent) -> bool {
    let Some(token) = label_token(window.label()) else { return false; };
    match event {
        tauri::WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            close(window.app_handle(), token, false);
        }
        tauri::WindowEvent::Destroyed => {
            let app = window.app_handle();
            let was_presented = owned(&app.state::<Controller>().0.lock().unwrap(), token)
                .is_ok_and(Session::presented);
            close(app, token, true);
            if was_presented { crate::macos_host::show(app); }
        }
        _ => {}
    }
    true
}

pub(crate) fn serve_frame(
    app: &AppHandle, label: &str, request: tauri::http::Request<Vec<u8>>,
) -> tauri::http::Response<Vec<u8>> {
    let bytes = (|| {
        if request.method() != tauri::http::Method::GET || request.uri().host() != Some("localhost")
            || request.uri().query().is_some() { return None; }
        let controller = app.state::<Controller>();
        let slot = controller.0.lock().unwrap();
        let session = slot.as_ref()?;
        let display = session.display_for(label)?;
        (request.uri().path() == format!("/{}/{}.png", session.token, display.id))
            .then(|| session.frames.get(&display.id).cloned()).flatten()
    })();
    if let Some(frame) = bytes {
        tauri::http::Response::builder().header("Content-Type", "image/png")
            .header("Cache-Control", "no-store").body(frame.as_ref().clone()).unwrap()
    } else {
        tauri::http::Response::builder().status(404).body(Vec::new()).unwrap()
    }
}

#[tauri::command]
pub(crate) async fn start_screenshot(
    window: WebviewWindow, mode: String, invocation_id: String, query_sequence: u64,
) -> Result<(), String> {
    host_capabilities::require_main(&window).map_err(str::to_owned)?;
    let window_mode = match mode.as_str() {
        "region" => false,
        "window" if cfg!(feature = "macos-screenshot-elements") => true,
        _ => return Err("此版本不支持所选截图模式。".into()),
    };
    let id: u64 = invocation_id.parse().map_err(|_| UNAVAILABLE.to_string())?;
    let app = window.app_handle().clone();
    start(&app, Some((id, invocation_id, query_sequence)), None, window_mode).await
}

pub(super) async fn start_from_shortcut(app: &AppHandle, binding: crate::macos_screenshot_hotkeys::Binding) {
    if let Err(message) = start(app, None, Some(binding), false).await {
        if message != RETIRED { crate::macos_messages::present("截图", &message); }
    }
}

async fn start(
    app: &AppHandle,
    invocation: Option<(u64, String, u64)>,
    shortcut: Option<crate::macos_screenshot_hotkeys::Binding>,
    window_mode: bool,
) -> Result<(), String> {
    let token = native::token().map_err(|_| UNAVAILABLE.to_string())?;
    let owner = token.clone();
    let cancel = CancellationToken::new();
    let start_cancel = cancel.clone();
    let (startup, launcher_id) = main_thread(app, move |app| -> Result<_, String> {
        if let Some((id, invocation_id, sequence)) = invocation {
            if !application_query_is_current(&app, &invocation_id, sequence)
                || !crate::macos_host::main_invocation_current(&app, id) {
                return Err(UNAVAILABLE.into());
            }
        }
        if let Some(binding) = shortcut {
            let keys = app.state::<crate::macos_screenshot_hotkeys::ScreenshotHotkeys>();
            if keys.candidate(binding.shortcut.id()) != Some(binding) {
                return Err(RETIRED.into());
            }
        }
        let launcher_id = crate::macos_host::visible_invocation(&app);
        if !native::preflight() { return Err(PERMISSION.into()); }
        let (startup, receiver) = watch::channel(Startup::Waiting);
        let start = app.state::<SettingsStore>().with_enabled_builtin_settings(ManagedBuiltinFeature::Screenshot, |settings| -> Result<(), String> {
            let state = app.state::<Controller>();
            let mut slot = state.0.lock().unwrap();
            if slot.is_some() { return Err("已有截图正在进行。".into()); }
            *slot = Some(Session {
                token: owner.clone(),
                theme: settings.theme,
                window_mode,
                #[cfg(feature = "macos-screenshot-elements")]
                windows: None,
                displays: Vec::new(), frames: HashMap::new(), ready: HashSet::new(),
                selection: None, span: None, startup, cancel: start_cancel, writing: false, typing: false,
                #[cfg(feature = "macos-screenshot-elements")]
                elements: None,
                #[cfg(feature = "macos-screenshot-elements")]
                hover: Hover::default(),
            });
            Ok(())
        });
        start.map_err(|_| "截图已停用。")??;
        let ready = install_input_monitor(&app, owner) && (launcher_id.is_none()
            || app.get_webview_window("main").is_some_and(|window| window.hide().is_ok()));
        if !ready {
            shutdown(&app);
            if let Some(id) = launcher_id { crate::macos_host::restore_launcher(&app, id); }
            return Err(UNAVAILABLE.into());
        }
        Ok((receiver, launcher_id))
    }).await??;

    let outcome = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(RETIRED.into()),
        result = begin(app, &token, startup.clone(), cancel.clone(), window_mode) => result,
    };
    let owner = token.clone();
    let success = outcome.is_ok();
    let (presented, cancelled) = main_thread(app, move |app| {
        if *startup.borrow() == Startup::Cancelled {
            close(&app, &owner, false);
            if let Some(id) = launcher_id { let _ = crate::macos_host::hide_if_current(&app, id); }
            return (false, true);
        }
        let active = owned(&app.state::<Controller>().0.lock().unwrap(), &owner)
            .is_ok_and(Session::presented);
        if success && active {
            if let Some(id) = launcher_id { let _ = crate::macos_host::hide_if_current(&app, id); }
            (true, false)
        } else {
            close(&app, &owner, true);
            if let Some(id) = launcher_id { crate::macos_host::restore_launcher(&app, id); }
            (false, false)
        }
    }).await?;
    if cancelled { return Ok(()); }
    if presented {
        tauri::async_runtime::spawn(watch_layout(app.clone(), token));
    }
    outcome
}

async fn begin(app: &AppHandle, token: &str, startup: watch::Receiver<Startup>, cancel: CancellationToken, window_mode: bool) -> Result<(), String> {
    // Allow the WindowServer to remove the hidden launcher before sampling.
    tokio::time::sleep(Duration::from_millis(80)).await;
    let displays = native::layout().map_err(|_| LAYOUT.to_string())?;
    #[cfg(feature = "macos-screenshot-elements")]
    let (before, finder) = tokio::join!(elements::freeze_snapshot(), async {
        if window_mode { None } else { elements::finder_helper().await }
    });
    #[cfg(feature = "macos-screenshot-elements")]
    let covering_surface = finder.as_ref().and(before.as_ref()).and_then(elements::surface_candidate);
    #[cfg(feature = "macos-screenshot-elements")]
    let capture_started = std::time::Instant::now();
    #[cfg(feature = "macos-screenshot-elements")]
    let pre_alpha = match covering_surface.as_ref() {
        Some(surface) => elements::surface_alpha(surface.clone(), cancel.clone()).await,
        None => None,
    };
    let frames = native::capture(displays.clone()).await.map_err(|error| {
        if !native::preflight() { PERMISSION.to_owned() }
        else { format!("无法冻结屏幕，请重试（{error}）。") }
    })?;
    if native::layout().ok().as_ref() != Some(&displays) { return Err(LAYOUT.into()); }
    #[cfg(feature = "macos-screenshot-elements")]
    let (windows, frozen_elements) = if window_mode {
        let after = elements::freeze_snapshot().await;
        let snapshot = before.zip(after).and_then(|(a, b)| elements::FrozenWindows::new(a, b))
            .ok_or("无法读取窗口位置，请重新截图。")?;
        (Some(snapshot), None)
    } else {
        let frozen = if let Some(before) = before {
            let second = if let Some(surface) = covering_surface.as_ref().filter(|_| pre_alpha.is_some() && capture_started.elapsed() < Duration::from_millis(1200)) {
                elements::surface_alpha(surface.clone(), cancel.clone()).await
            } else { None };
            elements::freeze_snapshot().await.and_then(|after| {
                let evidence = covering_surface.zip(pre_alpha).zip(second).and_then(|((surface, first), second)| {
                    elements::surface_evidence(&before, &after, surface, first, second)
                });
                elements::Elements::new(before, after, &displays, cancel.clone(), finder, evidence)
            }).map(Arc::new)
        } else {
            None
        };
        (None, frozen)
    };
    #[cfg(all(feature = "macos-screenshot-elements", feature = "macos-plugin-local-qa"))]
    crate::local_launcher_smoke::screenshot_trace(if frozen_elements.is_some() {
        "frozenElementsReady"
    } else {
        "frozenElementsUnavailable"
    });
    let owner = token.to_owned();
    main_thread(app, move |app| -> Result<(), String> {
        let frames: HashMap<_, _> = frames.into_iter().map(|(id, data)| (id, Arc::new(data))).collect();
        if frames.len() != displays.len() || native::layout().ok().as_ref() != Some(&displays) {
            return Err(LAYOUT.into());
        }
        {
            let state = app.state::<Controller>();
            let mut slot = state.0.lock().unwrap();
            if cancel.is_cancelled() { return Err(RETIRED.into()); }
            owned(&slot, &owner)?;
            let session = slot.as_mut().unwrap();
            session.displays = displays.clone();
            session.frames = frames.clone();
            #[cfg(feature = "macos-screenshot-elements")]
            { session.elements = frozen_elements; session.windows = windows; }
        }
        let point = objc2_app_kit::NSEvent::mouseLocation();
        let y = native::primary_height() - point.y;
        let mut windows = Vec::new();
        let mut focus = 0;
        for display in &displays {
            let bounds = display.bounds;
            if point.x >= bounds.x && point.x < bounds.x + bounds.width && y >= bounds.y && y < bounds.y + bounds.height {
                focus = windows.len();
            }
            let window = WebviewWindowBuilder::new(&app, format!("{PREFIX}{}-{owner}", display.id), WebviewUrl::App(OVERLAY.into()))
                .title(if window_mode { "UiPilot · 窗口截图" } else { "UiPilot · 区域截图" }).decorations(false).resizable(false)
                .visible(false).focused(false).focusable(true).always_on_top(true).shadow(false).accept_first_mouse(true)
                .build().map_err(|_| UNAVAILABLE.to_string())?;
            let frame = frames.get(&display.id).ok_or(UNAVAILABLE)?;
            native::configure_overlay(&window, display, frame).map_err(|_| UNAVAILABLE.to_string())?;
            windows.push(window);
        }
        for window in &windows { window.show().map_err(|_| UNAVAILABLE.to_string())?; }
        native::focus_overlay(&windows[focus]).map_err(|_| UNAVAILABLE.to_string())?;
        Ok(())
    }).await??;

    wait_for_overlay(startup, Duration::from_secs(6)).await
}

async fn watch_layout(app: AppHandle, token: String) {
    loop {
        tokio::time::sleep(Duration::from_millis(450)).await;
        let owner = token.clone();
        let alive = main_thread(&app, move |app| {
            let status = {
                let state = app.state::<Controller>();
                let slot = state.0.lock().unwrap();
                let Ok(s) = owned(&slot, &owner) else { return false; };
                (s.writing, still_visible(&app, s))
            };
            if !status.0 && !status.1 {
                close(&app, &owner, true);
                crate::macos_host::show(&app);
                return false;
            }
            true
        }).await.unwrap_or(false);
        if !alive { return; }
    }
}

fn still_visible(app: &AppHandle, session: &Session) -> bool {
    native::preflight() && native::layout().ok().as_ref() == Some(&session.displays)
        && session.displays.iter().all(|d|
            app.get_webview_window(&session.label(d.id)).is_some_and(|w| native::overlay_verified(&w, d)))
}

fn caller(window: &WebviewWindow) -> Result<&str, String> {
    let url = window.url().map_err(|_| RETIRED.to_string())?;
    if !host_capabilities::screenshot_page(window.label(), &url, window.app_handle().config()) {
        return Err(RETIRED.into());
    }
    label_token(window.label()).ok_or_else(|| RETIRED.into())
}

#[derive(Serialize)]
pub(crate) struct OverlayInfo {
    frame: String,
    theme: ThemePreference,
    elements: bool,
    #[serde(rename = "windowMode")]
    window_mode: bool,
    #[serde(rename = "multiDisplay")]
    multi_display: bool,
}

#[tauri::command]
pub(crate) fn mac_shot_info(window: WebviewWindow) -> Result<OverlayInfo, String> {
    let token = caller(&window)?;
    let controller = window.state::<Controller>();
    let slot = controller.0.lock().unwrap();
    let session = owned(&slot, token)?;
    let display = session.display_for(window.label()).ok_or(RETIRED)?;
    Ok(OverlayInfo {
        frame: format!("mac-shot-frame://localhost/{token}/{}.png", display.id),
        theme: session.theme,
        window_mode: session.window_mode,
        multi_display: session.displays.len() > 1,
        #[cfg(feature = "macos-screenshot-elements")]
        elements: session.elements.is_some(),
        #[cfg(not(feature = "macos-screenshot-elements"))]
        elements: false,
    })
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum OverlayReport {
    Ready { width: f64, height: f64 },
    InitializationFailed,
    DecodeFailed,
}

#[tauri::command]
pub(crate) async fn mac_shot_ready(window: WebviewWindow, report: OverlayReport) -> Result<(), String> {
    let token = caller(&window)?.to_owned();
    main_thread(window.app_handle(), {
        let window = window.clone();
        move |app| {
            let state = app.state::<Controller>();
            let mut slot = state.0.lock().unwrap();
            let session = slot.as_mut().filter(|s| s.token == token).ok_or(RETIRED)?;
            let display = session.display_for(window.label()).ok_or(RETIRED)?;
            if *session.startup.borrow() != Startup::Waiting { return Ok(()); }
            match report {
                OverlayReport::InitializationFailed => {
                    session.startup.send_replace(Startup::Failed(OVERLAY_START));
                }
                OverlayReport::DecodeFailed => {
                    session.startup.send_replace(Startup::Failed(FRAME_DECODE));
                }
                OverlayReport::Ready { width, height } => {
                    let id = display.id;
                    if width != display.bounds.width || height != display.bounds.height
                        || !native::overlay_verified(&window, display)
                    {
                        session.startup.send_replace(Startup::Failed(LAYOUT));
                    } else if session.ready.insert(id) && session.ready.len() == session.displays.len() {
                        let result = if !still_visible(&app, session) {
                            Startup::Failed(LAYOUT)
                        } else if session.displays.iter().all(|d| {
                            app.get_webview_window(&session.label(d.id))
                                .is_some_and(|w| native::reveal_overlay_page(&w).is_ok())
                        }) {
                            Startup::Ready
                        } else {
                            Startup::Failed(OVERLAY_START)
                        };
                        session.startup.send_replace(result);
                    }
                }
            }
            Ok(())
        }
    }).await?
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Region { left: f64, top: f64, right: f64, bottom: f64 }

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(crate) struct Pixels { x: u32, y: u32, width: u32, height: u32 }

fn pixel_region(display: &Display, region: Region) -> Option<Pixels> {
    let Region { left, top, right, bottom } = region;
    let bounds = display.bounds;
    if ![left, top, right, bottom].iter().all(|v| v.is_finite())
        || left < 0. || top < 0. || right > bounds.width || bottom > bounds.height
        || right - left < 1. || bottom - top < 1. { return None; }
    let scale_x = display.pixel_width as f64 / bounds.width;
    let scale_y = display.pixel_height as f64 / bounds.height;
    let x = (left * scale_x).floor() as u32;
    let y = (top * scale_y).floor() as u32;
    let end_x = ((right * scale_x).ceil() as u32).min(display.pixel_width as u32);
    let end_y = ((bottom * scale_y).ceil() as u32).min(display.pixel_height as u32);
    (end_x > x && end_y > y).then(|| Pixels { x, y, width: end_x - x, height: end_y - y })
}

#[tauri::command]
pub(crate) fn mac_shot_select(window: WebviewWindow, region: Region) -> Result<Pixels, String> {
    let token = caller(&window)?;
    let state = window.state::<Controller>();
    let (pixels, other_labels) = {
        let mut slot = state.0.lock().unwrap();
        let session = slot.as_mut().filter(|s| s.token == token && s.presented() && !s.writing).ok_or(RETIRED)?;
        let display = session.display_for(window.label()).ok_or(RETIRED)?;
        let pixels = pixel_region(display, region).ok_or("请拖出有效的截图范围。")?;
        session.selection = Some((display.id, pixels));
        session.span = None;
        session.typing = false;
        #[cfg(feature = "macos-screenshot-elements")]
        session.hover.clear();
        let labels = session.displays.iter().map(|d| session.label(d.id))
            .filter(|label| label != window.label()).collect::<Vec<_>>();
        (pixels, labels)
    };
    clear_other_overlays(window.app_handle(), other_labels);
    Ok(pixels)
}

#[tauri::command]
pub(crate) async fn mac_shot_span(window: WebviewWindow, region: Option<Region>, commit: bool) -> Result<Option<Pixels>, String> {
    let token = caller(&window)?.to_owned();
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    let (area, displays, frames, anchor) = {
        let state = window.state::<Controller>();
        let slot = state.0.lock().unwrap();
        let session = slot.as_ref().filter(|s| s.token == token && s.presented() && s.selection.is_none() && !s.writing)
            .ok_or(RETIRED)?;
        let origin = session.display_for(&label).ok_or(RETIRED)?;
        let area = region.and_then(|r| span::global_region(&session.displays, origin, r));
        if !commit {
            let previews: Vec<_> = session.displays.iter().filter(|d| d.id != origin.id).map(|d| {
                let clipped = area.and_then(|r| span::intersection(span::region_on_display(d), r))
                    .map(|r| span::translate(r, -d.bounds.x, -d.bounds.y));
                (session.label(d.id), clipped)
            }).collect();
            drop(slot);
            for (label, preview) in previews {
                let _ = app.emit_to(tauri::EventTarget::webview_window(label), "mac-shot://span-preview", preview);
            }
            return Ok(None);
        }
        let area = area.ok_or("请拖出有效的截图范围。")?;
        if session.displays.iter().filter(|d| span::intersection(span::region_on_display(d), area).is_some()).take(2).count() < 2 {
            return Ok(None);
        }
        (area, session.displays.clone(), session.frames.clone(), origin.clone())
    };
    let image = tauri::async_runtime::spawn_blocking(move || span::compose(&displays, &frames, area))
        .await.map_err(|_| "无法合成跨屏截图。")??;
    let pixels = image.pixels;
    main_thread(&app, move |app| -> Result<(), String> {
        let state = app.state::<Controller>();
        let mut slot = state.0.lock().unwrap();
        let session = slot.as_mut().filter(|s| s.token == token && s.selection.is_none() && !s.writing).ok_or(RETIRED)?;
        if !still_visible(&app, session) { return Err(LAYOUT.into()); }
        session.selection = Some((anchor.id, pixels));
        session.span = Some(image);
        session.typing = false;
        #[cfg(feature = "macos-screenshot-elements")]
        session.hover.clear();
        let labels = session.displays.iter().filter(|d| d.id != anchor.id).map(|d| session.label(d.id)).collect();
        drop(slot);
        clear_other_overlays(&app, labels);
        Ok(())
    }).await??;
    Ok(Some(pixels))
}

fn clear_other_overlays(app: &AppHandle, other_labels: Vec<String>) {
    for label in other_labels {
        if let Some(other) = app.get_webview_window(&label) {
            let _ = other.emit_to(tauri::EventTarget::webview_window(label), "mac-shot://clear", ());
        }
    }
}

#[cfg(feature = "macos-screenshot-elements")]
#[derive(Serialize)]
pub(crate) struct ElementRegion {
    sequence: Option<u64>,
    region: Region,
    pixels: Option<Pixels>,
    kind: ElementKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    span: Option<Region>,
}

#[cfg(feature = "macos-screenshot-elements")]
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
enum ElementKind { Verified, FinderPreview, FrozenRectangle, Window }

#[cfg(feature = "macos-screenshot-elements")]
#[tauri::command]
pub(crate) async fn mac_shot_window(window: WebviewWindow, select: bool) -> Result<Option<ElementRegion>, String> {
    let token = caller(&window)?.to_owned();
    let app = window.app_handle().clone();
    main_thread(&app, move |app| {
        let state = app.state::<Controller>();
        let mut slot = state.0.lock().unwrap();
        let session = slot.as_mut().filter(|s| s.token == token && s.presented() && !s.writing && s.selection.is_none())?;
        let display = session.display_for(window.label())?;
        let bounds = display.bounds;
        let point = elements::pointer_location();
        if point.x < bounds.x || point.x >= bounds.x + bounds.width
            || point.y < bounds.y || point.y >= bounds.y + bounds.height
            || !native::overlay_verified(&window, display) || !native::preflight() {
            return None;
        }
        let target = session.windows.as_ref()?.at(point)?;
        let region = Region {
            left: (target.x - bounds.x).max(0.),
            top: (target.y - bounds.y).max(0.),
            right: (target.x + target.width - bounds.x).min(bounds.width),
            bottom: (target.y + target.height - bounds.y).min(bounds.height),
        };
        let display_id = display.id;
        let pixels = pixel_region(display, region)?;
        let global = Region { left: target.x, top: target.y, right: target.x + target.width, bottom: target.y + target.height };
        let spanning = session.displays.iter().filter(|d| span::intersection(span::region_on_display(d), global).is_some())
            .take(2).count() > 1;
        let span = spanning.then(|| span::translate(global, -bounds.x, -bounds.y));
        if select && !spanning {
            session.selection = Some((display_id, pixels));
            let other_labels = session.displays.iter().filter(|d| d.id != display_id)
                .map(|d| session.label(d.id)).collect();
            drop(slot);
            clear_other_overlays(&app, other_labels);
        }
        Some(ElementRegion { sequence: None, region, pixels: (select && !spanning).then_some(pixels),
            kind: ElementKind::Window, span })
    }).await
}

#[cfg(feature = "macos-screenshot-elements")]
#[tauri::command]
pub(crate) fn mac_shot_preview_painted(window: WebviewWindow, sequence: u64) -> Result<bool, String> {
    let token = caller(&window)?;
    let state = window.state::<Controller>();
    let mut slot = state.0.lock().unwrap();
    let Some(session) = slot.as_mut().filter(|s| s.token == token && s.presented() && !s.writing) else {
        return Ok(false);
    };
    let display = session.display_for(window.label()).ok_or(RETIRED)?.id;
    Ok(session.hover.acknowledge_paint(display, sequence, elements::event_clock()))
}

#[cfg(feature = "macos-screenshot-elements")]
fn verified_masks(app: &AppHandle, session: &Session, elements: &elements::Elements) -> Option<HashMap<u32, u32>> {
    session.displays.iter().map(|d| {
        let window = app.get_webview_window(&session.label(d.id))?;
        Some((d.id, elements.mask_id(d.id, &window)?))
    }).collect()
}

#[cfg(feature = "macos-screenshot-elements")]
#[tauri::command]
pub(crate) async fn mac_shot_probe(window: WebviewWindow, lock: Option<u64>) -> Result<Option<ElementRegion>, String> {
    #[cfg(feature = "macos-plugin-local-qa")]
    crate::local_launcher_smoke::screenshot_trace("probeCommandEntered");
    let token = caller(&window)?.to_owned();
    let app = window.app_handle().clone();
    let sample = main_thread(&app, {
        let window = window.clone();
        let token = token.clone();
        move |app| {
            let state = app.state::<Controller>();
            let mut slot = state.0.lock().unwrap();
            let session = slot.as_mut().filter(|s| s.token == token && s.presented() && !s.writing)?;
            if session.selection.is_some() || !native::preflight() { return None; }
            let id = session.display_for(window.label())?.id;
            let elements = session.elements.clone()?;
            let masks = verified_masks(&app, session, &elements).or_else(|| {
                #[cfg(feature = "macos-plugin-local-qa")]
                crate::local_launcher_smoke::screenshot_trace("maskIdentityUnavailable");
                None
            })?;
            if let Some(offer_id) = lock {
                let (sequence, point, expected) = session.hover.begin_confirmation(id, offer_id, std::time::Instant::now())?;
                if !elements.intercepts(id, &window, point) {
                    session.hover.finish_confirmation(sequence);
                    return None;
                }
                Some((id, point, elements, masks, sequence, session.hover.movement, Some(expected)))
            } else {
                let point = elements::pointer_location();
                if objc2_app_kit::NSEvent::pressedMouseButtons() != 0 || !elements.intercepts(id, &window, point) {
                    #[cfg(feature = "macos-plugin-local-qa")]
                    crate::local_launcher_smoke::screenshot_trace("overlayDoesNotInterceptHover");
                    return None;
                }
                let sequence = session.hover.begin_hover(std::time::Instant::now())?;
                Some((id, point, elements, masks, sequence, session.hover.movement, None))
            }
        }
    }).await?;
    let Some((id, point, elements, masks, sequence, movement, expected)) = sample else { return Ok(None); };
    #[cfg(feature = "macos-plugin-local-qa")]
    crate::local_launcher_smoke::screenshot_trace("hoverSampleAdmitted");
    let click = expected.is_some();
    let hit = elements.probe(id, point, masks.clone(), &token, sequence, expected.as_ref()).await;
    let hit = hit.filter(|hit| expected.as_ref().is_none_or(|expected| expected.matches_confirmation(hit)));
    main_thread(&app, move |app| {
        let state = app.state::<Controller>();
        let mut slot = state.0.lock().unwrap();
        let session = slot.as_mut().filter(|s| s.token == token && s.hover.sequence == sequence
            && s.presented() && s.selection.is_none() && !s.writing)?;
        if click && !session.hover.finish_confirmation(sequence) { return None; }
        // Hover follows the current pointer. A click is bound to its native release
        // point and may complete after the user has moved away from the control.
        let admission_point = if click { point } else { elements::pointer_location() };
        if !click && objc2_app_kit::NSEvent::pressedMouseButtons() != 0 {
            return None;
        }
        let previous = session.hover.shown.take();
        let hit = hit?;
        let display = session.display_for(window.label())?;
        if display.id != id || !hit.rect.contains(admission_point)
            || !elements.intercepts(id, &window, admission_point) || !native::preflight()
            || verified_masks(&app, session, &elements).as_ref() != Some(&masks)
        {
            return None;
        }
        let region = Region {
            left: hit.rect.x - display.bounds.x,
            top: hit.rect.y - display.bounds.y,
            right: hit.rect.x + hit.rect.width - display.bounds.x,
            bottom: hit.rect.y + hit.rect.height - display.bounds.y,
        };
        let pixels = pixel_region(display, region)?;
        let kind = if hit.lockable() { ElementKind::Verified }
            else if click { ElementKind::FrozenRectangle }
            else { ElementKind::FinderPreview };
        let issued_sequence = if click {
            session.selection = Some((id, pixels));
            let labels = session.displays.iter().filter(|d| d.id != id).map(|d| session.label(d.id)).collect();
            drop(slot);
            clear_other_overlays(&app, labels);
            None
        } else if hit.lockable() || (admission_point == point && movement == session.hover.movement) {
            let (issued, painted) = previous.filter(|offer| offer.display == id && offer.hit.same_offer(&hit))
                .map_or((sequence, None), |offer| (offer.sequence, offer.painted));
            session.hover.shown = Some(Offer { sequence: issued, display: id, hit, painted, published: std::time::Instant::now() });
            Some(issued)
        } else {
            None
        };
        Some(ElementRegion { sequence: issued_sequence, region, pixels: click.then_some(pixels), kind, span: None })
    }).await
}

#[tauri::command]
pub(crate) fn mac_shot_frame(window: WebviewWindow, span: Option<bool>) -> Result<tauri::ipc::Response, String> {
    let token = caller(&window)?;
    let state = window.state::<Controller>();
    let slot = state.0.lock().unwrap();
    let session = owned(&slot, token)?;
    let display = session.display_for(window.label()).ok_or(RETIRED)?;
    let frame = if span == Some(true) {
        if session.selection.is_none_or(|(id, _)| id != display.id) { return Err(RETIRED.into()); }
        session.span.as_ref().map(|image| image.png.clone()).ok_or(FRAME_DECODE)?
    } else {
        session.frames.get(&display.id).ok_or(FRAME_DECODE)?.clone()
    };
    drop(slot);
    Ok(tauri::ipc::Response::new(frame.as_ref().clone()))
}

#[tauri::command]
pub(crate) fn mac_shot_typing(window: WebviewWindow, active: bool) -> Result<(), String> {
    let token = caller(&window)?;
    let state = window.state::<Controller>();
    let mut slot = state.0.lock().unwrap();
    let session = slot.as_mut().filter(|s| s.token == token && s.presented() && !s.writing).ok_or(RETIRED)?;
    let display = session.display_for(window.label()).ok_or(RETIRED)?;
    if session.selection.is_none_or(|(id, _)| id != display.id) {
        if active { return Err(RETIRED.to_owned()); }
        return Ok(());
    }
    session.typing = active;
    Ok(())
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Output { Copy, Save, Pin }

const MAX_EDITED_PNG: usize = 80 * 1024 * 1024;

fn decode_edited_png(bytes: &[u8], pixels: Pixels) -> Result<Vec<u8>, String> {
    use image::{ImageReader, Limits};
    const INVALID: &str = "标注截图尺寸或格式无效，请重试。";
    if bytes.len() > MAX_EDITED_PNG { return Err(INVALID.into()); }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), image::ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(pixels.width);
    limits.max_image_height = Some(pixels.height);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| INVALID)?;
    if image.width() != pixels.width || image.height() != pixels.height { return Err(INVALID.into()); }
    encode_png(&image.into_rgba8()).map_err(|_| INVALID.into())
}

fn crop_png(frame: &[u8], display: &Display, pixels: Pixels) -> Result<Vec<u8>, String> {
    use image::{ImageReader, Limits};
    let mut reader = ImageReader::with_format(Cursor::new(frame), image::ImageFormat::Png);
    let mut limits = Limits::default();
    limits.max_image_width = Some(display.pixel_width as u32);
    limits.max_image_height = Some(display.pixel_height as u32);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| "无法读取冻结画面。")?;
    if (image.width(), image.height()) != (display.pixel_width as u32, display.pixel_height as u32) {
        return Err(LAYOUT.into());
    }
    encode_png(&image.crop_imm(pixels.x, pixels.y, pixels.width, pixels.height).into_rgba8())
}

fn encode_png(image: &image::RgbaImage) -> Result<Vec<u8>, String> {
    use image::{codecs::png::PngEncoder, ImageEncoder};
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(image, image.width(), image.height(), image::ExtendedColorType::Rgba8)
        .map_err(|_| "无法编码 PNG。")?;
    Ok(png)
}

fn copy_png(png: &[u8]) -> Result<(), String> {
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSData, NSString};
    objc2::exception::catch(|| {
        let item = NSPasteboardItem::new();
        if !item.setData_forType(&NSData::with_bytes(png), &NSString::from_str("public.png")) {
            return false;
        }
        let writer = ProtocolObject::<dyn NSPasteboardWriting>::from_ref(&*item);
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        board.writeObjects(&NSArray::from_slice(&[writer]))
    }).ok().filter(|ok| *ok).map(|_| ()).ok_or("未能复制截图，请重试。".into())
}

fn save_png<T>(directory: &Path, png: &[u8], admit: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<PathBuf> {
    use rustix::fs::{openat, renameat_with, unlinkat, AtFlags, Mode, OFlags, RenameFlags};
    let directory_fd = crate::atomic_file::open_data_directory(directory, false)?;
    let nonce = native::token().map_err(std::io::Error::other)?;
    let temp = format!(".uipilot-screenshot-{nonce}.tmp");
    let fd = openat(&directory_fd, temp.as_str(), OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR)?;
    let result = (|| {
        let mut file = std::fs::File::from(fd);
        file.write_all(png)?;
        file.sync_all()?;
        // Keep the guard through publication only. Encoding and disk writes
        // must never block a window event waiting for the session mutex.
        let _owner = admit()?;
        let time = chrono::Local::now().format("%Y-%m-%d %H.%M.%S");
        for suffix in 0..100 {
            let name = if suffix == 0 { format!("截图 {time}.png") } else { format!("截图 {time} {suffix}.png") };
            match renameat_with(&directory_fd, temp.as_str(), &directory_fd, name.as_str(), RenameFlags::NOREPLACE) {
                Ok(()) => return Ok(directory.join(name)),
                Err(rustix::io::Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(std::io::Error::other("screenshot filenames exhausted"))
    })();
    if result.is_err() { let _ = unlinkat(&directory_fd, temp.as_str(), AtFlags::empty()); }
    result
}

#[tauri::command]
pub(crate) async fn mac_shot_output(window: WebviewWindow, action: Output) -> Result<(), String> {
    write_output(window, action, None).await
}

#[tauri::command]
pub(crate) async fn mac_shot_output_edited(
    window: WebviewWindow, request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else { return Err("标注截图格式无效。".into()); };
    let Some((&kind, png)) = bytes.split_first() else { return Err("标注截图为空。".into()); };
    let action = match kind {
        0 => Output::Copy, 1 => Output::Save, 2 => Output::Pin,
        _ => return Err("截图操作无效。".into()),
    };
    if png.is_empty() || png.len() > MAX_EDITED_PNG { return Err("标注截图尺寸无效。".into()); }
    write_output(window, action, Some(png.to_vec())).await
}

async fn write_output(window: WebviewWindow, action: Output, edited: Option<Vec<u8>>) -> Result<(), String> {
    let token = caller(&window)?.to_owned();
    let app = window.app_handle().clone();
    let label = window.label().to_owned();
    let owner = token.clone();
    let (frame, display, pixels, spanning) = main_thread(&app, move |app| {
        let state = app.state::<Controller>();
        let mut slot = state.0.lock().unwrap();
        let session = slot.as_mut().filter(|s| s.token == owner && s.presented() && !s.writing).ok_or(RETIRED)?;
        if !still_visible(&app, session) { return Err(LAYOUT); }
        let display = session.display_for(&label).ok_or(RETIRED)?.clone();
        let (id, pixels) = session.selection.ok_or("请先选择截图区域。")?;
        if id != display.id { return Err("请先选择截图区域。"); }
        let (frame, display, spanning) = if let Some(span) = &session.span {
            (span.png.clone(), span.display.clone(), true)
        } else {
            (session.frames.get(&id).ok_or(FRAME_DECODE)?.clone(), display, false)
        };
        session.writing = true;
        session.typing = false;
        Ok((frame, display, pixels, spanning))
    }).await??;

    let result = (async {
        let source_display = display.clone();
        let png = tauri::async_runtime::spawn_blocking(move || match edited {
            Some(png) => decode_edited_png(&png, pixels),
            None if spanning => Ok(frame.as_ref().clone()),
            None => crop_png(&frame, &source_display, pixels),
        }).await.map_err(|_| "无法处理截图。")??;
        let owner = token.clone();
        match action {
            Output::Copy => main_thread(&app, move |app| {
                let state = app.state::<Controller>();
                let slot = state.0.lock().unwrap();
                let session = owned(&slot, &owner)?;
                if !still_visible(&app, session) { return Err(LAYOUT.into()); }
                copy_png(&png)
            }).await?,
            Output::Pin => main_thread(&app, move |app| {
                let state = app.state::<Controller>();
                let slot = state.0.lock().unwrap();
                let session = owned(&slot, &owner)?;
                if !still_visible(&app, session) { return Err(LAYOUT.into()); }
                drop(slot);
                pin::show(&app, png, &display, pixels)
            }).await?,
            Output::Save => {
                let owner_for_check = owner.clone();
                main_thread(&app, move |app| {
                    let state = app.state::<Controller>();
                    let slot = state.0.lock().unwrap();
                    if still_visible(&app, owned(&slot, &owner_for_check)?) { Ok(()) } else { Err(LAYOUT.to_string()) }
                }).await??;
                let directory = app.state::<SettingsStore>().snapshot()
                    .screenshot_save_directory.or_else(|| app.path().desktop_dir().ok())
                    .ok_or("无法找到截图保存位置。")?;
                let state = app.state::<Controller>().inner().clone();
                tauri::async_runtime::spawn_blocking(move || {
                    save_png(&directory, &png, || {
                        let slot = state.0.lock().unwrap();
                        let session = owned(&slot, &owner).map_err(std::io::Error::other)?;
                        if !native::preflight() || native::layout().ok().as_ref() != Some(&session.displays) {
                            return Err(std::io::Error::new(std::io::ErrorKind::Interrupted, LAYOUT));
                        }
                        Ok(slot)
                    }).map(|_| ()).map_err(|error| {
                        if error.kind() == std::io::ErrorKind::Interrupted { LAYOUT.into() }
                        else { "无法将 PNG 保存到选定位置，请检查目录和访问权限后重试。".into() }
                    })
                }).await.map_err(|_| "无法保存 PNG。")?
            }
        }
    }).await;
    let success = result.is_ok();
    main_thread(&app, move |app| {
        if success { close(&app, &token, true); }
        else if let Some(session) = app.state::<Controller>().0.lock().unwrap().as_mut().filter(|s| s.token == token) {
            session.writing = false;
        }
    }).await?;
    result
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveDirectory { directory: Option<PathBuf>, path: Option<PathBuf> }

fn save_directory(app: &AppHandle) -> SaveDirectory {
    let directory = app.state::<SettingsStore>().snapshot().screenshot_save_directory;
    let path = directory.clone().or_else(|| app.path().desktop_dir().ok());
    SaveDirectory { directory, path }
}

thread_local! {
    static SAVE_PANEL: std::cell::RefCell<Option<objc2::rc::Retained<objc2_app_kit::NSOpenPanel>>> =
        const { std::cell::RefCell::new(None) };
}

type FolderChoice = tokio::sync::oneshot::Receiver<Result<Option<PathBuf>, &'static str>>;

fn choose_save_folder(parent: &objc2_app_kit::NSWindow) -> Result<FolderChoice, &'static str> {
    use objc2::{MainThreadOnly, rc::Retained};
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::NSString;
    const ERROR: &str = "无法选择截图保存文件夹。";
    if SAVE_PANEL.with_borrow(Option::is_some) { return Err(ERROR); }
    let panel = NSOpenPanel::openPanel(parent.mtm());
    panel.setTitle(Some(&NSString::from_str("选择截图保存文件夹")));
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setAllowsMultipleSelection(false);
    panel.setCanCreateDirectories(true);
    let (send, receive) = tokio::sync::oneshot::channel();
    let send = std::cell::RefCell::new(Some(send));
    SAVE_PANEL.with_borrow_mut(|slot| *slot = Some(panel.clone()));
    let done = block2::RcBlock::new(move |response| {
        let panel: Option<Retained<NSOpenPanel>> = SAVE_PANEL.with_borrow_mut(Option::take);
        let path = if response == NSModalResponseOK {
            panel.and_then(|panel| panel.URL()).and_then(|url| url.to_file_path())
                .map(Some).ok_or(ERROR)
        } else { Ok(None) };
        if let Some(send) = send.borrow_mut().take() { let _ = send.send(path); }
    });
    panel.beginSheetModalForWindow_completionHandler(parent, &done);
    Ok(receive)
}

#[tauri::command]
pub(crate) async fn select_screenshot_save_directory(window: WebviewWindow) -> Result<Option<SaveDirectory>, String> {
    use objc2_app_kit::NSWindow;
    const ERROR: &str = "无法选择截图保存文件夹。";
    host_capabilities::require_main(&window).map_err(str::to_owned)?;
    let app = window.app_handle().clone();
    let receive = main_thread(&app, move |_| {
        let ptr = window.ns_window().map_err(|_| ERROR)?.cast::<NSWindow>();
        let parent = unsafe { ptr.as_ref() }.ok_or(ERROR)?;
        choose_save_folder(parent)
    }).await??;
    let Some(directory) = receive.await.map_err(|_| ERROR)?? else { return Ok(None); };
    let destination = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        destination.state::<SettingsStore>().set_screenshot_save_directory(Some(directory))
            .map_err(|_| ERROR.to_owned())?;
        Ok(Some(save_directory(&destination)))
    }).await.map_err(|_| ERROR)?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResetSaveDirectory { directory: serde_json::Value }

#[tauri::command]
pub(crate) fn set_screenshot_save_directory(window: WebviewWindow, input: ResetSaveDirectory) -> Result<SaveDirectory, String> {
    host_capabilities::require_main(&window).map_err(str::to_owned)?;
    if !input.directory.is_null() { return Err("请通过文件夹选择器设置截图保存位置。".into()); }
    let app = window.app_handle();
    app.state::<SettingsStore>().set_screenshot_save_directory(None)
        .map_err(|_| "无法恢复默认保存位置。")?;
    Ok(save_directory(app))
}

#[tauri::command]
pub(crate) async fn mac_shot_cancel(window: WebviewWindow) -> Result<(), String> {
    let token = caller(&window)?.to_owned();
    main_thread(window.app_handle(), move |app| {
        if mark_cancelled(&app, &token) { close(&app, &token, false); }
    }).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos_capture::Rect;

    #[test]
    fn native_history_shortcut_requires_command_z_and_shift_selects_redo() {
        use objc2_app_kit::NSEventModifierFlags as Flags;
        assert_eq!(history_shortcut("z", Flags::Command), Some(false));
        assert_eq!(history_shortcut("Z", Flags::Command | Flags::Shift), Some(true));
        assert_eq!(history_shortcut("z", Flags::Command | Flags::CapsLock), Some(false));
        for modifiers in [Flags::empty(), Flags::Shift, Flags::Control | Flags::Command, Flags::Option | Flags::Command] {
            assert_eq!(history_shortcut("z", modifiers), None);
        }
        assert_eq!(history_shortcut("y", Flags::Command), None);
    }

    #[test]
    fn edited_png_is_reencoded_only_at_the_authorized_selection_dimensions() {
        let rgba = image::RgbaImage::from_fn(3, 2, |x, y| image::Rgba([x as u8, y as u8, 90, 255]));
        let encoded = encode_png(&rgba).unwrap();
        let region = Pixels { x: 70, y: 52, width: 3, height: 2 };
        let decoded = decode_edited_png(&encoded, region).unwrap();
        assert_eq!(image::load_from_memory(&decoded).unwrap().into_rgba8(), rgba);
        assert!(decode_edited_png(&encoded, Pixels { width: 2, ..region }).is_err());
        assert!(decode_edited_png(&encoded, Pixels { height: 3, ..region }).is_err());
        assert!(decode_edited_png(b"not a PNG", region).is_err());
    }

    #[test]
    fn escape_admission_accepts_either_mask_and_early_windowless_events_only() {
        let masks = [101, 202];
        assert!(capture_owns_escape(true, false, Some(101), &masks));
        assert!(capture_owns_escape(true, false, Some(202), &masks));
        assert!(capture_owns_escape(true, true, None, &[]));
        assert!(!capture_owns_escape(true, false, None, &masks));
        assert!(!capture_owns_escape(true, true, Some(303), &masks));
        assert!(!capture_owns_escape(false, false, Some(202), &masks));
        assert!(!capture_owns_escape(false, true, None, &[]));
    }

    #[cfg(feature = "macos-screenshot-elements")]
    fn offered_control(hover: &mut Hover, display: u32) -> u64 {
        let sequence = hover.advance();
        let rect = elements::Rect { x: 60., y: 60., width: 80., height: 40. };
        hover.shown = Some(Offer { sequence, display, hit: elements::Hit::synthetic_verified(rect), painted: None, published: std::time::Instant::now() });
        sequence
    }

    #[cfg(feature = "macos-screenshot-elements")]
    #[test]
    fn pressed_offer_survives_late_hover_and_blocks_other_displays_until_click_finishes() {
        let mut hover = Hover::default();
        let offer = offered_control(&mut hover, 2);
        let now = std::time::Instant::now();
        let late_hover = hover.begin_hover(now).unwrap();
        let start = elements::Point { x: 105., y: 70. };
        let release = elements::Point { x: 107., y: 71. };
        hover.press(2, start, 1., now);
        assert_ne!(hover.sequence, late_hover);
        assert!(hover.begin_hover(now).is_none());
        hover.drag(2, release);
        hover.release(2, release, now);
        assert!(hover.begin_hover(now).is_none());
        assert!(hover.begin_confirmation(1, offer, now).is_none());
        let (sequence, actual, _) = hover.begin_confirmation(2, offer, now).unwrap();
        assert_eq!(actual, release);
        assert!(hover.begin_hover(now).is_none());
        assert!(hover.finish_confirmation(sequence));
        assert!(hover.begin_confirmation(2, offer, now).is_none());
    }

    #[cfg(feature = "macos-screenshot-elements")]
    #[test]
    fn cross_screen_drag_expiry_and_new_press_retire_click_authority() {
        let mut hover = Hover::default();
        let now = std::time::Instant::now();
        let start = elements::Point { x: 105., y: 70. };
        for case in ["screen", "drag", "expired"] {
            let offer = offered_control(&mut hover, 2);
            hover.press(2, start, 1., now);
            if case == "drag" {
                hover.drag(2, elements::Point { x: 110., y: 70. });
            }
            hover.release(if case == "screen" { 3 } else { 2 }, start, now);
            let check = if case == "expired" { now + CLICK_HANDOFF } else { now };
            assert!(hover.begin_confirmation(2, offer, check).is_none(), "{case}");
            assert!(hover.begin_hover(check).is_some(), "{case}");
        }
        let offer = offered_control(&mut hover, 2);
        hover.press(2, start, 1., now);
        hover.release(2, start, now);
        let (sequence, _, _) = hover.begin_confirmation(2, offer, now).unwrap();
        hover.press(1, start, 1., now);
        assert!(!hover.finish_confirmation(sequence));
        hover.clear();
        assert!(hover.begin_confirmation(2, offer, now).is_none());
    }

    #[cfg(feature = "macos-screenshot-elements")]
    #[test]
    fn finder_rectangle_requires_paint_before_press_on_the_same_screen() {
        let now = std::time::Instant::now();
        let point = elements::Point { x: 105., y: 70. };
        for (screen, paint_stamp, down_stamp, permitted) in [
            (None, 0., 1., false),
            (Some(1), 1., 2., false),
            (Some(2), 2., 1., false),
            (Some(2), 1., 2., true),
        ] {
            let mut hover = Hover::default();
            let sequence = offered_control(&mut hover, 2);
            let offer = hover.shown.as_mut().unwrap();
            offer.hit = elements::Hit::synthetic_preview(offer.hit.rect);
            offer.published = now;
            if let Some(screen) = screen {
                assert_eq!(hover.acknowledge_paint(screen, sequence, paint_stamp), screen == 2);
            }
            hover.press(2, point, down_stamp, now);
            hover.release(2, point, now);
            let released = hover.begin_confirmation(2, sequence, now);
            assert_eq!(released.is_some(), permitted);
            if let Some((_, _, hit)) = released { assert!(!hit.lockable()); }
        }
    }

    #[test]
    fn screenshot_admission_reads_the_mac_shared_registry_and_fails_closed() {
        use crate::result_registry::QueryDomain;
        let missing = tauri::test::mock_app();
        assert!(!application_query_is_current(&missing, "1", 7));
        // A bare registry is the Windows shape and must not panic on Mac admission.
        assert!(missing.manage(ResultRegistries::default()));
        assert!(!application_query_is_current(&missing, "1", 7));
        let app = tauri::test::mock_app();
        let registries = Arc::new(ResultRegistries::default());
        assert!(app.manage(registries.clone()));
        registries.main().on_show("1".into());
        assert!(registries.main().begin_query(QueryDomain::Application, "1", 7).is_some());
        assert!(application_query_is_current(&app, "1", 7));
        assert!(!application_query_is_current(&app, "1", 6));
        assert!(!application_query_is_current(&app, "2", 7));
        registries.main().hide_and_clear();
        assert!(!application_query_is_current(&app, "1", 7));
    }

    #[tokio::test]
    async fn startup_distinguishes_renderer_failure_timeout_and_retired_owner() {
        let (tx, rx) = watch::channel(Startup::Waiting);
        tx.send_replace(Startup::Failed(FRAME_DECODE));
        assert_eq!(wait_for_overlay(rx, Duration::from_secs(1)).await, Err(FRAME_DECODE.into()));
        let (tx, rx) = watch::channel(Startup::Waiting);
        assert_eq!(wait_for_overlay(rx.clone(), Duration::from_millis(5)).await,
            Err(OVERLAY_TIMEOUT.into()));
        drop(tx);
        assert_eq!(wait_for_overlay(rx, Duration::from_secs(1)).await, Err(RETIRED.into()));
        let (tx, rx) = watch::channel(Startup::Waiting);
        tx.send_replace(Startup::Ready);
        assert_eq!(wait_for_overlay(rx, Duration::from_secs(1)).await, Ok(()));
    }

    fn display() -> Display {
        Display {
            id: 1, bounds: Rect { x: -50., y: 20., width: 3., height: 2. },
            pixel_width: 6, pixel_height: 4, rotation: 0.,
        }
    }

    #[test]
    fn retina_crop_preserves_the_original_top_left_pixel_coordinates() {
        use image::{codecs::png::PngEncoder, ImageEncoder, Rgba, RgbaImage};
        let display = display();
        let rgba = RgbaImage::from_fn(6, 4, |x, y| Rgba([x as u8, y as u8, 200, 255]));
        let mut frame = Vec::new();
        PngEncoder::new(&mut frame).write_image(&rgba, 6, 4, image::ExtendedColorType::Rgba8).unwrap();
        let pixels = pixel_region(&display, Region { left: 0.6, top: 1., right: 2., bottom: 2. }).unwrap();
        assert_eq!(pixels, Pixels { x: 1, y: 2, width: 3, height: 2 });
        let cropped = image::load_from_memory(&crop_png(&frame, &display, pixels).unwrap()).unwrap().into_rgba8();
        assert_eq!(cropped.dimensions(), (3, 2));
        assert_eq!(*cropped.get_pixel(0, 0), Rgba([1, 2, 200, 255]));
        assert_eq!(*cropped.get_pixel(2, 1), Rgba([3, 3, 200, 255]));
        assert!(pixel_region(&display, Region { left: f64::NAN, top: 0., right: 3., bottom: 2. }).is_none());
        assert!(pixel_region(&display, Region { left: 0., top: 0., right: 3.01, bottom: 2. }).is_none());
        assert!(pixel_region(&display, Region { left: 2., top: 0., right: 1., bottom: 2. }).is_none());
    }

    #[test]
    fn desktop_output_publishes_distinct_files_and_removes_retired_temporary_files() {
        let directory = std::env::temp_dir().canonicalize().unwrap().join(native::token().unwrap());
        std::fs::create_dir(&directory).unwrap();
        let first = save_png(&directory, b"one", || Ok(())).unwrap();
        let second = save_png(&directory, b"two", || Ok(())).unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(first).unwrap(), b"one");
        assert_eq!(std::fs::read(second).unwrap(), b"two");
        assert!(save_png::<()>(&directory, b"stale", || Err(std::io::Error::other("retired"))).is_err());
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 2);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
