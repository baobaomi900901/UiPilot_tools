use super::{
    contract,
    dto::{self, App, Point, Rect, Reference},
    model::{self, Display, Sequence, Snapshot},
    native,
    process::{self, Provider},
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::watch;

#[derive(Clone)]
struct Sample {
    sequence: u64,
    point: Point,
}
const HOVER_DWELL: Duration = Duration::from_millis(100);

fn take_settled_hover(
    pending: &mut Option<(Sample, Instant)>,
    point: Point,
    now: Instant,
) -> Option<Sample> {
    if pending.as_ref().is_some_and(|(sample, since)| {
        sample.point == point && now.saturating_duration_since(*since) >= HOVER_DWELL
    }) {
        pending.take().map(|(sample, _)| sample)
    } else {
        None
    }
}
struct Active {
    token: String,
    frozen: Arc<Snapshot>,
    captured: Arc<Snapshot>,
    sequence: Sequence,
    sender: Option<watch::Sender<Option<Sample>>>,
    ready: HashSet<u32>,
    anchor: Option<Point>,
    fallback: Option<Rect>,
    selection: Option<Rect>,
    last_event_ms: f64,
    last_point: Option<Point>,
    hover_samples: u64,
    pending_hover: Option<(Sample, Instant)>,
    pending_down: Option<Rect>,
}
impl Active {
    fn hover_matches_cursor(&self, sample: &Sample) -> bool {
        self.sequence.is_current_hover(sample.sequence)
            && self.ready.len() == self.frozen.displays.len()
            && self.last_point == Some(sample.point)
            && native::pointer_location() == sample.point
            && objc2_app_kit::NSEvent::pressedMouseButtons() == 0
    }

    fn outline_view(&self, status: &str) -> Value {
        let (rect, kind) = if self.sequence.dragging || self.sequence.selected {
            (self.selection, "free_selection")
        } else {
            self.sequence.hover_outline(self.fallback)
        };
        json!({"rect":rect,"kind":kind,"status":status,"point":self.last_point})
    }
}
struct State {
    generation: u64,
    busy: bool,
    quitting: bool,
    allow_exit: bool,
    active: Option<Active>,
    frames: HashMap<String, Arc<Vec<u8>>>,
    logs: VecDeque<Value>,
    handshake: Option<Value>,
    embedding: Value,
    last_snapshot: Option<Snapshot>,
    view: Value,
}
impl State {
    fn log(&mut self, v: Value) {
        if self.logs.len() >= 128 {
            self.logs.pop_front();
        }
        self.logs.push_back(v)
    }
}
fn state(app: &AppHandle) -> tauri::State<'_, Mutex<State>> {
    app.state::<Mutex<State>>()
}
fn allowed(label: &str, page: &url::Url, overlay: bool) -> bool {
    let label_ok = if overlay {
        label
            .strip_prefix("g0-overlay-")
            .is_some_and(|s| s.parse::<u32>().is_ok())
    } else {
        label == "main"
    };
    label_ok
        && page.scheme() == "tauri"
        && page.host_str() == Some("localhost")
        && page.username().is_empty()
        && page.password().is_none()
        && page.query().is_none()
        && page.fragment().is_none()
        && page.path()
            == if overlay {
                "/g0-overlay.html"
            } else {
                "/g0.html"
            }
}
fn require(w: &WebviewWindow, overlay: bool) -> Result<(), String> {
    if allowed(w.label(), &w.url().map_err(|_| "caller URL")?, overlay) {
        Ok(())
    } else {
        Err("invalid G0 caller".into())
    }
}
async fn main_thread<T: Send + 'static>(
    app: &AppHandle,
    f: impl FnOnce(AppHandle) -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let a = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(f(a));
    })
    .map_err(|_| "main-thread scheduling failed")?;
    rx.await.map_err(|_| "main-thread response lost".into())
}
fn embedded(app: &AppHandle) -> Result<PathBuf, String> {
    use sha2::{Digest, Sha256};
    let exe = std::env::current_exe().map_err(|_| "executable path")?;
    let contents = exe
        .parent()
        .and_then(|p| p.parent())
        .ok_or("bundle topology")?;
    let path = contents.join("Helpers/mac-acc-provider");
    if std::fs::canonicalize(&path).map_err(|_| "embedded helper missing")? != path
        || !std::fs::symlink_metadata(&path)
            .map_err(|_| "helper metadata")?
            .is_file()
    {
        return Err("helper topology invalid".into());
    }
    let bytes = std::fs::read(&path).map_err(|_| "helper read")?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("helper size limit".into());
    }
    let expected = state(app).lock().unwrap().embedding["embedded_helper_sha256"]
        .as_str()
        .ok_or("embedding metadata missing")?
        .to_owned();
    if format!("{:x}", Sha256::digest(&bytes)) != expected {
        return Err("embedded helper hash mismatch".into());
    }
    Ok(path)
}
fn render(app: &AppHandle) {
    let view = state(app).lock().unwrap().view.clone();
    for (label, w) in app.webview_windows() {
        if label.starts_with("g0-overlay-") {
            let _ = w.emit("g0://view", &view);
        }
    }
}
fn finish(app: &AppHandle, exit: Option<process::Exit>, error: Option<String>) {
    let s = state(app);
    let mut s = s.lock().unwrap();
    s.busy = false;
    if let Some(e) = exit {
        s.log(json!({"event":"child_exit","actual":e}));
    }
    if let Some(e) = error {
        if let Some(active) = s.active.as_mut() {
            active.sequence.settle_window(active.sequence.current);
            s.view = active.outline_view(&format!("AX 不可用：{e}，可继续框选"));
        } else {
            s.view = json!({"status":format!("测试失败：{e}"),"rect":null,"kind":"none"});
        }
        s.log(json!({"event":"failure","reason":e}));
        drop(s);
        render(app);
    }
}
#[tauri::command]
pub fn g0_status(window: WebviewWindow) -> Result<Value, String> {
    require(&window, false)?;
    let s = state(window.app_handle());
    let s = s.lock().unwrap();
    Ok(
        json!({"validation_stage":"g0_pending","busy":s.busy,"active":s.active.is_some(),"handshake":s.handshake,"embedding":s.embedding,"view":s.view,"events":s.logs,"reaps":process::reaps(),"tcc_attribution":"pending_user_observation"}),
    )
}
#[tauri::command]
pub async fn g0_copy_logs(window: WebviewWindow) -> Result<(), String> {
    require(&window, false)?;
    let text = {
        let state = state(window.app_handle());
        let state = state.lock().unwrap();
        if state.logs.is_empty() {
            return Err("no G0 logs".into());
        }
        serde_json::to_string_pretty(&state.logs).map_err(|_| "G0 log serialization failed")?
    };

    tauri::async_runtime::spawn_blocking(move || {
        crate::clipboard_history::copy_host_text(&text, || require(&window, false).is_ok())
            .map(|_| ())
            .map_err(|_| "G0 log copy failed".to_owned())
    })
    .await
    .map_err(|_| "G0 copy worker failed")?
}
#[tauri::command]
pub fn g0_clear_logs(window: WebviewWindow) -> Result<(), String> {
    require(&window, false)?;
    state(window.app_handle()).lock().unwrap().logs.clear();
    Ok(())
}
#[tauri::command]
pub fn g0_directory(window: WebviewWindow) -> Result<Value, String> {
    require(&window, false)?;
    let s = state(window.app_handle());
    let s = s.lock().unwrap();
    Ok(
        json!({"validation_stage":"g0_pending","snapshot":s.last_snapshot,"coordinate_space":"ax_screen_points","normalization":"CG top-left points; exact comparison; no rounding or tolerance"}),
    )
}
#[tauri::command]
pub async fn g0_passive(window: WebviewWindow) -> Result<Value, String> {
    require(&window, false)?;
    let app = window.app_handle().clone();
    let generation = {
        let s = state(&app);
        let mut s = s.lock().unwrap();
        if s.busy || s.active.is_some() || s.quitting {
            return Err("G0 session busy".into());
        }
        s.busy = true;
        s.generation += 1;
        s.log(json!({"event":"passive_start","host_pid":std::process::id()}));
        s.generation
    };
    let result:Result<_,String>=async{let path=embedded(&app)?;let mut provider=Provider::spawn(&path)?;let pid=provider.pid();
  {state(&app).lock().unwrap().log(json!({"event":"embedded_child_started","host_pid":std::process::id(),"child_pid":pid,"path":path}));}
  let handshake=provider.handshake().await;let exit=provider.shutdown().await;
  {let s=state(&app);let mut s=s.lock().unwrap();if s.generation==generation{if let Ok(v)=&handshake{s.handshake=Some(v.clone());s.view=json!({"status":format!("被动握手完成：AX trusted={}；请观察是否出现 GUI/提示，TCC 归属仍待确认",v["trusted"])});s.log(json!({"event":"passive_observed","result":v,"native_no_prompt_observation":"pending_user"}));}}}
  finish(&app,Some(exit),handshake.as_ref().err().cloned());handshake
 }.await;
    if result.is_err() {
        finish(&app, None, result.as_ref().err().cloned());
    }
    result
}
#[tauri::command]
pub async fn g0_begin(window: WebviewWindow) -> Result<(), String> {
    require(&window, false)?;
    let app = window.app_handle().clone();
    let generation = {
        let s = state(&app);
        let mut s = s.lock().unwrap();
        if s.busy || s.active.is_some() || s.quitting {
            return Err("G0 session busy".into());
        }
        if s.handshake.is_none() {
            return Err("perform passive handshake first".into());
        }
        s.busy = true;
        s.generation += 1;
        s.log(json!({"event":"explicit_capture_start"}));
        s.generation
    };
    let result: Result<(), String> = async {
        embedded(&app)?;
        if state(&app).lock().unwrap().embedding["native_local_input_guard"] != true {
            return Err("native input retirement guard unavailable".into());
        }
        if !native::preflight() {
            return Err("screen recording unavailable; enable manually in System Settings, then reopen this app".into());
        }
        main_thread(&app, |a| {
            if let Some(w) = a.get_webview_window("main") {
                let _ = w.hide();
            }
        }).await?;
        let before = tokio::task::spawn_blocking(native::snapshot)
            .await.map_err(|_| "CG snapshot task")??;
        let frames = native::capture(before.displays.clone()).await?;
        let after = tokio::task::spawn_blocking(native::snapshot)
            .await.map_err(|_| "CG recheck task")??;
        let geometry_block = model::freeze_geometry_block(&before, &after)?;
        let (before, after) = (Arc::new(before), Arc::new(after));
        let token = native::token()?;
        let (sender, receiver) = watch::channel(None);
        {
            let s = state(&app);
            let mut s = s.lock().unwrap();
            if s.generation != generation || s.quitting {
                return Err("capture retired".into());
            }
            s.last_snapshot = Some(before.as_ref().clone());
            s.frames = frames.into_iter().map(|(id, bytes)| {
                (format!("{token}/{id}.png"), Arc::new(bytes))
            }).collect();
            s.active = Some(Active {
                token: token.clone(),
                frozen: before.clone(),
                captured: after.clone(),
                sequence: Sequence::default(),
                sender: geometry_block.is_none().then_some(sender),
                ready: HashSet::new(),
                anchor: None,
                fallback: None,
                selection: None,
                last_event_ms: 0.,
                last_point: None,
                hover_samples: 0,
                pending_hover: None,
                pending_down: None,
            });
            s.view = json!({"status":"遮罩准备中，AX 尚未启动","rect":null,"kind":"none"});
            s.log(json!({
                "event": "frame_frozen",
                "layout": before.displays,
                "cg_complete": before.complete,
                "cg_window_count": before.windows.len(),
                "cg_after_complete": after.complete,
                "cg_after_window_count": after.windows.len(),
                "cg_before_diagnostics": before.cg_diagnostics,
                "cg_after_diagnostics": after.cg_diagnostics,
                "cg_geometry_block": geometry_block,
                "normalization": "global top-left points; exact finite rectangles; no tolerance"
            }));
        }
        let displays = before.displays.clone();
        main_thread(&app, move |a| -> Result<(), String> {
            if state(&a).lock().unwrap().generation != generation {
                return Err("capture retired".into());
            }
            for display in &displays {
                let label = format!("g0-overlay-{}", display.id);
                let w = WebviewWindowBuilder::new(&a, &label, WebviewUrl::App("g0-overlay.html".into()))
                    .title("UiPilot G0 opaque overlay")
                    .decorations(false)
                    .resizable(false)
                    .visible(false)
                    .shadow(false)
                    .always_on_top(true)
                    // The pressed button must reach the overlay even on a screen whose window isn't key yet.
                    .accept_first_mouse(true)
                    .build().map_err(|_| "overlay creation failed")?;
                native::configure_overlay(&w, display)?;
                w.show().map_err(|_| "overlay show failed")?;
                w.set_focus().map_err(|_| "overlay focus request failed")?;
            }
            Ok(())
        }).await??;
        if geometry_block.is_some() {
            finish(&app, None, None);
        } else {
            let sampler = app.clone();
            let sample_token = token.clone();
            tauri::async_runtime::spawn(async move {
                sample_overlay_pointer(sampler, sample_token).await;
            });
            let worker = app.clone();
            tauri::async_runtime::spawn(async move {
                run_session(worker, token, before, after, receiver).await;
            });
        }
        Ok(())
    }.await;
    if let Err(e) = &result {
        stop(&app).await;
        finish(&app, None, Some(e.clone()));
    }
    result
}
fn overlay_id(w: &WebviewWindow) -> Result<u32, String> {
    require(w, true)?;
    w.label()
        .trim_start_matches("g0-overlay-")
        .parse()
        .map_err(|_| "overlay ID".into())
}
#[tauri::command]
pub fn g0_overlay_info(window: WebviewWindow) -> Result<Value, String> {
    let id = overlay_id(&window)?;
    let s = state(window.app_handle());
    let s = s.lock().unwrap();
    let active = s.active.as_ref().ok_or("retired overlay")?;
    let display = active
        .frozen
        .displays
        .iter()
        .find(|d| d.id == id)
        .ok_or("unknown overlay")?;
    Ok(
        json!({"display":display,"image":format!("g0-frame://localhost/{}/{id}.png",active.token),"view":s.view}),
    )
}
#[tauri::command]
pub async fn g0_overlay_ready(
    window: WebviewWindow,
    width: f64,
    height: f64,
    dpr: f64,
) -> Result<(), String> {
    let id = overlay_id(&window)?;
    let app = window.app_handle().clone();
    let valid=main_thread(&app,move|a|{let s=state(&a);let mut s=s.lock().unwrap();let Some(active)=s.active.as_mut()else{return false};
 let Some(display)=active.frozen.displays.iter().find(|d|d.id==id)else{return false};
 let valid=width==display.bounds.width&&height==display.bounds.height&&dpr.is_finite()&&dpr>0.;
 if !valid{active.ready.remove(&id);active.sequence.invalidate();s.view=json!({"status":"遮罩 CSS/原生坐标不一致；AX 已撤销，Esc 结束","kind":"none","rect":null});return false}
 let newly_ready = active.ready.insert(id);
 if newly_ready && active.ready.len() == active.frozen.displays.len() {
     active.last_point = Some(native::pointer_location());
     active.pending_hover = None;
     let status = if active.sender.is_some() {
         "遮罩已就绪，移动鼠标探测或拖动框选"
     } else {
         "冻结时窗口目录变化或不完整，可拖动框选"
     };
     s.view = json!({"status":status,"kind":"none","rect":null});
 }
 s.log(json!({"event":"overlay_viewport_ready","display_id":id,"css_width":width,"css_height":height,"device_pixel_ratio":dpr}));true
 }).await?;
    render(&app);
    if valid {
        Ok(())
    } else {
        Err("overlay viewport mismatch".into())
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub x: f64,
    pub y: f64,
    pub event: String,
    pub timestamp_ms: f64,
}
#[tauri::command]
pub fn g0_pointer(window: WebviewWindow, input: Input) -> Result<(), String> {
    let id = overlay_id(&window)?;
    if !input.x.is_finite()
        || !input.y.is_finite()
        || !input.timestamp_ms.is_finite()
        || !matches!(input.event.as_str(), "move" | "down" | "up")
    {
        return Err("invalid pointer sample".into());
    }
    let app = window.app_handle();
    {
        let s = state(app);
        let mut s = s.lock().unwrap();
        let active = s.active.as_mut().ok_or("retired overlay")?;
        let d = active
            .frozen
            .displays
            .iter()
            .find(|d| d.id == id)
            .ok_or("unknown overlay")?;
        let p = Point {
            x: d.bounds.x + input.x,
            y: d.bounds.y + input.y,
        };
        let in_layout = active.frozen.displays.iter().any(|d| d.bounds.contains(p));
        // A pointer can arrive while another screen is still loading. Ignore
        // it so the renderer's input queue remains available after readiness.
        if active.ready.len() != active.frozen.displays.len() {
            return Ok(());
        }
        if !in_layout
            || (!active.sequence.dragging && !d.bounds.contains(p))
            || input.timestamp_ms < active.last_event_ms
        {
            return Err("stale/outside pointer".into());
        }
        if input.event == "move" && active.anchor.is_none() {
            return Ok(());
        }
        active.last_event_ms = input.timestamp_ms;
        active.sequence.invalidate();
        match input.event.as_str() {
            "down" => {
                let fallback = active
                    .sender
                    .as_ref()
                    .and_then(|_| model::stable_window_at(&active.frozen, &active.captured, p))
                    .map(|w| w.bounds);
                active.sequence.dragging = true;
                active.sequence.selected = false;
                active.anchor = Some(p);
                active.selection = active.pending_down.take().or(fallback);
            }
            "up" => {
                if let Some(start) = active.anchor.take() {
                    if (start.x - p.x).abs() > 2. || (start.y - p.y).abs() > 2. {
                        active.selection = Some(drag_rect(start, p));
                    }
                }
                active.sequence.dragging = false;
                active.sequence.selected = true;
            }
            _ => {
                if let Some(start) = active.anchor {
                    active.selection = Some(drag_rect(start, p));
                }
            }
        }
        s.view = json!({"rect":active.selection,"kind":"free_selection","status":"自由框选/锁定选择","point":p});
    }
    render(app);
    Ok(())
}

fn intercepts_point(app: &AppHandle, displays: &[Display], point: Point) -> bool {
    displays
        .iter()
        .find(|display| display.bounds.contains(point))
        .is_some_and(|display| {
            app.get_webview_window(&format!("g0-overlay-{}", display.id))
                .is_some_and(|window| native::overlay_receives_point(&window, display, point))
        })
}

/// Sampler has one main-thread operation at a time. Keep the latest hover
/// position even when the target-directory RPC is still in progress.
async fn sample_overlay_pointer(app: AppHandle, token: String) {
    let mut timer = tokio::time::interval(Duration::from_millis(50));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let token = Arc::new(token);
    while running(&app, &token) {
        timer.tick().await;
        let token = token.clone();
        let next = main_thread(&app, move |a| {
            let s = state(&a);
            let mut s = s.lock().unwrap();
            let Some(active) = s.active.as_mut().filter(|active| active.token == *token) else { return false; };
            if active.sequence.closed {
                return false;
            }
            let Some(sender) = active.sender.as_ref() else { return false; };
            if active.ready.len() != active.frozen.displays.len()
                || objc2_app_kit::NSEvent::pressedMouseButtons() != 0
            {
                return true;
            }
            let point = native::pointer_location();
            if !point.x.is_finite() || !point.y.is_finite() {
                return true;
            }
            if active.last_point == Some(point) {
                let Some(sample) = take_settled_hover(&mut active.pending_hover, point, Instant::now()) else {
                    return true;
                };
                if !active.hover_matches_cursor(&sample) {
                    return true;
                }
                if !intercepts_point(&a, &active.frozen.displays, point) {
                    active.sequence.invalidate();
                    active.fallback = None;
                    s.view = active.outline_view("鼠标位置未由遮罩拦截，可继续框选");
                } else if sender.is_closed() {
                    active.sequence.settle_window(sample.sequence);
                    s.view = active.outline_view("AX 探测已结束，可继续选择窗口或拖动框选");
                } else {
                    sender.send_replace(Some(sample));
                    return true;
                }
                drop(s);
                render(&a);
                return true;
            }
            let intercepted = intercepts_point(&a, &active.frozen.displays, point);
            let window = if intercepted {
                model::stable_window_at(&active.frozen, &active.captured, point)
            } else {
                None
            };
            let same_window = window.is_some()
                && active.last_point.and_then(|prior| model::front(&active.frozen, prior)) == window;
            let Some(sequence) = active.sequence.move_hover(point, same_window) else { return true; };
            active.pending_hover = None;
            active.last_point = Some(point);
            active.hover_samples += 1;
            let first = active.hover_samples == 1;
            active.fallback = window.map(|window| window.bounds);
            let status = if intercepted {
                if sender.is_closed() {
                    active.sequence.settle_window(sequence);
                    "AX 探测已结束，可继续选择窗口或拖动框选"
                } else {
                    active.pending_hover = Some((Sample { sequence, point }, Instant::now()));
                    "已接收悬停位置，正在检查 AX 候选"
                }
            } else {
                "鼠标位置未由遮罩拦截，可继续框选"
            };
            s.view = active.outline_view(status);
            if first {
                s.log(json!({"event":"first_hover_sample","source":"appkit","sequence":sequence,"point":point,"overlay_intercepts":intercepted}));
            }
            drop(s);
            render(&a);
            true
        }).await;
        if next != Ok(true) {
            break;
        }
    }
}
fn drag_rect(a: Point, b: Point) -> Rect {
    Rect {
        x: a.x.min(b.x),
        y: a.y.min(b.y),
        width: (a.x - b.x).abs().max(1.),
        height: (a.y - b.y).abs().max(1.),
    }
}
async fn stop(app: &AppHandle) {
    {
        let s = state(app);
        let mut s = s.lock().unwrap();
        s.generation += 1;
        if let Some(mut active) = s.active.take() {
            active.sequence.invalidate();
            active.sequence.closed = true;
            if let Some(sender) = &active.sender {
                sender.send_replace(None);
            }
            s.log(json!({"event":"hover_summary","appkit_samples":active.hover_samples}));
        }
        s.frames.clear();
        let status = if s.busy {
            "已结束遮罩，测试收尾中"
        } else {
            "已结束遮罩"
        };
        s.view = json!({"status":status,"rect":null,"kind":"none"});
    }
    let _ = main_thread(app, |a| {
        for (label, w) in a.webview_windows() {
            if label.starts_with("g0-overlay-") {
                let _ = w.destroy();
            }
        }
        if !state(&a).lock().unwrap().quitting {
            if let Some(w) = a.get_webview_window("main") {
                let _ = w.show();
                let _ = w.set_focus();
            }
        }
    })
    .await;
}
#[tauri::command]
pub async fn g0_end(window: WebviewWindow) -> Result<(), String> {
    let overlay = window.label() != "main";
    require(&window, overlay)?;
    stop(window.app_handle()).await;
    Ok(())
}
async fn failure(
    app: &AppHandle,
    token: &str,
    sample: &Sample,
    reason: &str,
) -> Result<(), String> {
    let (token, sample, reason) = (token.to_owned(), sample.clone(), reason.to_owned());
    main_thread(app, move |a| {
        let state = state(&a);
        let mut state = state.lock().unwrap();
        let Some(active) = state.active.as_mut().filter(|active| active.token == token) else {
            return;
        };
        if !active.hover_matches_cursor(&sample)
            || !intercepts_point(&a, &active.frozen.displays, sample.point)
            || !active.sequence.settle_window(sample.sequence)
        {
            return;
        }
        state.view = active.outline_view(&format!("AX 无候选：{reason}，可继续框选"));
        state.log(json!({"event":"fallback","sequence":sample.sequence,"reason":reason}));
        drop(state);
        render(&a);
    })
    .await
}
fn running(app: &AppHandle, token: &str) -> bool {
    state(app)
        .lock()
        .unwrap()
        .active
        .as_ref()
        .is_some_and(|a| a.token == token && !a.sequence.closed)
}
async fn run_session(
    app: AppHandle,
    token: String,
    frozen: Arc<Snapshot>,
    captured: Arc<Snapshot>,
    mut receiver: watch::Receiver<Option<Sample>>,
) {
    let path = match embedded(&app) {
        Ok(p) => p,
        Err(e) => {
            finish(&app, None, Some(e));
            return;
        }
    };
    let mut provider = match Provider::spawn(&path) {
        Ok(p) => p,
        Err(e) => {
            finish(&app, None, Some(e));
            return;
        }
    };
    state(&app).lock().unwrap().log(json!({"event":"overlay_child_started","host_pid":std::process::id(),"child_pid":provider.pid()}));
    let outcome=async{
  let handshake=provider.handshake().await?;let mut trusted=handshake["trusted"].as_bool().unwrap_or(false);
  state(&app).lock().unwrap().log(json!({"event":"overlay_handshake","result":handshake}));
  if !running(&app,&token){return Ok(())}
  let mut apps=HashMap::<u32,App>::new();
  if trusted{
   let raw=provider.call("apps.list",json!({}),Duration::from_secs(2)).await?;let v=contract::parse(&raw)?;process::exact(&v["result"],&["apps"])?;
   let list=v["result"]["apps"].as_array().ok_or("apps DTO")?;if list.len()>1024{return Err("app directory limit".into())}
   for item in list{
    let m=item.as_object().ok_or("app DTO")?;if m.keys().any(|k|!["pid","launch_id","name","scope","bundle_id"].contains(&k.as_str()))||!item["name"].as_str().is_some_and(|s|s.len()<=1024)||!matches!(item["scope"].as_str(),Some("application"|"session")){return Err("app metadata DTO".into())}
    if item.get("bundle_id").is_some_and(|v|!v.as_str().is_some_and(|s|s.len()<=1024)){return Err("bundle ID DTO".into())}
    let value=json!({"pid":item["pid"],"launch_id":item["launch_id"]});contract::validate("app",&serde_json::to_vec(&value).unwrap())?;let app:App=serde_json::from_value(value).map_err(|_|"app DTO")?;if apps.insert(app.pid,app).is_some(){return Err("duplicate app identity".into())}
   }
   state(&app).lock().unwrap().log(json!({"event":"apps_list_received","count":apps.len(),"target_text_read":false}));
  }
  let mut cache:Option<(App,Reference,dto::Directory)>=None;
  let mut timer=tokio::time::interval(Duration::from_millis(250));timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);let mut ticks=0u32;
  loop{
   let changed=tokio::select!{biased; _ = timer.tick()=>false,changed=receiver.changed()=>{if changed.is_err(){break}true}};
   if !changed{
    if !running(&app,&token){break}
    ticks=ticks.wrapping_add(1);
    if trusted&&ticks%4==0{match provider.call("permission.status",json!({}),Duration::from_millis(1100)).await{
     Ok(raw)=>{let v=contract::parse(&raw)?;process::exact(&v["result"],&["trusted"])?;trusted=v["result"]["trusted"].as_bool().ok_or("permission DTO")?;},Err(e)=>{if !e.starts_with("rpc:"){return Err(e)}trusted=false;}
    }}
    let now=tokio::task::spawn_blocking(native::snapshot).await.map_err(|_|"CG monitor task")?;
    let a=app.clone();let token0=token.clone();let baseline=frozen.clone();
    main_thread(&app,move|_|{let opaque=baseline.displays.iter().all(|d|a.get_webview_window(&format!("g0-overlay-{}",d.id)).is_some_and(|w|native::overlay_verified(&w,d)));
     let s=state(&a);let mut s=s.lock().unwrap();
     if let Some(active)=s.active.as_mut(){
      let geometry_valid = now.as_ref().is_ok_and(|snapshot| {
       snapshot.complete && snapshot.displays == baseline.displays
        && (!active.sequence.has_ax_outline() || active.last_point.is_some_and(|point| {
         model::stable_window_at(&baseline, snapshot, point).is_some()
          && intercepts_point(&a, &baseline.displays, point)
        }))
      });
      if active.token==token0 && (!trusted || !opaque || !native::preflight() || !geometry_valid) {
       let may_show_window = opaque && active.last_point.is_some_and(|point| {
        active.hover_matches_cursor(&Sample { sequence: active.sequence.current, point })
         && intercepts_point(&a, &baseline.displays, point)
       });
       active.sequence.invalidate();
       if may_show_window {
        active.sequence.settle_window(active.sequence.current);
       }
       s.view = active.outline_view("遮罩、权限或窗口状态已变化，可继续框选");
      }
     }
     drop(s);render(&a);
    }).await?;continue
   }
   let Some(sample)=receiver.borrow_and_update().clone() else{break};if !running(&app,&token){break}
   if !trusted{failure(&app, &token, &sample, "权限不可用；不请求授权").await?;continue}
   let current=tokio::task::spawn_blocking(native::snapshot).await.map_err(|_|"CG task")??;
   if !current.complete {
    let reasons = current.cg_diagnostics.keys().map(String::as_str).collect::<Vec<_>>().join(", ");
    failure(&app, &token, &sample, &format!("CG 目录不完整 ({reasons})")).await?;
    continue;
   }
   if model::stable_window_at(&frozen, &captured, sample.point).is_none() {
    failure(&app, &token, &sample, "冻结时目标窗口、候选域或遮挡不稳定").await?;
    continue;
   }
   let Some(cg)=model::stable_window_at(&frozen,&current,sample.point)else{
    failure(&app, &token, &sample, "当前窗口、候选域、遮挡或布局变化").await?;continue
   };
   let Some(target)=apps.get(&cg.pid).filter(|a|cg.launch_id.as_deref()==Some(a.launch_id.as_str())).cloned()else{failure(&app, &token, &sample, "进程启动身份不可确认").await?;continue};
   if cache.as_ref().is_some_and(|(app,_,_)|app!=&target){if let Some((_,root,_))=cache.take(){let _=provider.call("session.close",json!({"session_id":root.session_id}),Duration::from_secs(1)).await;}}
   if cache.is_none(){
    let open=provider.call("tree.open",json!({"app":target}),Duration::from_secs(3)).await;
    let raw=match open{Ok(v)=>v,Err(e)=>{failure(&app, &token, &sample, &e).await?;if e=="rpc:permission_denied"{trusted=false;}continue}};
    let open=contract::parse(&raw)?;process::exact(&open["result"],&["session_id","generation","root_ref"])?;
    let reference=contract::validate("ref",&serde_json::to_vec(&open["result"]["root_ref"]).unwrap())?;let root:Reference=serde_json::from_value(reference).map_err(|_|"root DTO")?;
    if open["result"]["session_id"]!=root.session_id||open["result"]["generation"].as_u64()!=Some(root.generation){return Err("root identity mismatch".into())}
    let raw=provider.call("screenshot.windows",json!({"session_id":root.session_id,"generation":root.generation}),Duration::from_millis(2500)).await;
    let directory=raw.and_then(|v|dto::directory(&v,&target,&root));
    match directory{Ok(d)if d.directory_complete=>{state(&app).lock().unwrap().log(json!({"event":"AX_directory","app":d.app,"session_id":d.session_id,"generation":d.generation,"directory_revision":d.directory_revision,"complete":true,"count":d.windows.len()}));cache=Some((target.clone(),root,d));},other=>{
     let message=match other{Ok(d)=>format!("AX directory {} / {}",d.status,d.reason.unwrap_or_default()),Err(e)=>e};
     state(&app).lock().unwrap().log(json!({"event":"AX_directory_rejected","sequence":sample.sequence,"app":target,"reason":message}));
     failure(&app, &token, &sample, &message).await?;let _=provider.call("session.close",json!({"session_id":root.session_id}),Duration::from_secs(1)).await;continue
    }}
   }
   let (_, _, directory) = cache.as_ref().unwrap();
   let window = match model::associate(directory, &frozen, sample.point) {
    Ok(window) => window.clone(),
    Err(reason) => {
     let windows: Vec<_> = directory.windows.iter().take(12)
      .map(|window| json!({"bounds":window.bounds,"minimized":window.minimized})).collect();
     state(&app).lock().unwrap().log(json!({
      "event":"window_association_rejected","sequence":sample.sequence,"app":target,
      "reason":reason,"cg_bounds":cg.bounds,"ax_window_count":directory.windows.len(),"ax_windows":windows
     }));
     failure(&app, &token, &sample, &reason).await?;
     continue;
    }
   };
   let (token_at_probe, sample_at_probe) = (token.clone(), sample.clone());
   let still_current = main_thread(&app, move |a| {
    let s = state(&a);
    let s = s.lock().unwrap();
    s.active.as_ref().is_some_and(|active| {
     active.token == token_at_probe
      && active.hover_matches_cursor(&sample_at_probe)
      && intercepts_point(&a, &active.frozen.displays, sample_at_probe.point)
    })
   }).await?;
   if !still_current { failure(&app, &token, &sample, "悬停已变化或遮罩不再拦截").await?; continue; }
   let tag=format!("g0/{}/{}/layout-1",&token[..12],sample.sequence);let request=dto::request(&tag,&target,&window,directory.directory_revision.unwrap(),sample.point,vec![std::process::id(),provider.pid()]);
   let started=Instant::now();let raw=provider.call("screenshot.probe",request["params"].clone(),Duration::from_millis(650)).await;
   let probe=raw.and_then(|v|dto::probe(&v,&request));
   let evidence=match probe{Ok(p)=>p,Err(e)=>{failure(&app, &token, &sample, &e).await?;if e=="rpc:permission_denied"{trusted=false;}if !e.starts_with("rpc:"){return Err(e)}continue}};
   state(&app).lock().unwrap().log(json!({"event":"probe_result","request_sequence":sample.sequence,"point":sample.point,"geometry":evidence}));
   if evidence.status!="candidate"{failure(&app, &token, &sample, evidence.reason.as_deref().unwrap_or("no_candidate")).await?;
    if matches!(evidence.reason.as_deref(),Some("directory_changed"|"directory_unreadable"|"directory_baseline_missing"|"directory_revision_mismatch")){if let Some((_,root,_))=cache.take(){let _=provider.call("session.close",json!({"session_id":root.session_id}),Duration::from_secs(1)).await;}}continue
   }
   let directory=directory.clone();let token0=token.clone();let baseline=frozen.clone();let target0=target.clone();let a=app.clone();
   main_thread(&app,move|_|{
    let current = native::snapshot();
    let opaque = baseline.displays.iter().all(|d| {
     a.get_webview_window(&format!("g0-overlay-{}", d.id)).is_some_and(|w| native::overlay_verified(&w, d))
    }) && intercepts_point(&a, &baseline.displays, sample.point);
    let mut accepted=false;let reason;
    {let s=state(&a);let mut s=s.lock().unwrap();if let Some(active)=s.active.as_mut(){
     let can_show_outline = active.token == token0 && opaque && active.hover_matches_cursor(&sample);
     let valid = can_show_outline && native::preflight()
      && started.elapsed() <= Duration::from_millis(650)
      && current.as_ref().is_ok_and(|now| {
       model::stable_window_at(&baseline, now, sample.point).is_some()
        && model::associate(&directory, now, sample.point).is_ok()
      })
      && native::launch_id(target0.pid).as_deref() == Some(target0.launch_id.as_str());
     reason=if valid{"unique_geometry; AX window membership only"}else{"publication recheck failed"};
     if valid{accepted=active.sequence.publish(sample.sequence,evidence.clipped_bounds.unwrap());}
     if accepted {
      s.view = active.outline_view("AX 候选：仅 API 命中及窗口归属，g0_pending");
      s.view["request_sequence"] = json!(sample.sequence);
     } else if can_show_outline && active.sequence.settle_window(sample.sequence) {
      s.view = active.outline_view("AX 候选未通过复核，可继续框选");
     }
     s.log(json!({"event":"publication","sequence":sample.sequence,"accepted":accepted,"opaque_intercepting":opaque,"decision":reason,"association":if accepted{"unique_geometry"}else{"unverified"},"frozen_frame_atomic":false}));
    }}render(&a);
   }).await?;
  }
  if let Some((_,root,_))=cache{let _=provider.call("session.close",json!({"session_id":root.session_id}),Duration::from_secs(1)).await;}Ok::<(),String>(())
 }.await;
    let exit = provider.shutdown().await;
    finish(&app, Some(exit), outcome.err());
}

thread_local! {static ESC_MONITOR:std::cell::RefCell<Option<objc2::rc::Retained<objc2::runtime::AnyObject>>>=const{std::cell::RefCell::new(None)};}
fn install_escape(app: &AppHandle) -> bool {
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventType};
    let app = app.clone();
    let block = block2::RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let e = unsafe { event.as_ref() };
        let kind = e.r#type();
        let mut cancel = false;
        {
            let s = state(&app);
            let mut s = s.lock().unwrap();
            if let Some(active) = s.active.as_mut() {
                if kind == NSEventType::KeyDown && e.keyCode() == 53 {
                    active.sequence.invalidate();
                    active.sequence.closed = true;
                    if let Some(sender) = &active.sender {
                        sender.send_replace(None);
                    }
                    cancel = true;
                } else if kind == NSEventType::LeftMouseDown {
                    active.pending_hover = None;
                    active.pending_down = if active.last_point == Some(native::pointer_location()) {
                        active.sequence.ax.or(active.fallback)
                    } else {
                        None
                    };
                    active.sequence.invalidate();
                    active.sequence.dragging = true;
                    active.sequence.selected = false;
                } else if kind == NSEventType::LeftMouseDragged {
                    active.sequence.invalidate();
                    active.sequence.dragging = true;
                } else if kind == NSEventType::LeftMouseUp {
                    active.sequence.invalidate();
                    active.sequence.dragging = false;
                    active.sequence.selected = true;
                }
            }
        }
        if cancel {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                stop(&app).await;
            });
            std::ptr::null_mut()
        } else {
            event.as_ptr()
        }
    });
    let mask = NSEventMask::KeyDown
        | NSEventMask::LeftMouseDown
        | NSEventMask::LeftMouseUp
        | NSEventMask::LeftMouseDragged;
    let monitor = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) };
    let installed = monitor.is_some();
    ESC_MONITOR.with_borrow_mut(|slot| *slot = monitor);
    installed
}
fn remove_escape() {
    if objc2::MainThreadMarker::new().is_some() {
        ESC_MONITOR.with_borrow_mut(|slot| {
            if let Some(m) = slot.take() {
                unsafe {
                    objc2_app_kit::NSEvent::removeMonitor(&m);
                }
            }
        });
    }
}
fn request_quit(app: &AppHandle) {
    {
        let s = state(app);
        let mut s = s.lock().unwrap();
        if s.quitting {
            return;
        }
        s.quitting = true;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        stop(&app).await;
        // Keep the async owner alive until all Children are actually reaped.
        // A delayed kernel wait never authorizes abandoning the tracked Child.
        while state(&app).lock().unwrap().busy || process::reaps().iter().any(|r| !r.finished) {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        state(&app).lock().unwrap().allow_exit = true;
        app.exit(0);
    });
}
pub fn run() {
    tauri::Builder::default()
        .plugin(crate::webview_reload_guard::init())
        .register_uri_scheme_protocol("g0-frame", |context, request| {
            let key = request.uri().path().trim_start_matches('/');
            let bytes = {
                let s = state(context.app_handle());
                let s = s.lock().unwrap();
                s.frames.get(key).cloned()
            };
            match bytes {
                Some(bytes) => tauri::http::Response::builder()
                    .status(200)
                    .header("Content-Type", "image/png")
                    .header("Cache-Control", "no-store")
                    .body(bytes.as_ref().clone())
                    .unwrap(),
                None => tauri::http::Response::builder()
                    .status(404)
                    .body(Vec::new())
                    .unwrap(),
            }
        })
        .plugin(
            tauri::plugin::Builder::<tauri::Wry, ()>::new("g0-navigation")
                .on_navigation(|w, u| allowed(w.label(), u, w.label() != "main"))
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            g0_status,
            g0_copy_logs,
            g0_clear_logs,
            g0_directory,
            g0_passive,
            g0_begin,
            g0_overlay_info,
            g0_overlay_ready,
            g0_pointer,
            g0_end
        ])
        .setup(|app| {
            use sha2::{Digest, Sha256};
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let resource = app.path().resource_dir()?;
            let bytes = std::fs::read(resource.join("mac-acc-provider/embedding.json"))?;
            let mut embedding: Value = serde_json::from_slice(&bytes)?;
            let exe = std::env::current_exe()?;
            embedding["actual_host_executable"] = json!(exe);
            embedding["actual_host_sha256"] =
                json!(format!("{:x}", Sha256::digest(std::fs::read(&exe)?)));
            embedding["actual_host_pid"] = json!(std::process::id());
            app.manage(Mutex::new(State {
                generation: 0,
                busy: false,
                quitting: false,
                allow_exit: false,
                active: None,
                frames: HashMap::new(),
                logs: VecDeque::new(),
                handshake: None,
                embedding,
                last_snapshot: None,
                view: json!({"status":"尚未执行原生测试；g0_pending"}),
            }));
            let native_escape = install_escape(app.handle());
            state(app.handle()).lock().unwrap().embedding["native_local_input_guard"] =
                json!(native_escape);
            if let Some(w) = app.get_webview_window("main") {
                native::configure_dashboard(&w).map_err(std::io::Error::other)?;
                w.show()?;
                w.set_focus()?;
            }
            Ok(())
        })
        .on_window_event(|w, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if w.label() == "main" {
                    request_quit(w.app_handle())
                } else {
                    let app = w.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        stop(&app).await;
                    });
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("G0 validation app configuration failed")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                remove_escape();
            }
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                if !state(app).lock().unwrap().allow_exit {
                    api.prevent_exit();
                    request_quit(app);
                }
            }
        });
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hover_debounce_probes_only_the_latest_settled_point_once() {
        let start = Instant::now();
        let first = Point { x: 10., y: 10. };
        let second = Point { x: 12., y: 15. };
        let mut pending = Some((
            Sample {
                sequence: 1,
                point: first,
            },
            start,
        ));
        assert!(
            take_settled_hover(&mut pending, first, start + Duration::from_millis(75)).is_none()
        );

        let moved = start + Duration::from_millis(75);
        pending = Some((
            Sample {
                sequence: 2,
                point: second,
            },
            moved,
        ));
        assert!(take_settled_hover(&mut pending, second, start + HOVER_DWELL).is_none());
        assert!(take_settled_hover(&mut pending, first, moved + HOVER_DWELL).is_none());
        assert_eq!(
            take_settled_hover(&mut pending, second, moved + HOVER_DWELL)
                .unwrap()
                .sequence,
            2
        );
        assert!(take_settled_hover(&mut pending, second, moved + HOVER_DWELL).is_none());
    }
    #[test]
    fn only_exact_local_g0_pages_are_privileged() {
        let u = |s| url::Url::parse(s).unwrap();
        assert!(allowed("main", &u("tauri://localhost/g0.html"), false));
        assert!(allowed(
            "g0-overlay-1",
            &u("tauri://localhost/g0-overlay.html"),
            true
        ));
        for page in [
            "https://localhost/g0.html",
            "tauri://localhost/index.html",
            "tauri://localhost/g0.html?x=1",
            "tauri://attacker/g0.html",
        ] {
            assert!(!allowed("main", &u(page), false))
        }
        assert!(!allowed("find", &u("tauri://localhost/g0.html"), false));
    }
    #[test]
    fn drag_rect_handles_negative_and_reversed_screen_coordinates() {
        assert_eq!(
            drag_rect(Point { x: -10., y: 30. }, Point { x: -70., y: 5. }),
            Rect {
                x: -70.,
                y: 5.,
                width: 60.,
                height: 25.
            }
        );
    }
}
