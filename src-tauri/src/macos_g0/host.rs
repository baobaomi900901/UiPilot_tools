use super::{
    contract,
    dto::{self, App, Point, Rect, Reference},
    model::{self, Display, Sequence, Snapshot},
    native,
    process::{self, Provider},
    sampling,
};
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
    click: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkerCursor {
    Current,
    DisplacedHover,
    Rejected,
}

const HOVER_SAMPLE_INTERVAL: Duration = Duration::from_millis(50);
// The former sampler needed one tick to observe a new point and two to settle.
const HOVER_DISPATCH_INTERVAL: Duration = Duration::from_millis(150);

struct Active {
    token: String,
    frozen: Arc<Snapshot>,
    captured: Arc<Snapshot>,
    sequence: Sequence,
    sender: Option<watch::Sender<Option<Sample>>>,
    ready: HashSet<u32>,
    masks: HashMap<u32, u32>,
    manual_only: bool,
    anchor: Option<Point>,
    gesture_owner: Option<u32>,
    pending_click: Option<Sample>,
    drag_moved: bool,
    fallback: Option<Rect>,
    selection: Option<Rect>,
    selection_is_manual: bool,
    selection_is_ax: bool,
    last_point: Option<Point>,
    hover_samples: u64,
    last_hover_dispatch: Option<Instant>,
    pending_hover: Option<Sample>,
    pending_down: Option<Rect>,
}
impl Active {
    fn disable_auto(&mut self) {
        if self.manual_only { return; }
        self.manual_only = true;
        self.sequence.invalidate();
        if !self.selection_is_manual { self.selection = None; self.selection_is_ax = false; self.sequence.selected = false; }
        self.fallback = None;
        self.pending_down = None;
        self.pending_click = None;
        if let Some(sender) = self.sender.take() { sender.send_replace(None); }
    }

    /// Returns true only when this observation first retires automatic evidence.
    fn observe_geometry(&mut self, current: Option<&Snapshot>, point: Option<Point>) -> bool {
        if self.manual_only { return false; }
        if current.is_some_and(|snapshot| model::relevant_geometry_stable(
            &self.frozen, &self.captured, snapshot, point, self.sequence.ax.or(self.fallback))) {
            return false;
        }
        self.disable_auto();
        true
    }

    /// Existing outlines belong to their sampled point, never a new IPC point.
    fn prepare_pointer(&mut self, current: Option<&Snapshot>, point: Point, down: bool) {
        self.observe_geometry(current, self.last_point);
        if down && self.last_point != Some(point) {
            self.sequence.invalidate();
            self.fallback = None;
            self.pending_down = None;
            self.last_point = Some(point);
        }
    }

    fn native_down(&mut self, point: Point, owner: u32, current: Option<&Snapshot>) -> bool {
        if self.frozen.displays.is_empty() || self.ready.len() != self.frozen.displays.len() { return false; }
        self.prepare_pointer(current, point, true);
        self.sequence.invalidate();
        self.sequence.dragging = true;
        self.sequence.selected = false;
        self.pending_click = None;
        self.pending_hover = None;
        self.gesture_owner = Some(owner);
        self.anchor = Some(point);
        self.drag_moved = false;
        self.selection = None;
        self.selection_is_manual = false;
        self.selection_is_ax = false;
        self.fallback = None;
        self.last_point = Some(point);
        true
    }
    fn native_drag(&mut self, point: Point, owner: u32) -> bool {
        if self.gesture_owner != Some(owner) || self.ready.len() != self.frozen.displays.len() { return false; }
        let Some(start) = self.anchor else { return false; };
        self.sequence.invalidate();
        self.sequence.dragging = true;
        self.drag_moved |= (start.x - point.x).abs() > 2. || (start.y - point.y).abs() > 2.;
        if self.drag_moved {
            let rect = drag_rect(start, point);
            self.selection = model::captured_rect(&self.frozen, rect).then_some(rect);
            self.selection_is_manual = self.selection.is_some();
        }
        true
    }
    fn cancel_gesture(&mut self) {
        self.sequence.invalidate();
        self.sequence.dragging = false;
        self.sequence.selected = false;
        self.anchor = None;
        self.gesture_owner = None;
        self.pending_click = None;
        self.selection = None;
        self.selection_is_manual = false;
        self.selection_is_ax = false;
        self.fallback = None;
    }
    fn native_up(&mut self, point: Point, owner: u32, current: Option<&Snapshot>) -> Option<Sample> {
        if self.gesture_owner.is_none() { return None; }
        if self.gesture_owner != Some(owner) || self.frozen.displays.is_empty() || self.ready.len() != self.frozen.displays.len() { self.cancel_gesture(); return None; }
        let Some(start) = self.anchor.take() else { self.cancel_gesture(); return None; };
        self.gesture_owner = None;
        let moved = self.drag_moved || (start.x - point.x).abs() > 2. || (start.y - point.y).abs() > 2.;
        self.sequence.invalidate();
        self.sequence.dragging = false;
        if moved {
            let rect = drag_rect(start, point);
            self.selection = model::captured_rect(&self.frozen, rect).then_some(rect);
            self.selection_is_manual = self.selection.is_some();
            self.selection_is_ax = false;
            self.sequence.selected = self.selection.is_some();
            return None;
        }
        self.last_point = Some(point);
        self.selection = None;
        self.selection_is_manual = false;
        self.selection_is_ax = false;
        self.sequence.selected = false;
        self.observe_geometry(current, Some(point));
        if !self.manual_only {
            self.fallback = model::stable_window_at(&self.frozen, &self.captured, point)
                .filter(|w| w.pid != std::process::id())
                .filter(|w| model::stable_visible_rect(&self.frozen, &self.captured, point, w.bounds)
                    && current.is_some_and(|now| model::stable_visible_rect(&self.frozen, now, point, w.bounds)))
                .map(|w| w.bounds);
            if let Some(sample) = self.queue_click(point) { return Some(sample); }
            self.selection = self.fallback;
            self.sequence.selected = self.selection.is_some();
        }
        None
    }

    fn queue_click(&mut self, point: Point) -> Option<Sample> {
        if self.manual_only || self.sender.as_ref().is_none_or(|sender| sender.is_closed()) { return None; }
        self.last_point = Some(point);
        let sample = Sample { sequence: self.sequence.start_hover()?, point, click: true };
        self.pending_click = Some(sample.clone());
        self.sender.as_ref()?.send_replace(Some(sample.clone()));
        Some(sample)
    }

    fn publish_sample(&mut self, sample: &Sample, rect: Rect) -> bool {
        if !self.sequence.publish(sample.sequence, rect) { return false; }
        if sample.click { self.pending_click = None; self.selection = Some(rect); self.selection_is_manual = false; self.selection_is_ax = true; self.sequence.selected = true; }
        true
    }

    fn reject_sample(&mut self, sample: &Sample) -> bool {
        if !self.sequence.settle_window(sample.sequence) { return false; }
        if sample.click {
            self.pending_click = None;
            self.selection = self.fallback;
            self.selection_is_manual = false;
            self.selection_is_ax = false;
            self.sequence.selected = self.selection.is_some();
            if self.selection.is_none() { self.last_point = None; }
            self.sequence.invalidate(); // a later completion cannot revive a rejected click
        }
        true
    }

    fn sample_matches(&self, sample: &Sample, cursor: Point, buttons_down: bool) -> bool {
        self.sequence.is_current_hover(sample.sequence)
            && self.ready.len() == self.frozen.displays.len()
            && !buttons_down
            && if sample.click {
                self.pending_click.as_ref().is_some_and(|pending| pending.sequence == sample.sequence && pending.point == sample.point)
            } else {
                self.pending_click.is_none() && self.last_point == Some(sample.point) && cursor == sample.point
            }
    }
    fn hover_matches_cursor(&self, sample: &Sample) -> bool {
        self.sample_matches(sample, native::pointer_location(), objc2_app_kit::NSEvent::pressedMouseButtons() != 0)
    }
    // Only the probe and publication gates can rearm a dispatched hover. A
    // terminal failure (permission, exclusion, no candidate, etc.) stays settled.
    fn check_worker_cursor(
        &mut self,
        sample: &Sample,
        cursor: Point,
        buttons_down: bool,
        allow_resample: impl FnOnce() -> bool,
    ) -> WorkerCursor {
        if !self.sample_matches(sample, sample.point, buttons_down) {
            return WorkerCursor::Rejected;
        }
        if sample.click || cursor == sample.point {
            return WorkerCursor::Current;
        }
        if !cursor.x.is_finite() || !cursor.y.is_finite() || self.manual_only
            || self.pending_hover.is_some() || self.sender.as_ref().is_none_or(|s| s.is_closed())
            || !allow_resample() {
            return WorkerCursor::Rejected;
        }
        // The worker saw motion the sampler may miss. Retire now, before a
        // return to this coordinate could make the same reply look current.
        self.sequence.invalidate();
        self.fallback = None;
        self.last_point = None;
        WorkerCursor::DisplacedHover
    }

    fn retire_pending_click(&mut self, sample: &Sample) -> bool {
        if !sample.click || !self.pending_click.as_ref().is_some_and(|pending|
            pending.sequence == sample.sequence && pending.point == sample.point)
            || !self.sequence.is_current_hover(sample.sequence) { return false; }
        self.sequence.invalidate();
        self.pending_click = None;
        self.fallback = None;
        self.selection = None;
        self.selection_is_ax = false;
        self.sequence.selected = false;
        self.last_point = None; // force a new hover sample after cancellation
        true
    }
    fn hover_sampling_allowed(&self) -> bool {
        self.pending_click.is_none() && !self.sequence.selected && !self.sequence.dragging
    }

    /// Run one sampler tick. AppKit supplies the cursor and mask observations;
    /// tests replay the same admission and watch-channel dispatch with a synthetic clock.
    fn hover_tick(
        &mut self,
        point: Point,
        clock: impl Fn() -> Instant,
        current: Option<&Snapshot>,
        buttons_down: bool,
        intercepts: impl FnOnce(&Self) -> bool,
        matches_cursor: impl FnOnce(&Self, &Sample) -> bool,
    ) -> Option<(&'static str, bool)> {
        if !self.hover_sampling_allowed() || self.manual_only || self.sequence.closed
            || self.ready.len() != self.frozen.displays.len() || buttons_down
            || !point.x.is_finite() || !point.y.is_finite() {
            return None;
        }
        let sender = self.sender.as_ref()?;
        let moved = self.last_point != Some(point);
        let due = self.last_hover_dispatch.is_none_or(|last|
            clock().saturating_duration_since(last) >= HOVER_DISPATCH_INTERVAL);
        if !moved && (!due || self.pending_hover.is_none()) {
            return None;
        }

        let intercepted = intercepts(self);
        if moved {
            let window = intercepted.then(|| model::stable_window_at(&self.frozen, &self.captured, point)).flatten();
            let same_window = window.is_some()
                && self.last_point.and_then(|prior| model::front(&self.frozen, prior)) == window;
            let sequence = self.sequence.move_hover(point, same_window)?;
            self.last_point = Some(point);
            self.hover_samples += 1;
            self.fallback = window.filter(|w| w.pid != std::process::id()
                && model::stable_visible_rect(&self.frozen, &self.captured, point, w.bounds)
                && current.is_some_and(|snapshot| model::stable_visible_rect(&self.frozen, snapshot, point, w.bounds)))
                .map(|w| w.bounds);
            self.pending_hover = Some(Sample { sequence, point, click: false });
        }
        if !intercepted {
            self.pending_hover = None;
            // move_hover already retired the old sequence on a position change.
            if !moved { self.sequence.invalidate(); }
            self.fallback = None;
            return Some(("鼠标位置未由遮罩拦截，可继续框选", false));
        }
        if sender.is_closed() {
            let sample = self.pending_hover.take()?;
            if !self.fallback.is_some_and(|rect| current.is_some_and(|snapshot|
                model::stable_visible_rect(&self.frozen, snapshot, point, rect))) {
                self.fallback = None;
            }
            self.sequence.settle_window(sample.sequence);
            return Some(("AX 探测已结束，可继续选择窗口或拖动框选", true));
        }
        if due {
            let sample = self.pending_hover.as_ref()?;
            if !self.sequence.is_current_hover(sample.sequence) {
                self.pending_hover = None;
            } else if matches_cursor(self, sample) {
                sender.send_replace(self.pending_hover.take());
                self.last_hover_dispatch = Some(clock());
            }
        }
        moved.then_some(("已接收悬停位置，正在检查 AX 候选", true))
    }

    fn invalidate_ax(&mut self) {
        self.sequence.invalidate();
        self.pending_click = None;
        if self.selection_is_ax { self.selection = None; self.selection_is_ax = false; self.sequence.selected = false; }
    }

    fn selection_kind(&self) -> &'static str {
        if !self.sequence.selected { "none" }
        else if self.selection_is_ax { "ax_locked" }
        else if self.selection_is_manual { "free_selection" }
        else { "window_locked" }
    }

    fn outline_view(&self, status: &str) -> Value {
        let (rect, kind) = if self.sequence.dragging || self.sequence.selected {
            (self.selection, if self.selection_is_ax { "ax_locked" } else if self.selection_is_manual { "free_selection" } else { "window_locked" })
        } else {
            self.sequence.hover_outline(self.fallback)
        };
        json!({"rect":rect,"kind":kind,"status":status,"point":self.last_point})
    }
}
/// A stale completion must not change even fallback state of a newer owner.
fn current_sample_mut<'a>(active: Option<&'a mut Active>, token: &str, sample: &Sample) -> Option<&'a mut Active> {
    active.filter(|active| active.token == token && active.sequence.is_current_hover(sample.sequence)
        && if sample.click { active.pending_click.as_ref().is_some_and(|pending| pending.sequence == sample.sequence && pending.point == sample.point) }
           else { active.pending_click.is_none() && active.last_point == Some(sample.point) })
}

struct State {
    generation: u64,
    busy: bool,
    busy_generation: u64,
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
fn overlay_label(id: u32, token: &str) -> String { format!("g0-overlay-{id}-{token}") }
fn overlay_parts(label: &str) -> Option<(u32, &str)> {
    let (id, token) = label.strip_prefix("g0-overlay-")?.split_once('-')?;
    if token.len() != 48 || !token.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) { return None; }
    Some((id.parse().ok()?, token))
}
fn allowed(label: &str, page: &url::Url, overlay: bool) -> bool {
    let label_ok = if overlay {
        overlay_parts(label).is_some()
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
fn embedded_comparison(app: &AppHandle) -> Result<PathBuf, String> {
    use sha2::{Digest, Sha256};
    let exe = std::env::current_exe().map_err(|_| "executable path")?;
    let contents = exe.parent().and_then(|p| p.parent()).ok_or("bundle topology")?;
    let path = contents.join("Helpers/mac-acc-app-hit-compare");
    if std::fs::canonicalize(&path).map_err(|_| "comparison helper missing")? != path
        || !std::fs::symlink_metadata(&path).map_err(|_| "comparison helper metadata")?.is_file() {
        return Err("comparison helper topology invalid".into());
    }
    let bytes = std::fs::read(&path).map_err(|_| "comparison helper read")?;
    if bytes.len() > 16 * 1024 * 1024 { return Err("comparison helper size limit".into()); }
    let expected = state(app).lock().unwrap().embedding["comparison_embedded_helper_sha256"]
        .as_str().ok_or("comparison embedding metadata missing")?.to_owned();
    if format!("{:x}", Sha256::digest(&bytes)) != expected { return Err("comparison helper hash mismatch".into()); }
    Ok(path)
}
fn render(app: &AppHandle) {
    let (view, owner) = { let s = state(app); let s = s.lock().unwrap(); (s.view.clone(), s.active.as_ref().map(|a| a.token.clone())) };
    for (label, w) in app.webview_windows() {
        if overlay_parts(&label).is_some_and(|(_, token)| Some(token) == owner.as_deref()) {
            let _ = w.emit("g0://view", &view);
        }
    }
}
fn finish_owned(app: &AppHandle, generation: u64, owner: Option<&str>, exit: Option<process::Exit>, error: Option<String>) {
    let s = state(app);
    let mut s = s.lock().unwrap();
    if s.busy_generation != generation || owner.is_some_and(|token| s.active.as_ref().is_some_and(|active| active.token != token)) { return; }
    s.busy = false;
    if let Some(e) = exit {
        s.log(json!({"event":"child_exit","actual":e}));
    }
    if let Some(e) = error {
        if let Some(active) = s.active.as_mut() {
            active.invalidate_ax();
            active.fallback = None;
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
    if cfg!(uipilot_g0_offline_fixture) { return Err("offline fixture builds cannot launch the validator".into()); }
    let app = window.app_handle().clone();
    let generation = {
        let s = state(&app);
        let mut s = s.lock().unwrap();
        if s.busy || s.active.is_some() || s.quitting {
            return Err("G0 session busy".into());
        }
        s.busy = true;
        s.generation += 1;
        s.busy_generation = s.generation;
        s.log(json!({"event":"passive_start","host_pid":std::process::id()}));
        s.generation
    };
    let result:Result<_,String>=async{let path=embedded(&app)?;let mut provider=Provider::spawn(&path)?;let pid=provider.pid();
  {state(&app).lock().unwrap().log(json!({"event":"embedded_child_started","host_pid":std::process::id(),"child_pid":pid,"path":path}));}
  let handshake=provider.handshake().await;let exit=provider.shutdown().await;
  {let s=state(&app);let mut s=s.lock().unwrap();if s.generation==generation{if let Ok(v)=&handshake{s.handshake=Some(v.clone());s.view=json!({"status":format!("被动握手完成：AX trusted={}；请观察是否出现 GUI/提示，TCC 归属仍待确认",v["trusted"])});s.log(json!({"event":"passive_observed","result":v,"native_no_prompt_observation":"pending_user"}));}}}
  finish_owned(&app,generation,None,Some(exit),handshake.as_ref().err().cloned());handshake
 }.await;
    if result.is_err() {
        finish_owned(&app, generation, None, None, result.as_ref().err().cloned());
    }
    result
}
#[tauri::command]
pub async fn g0_begin(window: WebviewWindow, comparison: Option<bool>) -> Result<(), String> {
    require(&window, false)?;
    if cfg!(uipilot_g0_offline_fixture) { return Err("offline fixture builds cannot launch the validator".into()); }
    let app = window.app_handle().clone();
    let comparison_path = if comparison.unwrap_or(false) { Some(embedded_comparison(&app)?) } else { None };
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
        s.busy_generation = s.generation;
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
        let live_app = app.clone();
        let log_app = app.clone();
        let frozen = sampling::freeze(
            || sampling::blocking_snapshot(native::snapshot_for_freeze),
            |displays| async move { native::capture(displays).await },
            move || {
                let s = state(&live_app); let s = s.lock().unwrap();
                if s.generation != generation || s.quitting { return Err("capture retired".into()); }
                if !native::preflight() { return Err("screen recording unavailable".into()); }
                Ok(())
            },
            move |attempt| {
                let s = state(&log_app); let mut s = s.lock().unwrap();
                if s.generation == generation {
                    s.log(json!({"event":"cg_snapshot_attempt", "detail":attempt}));
                }
            },
        ).await?;
        let sampling::Frozen { before, after, frames, geometry_block } = frozen;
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
                masks: HashMap::new(),
                manual_only: geometry_block.is_some(),
                anchor: None,
                gesture_owner: None,
                pending_click: None,
                drag_moved: false,
                fallback: None,
                selection: None,
                selection_is_manual: false,
                selection_is_ax: false,
                last_point: None,
                hover_samples: 0,
                last_hover_dispatch: None,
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
        let overlay_token = token.clone();
        main_thread(&app, move |a| -> Result<(), String> {
            if state(&a).lock().unwrap().generation != generation {
                return Err("capture retired".into());
            }
            for display in &displays {
                let label = overlay_label(display.id, &overlay_token);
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
                let id = native::overlay_identity(&w, display).ok_or("overlay identity unavailable")?;
                let s = state(&a); let mut s = s.lock().unwrap();
                let active = s.active.as_mut().filter(|active| active.token == overlay_token)
                    .ok_or("capture retired")?;
                if active.masks.values().any(|existing| *existing == id) {
                    return Err("duplicate overlay identity".into());
                }
                active.masks.insert(display.id, id);
            }
            Ok(())
        }).await??;
        let guard_app = app.clone(); let guard_token = token.clone();
        tauri::async_runtime::spawn(async move { guard_session(guard_app, guard_token).await; });
        if geometry_block.is_some() {
            finish_owned(&app, generation, None, None, None);
        } else {
            let sampler = app.clone();
            let sample_token = token.clone();
            tauri::async_runtime::spawn(async move {
                sample_overlay_pointer(sampler, sample_token).await;
            });
            let worker = app.clone();
            tauri::async_runtime::spawn(async move {
                run_session(worker, token, generation, before, after, receiver, comparison_path).await;
            });
        }
        Ok(())
    }.await;
    if let Err(e) = &result {
        stop_owned(&app, None, Some(generation)).await;
        finish_owned(&app, generation, None, None, Some(e.clone()));
    }
    result
}
fn overlay_id(w: &WebviewWindow) -> Result<u32, String> {
    require(w, true)?;
    overlay_parts(w.label()).map(|(id, _)| id).ok_or("overlay ID".into())
}
#[tauri::command]
pub fn g0_overlay_info(window: WebviewWindow) -> Result<Value, String> {
    let id = overlay_id(&window)?;
    let s = state(window.app_handle());
    let s = s.lock().unwrap();
    let active = s.active.as_ref().ok_or("retired overlay")?;
    if overlay_parts(window.label()).map(|(_, token)| token) != Some(active.token.as_str()) { return Err("retired overlay".into()); }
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
    let owner = overlay_parts(window.label()).ok_or("overlay ID")?.1.to_owned();
    let owner_for_check = owner.clone();
    let app = window.app_handle().clone();
    let valid=main_thread(&app,move|a|{let s=state(&a);let mut s=s.lock().unwrap();let Some(active)=s.active.as_mut().filter(|active| active.token == owner_for_check)else{return false};
 let Some(display)=active.frozen.displays.iter().find(|d|d.id==id)else{return false};
 let valid=width==display.bounds.width&&height==display.bounds.height&&dpr.is_finite()&&dpr>0.
  && a.get_webview_window(&overlay_label(id, &owner_for_check)).and_then(|w| native::overlay_identity(&w, display)) == active.masks.get(&id).copied()
  && active.masks.contains_key(&id);
 if !valid{active.ready.remove(&id);active.sequence.invalidate();s.view=json!({"status":"遮罩 CSS/原生坐标不一致；AX 已撤销，Esc 结束","kind":"none","rect":null});return false}
 let newly_ready = active.ready.insert(id);
 if newly_ready && active.ready.len() == active.frozen.displays.len() {
     // Force a fresh sample even when the cursor stayed still during loading.
     active.last_point = None;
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
        stop_owned(&app, Some(&owner), None).await;
        Err("overlay viewport mismatch".into())
    }
}

fn intercepts_point(app: &AppHandle, displays: &[Display], point: Point, token: &str) -> bool {
    displays
        .iter()
        .find(|display| display.bounds.contains(point))
        .is_some_and(|display| {
            app.get_webview_window(&overlay_label(display.id, token))
                .is_some_and(|window| native::overlay_receives_point(&window, display, point))
        })
}

/// Read a complete directory and remove only native windows proven to belong to
/// this session. Ordinary windows owned by this process remain as occluders.
fn verified_snapshot(app: &AppHandle, token: &str) -> Result<Snapshot, String> {
    let (displays, masks) = {
        let s = state(app); let s = s.lock().unwrap();
        let active = s.active.as_ref().filter(|a| a.token == token).ok_or("capture retired")?;
        (active.frozen.displays.clone(), active.masks.clone())
    };
    if masks.len() != displays.len() { return Err("overlay set incomplete".into()); }
    for d in &displays {
        let w = app.get_webview_window(&overlay_label(d.id, token)).ok_or("overlay missing")?;
        if native::overlay_identity(&w, d) != masks.get(&d.id).copied() {
            return Err("overlay identity/attributes changed".into());
        }
    }
    model::strip_verified_masks(native::snapshot()?, &masks, std::process::id())
}

/// Guard remains active even when AX is unavailable or the worker exits.
async fn guard_session(app: AppHandle, token: String) {
    let mut timer = tokio::time::interval(Duration::from_millis(250));
    while running(&app, &token) {
        timer.tick().await;
        let token0 = token.clone();
        let status = main_thread(&app, move |a| {
            let (displays, masks) = {
                let s = state(&a); let s = s.lock().unwrap();
                let Some(active) = s.active.as_ref().filter(|active| active.token == token0) else { return 0; };
                (active.frozen.displays.clone(), active.masks.clone())
            };
            if masks.len() != displays.len() { return 1; } // creation may still be in progress
            if !native::preflight() || native::layout().ok().as_ref() != Some(&displays)
                || displays.iter().any(|d| a.get_webview_window(&overlay_label(d.id, &token0))
                    .and_then(|w| native::overlay_identity(&w, d)) != masks.get(&d.id).copied()) {
                return -1;
            }
            let current = verified_snapshot(&a, &token0);
            if current.as_ref().err().is_some_and(|e| e.starts_with("overlay ")) { return -1; }
            let s = state(&a); let mut s = s.lock().unwrap();
            let changed = if let Some(active) = s.active.as_mut().filter(|active| active.token == token0) {
                if active.observe_geometry(current.as_ref().ok(), active.last_point) {
                    s.view = active.outline_view("窗口证据已变化，重新冻结可恢复自动吸附；可手动框选");
                    true
                } else { false }
            } else { false };
            drop(s);
            if changed { render(&a); }
            1
        }).await;
        if status != Ok(1) { if status == Ok(-1) { stop_owned(&app, Some(&token), None).await; } break; }
    }
}

/// Sampler has one main-thread operation at a time. Keep the latest hover
/// position even when the target-directory RPC is still in progress.
async fn sample_overlay_pointer(app: AppHandle, token: String) {
    let mut timer = tokio::time::interval(HOVER_SAMPLE_INTERVAL);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let token = Arc::new(token);
    while running(&app, &token) {
        timer.tick().await;
        let token = token.clone();
        let next = main_thread(&app, move |a| {
            let current = verified_snapshot(&a, &token).ok();
            let s = state(&a);
            let mut s = s.lock().unwrap();
            let Some(active) = s.active.as_mut().filter(|active| active.token == *token) else { return false; };
            if active.sequence.closed {
                return false;
            }
            if active.sender.is_none() { return false; }
            let first = active.hover_samples == 0;
            let point = native::pointer_location();
            let status = active.hover_tick(point, Instant::now, current.as_ref(),
                objc2_app_kit::NSEvent::pressedMouseButtons() != 0,
                |active| intercepts_point(&a, &active.frozen.displays, point, &active.token),
                |active, sample| active.hover_matches_cursor(sample));
            let Some((status, intercepted)) = status else { return true; };
            let sequence = active.sequence.current;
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
fn stop_allowed(current_owner: Option<&str>, generation: u64, expected: Option<&str>, expected_generation: Option<u64>) -> bool {
    expected_generation.is_none_or(|wanted| wanted == generation)
        && expected.is_none_or(|wanted| Some(wanted) == current_owner)
}
impl State {
    fn retire_owned(&mut self, expected: Option<&str>, expected_generation: Option<u64>) -> Option<(Option<String>, u64)> {
        if !stop_allowed(self.active.as_ref().map(|a| a.token.as_str()), self.generation, expected, expected_generation) { return None; }
        let owner = self.active.as_ref().map(|a| a.token.clone());
        self.generation = self.generation.checked_add(1)?;
        if let Some(mut active) = self.active.take() {
            active.sequence.invalidate();
            active.sequence.closed = true;
            if let Some(sender) = &active.sender { sender.send_replace(None); }
            self.log(json!({"event":"hover_summary","appkit_samples":active.hover_samples}));
        }
        self.frames.clear();
        let status = if self.busy { "已结束遮罩，测试收尾中" } else { "已结束遮罩" };
        self.view = json!({"status":status,"rect":null,"kind":"none"});
        Some((owner, self.generation))
    }
}
async fn stop(app: &AppHandle) { stop_owned(app, None, None).await; }
async fn stop_owned(app: &AppHandle, expected: Option<&str>, expected_generation: Option<u64>) {
    let Some((owner, stopped_generation)) = ({
        let s = state(app); let mut s = s.lock().unwrap();
        s.retire_owned(expected, expected_generation)
    }) else { return; };
    let _ = main_thread(app, move |a| {
        for (label, w) in a.webview_windows() {
            if overlay_parts(&label).is_some_and(|(_, token)| Some(token) == owner.as_deref()) {
                let _ = w.destroy();
            }
        }
        let show_main = { let s = state(&a); let s = s.lock().unwrap(); !s.quitting && s.generation == stopped_generation && s.active.is_none() };
        if show_main {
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
    let owner = overlay_parts(window.label()).map(|(_, token)| token.to_owned());
    stop_owned(window.app_handle(), owner.as_deref(), None).await;
    Ok(())
}
fn directory_event(directory: &dto::Directory, sequence: u64) -> Value {
    json!({"event":"AX_directory", "stage":"directory", "sequence":sequence,
        "status":directory.status, "directory_complete":directory.directory_complete, "complete":directory.directory_complete,
        "raw_catalog_complete":directory.raw_catalog_complete,
        "eligible_domain_complete":directory.eligible_domain_complete,
        "raw_count":directory.raw_count, "excluded_count":directory.excluded_count,
        "window_count":directory.windows.len(), "count":directory.windows.len(), "directory_revision":directory.directory_revision,
        "contract_revision":directory.contract_revision, "domain_id":directory.domain_id,
        "association_policy":directory.association_policy, "reason":directory.reason})
}
fn exclusion_gate(directory: &dto::Directory) -> bool {
    directory.excluded_count.is_some_and(|count| count > 0)
}

// Comparison can only observe the same current sample through the same opaque
// mask and stable CG evidence used by the normal path. It never publishes.
async fn comparison_current(app: &AppHandle, token: &str, sample: &Sample, target: &App,
    expected: &model::CgWindow) -> Result<bool, String> {
    let token = token.to_owned(); let sample = sample.clone();
    let target = target.clone(); let expected = expected.clone();
    main_thread(app, move |a| {
        let now = verified_snapshot(&a, &token).ok();
        let state = state(&a); let mut state = state.lock().unwrap();
        let Some(active) = current_sample_mut(state.active.as_mut(), &token, &sample) else { return false; };
        active.hover_matches_cursor(&sample) && native::preflight()
            && intercepts_point(&a, &active.frozen.displays, sample.point, &token)
            && active.frozen.displays.iter().all(|d| a.get_webview_window(&overlay_label(d.id, &token))
                .is_some_and(|w| native::overlay_verified(&w, d)))
            && native::is_same_system_finder(target.pid, &target.launch_id)
            && model::stable_window_at(&active.frozen, &active.captured, sample.point) == Some(&expected)
            && now.as_ref().is_some_and(|n| model::stable_window_at(&active.frozen, n, sample.point) == Some(&expected))
    }).await
}

// All result handling remains diagnostic-only; stale work is cancelled and reaped.
async fn comparison_sample(app: &AppHandle, token: &str, sample: &Sample, target: &App,
    cg: &model::CgWindow, directory: &dto::Directory, finder: bool, path: &std::path::Path, receiver: &watch::Receiver<Option<Sample>>) {
    let current = comparison_current(app, token, sample, target, cg).await.unwrap_or(false);
    let prepared = super::comparison::prepare(true, finder, current, target, directory, token, sample.sequence, sample.point, cg.bounds);
    let (session, args) = match prepared {
        Ok(Some(prepared)) => prepared,
        Ok(None) => return,
        Err(_) => {
            let state = state(app); let mut state = state.lock().unwrap();
            if current_sample_mut(state.active.as_mut(), token, sample).is_some() {
                state.log(json!({"event":"finder_comparison", "sequence":sample.sequence,
                    "comparison_only":true, "publish_allowed":false, "stage":"not_started", "reason":"input_unrepresentable"}));
            }
            return;
        }
    };
    let cancel = tokio_util::sync::CancellationToken::new();
    let child_cancel = cancel.clone(); let child_path = path.to_path_buf();
    let mut future = tokio::spawn(async move { super::comparison::run_child(&child_path, &args, child_cancel).await });
    let mut updates = receiver.clone();
    let mut interval = tokio::time::interval(Duration::from_millis(50));
    let outcome = loop {
        tokio::select! {
            result = &mut future => break result.unwrap_or(Err(("worker_failed", None))),
            _ = updates.changed() => { cancel.cancel(); let _ = future.await; return; }
            _ = interval.tick() => {
                if !comparison_current(app, token, sample, target, cg).await.unwrap_or(false) {
                    cancel.cancel(); let _ = future.await; return;
                }
            }
        }
    };
    if !comparison_current(app, token, sample, target, cg).await.unwrap_or(false) { return; }
    let result = outcome.and_then(|bytes| super::comparison::validate_response(&bytes, &session, sample.sequence).map_err(|e| (e, None)));
    let s = state(app); let mut s = s.lock().unwrap();
    if current_sample_mut(s.active.as_mut(), token, sample).is_none() { return; }
    match result {
        Ok(value) => s.log(json!({"event":"finder_comparison", "result":value})),
        Err((reason, report_id)) => s.log(json!({"event":"finder_comparison", "sequence":sample.sequence,
            "comparison_only":true, "publish_allowed":false, "transport":reason, "report_id":report_id})),
    }
}

async fn failure(
    app: &AppHandle,
    token: &str,
    sample: &Sample,
    stage: &str,
    reason: &str,
) -> Result<(), String> {
    let (token, sample, stage, reason) = (token.to_owned(), sample.clone(), stage.to_owned(), reason.to_owned());
    main_thread(app, move |a| {
        let now = verified_snapshot(&a, &token).ok();
        let state = state(&a);
        let mut state = state.lock().unwrap();
        let Some(active) = current_sample_mut(state.active.as_mut(), &token, &sample) else {
            return;
        };
        if !active.hover_matches_cursor(&sample)
            || !intercepts_point(&a, &active.frozen.displays, sample.point, &active.token) {
            if active.retire_pending_click(&sample) {
                let view = active.outline_view("点击已取消，可继续框选");
                state.view = view;
                state.log(json!({"event":"selection_state","source":"click","state":"cancelled", "sequence":sample.sequence,"selection_locked":false}));
                drop(state); render(&a);
            }
            return;
        }
        if !active.fallback.is_some_and(|rect| now.as_ref().is_some_and(|now|
            model::stable_visible_rect(&active.frozen, &active.captured, sample.point, rect)
                && model::stable_visible_rect(&active.frozen, now, sample.point, rect))) {
            active.fallback = None;
        }
        if !active.reject_sample(&sample) { return; }
        let locked = active.sequence.selected;
        let kind = active.selection_kind();
        let view = active.outline_view(&format!("AX 无候选：{reason}，可继续框选"));
        state.view = view;
        state.log(json!({"event":"fallback","source":if sample.click {"click"} else {"hover"},"selection_locked":locked,"selection_kind":kind,"stage":stage,"sequence":sample.sequence,"reason":reason}));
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
    generation: u64,
    frozen: Arc<Snapshot>,
    captured: Arc<Snapshot>,
    mut receiver: watch::Receiver<Option<Sample>>,
    comparison_path: Option<PathBuf>,
) {
    let path = match embedded(&app) {
        Ok(p) => p,
        Err(e) => {
            finish_owned(&app, generation, Some(&token), None, Some(e));
            return;
        }
    };
    let mut provider = match Provider::spawn(&path) {
        Ok(p) => p,
        Err(e) => {
            finish_owned(&app, generation, Some(&token), None, Some(e));
            return;
        }
    };
    state(&app).lock().unwrap().log(json!({"event":"overlay_child_started","host_pid":std::process::id(),"child_pid":provider.pid()}));
    let outcome=async{
  let handshake=provider.handshake().await?;let mut trusted=handshake["trusted"].as_bool().unwrap_or(false);
  state(&app).lock().unwrap().log(json!({"event":"overlay_handshake","result":handshake}));
  if !running(&app,&token){return Ok(())}
  let mut apps=HashMap::<u32,App>::new();
  let mut finder_pids=HashSet::<u32>::new();
  if trusted{
   let raw=provider.call("apps.list",json!({}),Duration::from_secs(2)).await?;let v=contract::parse(&raw)?;process::exact(&v["result"],&["apps"])?;
   let list=v["result"]["apps"].as_array().ok_or("apps DTO")?;if list.len()>1024{return Err("app directory limit".into())}
   for item in list{
    let m=item.as_object().ok_or("app DTO")?;if m.keys().any(|k|!["pid","launch_id","name","scope","bundle_id"].contains(&k.as_str()))||!item["name"].as_str().is_some_and(|s|s.len()<=1024)||!matches!(item["scope"].as_str(),Some("application"|"session")){return Err("app metadata DTO".into())}
    if item.get("bundle_id").is_some_and(|v|!v.as_str().is_some_and(|s|s.len()<=1024)){return Err("bundle ID DTO".into())}
    let value=json!({"pid":item["pid"],"launch_id":item["launch_id"]});contract::validate("app",&serde_json::to_vec(&value).unwrap())?;let app:App=serde_json::from_value(value).map_err(|_|"app DTO")?;if item["bundle_id"].as_str()==Some("com.apple.finder") { finder_pids.insert(app.pid); } if apps.insert(app.pid,app).is_some(){return Err("duplicate app identity".into())}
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
    let snapshot_token = token.clone();
    let now=main_thread(&app,move|a| verified_snapshot(&a,&snapshot_token)).await?;
    let a=app.clone();let token0=token.clone();let baseline=frozen.clone();
    main_thread(&app,move|_|{let opaque=baseline.displays.iter().all(|d|a.get_webview_window(&overlay_label(d.id, &token0)).is_some_and(|w|native::overlay_verified(&w,d)));
     let s=state(&a);let mut s=s.lock().unwrap();
     if let Some(active)=s.active.as_mut(){
      let geometry_valid = now.as_ref().is_ok_and(|snapshot| {
       snapshot.complete && snapshot.displays == baseline.displays
        && (!active.sequence.has_ax_outline() || active.last_point.is_some_and(|point| {
         model::stable_window_at(&baseline, snapshot, point).is_some()
          && intercepts_point(&a, &baseline.displays, point, &token0)
        }))
      });
      if active.token==token0 && (!trusted || !opaque || !native::preflight() || !geometry_valid) {
       let may_show_window = opaque && active.last_point.is_some_and(|point| {
        active.hover_matches_cursor(&Sample { sequence: active.sequence.current, point, click: false })
         && intercepts_point(&a, &baseline.displays, point, &token0)
       });
       active.invalidate_ax();
       active.fallback = None;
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
   if !trusted{failure(&app, &token, &sample, "permission", "权限不可用；不请求授权").await?;continue}
   let snapshot_token = token.clone();
   let current=main_thread(&app,move|a| verified_snapshot(&a,&snapshot_token)).await??;
   if !current.complete {
    let reasons = current.cg_diagnostics.keys().map(String::as_str).collect::<Vec<_>>().join(", ");
    failure(&app, &token, &sample, "cg_directory", &format!("CG 目录不完整 ({reasons})")).await?;
    continue;
   }
   if let Err(reason) = model::stable_window_at_reason(&frozen, &captured, sample.point) {
    failure(&app, &token, &sample, "freeze_geometry", reason).await?;
    continue;
   }
   let cg=match model::stable_window_at_reason(&frozen,&current,sample.point) { Ok(cg) => cg, Err(reason) => {
    failure(&app, &token, &sample, "current_geometry", reason).await?;continue
   }};
   if cg.pid == std::process::id() { failure(&app, &token, &sample, "target_identity", "宿主窗口仅作为遮挡物").await?; continue; }
   let Some(target)=apps.get(&cg.pid).filter(|a|cg.launch_id.as_deref()==Some(a.launch_id.as_str())).cloned()else{failure(&app, &token, &sample, "target_identity", "进程启动身份不可确认").await?;continue};
   if cache.as_ref().is_some_and(|(app,_,_)|app!=&target){if let Some((_,root,_))=cache.take(){let _=provider.call("session.close",json!({"session_id":root.session_id}),Duration::from_secs(1)).await;}}
   if cache.is_none(){
    let open=provider.call("tree.open",json!({"app":target}),Duration::from_secs(3)).await;
    let raw=match open{Ok(v)=>v,Err(e)=>{failure(&app, &token, &sample, "tree_open", &e).await?;if e=="rpc:permission_denied"{trusted=false;}continue}};
    let open=contract::parse(&raw)?;process::exact(&open["result"],&["session_id","generation","root_ref"])?;
    let reference=contract::validate("ref",&serde_json::to_vec(&open["result"]["root_ref"]).unwrap())?;let root:Reference=serde_json::from_value(reference).map_err(|_|"root DTO")?;
    if open["result"]["session_id"]!=root.session_id||open["result"]["generation"].as_u64()!=Some(root.generation){return Err("root identity mismatch".into())}
    let raw=provider.call("screenshot.windows",json!({"session_id":root.session_id,"generation":root.generation,"expected_contract_revision":"g0-candidate-2","expected_domain_id":"axwindow_rooted_v1","expected_association_policy":"reject_if_exclusions_v1"}),Duration::from_millis(2500)).await;
    let directory=raw.and_then(|v|dto::directory(&v,&target,&root));
    match directory{Ok(d)if d.directory_complete=>{state(&app).lock().unwrap().log(directory_event(&d,sample.sequence));cache=Some((target.clone(),root,d));},other=>{
     let message=match other{Ok(d)=>{state(&app).lock().unwrap().log(directory_event(&d,sample.sequence));format!("AX directory {} / {}",d.status,d.reason.unwrap_or_default())},Err(e)=>e};
     state(&app).lock().unwrap().log(json!({"event":"AX_directory_rejected","stage":"directory_failure","sequence":sample.sequence,"reason":message}));
     failure(&app, &token, &sample, "directory_failure", &message).await?;let _=provider.call("session.close",json!({"session_id":root.session_id}),Duration::from_secs(1)).await;continue
    }}
   }
   let (_, _, directory) = cache.as_ref().unwrap();
   if exclusion_gate(directory) {
    if let Some(path) = comparison_path.as_deref() {
     comparison_sample(&app, &token, &sample, &target, cg, directory, finder_pids.contains(&target.pid), path, &receiver).await;
    }
    state(&app).lock().unwrap().log(json!({"event":"window_association_rejected", "stage":"excluded_identity_gate",
     "sequence":sample.sequence, "excluded_count":directory.excluded_count,
     "reason":"excluded_identity_unresolved"}));
    failure(&app, &token, &sample, "excluded_identity_gate", "排除条目身份无法关联").await?;
    continue;
   }
   let window = match model::associate(directory, &frozen, sample.point) {
    Ok(window) => window.clone(),
    Err(reason) => {
     let windows: Vec<_> = directory.windows.iter().take(12)
      .map(|window| json!({"bounds":window.bounds,"minimized":window.minimized})).collect();
     state(&app).lock().unwrap().log(json!({
      "event":"window_association_rejected","stage":"window_association","sequence":sample.sequence,"app":target,
      "reason":reason,"cg_bounds":cg.bounds,"ax_window_count":directory.windows.len(),"ax_windows":windows
     }));
     failure(&app, &token, &sample, "window_association", &reason).await?;
     continue;
    }
   };
   let (token_at_probe, sample_at_probe) = (token.clone(), sample.clone());
   let cursor_check = main_thread(&app, move |a| {
    let s = state(&a);
    let mut s = s.lock().unwrap();
    let Some(active) = current_sample_mut(s.active.as_mut(), &token_at_probe, &sample_at_probe)
     else { return WorkerCursor::Rejected };
    if !intercepts_point(&a, &active.frozen.displays, sample_at_probe.point, &active.token) {
     return WorkerCursor::Rejected;
    }
    let check = active.check_worker_cursor(&sample_at_probe, native::pointer_location(),
     objc2_app_kit::NSEvent::pressedMouseButtons() != 0, native::preflight);
    if check == WorkerCursor::DisplacedHover {
     s.view = active.outline_view("光标已移动，等待下一次采样");
     drop(s); render(&a);
    }
    check
   }).await?;
   if cursor_check == WorkerCursor::DisplacedHover { continue; }
   if cursor_check == WorkerCursor::Rejected { failure(&app, &token, &sample, "sample_retired", "悬停已变化或遮罩不再拦截").await?; continue; }
   let tag=format!("g0/{}/{}/layout-1",&token[..12],sample.sequence);let request=dto::request(&tag,&target,&window,directory.directory_revision.unwrap(),sample.point,vec![std::process::id(),provider.pid()]);
   let started=Instant::now();let raw=provider.call("screenshot.probe",request["params"].clone(),Duration::from_millis(650)).await;
   let probe=raw.and_then(|v|dto::probe(&v,&request));
   let evidence=match probe{Ok(p)=>p,Err(e)=>{failure(&app, &token, &sample, "probe_rpc", &e).await?;if e=="rpc:permission_denied"{trusted=false;}if !e.starts_with("rpc:"){return Err(e)}continue}};
   state(&app).lock().unwrap().log(json!({"event":"probe_result","source":if sample.click {"click"} else {"hover"},"request_sequence":sample.sequence,"point":sample.point,"geometry":evidence}));
   if evidence.status!="candidate"{failure(&app, &token, &sample, "probe_result", evidence.reason.as_deref().unwrap_or("no_candidate")).await?;
    if matches!(evidence.reason.as_deref(),Some("directory_changed"|"directory_unreadable"|"directory_baseline_missing"|"directory_revision_mismatch")){if let Some((_,root,_))=cache.take(){let _=provider.call("session.close",json!({"session_id":root.session_id}),Duration::from_secs(1)).await;}}continue
   }
   let directory = directory.clone();
   let permission = provider.call("permission.status", json!({}), Duration::from_millis(650)).await
    .and_then(|raw| contract::parse(&raw));
   let permission_ok = permission.as_ref().is_ok_and(|v| process::exact(&v["result"], &["trusted"]).is_ok() && v["result"]["trusted"] == true);
   if !permission_ok {
    trusted = false;
    if let Some((_,root,_))=cache.take(){let _=provider.call("session.close",json!({"session_id":root.session_id}),Duration::from_secs(1)).await;}
    failure(&app, &token, &sample, "permission_recheck", "AX 权限已失效或无法验证").await?;
    continue;
   }
   let token0=token.clone();let baseline=frozen.clone();let target0=target.clone();let a=app.clone();
   main_thread(&app,move|_|{
    let current = verified_snapshot(&a, &token0);
    let opaque = baseline.displays.iter().all(|d| {
     a.get_webview_window(&overlay_label(d.id, &token0)).is_some_and(|w| native::overlay_verified(&w, d))
    }) && intercepts_point(&a, &baseline.displays, sample.point, &token0);
    let mut accepted=false;let reason;
    {let s=state(&a);let mut s=s.lock().unwrap();if let Some(active)=current_sample_mut(s.active.as_mut(), &token0, &sample){
     let can_show_outline = opaque;
     let cg_valid = current.as_ref().is_ok_and(|now| {
       evidence.clipped_bounds.is_some_and(|rect| model::publication_is_valid(
        &directory, &baseline, &active.captured, now, sample.point, rect))
      });
     reason = if !can_show_outline { "overlay_or_cursor" }
      else if !native::preflight() { "screen_permission" }
      else if started.elapsed() > Duration::from_millis(650) { "deadline" }
      else if !cg_valid { "cg_publication" }
      else if native::launch_id(target0.pid).as_deref() != Some(target0.launch_id.as_str()) { "process_identity" }
      else { "accepted" };
     let valid = reason == "accepted";
     match active.check_worker_cursor(&sample, native::pointer_location(),
      objc2_app_kit::NSEvent::pressedMouseButtons() != 0, || valid) {
      WorkerCursor::Current => {}
      WorkerCursor::DisplacedHover => {
       s.view = active.outline_view("光标已移动，等待下一次采样");
       drop(s); render(&a); return;
      }
      WorkerCursor::Rejected => {
       if active.retire_pending_click(&sample) {
        s.view = active.outline_view("点击已取消，可继续框选");
        s.log(json!({"event":"selection_state","source":"click","state":"cancelled","sequence":sample.sequence,"selection_locked":false}));
        drop(s); render(&a);
       }
       return;
      }
     }
     if valid{accepted=active.publish_sample(&sample,evidence.clipped_bounds.unwrap());}
     if !accepted && !can_show_outline { active.retire_pending_click(&sample); }
     if !accepted && !active.fallback.is_some_and(|rect| current.as_ref().is_ok_and(|now|
      model::stable_visible_rect(&baseline, &active.captured, sample.point, rect)
       && model::stable_visible_rect(&baseline, now, sample.point, rect))) { active.fallback = None; }
     let view = if accepted {
      let mut view = active.outline_view("AX 候选：仅 API 命中及窗口归属，g0_pending");
      view["request_sequence"] = json!(sample.sequence); Some(view)
     } else if can_show_outline && active.reject_sample(&sample) {
      Some(active.outline_view("AX 候选未通过复核，可继续框选"))
     } else if !can_show_outline { Some(active.outline_view("点击已取消，可继续框选")) } else { None };
     let locked = active.sequence.selected;
     let kind = active.selection_kind();
     if let Some(view) = view { s.view = view; }
     s.log(json!({"event":"publication","source":if sample.click {"click"} else {"hover"},"selection_locked":locked,"selection_kind":kind,"stage":"publication","sequence":sample.sequence,"accepted":accepted,"opaque_intercepting":opaque,"decision":reason,"association":if accepted{"unique_geometry"}else{"unverified"},"frozen_frame_atomic":false}));
    }}render(&a);
   }).await?;
  }
  if let Some((_,root,_))=cache{let _=provider.call("session.close",json!({"session_id":root.session_id}),Duration::from_secs(1)).await;}Ok::<(),String>(())
 }.await;
    let exit = provider.shutdown().await;
    finish_owned(&app, generation, Some(&token), Some(exit), outcome.err());
}

thread_local! {static ESC_MONITOR:std::cell::RefCell<Option<objc2::rc::Retained<objc2::runtime::AnyObject>>>=const{std::cell::RefCell::new(None)};}
fn install_escape(app: &AppHandle) -> bool {
    use objc2_app_kit::{NSEvent, NSEventMask, NSEventType};
    let app = app.clone();
    let block = block2::RcBlock::new(move |event: std::ptr::NonNull<NSEvent>| -> *mut NSEvent {
        let e = unsafe { event.as_ref() };
        let kind = e.r#type();
        let event_window = objc2::MainThreadMarker::new().and_then(|main| e.window(main));
        let mut cancel: Option<String> = None;
        let origin = {
            let s = state(&app); let s = s.lock().unwrap();
            s.active.as_ref().and_then(|active| event_window.as_ref().and_then(|native_event_window| {
                active.masks.iter().find_map(|(display, id)| {
                    (u32::try_from(e.windowNumber()).ok() == Some(*id)
                        && app.get_webview_window(&overlay_label(*display, &active.token))
                            .and_then(|w| w.ns_window().ok())
                            .is_some_and(|raw| std::ptr::eq(raw.cast::<objc2_app_kit::NSWindow>(), &**native_event_window)))
                        .then(|| (active.token.clone(), *id, active.frozen.displays.clone(), active.masks.clone()))
                })
            }))
        };
        if let Some((owner, native_id, displays, masks)) = origin {
            if kind == NSEventType::KeyDown && e.keyCode() == 53 {
                let s = state(&app); let mut s = s.lock().unwrap();
                if let Some(active) = s.active.as_mut().filter(|active| active.token == owner) {
                    active.sequence.invalidate(); active.sequence.closed = true; active.pending_click = None;
                    if let Some(sender) = &active.sender { sender.send_replace(None); }
                    cancel = Some(owner.clone());
                }
            } else if matches!(kind, NSEventType::LeftMouseDown | NSEventType::LeftMouseDragged | NSEventType::LeftMouseUp) {
                let ready = { let s = state(&app); let s = s.lock().unwrap();
                    s.active.as_ref().is_some_and(|active| active.token == owner && active.ready.len() == displays.len()) };
                if !ready { return event.as_ptr(); }
                let overlays_valid = native::preflight() && native::layout().ok().as_ref() == Some(&displays)
                    && masks.len() == displays.len() && displays.iter().all(|d|
                        app.get_webview_window(&overlay_label(d.id, &owner))
                            .and_then(|window| native::overlay_identity(&window, d)) == masks.get(&d.id).copied());
                if !overlays_valid {
                    cancel = Some(owner.clone());
                } else {
                    let point = native::event_point(e);
                    let intercepted = point.is_some_and(|point| intercepts_point(&app, &displays, point, &owner));
                    let snapshot = if intercepted && (kind == NSEventType::LeftMouseDown || kind == NSEventType::LeftMouseUp) {
                        Some(verified_snapshot(&app, &owner))
                    } else { None };
                    if snapshot.as_ref().and_then(|value| value.as_ref().err()).is_some_and(|error| error.starts_with("overlay ")) {
                        cancel = Some(owner.clone());
                    } else {
                    let current = snapshot.and_then(Result::ok);
                    let s = state(&app); let mut s = s.lock().unwrap();
                    if let Some(active) = s.active.as_mut().filter(|active| active.token == owner && active.masks.values().any(|id| *id == native_id)) {
                        let mut source = "native";
                        let mut outcome = "ignored";
                        if !intercepted {
                            active.cancel_gesture(); outcome = "cancelled";
                        } else if let Some(point) = point {
                            if kind == NSEventType::LeftMouseDown {
                                if active.native_down(point, native_id, current.as_ref()) { outcome = "down"; }
                            } else if kind == NSEventType::LeftMouseDragged {
                                if active.native_drag(point, native_id) { source = "drag"; outcome = "dragging"; }
                            } else if kind == NSEventType::LeftMouseUp {
                                let was_drag = active.drag_moved || active.anchor.is_some_and(|start|
                                    (start.x-point.x).abs() > 2. || (start.y-point.y).abs() > 2.);
                                let pending = active.native_up(point, native_id, current.as_ref());
                                source = if was_drag { "drag" } else { "click" };
                                outcome = if pending.is_some() { "pending" } else if active.sequence.selected { "locked" } else { "no_selection" };
                            }
                        }
                        let locked = active.sequence.selected;
                        let sequence = active.sequence.current;
                        s.view = active.outline_view(if outcome == "pending" { "正在确认点击" } else { "截图选区" });
                        if kind != NSEventType::LeftMouseDragged {
                            s.log(json!({"event":"selection_state", "source":source, "state":outcome,
                                "sequence":sequence, "selection_locked":locked}));
                        }
                    }
                    drop(s); render(&app);
                    }
                }
            }
        }
        if let Some(owner) = cancel {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                stop_owned(&app, Some(&owner), None).await;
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
                busy_generation: 0,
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
                    let owner = overlay_parts(w.label()).map(|(_, token)| token.to_owned());
                    tauri::async_runtime::spawn(async move {
                        if let Some(owner) = owner { stop_owned(&app, Some(&owner), None).await; }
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
    fn native_fixture() -> (Active, Snapshot, watch::Receiver<Option<Sample>>) {
        use super::super::model::CgWindow;
        let bounds = Rect { x: 0., y: 0., width: 100., height: 100. };
        let display = Display { id: 1, bounds, pixel_width: 100, pixel_height: 100, rotation: 0. };
        let snapshot = Snapshot { complete: true, displays: vec![display], windows: vec![CgWindow {
            id: 42, pid: 19, launch_id: Some("p19".into()), bounds, layer: 0, onscreen: true, alpha: 1.
        }], cg_diagnostics: Default::default() };
        let frozen = Arc::new(snapshot.clone()); let (sender, receiver) = watch::channel(None);
        let active = Active { token: "session".into(), frozen: frozen.clone(), captured: frozen,
            sequence: Sequence::default(), sender: Some(sender), ready: HashSet::from([1]), masks: HashMap::from([(1,7)]), manual_only: false,
            anchor: None, gesture_owner: None, pending_click: None, drag_moved: false, fallback: None, selection: None,
            selection_is_manual: false, selection_is_ax: false, last_point: None, hover_samples: 0, last_hover_dispatch: None, pending_hover: None, pending_down: None };
        (active, snapshot, receiver)
    }
    #[test]
    fn native_release_click_is_owned_and_remains_locked_when_cursor_moves() {
        let (mut active, snapshot, _receiver) = native_fixture();
        let point = Point { x: 10.25, y: 20.75 }; let moved = Point { x: 900., y: 500. };
        let old_hover = Sample { sequence: active.sequence.start_hover().unwrap(), point, click: false };
        assert!(active.native_down(point, 7, Some(&snapshot)));
        let click = active.native_up(point, 7, Some(&snapshot)).unwrap();
        assert_eq!(click.point, point); assert!(click.click);
        assert!(!active.hover_sampling_allowed());
        assert!(active.sample_matches(&click, moved, false));
        let rect = Rect { x: 5., y: 15., width: 20., height: 22. };
        assert!(active.publish_sample(&click, rect));
        assert_eq!(active.selection_kind(), "ax_locked");
        assert_eq!(active.outline_view("locked")["kind"], "ax_locked");
        assert_eq!(active.selection, Some(rect)); assert!(!active.hover_sampling_allowed());
        assert!(current_sample_mut(Some(&mut active), "session", &old_hover).is_none());
        assert!(!active.publish_sample(&old_hover, rect)); assert_eq!(active.selection, Some(rect));
        assert!(!active.observe_geometry(Some(&snapshot), active.last_point));
        assert_eq!(active.selection, Some(rect));
        active.invalidate_ax();
        assert!(active.selection.is_none()); assert_eq!(active.selection_kind(), "none");
    }
    #[test]
    fn native_drag_new_press_and_close_retire_pending_clicks() {
        let (mut active, snapshot, _receiver) = native_fixture(); let p = Point { x: 10., y: 10. };
        assert!(active.native_down(p, 7, Some(&snapshot)));
        let old = active.native_up(p, 7, Some(&snapshot)).unwrap();
        assert!(active.native_down(p, 7, Some(&snapshot)));
        assert!(!active.publish_sample(&old, Rect { x: 1., y: 1., width: 20., height: 20. }));
        assert!(active.native_drag(Point { x: 40., y: 40. }, 7));
        assert!(active.native_up(Point { x: 40., y: 40. }, 7, Some(&snapshot)).is_none());
        assert_eq!(active.selection_kind(), "free_selection");
        active.invalidate_ax(); assert_eq!(active.selection_kind(), "free_selection");
        assert!(active.native_down(p, 7, Some(&snapshot)));
        let pending = active.native_up(p, 7, Some(&snapshot)).unwrap();
        active.sequence.invalidate(); active.sequence.closed = true; active.pending_click = None;
        assert!(!active.publish_sample(&pending, Rect { x: 1., y: 1., width: 20., height: 20. }));
    }
    #[test]
    fn native_cross_display_drag_respects_capture_union() {
        let (mut active, mut snapshot, _receiver) = native_fixture();
        let mut second = snapshot.displays[0].clone(); second.id = 2; second.bounds.x = 100.;
        snapshot.displays.push(second.clone());
        active.frozen = Arc::new(snapshot.clone()); active.captured = Arc::new(snapshot.clone()); active.ready.insert(2); active.masks.insert(2, 8);
        let start = Point { x: 10., y: 10. }; let end = Point { x: 150., y: 40. };
        assert!(active.native_down(start, 7, Some(&snapshot)));
        assert!(active.native_drag(end, 7)); assert!(active.native_up(end, 7, Some(&snapshot)).is_none());
        assert_eq!(active.selection_kind(), "free_selection"); assert!(active.selection.is_some());
        snapshot.displays[1].bounds.x = 120.;
        active.frozen = Arc::new(snapshot.clone()); active.captured = Arc::new(snapshot.clone());
        assert!(active.native_down(start, 7, Some(&snapshot)));
        assert!(active.native_drag(end, 7)); assert!(active.native_up(end, 7, Some(&snapshot)).is_none());
        assert!(active.selection.is_none()); assert_eq!(active.selection_kind(), "none");
    }
    #[test]
    fn fresh_window_fallback_is_a_distinct_locked_state() {
        let (mut active, snapshot, _receiver) = native_fixture(); let point = Point { x: 10., y: 10. };
        active.sender = None;
        assert!(active.native_down(point, 7, Some(&snapshot)));
        assert!(active.native_up(point, 7, Some(&snapshot)).is_none());
        assert_eq!(active.selection_kind(), "window_locked");
        assert_eq!(active.outline_view("window")["kind"], "window_locked");
    }

    #[test]
    fn early_input_and_other_buttons_do_not_strand_or_cancel_new_click() {
        let (mut active, snapshot, _receiver) = native_fixture(); let p = Point { x: 10., y: 10. };
        active.ready.clear();
        assert!(!active.native_down(p, 7, Some(&snapshot)));
        assert!(active.native_up(p, 7, Some(&snapshot)).is_none());
        assert!(active.pending_click.is_none()); active.ready.insert(1);
        assert!(active.hover_sampling_allowed());
        assert!(active.native_down(p, 7, Some(&snapshot)));
        let held = active.native_up(p, 7, Some(&snapshot)).unwrap();
        assert!(!active.sample_matches(&held, p, true));
        assert!(active.retire_pending_click(&held)); assert!(active.hover_sampling_allowed());
        assert!(active.native_down(p, 7, Some(&snapshot)));
        let newer = active.native_up(p, 7, Some(&snapshot)).unwrap();
        assert!(!active.retire_pending_click(&held));
        assert!(active.sample_matches(&newer, Point { x: 999., y: 999. }, false));
        assert!(active.publish_sample(&newer, Rect { x: 5., y: 5., width: 20., height: 20. }));
    }
    #[test]
    fn native_release_from_different_gesture_owner_cancels() {
        let (mut active, snapshot, _receiver) = native_fixture(); let p = Point { x: 10., y: 10. };
        assert!(active.native_down(p, 7, Some(&snapshot)));
        assert!(active.native_up(p, 8, Some(&snapshot)).is_none());
        assert!(active.pending_click.is_none()); assert!(active.selection.is_none());
        assert!(active.hover_sampling_allowed());
    }

    #[test]
    fn replay_hover_dispatch_through_sampler() {
        fn replay(xs: &[u32]) -> Vec<(usize, u32)> {
            let (mut active, snapshot, mut rx) = native_fixture();
            let start = Instant::now();
            let mut sent = Vec::new();
            for (i, &x) in xs.iter().enumerate() {
                let point = Point { x: f64::from(x), y: 10. };
                let elapsed_ms = 50 * i;
                active.hover_tick(point, || start + Duration::from_millis(elapsed_ms as u64), Some(&snapshot), false,
                    |_| true, |active, sample| active.sample_matches(sample, point, false));
                if rx.has_changed().unwrap() {
                    let sample = rx.borrow_and_update().clone().unwrap();
                    assert_eq!(sample.point, point);
                    sent.push((elapsed_ms, x));
                }
            }
            sent
        }
        let stationary = replay(&[10; 12]);
        let moving = replay(&(10..20).collect::<Vec<_>>());
        let stopped = replay(&[10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 19, 19, 19]);
        println!("synth dispatch (ms, x): stationary={stationary:?} moving={moving:?} stopped={stopped:?}");
        let tail = replay(&[10, 11, 12, 12, 12, 12]);
        println!("synth tail: {tail:?}");
        assert_eq!(tail, [(0, 10), (150, 12)]);
        assert_eq!(stationary, [(0, 10)]);
        assert_eq!(moving, [(0, 10), (150, 13), (300, 16), (450, 19)]);
        assert_eq!(stopped, moving);
    }

    #[test]
    fn moving_inside_parent_retires_old_probe_and_dispatches_latest_child_point() {
        let (mut active, snapshot, mut rx) = native_fixture();
        let start = Instant::now();
        let tick = |active: &mut Active, x: f64, ms: u64| {
            let point = Point { x, y: 10. };
            active.hover_tick(point, || start + Duration::from_millis(ms), Some(&snapshot), false,
                |_| true, |active, sample| active.sample_matches(sample, point, false));
        };
        tick(&mut active, 10., 0);
        let first = rx.borrow_and_update().clone().unwrap();
        let parent = Rect { x: 0., y: 0., width: 80., height: 40. };
        assert!(active.publish_sample(&first, parent));
        tick(&mut active, 20., 50);
        assert_eq!(active.sequence.hover_outline(active.fallback), (Some(parent), "ax_candidate"));
        assert!(active.sequence.ax.is_none());
        assert!(!active.publish_sample(&first, parent));
        assert!(!rx.has_changed().unwrap());

        // Leave the worker on the first request across two dispatch opportunities.
        tick(&mut active, 30., 150);
        tick(&mut active, 40., 300);
        let latest = rx.borrow_and_update().clone().unwrap();
        assert_eq!(latest.point, Point { x: 40., y: 10. });
        let child = Rect { x: 39., y: 8., width: 5., height: 5. };
        assert!(active.publish_sample(&latest, child));
        assert_eq!(active.sequence.hover_outline(active.fallback), (Some(child), "ax_candidate"));
        assert!(active.native_down(latest.point, 7, Some(&snapshot)));
        let click = active.native_up(latest.point, 7, Some(&snapshot)).unwrap();
        assert!(click.click && click.sequence > latest.sequence);
        assert_eq!(rx.borrow_and_update().as_ref().unwrap().sequence, click.sequence);
        tick(&mut active, 50., 450);
        assert!(!rx.has_changed().unwrap());
        assert!(!active.publish_sample(&latest, child));
    }

    #[test]
    fn replay_dispatched_hover_returning_between_sampler_ticks() {
        let (mut active, snapshot, mut rx) = native_fixture();
        let start = Instant::now();
        let p = Point { x: 10., y: 10. };
        let q = Point { x: 20., y: 10. };
        let tick_p = |active: &mut Active, ms: u64| {
            active.hover_tick(p, || start + Duration::from_millis(ms), Some(&snapshot), false,
                |_| true, |active, sample| active.sample_matches(sample, p, false));
        };
        tick_p(&mut active, 0);
        let old = rx.borrow_and_update().clone().unwrap();
        assert!(active.pending_hover.is_none());
        // Worker sees Q while the sampler only ever sees P.
        assert_eq!(active.check_worker_cursor(&old, q, false, || true), WorkerCursor::DisplacedHover);
        assert!(current_sample_mut(Some(&mut active), "session", &old).is_none());
        let rect = Rect { x: 5., y: 5., width: 20., height: 20. };
        assert!(!active.publish_sample(&old, rect));
        for ms in [50, 100] {
            tick_p(&mut active, ms);
            assert!(!rx.has_changed().unwrap());
        }
        tick_p(&mut active, 150);
        assert!(rx.has_changed().unwrap());
        let fresh = rx.borrow_and_update().clone().unwrap();
        assert_eq!(fresh.point, p);
        assert!(fresh.sequence > old.sequence);
        assert_eq!(active.check_worker_cursor(&old, q, false, || true), WorkerCursor::Rejected);
        assert!(!active.reject_sample(&old));
        assert_eq!(active.check_worker_cursor(&fresh, p, false, || true), WorkerCursor::Current);
        assert!(active.publish_sample(&fresh, rect));
        for ms in [200, 250, 300] {
            tick_p(&mut active, ms);
            assert!(!rx.has_changed().unwrap());
        }
    }

    #[test]
    fn publication_after_cursor_excursion_requires_new_evidence_even_after_cooldown() {
        let (mut active, snapshot, mut rx) = native_fixture();
        let start = Instant::now();
        let p = Point { x: 10., y: 10. };
        let q = Point { x: 12., y: 10. };
        let tick = |active: &mut Active, ms| {
            active.hover_tick(p, || start + Duration::from_millis(ms), Some(&snapshot), false,
                |_| true, |active, sample| active.sample_matches(sample, p, false));
        };
        tick(&mut active, 0);
        let old = rx.borrow_and_update().clone().unwrap();
        assert_eq!(active.check_worker_cursor(&old, p, false, || true), WorkerCursor::Current);
        for ms in [50, 100, 150] {
            tick(&mut active, ms);
            assert!(!rx.has_changed().unwrap());
        }
        // The candidate is ready for publication after the 150 ms cooldown.
        assert_eq!(active.check_worker_cursor(&old, q, false, || true), WorkerCursor::DisplacedHover);
        assert!(!active.publish_sample(&old, snapshot.windows[0].bounds));
        tick(&mut active, 200);
        let fresh = rx.borrow_and_update().clone().unwrap();
        assert_eq!(fresh.point, p);
        assert!(fresh.sequence > old.sequence);
        assert!(active.sequence.ax.is_none());
        assert!(!active.reject_sample(&old));
        assert!(active.publish_sample(&fresh, snapshot.windows[0].bounds));
    }

    #[test]
    fn worker_displacement_cannot_rearm_on_other_rejections_or_input_owners() {
        let (mut active, snapshot, mut rx) = native_fixture();
        let start = Instant::now();
        let p = Point { x: 10., y: 10. };
        let q = Point { x: 11., y: 10. };
        let tick = |active: &mut Active, ms| {
            active.hover_tick(p, || start + Duration::from_millis(ms), Some(&snapshot), false,
                |_| true, |active, sample| active.sample_matches(sample, p, false));
        };
        tick(&mut active, 0);
        let sample = rx.borrow_and_update().clone().unwrap();
        assert_eq!(active.check_worker_cursor(&sample, q, true, || true), WorkerCursor::Rejected);
        assert_eq!(active.check_worker_cursor(&sample, q, false, || false), WorkerCursor::Rejected);
        active.ready.clear();
        assert_eq!(active.check_worker_cursor(&sample, q, false, || true), WorkerCursor::Rejected);
        active.ready.insert(1);
        assert_eq!(active.last_point, Some(p));
        assert!(active.reject_sample(&sample));
        tick(&mut active, 150);
        assert!(!rx.has_changed().unwrap());

        assert!(active.native_down(p, 7, Some(&snapshot)));
        assert_eq!(active.check_worker_cursor(&sample, q, false, || true), WorkerCursor::Rejected);
        let click = active.native_up(p, 7, Some(&snapshot)).unwrap();
        rx.borrow_and_update();
        assert_eq!(active.check_worker_cursor(&click, q, false, || true), WorkerCursor::Current);
        tick(&mut active, 300);
        assert!(!rx.has_changed().unwrap());
        active.sequence.closed = true;
        assert_eq!(active.check_worker_cursor(&click, q, false, || true), WorkerCursor::Rejected);
        assert_eq!(active.last_point, Some(p));
    }

    #[test]
    fn slow_admission_cannot_bunch_hover_dispatches() {
        let (mut active, snapshot, mut rx) = native_fixture();
        let start = Instant::now();
        let elapsed = std::cell::Cell::new(0);
        let tick = |active: &mut Active, x: f64, mask_cost: u64| {
            let point = Point { x, y: 10. };
            active.hover_tick(point, || start + Duration::from_millis(elapsed.get()), Some(&snapshot), false,
                |_| { elapsed.set(elapsed.get() + mask_cost); true },
                |active, sample| active.sample_matches(sample, point, false));
        };
        tick(&mut active, 10., 200);
        assert_eq!(rx.borrow_and_update().as_ref().unwrap().point.x, 10.);
        elapsed.set(250);
        tick(&mut active, 11., 0);
        assert!(!rx.has_changed().unwrap());
        elapsed.set(350);
        tick(&mut active, 11., 0);
        assert_eq!(rx.borrow_and_update().as_ref().unwrap().point.x, 11.);
    }

    #[test]
    fn hover_dispatch_requires_current_cursor_and_intercepting_mask() {
        let (mut active, snapshot, mut rx) = native_fixture();
        let start = Instant::now();
        let tick = |active: &mut Active, x: f64, ms: u64, mask: bool, cursor: f64| {
            let point = Point { x, y: 10. };
            active.hover_tick(point, || start + Duration::from_millis(ms), Some(&snapshot), false,
                |_| mask, |active, sample| active.sample_matches(sample, Point { x: cursor, y: 10. }, false));
        };
        tick(&mut active, 10., 0, true, 11.);
        assert!(!rx.has_changed().unwrap());
        tick(&mut active, 10., 50, true, 10.);
        assert!(rx.has_changed().unwrap());
        rx.borrow_and_update();
        tick(&mut active, 11., 100, true, 11.);
        tick(&mut active, 11., 200, false, 11.);
        assert!(!rx.has_changed().unwrap());
        assert!(active.pending_hover.is_none() && active.fallback.is_none());
    }
    #[test]
    fn only_exact_local_g0_pages_are_privileged() {
        let u = |s| url::Url::parse(s).unwrap();
        assert!(allowed("main", &u("tauri://localhost/g0.html"), false));
        assert!(allowed(
            "g0-overlay-1-0123456789abcdef0123456789abcdef0123456789abcdef",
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
    fn production_auto_retirement_clears_old_click_and_preserves_manual_frame() {
        let bounds = Rect { x: 0., y: 0., width: 100., height: 100. };
        let frozen = Arc::new(Snapshot { complete: true, displays: vec![Display { id: 1, bounds, pixel_width: 100, pixel_height: 100, rotation: 0. }], windows: vec![], cg_diagnostics: Default::default() });
        let (sender, mut receiver) = watch::channel(None);
        let mut active = Active { token: "session".into(), frozen: frozen.clone(), captured: frozen,
            sequence: Sequence::default(), sender: Some(sender), ready: HashSet::from([1]), masks: HashMap::from([(1, 7)]), manual_only: false,
            anchor: None, gesture_owner: None, pending_click: None, drag_moved: false, fallback: Some(bounds), selection: None, selection_is_manual: false, selection_is_ax: false, last_point: None,
            hover_samples: 0, last_hover_dispatch: None, pending_hover: None, pending_down: Some(bounds) };
        let old = active.sequence.start_hover().unwrap();
        assert!(active.sequence.publish(old, bounds));
        active.disable_auto();
        assert!(active.manual_only && active.sender.is_none() && active.pending_down.is_none() && active.fallback.is_none());
        assert!(!active.sequence.publish(old, bounds));
        assert!(receiver.borrow_and_update().is_none());
        assert!(receiver.has_changed().is_err());
        assert!(model::captured_rect(&active.frozen, drag_rect(Point { x: 5., y: 5. }, Point { x: 20., y: 20. })));
        active.selection = Some(bounds); active.selection_is_manual = true; active.sequence.selected = true;
        active.disable_auto();
        assert_eq!(active.selection, Some(bounds)); assert!(active.sequence.selected);
    }

    #[test]
    fn injected_guard_ignores_unrelated_windows_and_fast_cross_window_click_resamples() {
        use super::super::model::CgWindow;
        let display = Rect { x: 0., y: 0., width: 400., height: 200. };
        let a = Rect { x: 0., y: 0., width: 100., height: 100. };
        let b = Rect { x: 200., y: 0., width: 100., height: 100. };
        let window = |id, pid, bounds| CgWindow { id, pid, launch_id: Some(format!("launch-{pid}")), bounds, layer: 0, onscreen: true, alpha: 1. };
        let baseline = Arc::new(Snapshot { complete: true, displays: vec![Display { id: 1, bounds: display, pixel_width: 400, pixel_height: 200, rotation: 0. }],
            windows: vec![window(1,11,a), window(2,22,b)], cg_diagnostics: Default::default() });
        let (sender, _receiver) = watch::channel(None);
        let mut active = Active { token: "session".into(), frozen: baseline.clone(), captured: baseline.clone(),
            sequence: Sequence::default(), sender: Some(sender), ready: HashSet::from([1]), masks: HashMap::from([(1,7)]), manual_only: false,
            anchor: None, gesture_owner: None, pending_click: None, drag_moved: false, fallback: Some(a), selection: None, selection_is_manual: false, selection_is_ax: false,
            last_point: Some(Point { x: 20., y: 20. }), hover_samples: 0, last_hover_dispatch: None, pending_hover: None, pending_down: Some(a) };
        let hover = active.sequence.start_hover().unwrap(); assert!(active.sequence.publish(hover, a));
        let mut appeared = (*baseline).clone();
        appeared.windows.insert(0, window(3,33,Rect { x: 330., y: 120., width: 20., height: 20. }));
        assert!(!active.observe_geometry(Some(&appeared), active.last_point));
        assert!(!active.observe_geometry(Some(&baseline), active.last_point));
        assert!(!active.manual_only); assert_eq!(active.sequence.ax, Some(a)); assert_eq!(active.fallback, Some(a));
        let point_b = Point { x: 220., y: 20. };
        active.prepare_pointer(Some(&baseline), point_b, true);
        assert!(!active.manual_only); assert_eq!(active.last_point, Some(point_b));
        assert!(active.fallback.is_none()); assert!(active.pending_down.is_none()); assert!(active.sequence.ax.is_none());
        let click = active.queue_click(point_b).unwrap();
        assert_eq!(click.point, point_b); assert!(click.click);
        assert!(!active.publish_sample(&Sample { sequence: hover, point: Point { x: 20., y: 20. }, click: false }, a));
        assert!(active.publish_sample(&click, b));
    }

    #[test]
    fn click_uses_fresh_sample_and_drag_or_revocation_retire_it() {
        let bounds = Rect { x: 0., y: 0., width: 100., height: 100. };
        let frozen = Arc::new(Snapshot { complete: true, displays: vec![Display { id: 1, bounds, pixel_width: 100, pixel_height: 100, rotation: 0. }], windows: vec![], cg_diagnostics: Default::default() });
        let (sender, _receiver) = watch::channel(None);
        let mut active = Active { token: "session".into(), frozen: frozen.clone(), captured: frozen,
            sequence: Sequence::default(), sender: Some(sender), ready: HashSet::from([1]), masks: HashMap::from([(1,7)]), manual_only: false,
            anchor: None, gesture_owner: None, pending_click: None, drag_moved: false, fallback: None, selection: None, selection_is_manual: false, selection_is_ax: false, last_point: None,
            hover_samples: 0, last_hover_dispatch: None, pending_hover: None, pending_down: None };
        let point = Point { x: 10., y: 10. };
        let old = active.sequence.start_hover().unwrap();
        assert!(active.sequence.publish(old, bounds));
        let click = active.queue_click(point).unwrap();
        assert!(active.selection.is_none()); // cached hover was never selected
        let new_rect = Rect { x: 5., y: 5., width: 20., height: 20. };
        assert!(active.publish_sample(&click, new_rect));
        assert_eq!(active.selection, Some(new_rect));
        active.selection = None; active.sequence.selected = false;
        let denied = active.queue_click(point).unwrap();
        assert!(active.reject_sample(&denied)); // permission loss follows the production rejection path
        assert!(!active.publish_sample(&denied, bounds));
        let dragged = active.queue_click(point).unwrap();
        active.sequence.invalidate(); active.sequence.dragging = true;
        assert!(!active.publish_sample(&dragged, bounds));
        active.sequence.dragging = false;
        let closed = active.queue_click(point).unwrap();
        active.sequence.invalidate(); active.sequence.closed = true;
        assert!(!active.publish_sample(&closed, bounds));
    }
    #[test]
    fn stale_publication_and_failure_cannot_clear_new_owner_or_newer_point() {
        let bounds = Rect { x: 0., y: 0., width: 100., height: 100. };
        let frozen = Arc::new(Snapshot { complete: true, displays: vec![], windows: vec![], cg_diagnostics: Default::default() });
        let (sender, _receiver) = watch::channel(None);
        let mut active = Active { token: "B".into(), frozen: frozen.clone(), captured: frozen,
            sequence: Sequence::default(), sender: Some(sender), ready: HashSet::new(), masks: HashMap::new(), manual_only: false,
            anchor: None, gesture_owner: None, pending_click: None, drag_moved: false, fallback: Some(bounds), selection: None, selection_is_manual: false, selection_is_ax: false,
            last_point: Some(Point { x: 20., y: 20. }), hover_samples: 0, last_hover_dispatch: None, pending_hover: None, pending_down: None };
        let id = active.sequence.start_hover().unwrap();
        let stale_owner = Sample { sequence: id, point: Point { x: 20., y: 20. }, click: false };
        if let Some(a) = current_sample_mut(Some(&mut active), "A", &stale_owner) { a.fallback = None; }
        assert_eq!(active.fallback, Some(bounds));
        let old = Sample { sequence: id, point: Point { x: 10., y: 10. }, click: false };
        let _new_id = active.sequence.start_hover().unwrap();
        if let Some(a) = current_sample_mut(Some(&mut active), "B", &old) { a.fallback = None; }
        assert_eq!(active.fallback, Some(bounds));
        let same_point_old_seq = Sample { sequence: id, point: Point { x: 20., y: 20. }, click: false };
        assert!(current_sample_mut(Some(&mut active), "B", &same_point_old_seq).is_none());
        assert_eq!(active.fallback, Some(bounds));
    }

    #[test]
    fn directory_logs_distinguish_exclusion_from_incomplete_directory() {
        let examples: Value = serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/examples.json"))).unwrap();
        let get = |id: &str| examples["examples"].as_array().unwrap().iter().find(|x| x["case_id"] == id).unwrap()["value"]["result"].clone();
        let excluded: dto::Directory = serde_json::from_value(get("W04")).unwrap();
        let event = directory_event(&excluded, 7);
        assert_eq!(event["directory_complete"], true);
        assert_eq!(event["excluded_count"], excluded.excluded_count.unwrap());
        assert_eq!(event["raw_count"], excluded.raw_count.unwrap());
        assert_eq!(event["domain_id"], "axwindow_rooted_v1");
        assert_eq!(event["association_policy"], "reject_if_exclusions_v1");
        assert!(exclusion_gate(&excluded));
        let incomplete: dto::Directory = serde_json::from_value(get("W11")).unwrap();
        let event = directory_event(&incomplete, 8);
        assert_eq!(event["directory_complete"], false);
        assert!(event["raw_count"].is_null()); assert!(event["excluded_count"].is_null());
        assert!(!exclusion_gate(&incomplete));
        assert!(event.get("app").is_none());
    }

    #[test]
    fn stale_session_stop_and_label_cleanup_cannot_affect_replacement() {
        let a = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        let old_label = overlay_label(1, a); let new_label = overlay_label(1, b);
        assert!(!stop_allowed(Some(b), 2, Some(a), None));
        assert!(!stop_allowed(Some(b), 2, None, Some(1)));
        assert!(stop_allowed(Some(b), 2, Some(b), None));
        assert_eq!(overlay_parts(&old_label).unwrap().1, a);
        assert_eq!(overlay_parts(&new_label).unwrap().1, b);
        assert_ne!(overlay_parts(&new_label).unwrap().1, a);
        let frozen = Arc::new(Snapshot { complete: true, displays: vec![], windows: vec![], cg_diagnostics: Default::default() });
        let active = |token: &str| Active { token: token.into(), frozen: frozen.clone(), captured: frozen.clone(),
            sequence: Sequence::default(), sender: None, ready: HashSet::new(), masks: HashMap::new(), manual_only: false,
            anchor: None, gesture_owner: None, pending_click: None, drag_moved: false, fallback: None, selection: None, selection_is_manual: false, selection_is_ax: false, last_point: None,
            hover_samples: 0, last_hover_dispatch: None, pending_hover: None, pending_down: None };
        let mut state = State { generation: 1, busy: true, busy_generation: 1, quitting: false, allow_exit: false,
            active: Some(active(a)), frames: HashMap::new(), logs: VecDeque::new(), handshake: None,
            embedding: json!({}), last_snapshot: None, view: json!({}) };
        let (old_owner, _) = state.retire_owned(Some(a), None).unwrap();
        state.generation += 1; state.busy_generation = state.generation; state.active = Some(active(b));
        state.frames.insert("new frame".into(), Arc::new(vec![1]));
        assert!(state.retire_owned(Some(a), None).is_none());
        assert!(state.retire_owned(None, Some(1)).is_none());
        assert_eq!(state.active.as_ref().unwrap().token, b);
        assert!(state.frames.contains_key("new frame"));
        assert_ne!(overlay_parts(&new_label).map(|(_, token)| token), old_owner.as_deref());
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
