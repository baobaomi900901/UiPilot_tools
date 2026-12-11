//! A dedicated, bounded Provider client. No pipe or UIA work runs on the overlay thread.
#[path = "uia_point.rs"]
mod uia_point;
#[path = "window_point.rs"]
mod window_point;
use super::model::{PhysicalPoint, PhysicalRect};
use serde_json::json;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    io::Read,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::Manager;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::windows::named_pipe::{ClientOptions, NamedPipeClient},
};

const MAX_RESPONSE: usize = 4 * 1024 * 1024;
const MAX_DEPTH: usize = 64;
const HARD_TIMEOUT: Duration = Duration::from_secs(3);
const MIN_INTERVAL: Duration = Duration::from_millis(50);

pub(crate) fn trace(message: impl AsRef<str>) {
    #[cfg(debug_assertions)]
    {
        use std::io::Write;
        static LOCK: Mutex<()> = Mutex::new(());
        if let Ok(_lock) = LOCK.try_lock() {
            let millis = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let line = format!("[screenshot {millis}] {}", message.as_ref());
            eprintln!("{line}");
            let path =
                std::env::temp_dir().join(format!("uipilot-screenshot-{}.log", std::process::id()));
            if let Ok(mut file) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(file, "{line}");
            }
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = message;
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ProbeReply {
    pub sequence: u64,
    pub point: PhysicalPoint,
    pub rect: Option<PhysicalRect>,
    pub unavailable: bool,
    pub target: Option<ProbeTarget>,
    pub scope: Option<ProbeScope>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProbeTarget {
    pub hwnd: isize,
    pub pid: u32,
    pub rect: PhysicalRect,
}
pub(crate) fn snapshot_target(hwnd: isize) -> Option<ProbeTarget> {
    use windows::Win32::{
        Foundation::{HWND, RECT},
        UI::WindowsAndMessaging::*,
    };
    let native = HWND(hwnd as *mut _);
    let mut pid = 0;
    let mut rect = RECT::default();
    unsafe {
        if !IsWindow(Some(native)).as_bool()
            || !IsWindowVisible(native).as_bool()
            || IsIconic(native).as_bool()
        {
            return None;
        }
        GetWindowThreadProcessId(native, Some(&mut pid));
        GetWindowRect(native, &mut rect).ok()?;
    }
    let rect = PhysicalRect {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    if pid == 0 || rect.dimensions().is_err() {
        return None;
    }
    Some(ProbeTarget { hwnd, pid, rect })
}
pub(crate) fn target_is_current(target: ProbeTarget) -> bool {
    snapshot_target(target.hwnd) == Some(target)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Request {
    sequence: u64,
    point: PhysicalPoint,
}
#[derive(Default)]
struct Mailbox {
    sequence: u64,
    pending: Option<Request>,
    reply: Option<ProbeReply>,
    failed: bool,
}
impl Mailbox {
    fn request(&mut self, point: PhysicalPoint) -> u64 {
        self.sequence = self
            .sequence
            .checked_add(1)
            .expect("probe sequence exhausted");
        let request = Request {
            sequence: self.sequence,
            point,
        };
        if self.failed {
            self.reply = Some(ProbeReply {
                sequence: request.sequence,
                point,
                rect: None,
                unavailable: true,
                target: None,
                scope: None,
            });
        } else {
            self.pending = Some(request);
        }
        self.sequence
    }
    fn fail(&mut self) {
        self.failed = true;
        let request = self.pending.take();
        self.reply = Some(ProbeReply {
            sequence: request.map_or(self.sequence, |r| r.sequence),
            point: request.map_or(PhysicalPoint::default(), |r| r.point),
            rect: None,
            unavailable: true,
            target: None,
            scope: None,
        });
    }
}
#[derive(Default)]
struct Shared {
    mailbox: Mutex<Mailbox>,
    changed: Condvar,
    cancelled: AtomicBool,
    notify: Option<Box<dyn Fn() + Send + Sync>>,
}
impl Shared {
    fn current(&self, sequence: u64) -> bool {
        !self.cancelled.load(Ordering::Acquire)
            && self.mailbox.lock().is_ok_and(|m| m.sequence == sequence)
    }
    fn notify_reply(&self) {
        if !self.cancelled.load(Ordering::Acquire) {
            if let Some(notify) = &self.notify {
                notify();
            }
        }
    }
}

pub(crate) struct ProbeWorker {
    shared: Arc<Shared>,
}
type WindowHit = fn(ProbeScope, PhysicalPoint, &[ProbeTarget]) -> Option<PhysicalRect>;
impl ProbeWorker {
    pub fn start(
        exe: PathBuf,
        excluded: Vec<isize>,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        Self::start_with(exe, excluded, window_point::hit, notify)
    }
    fn start_with(
        exe: PathBuf,
        excluded: Vec<isize>,
        window_hit: WindowHit,
        notify: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let shared = Arc::new(Shared {
            notify: Some(Box::new(notify)),
            ..Shared::default()
        });
        let worker = shared.clone();
        if std::thread::Builder::new()
            .name("screenshot-probe".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run_worker(exe, excluded, &worker, window_hit)
                }));
                if !worker.cancelled.load(Ordering::Acquire) && !matches!(result, Ok(Ok(()))) {
                    trace("provider transport/startup failed; window selection remains available");
                    if let Ok(mut mailbox) = worker.mailbox.lock() {
                        mailbox.fail();
                    }
                    worker.notify_reply();
                }
            })
            .is_err()
        {
            shared.mailbox.lock().unwrap().fail();
            shared.notify_reply();
        }
        Self { shared }
    }
    pub fn request(&self, point: PhysicalPoint) -> u64 {
        let sequence = self.shared.mailbox.lock().unwrap().request(point);
        self.shared.changed.notify_one();
        sequence
    }
    pub fn poll(&self) -> Option<ProbeReply> {
        self.shared.mailbox.lock().ok()?.reply.take()
    }
}
impl Drop for ProbeWorker {
    fn drop(&mut self) {
        self.shared.cancelled.store(true, Ordering::Release);
        self.shared.changed.notify_all();
    }
}

pub(crate) fn executable(app: &tauri::AppHandle) -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("UIPILOT_SCREENSHOT_PROVIDER_EXE") {
        let path = PathBuf::from(path);
        return path.is_absolute().then_some(path);
    }
    app.path()
        .resource_dir()
        .ok()
        .map(|root| root.join("resources/provider/UIAutoma.UIAutomation.Provider.exe"))
}

// A matching manifest makes a partially staged or accidentally stale executable
// unavailable, rather than silently running a different build than the UI reports.
fn verify_asset(exe: &Path) -> Result<(), ()> {
    let manifest_path = exe.parent().ok_or(())?.join("asset-manifest.json");
    let file = std::fs::File::open(manifest_path).map_err(|_| ())?;
    let mut bytes = Vec::new();
    file.take((MAX_RESPONSE + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.len() > MAX_RESPONSE {
        return Err(());
    }
    let manifest: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if manifest["schema_version"] != 1 || !tree_capabilities(&manifest["capabilities"]) {
        return Err(());
    }
    let mut file = std::fs::File::open(exe).map_err(|_| ())?;
    if Some(file.metadata().map_err(|_| ())?.len()) != manifest["artifact"]["size"].as_u64() {
        return Err(());
    }
    let expected = manifest["artifact"]["sha256"].as_str().ok_or(())?;
    let mut hash = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buffer).map_err(|_| ())?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    if !format!("{:x}", hash.finalize()).eq_ignore_ascii_case(expected) {
        return Err(());
    }
    Ok(())
}

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn tree_capabilities(capabilities: &Value) -> bool {
    capabilities["win32_elementtree"] == true
        && capabilities["win32_inspect_tree_v2"] == true
        && capabilities["win32_observation_sessions"] == true
}

fn provider_command(exe: &Path) -> Command {
    let mut command = Command::new(exe);
    // Original Provider configuration: an empty object restores its defaults,
    // but a nonempty map with empty target lists disables every helper match.
    // Override only this owned child, including any inherited custom mapping.
    command.env("UIAUTOMA_HELPER_INJECT_MAP", r#"{"weixin":[],"wxwork":[]}"#);
    command
}

// This is native window selection only. UIA remains in the independent Provider.
fn target_at(point: PhysicalPoint, excluded: &[isize], provider_pid: u32) -> Option<ProbeTarget> {
    use windows::{
        core::BOOL,
        Win32::{
            Foundation::{HWND, LPARAM},
            Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED},
            UI::WindowsAndMessaging::EnumWindows,
        },
    };
    struct Search<'a> {
        point: PhysicalPoint,
        excluded: &'a [isize],
        provider_pid: u32,
        target: Option<ProbeTarget>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, data: LPARAM) -> BOOL {
        let search = &mut *(data.0 as *mut Search<'_>);
        if search.excluded.contains(&(hwnd.0 as isize)) {
            return BOOL(1);
        }
        let Some(target) = snapshot_target(hwnd.0 as isize) else {
            return BOOL(1);
        };
        if target.pid == std::process::id()
            || target.pid == search.provider_pid
            || !target.rect.contains(search.point)
        {
            return BOOL(1);
        }
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4).is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }
        search.target = Some(target);
        BOOL(0)
    }
    let mut search = Search {
        point,
        excluded,
        provider_pid,
        target: None,
    };
    // EnumWindows returns false when the callback intentionally stops at the first match.
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM(&mut search as *mut _ as isize));
    }
    search.target
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ProbeScope {
    top: ProbeTarget,
    seed: ProbeTarget,
    provider_pid: u32,
}

pub(crate) fn scope_is_current(
    scope: ProbeScope,
    point: PhysicalPoint,
    excluded: &[isize],
) -> bool {
    scope_at(point, excluded, scope.provider_pid) == Some(scope)
}

fn scope_at(point: PhysicalPoint, excluded: &[isize], provider_pid: u32) -> Option<ProbeScope> {
    scope_with_roots(point, excluded, provider_pid, |_| {})
}

fn scope_with_roots(
    point: PhysicalPoint,
    excluded: &[isize],
    provider_pid: u32,
    mut add_root: impl FnMut(ProbeTarget),
) -> Option<ProbeScope> {
    use windows::Win32::{
        Foundation::{GetLastError, SetLastError, ERROR_SUCCESS, HWND, POINT, RECT},
        Graphics::Gdi::MapWindowPoints,
        UI::WindowsAndMessaging::{
            ChildWindowFromPointEx, GetAncestor, GetClientRect, CWP_SKIPINVISIBLE, GA_PARENT,
            GA_ROOT,
        },
    };
    let top = target_at(point, excluded, provider_pid)?;
    add_root(top);
    let mut seed = top;
    for _ in 0..MAX_DEPTH {
        let hwnd = HWND(seed.hwnd as *mut _);
        let mut client = RECT::default();
        let mut local = POINT {
            x: point.x,
            y: point.y,
        };
        unsafe {
            GetClientRect(hwnd, &mut client).ok()?;
            // MapWindowPoints also handles mirrored/RTL client coordinates.
            SetLastError(ERROR_SUCCESS);
            if MapWindowPoints(None, Some(hwnd), std::slice::from_mut(&mut local)) == 0
                && GetLastError() != ERROR_SUCCESS
            {
                return None;
            }
            // ChildWindowFromPointEx expects client coordinates. Nonclient areas
            // belong to this window, not to children beneath its client surface.
            if local.x < client.left
                || local.x >= client.right
                || local.y < client.top
                || local.y >= client.bottom
            {
                break;
            }
            let child = ChildWindowFromPointEx(hwnd, local, CWP_SKIPINVISIBLE);
            if child == hwnd || child.0.is_null() {
                break;
            }
            if GetAncestor(child, GA_PARENT) != hwnd
                || GetAncestor(child, GA_ROOT).0 as isize != top.hwnd
                || excluded.contains(&(child.0 as isize))
            {
                return None;
            }
            let Some(next) = snapshot_target(child.0 as isize) else {
                break;
            };
            if next.pid == std::process::id() || next.pid == provider_pid {
                return None;
            }
            if !next.rect.contains(point) {
                break;
            }
            add_root(next);
            seed = next;
        }
    }
    Some(ProbeScope {
        top,
        seed,
        provider_pid,
    })
}

async fn tree_rpc(pipe: &mut NamedPipeClient, id: &mut u64, params: Value) -> Result<Value, ()> {
    *id = id.checked_add(1).ok_or(())?;
    let response = exchange(
        pipe,
        json!({"jsonrpc":"2.0","id":*id,"method":"elementtree","params":params}),
    )
    .await?;
    if response["jsonrpc"] != "2.0"
        || response["id"].as_u64() != Some(*id)
        || response.get("error").is_some()
    {
        return Err(());
    }
    response.get("result").cloned().ok_or(())
}

fn run_worker(
    exe: PathBuf,
    excluded: Vec<isize>,
    shared: &Shared,
    window_hit: WindowHit,
) -> Result<(), ()> {
    // Native target snapshots and Provider geometry use physical desktop pixels.
    unsafe {
        windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    trace(format!("provider validating {}", exe.display()));
    verify_asset(&exe)?;
    if shared.cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    let nonce = unsafe { windows::Win32::System::Com::CoCreateGuid() }.map_err(|_| ())?;
    let pipe_name = format!(r"\\.\pipe\UiPilot.Screenshot.{nonce:?}");
    let mut command = provider_command(&exe);
    command.stderr(Stdio::null());
    let mut child = OwnedChild(
        command
            .args([
                "--pipe-name",
                &pipe_name,
                "--parent-pid",
                &std::process::id().to_string(),
            ])
            .current_dir(exe.parent().ok_or(())?)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .creation_flags(0x08000000)
            .spawn()
            .map_err(|_| ())?,
    );
    trace("provider child spawned");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| ())?;
    let mut pipe = runtime.block_on(bounded(shared, async {
        loop {
            if child.0.try_wait().map_err(|_| ())?.is_some() {
                return Err(());
            }
            match ClientOptions::new().open(&pipe_name) {
                Ok(pipe) => {
                    let mut pid = 0;
                    unsafe {
                        windows::Win32::System::Pipes::GetNamedPipeServerProcessId(
                            windows::Win32::Foundation::HANDLE(pipe.as_raw_handle()),
                            &mut pid,
                        )
                    }
                    .map_err(|_| ())?;
                    if pid != child.0.id() {
                        return Err(());
                    }
                    return Ok(pipe);
                }
                Err(error) if matches!(error.raw_os_error(), Some(2 | 231)) => {
                    tokio::time::sleep(Duration::from_millis(10)).await
                }
                Err(_) => return Err(()),
            }
        }
    }))?;
    trace("provider pipe connected");
    let ping = runtime.block_on(bounded(
        shared,
        exchange(
            &mut pipe,
            json!({"jsonrpc":"2.0","id":0,"method":"system.ping","params":{}}),
        ),
    ))?;
    if ping["jsonrpc"] != "2.0"
        || ping["id"] != 0
        || ping.get("error").is_some()
        || !tree_capabilities(&ping["result"]["capabilities"])
    {
        return Err(());
    }
    let mut last = Instant::now()
        .checked_sub(MIN_INTERVAL)
        .unwrap_or_else(Instant::now);
    let mut rpc_id = 0;
    let mut uia_available = true;

    loop {
        let request = {
            let mut mailbox = shared.mailbox.lock().map_err(|_| ())?;
            loop {
                if shared.cancelled.load(Ordering::Acquire) {
                    return Ok(());
                }
                let remaining = MIN_INTERVAL.saturating_sub(last.elapsed());
                if remaining.is_zero() && mailbox.pending.is_some() {
                    break mailbox.pending.take().unwrap();
                }
                let wait = if mailbox.pending.is_some() {
                    remaining
                } else {
                    Duration::from_millis(100)
                };
                mailbox = shared
                    .changed
                    .wait_timeout(mailbox, wait)
                    .map_err(|_| ())?
                    .0;
            }
        };
        last = Instant::now();
        let mut roots = Vec::new();
        let scope = scope_with_roots(request.point, &excluded, child.0.id(), |root| {
            roots.push(root)
        });
        roots.reverse(); // Try the deepest native client before its host windows.
        let mut rect = None;
        if let Some(scope) = scope {
            rect = window_hit(scope, request.point, &roots);
            if rect.is_none() && uia_available && shared.current(request.sequence) {
                match runtime.block_on(bounded(
                    shared,
                    uia_point::hit(&mut pipe, &mut rpc_id, scope, &roots, request, shared),
                )) {
                    Ok(candidate) => rect = candidate,
                    Err(()) => {
                        // A timed-out RPC cannot be safely reused. Native hits
                        // can still serve the rest of this screenshot session.
                        uia_available = false;
                        trace("UIA fallback unavailable for this screenshot session");
                    }
                }
            }
        }
        let scope = scope.filter(|scope| scope_is_current(*scope, request.point, &excluded));
        let rect = scope.and(rect);
        let target = scope.map(|scope| scope.top);
        let mut mailbox = shared.mailbox.lock().map_err(|_| ())?;
        if shared.cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        if mailbox.sequence != request.sequence {
            continue;
        }
        mailbox.reply = Some(ProbeReply {
            sequence: request.sequence,
            point: request.point,
            rect,
            unavailable: false,
            target,
            scope,
        });
        drop(mailbox);
        trace(format!(
            "probe timing sequence={} elapsed_ms={}",
            request.sequence,
            last.elapsed().as_millis()
        ));
        shared.notify_reply();
    }
}

async fn bounded<T>(
    shared: &Shared,
    operation: impl std::future::Future<Output = Result<T, ()>>,
) -> Result<T, ()> {
    tokio::select! {
        result=tokio::time::timeout(HARD_TIMEOUT,operation)=>result.map_err(|_|())?,
        _=async { loop { if shared.cancelled.load(Ordering::Acquire) {break;} tokio::time::sleep(Duration::from_millis(10)).await; } }=>Err(()),
    }
}

async fn exchange(pipe: &mut NamedPipeClient, request: Value) -> Result<Value, ()> {
    let mut request = serde_json::to_vec(&request).map_err(|_| ())?;
    request.push(b'\n');
    pipe.write_all(&request).await.map_err(|_| ())?;
    read_response(pipe).await
}

async fn read_response(reader: &mut (impl tokio::io::AsyncRead + Unpin)) -> Result<Value, ()> {
    let mut response = Vec::new();
    let mut bytes = [0u8; 2048];
    loop {
        let n = reader.read(&mut bytes).await.map_err(|_| ())?;
        if n == 0 || response.len() + n > MAX_RESPONSE {
            return Err(());
        }
        let offset = response.len();
        response.extend_from_slice(&bytes[..n]);
        if let Some(end) = bytes[..n]
            .iter()
            .position(|v| *v == b'\n')
            .map(|end| offset + end)
        {
            if response[end + 1..].iter().any(|v| !v.is_ascii_whitespace()) {
                return Err(());
            }
            return serde_json::from_slice(&response[..end]).map_err(|_| ());
        }
    }
}

fn decode_root_geometry(opened: &Value, target: ProbeTarget) -> Result<Option<PhysicalRect>, ()> {
    let snapshot = opened["snapshot_id"]
        .as_i64()
        .filter(|id| *id > 0)
        .ok_or(())?;
    let display = &opened["display"];
    if opened["error"] != 0
        || opened["backend"] != "uia"
        || opened["ref"]["snapshot_id"].as_i64() != Some(snapshot)
        || opened["ref"]["platform"] != "win32"
        || opened["ref"]["automation_type"] != "UIA"
        || opened["has_children"].as_bool().is_none()
        || display["native_window_handle"].as_i64() != Some(target.hwnd as i64)
        || display["process_id"].as_u64() != Some(u64::from(target.pid))
    {
        return Err(());
    }
    // A logical root can have absent/stale bounds while descendants are valid.
    // Identity gates traversal; unusable root geometry only omits that candidate.
    if display["is_offscreen"] != false {
        return Ok(None);
    }
    let geometry = || {
        let number = |key: &str| {
            display["position_and_shape"][key]
                .as_i64()
                .and_then(|n| i32::try_from(n).ok())
        };
        let (x, y, w, h) = (number("x")?, number("y")?, number("w")?, number("h")?);
        if w <= 0 || h <= 0 {
            return None;
        }
        let rect = PhysicalRect {
            left: x,
            top: y,
            right: x.checked_add(w)?,
            bottom: y.checked_add(h)?,
        };
        if rect.left < target.rect.left
            || rect.top < target.rect.top
            || rect.right > target.rect.right
            || rect.bottom > target.rect.bottom
        {
            return None;
        }
        Some(rect)
    };
    Ok(geometry())
}

fn smallest_at(
    rectangles: impl IntoIterator<Item = PhysicalRect>,
    point: PhysicalPoint,
    bounds: PhysicalRect,
) -> Option<PhysicalRect> {
    let mut selected = None;
    let mut minimum = i64::MAX;
    let mut ambiguous = false;
    for rect in rectangles.into_iter().filter(|rect| {
        rect.contains(point)
            && rect.left >= bounds.left
            && rect.top >= bounds.top
            && rect.right <= bounds.right
            && rect.bottom <= bounds.bottom
    }) {
        let area = (i64::from(rect.right) - i64::from(rect.left))
            * (i64::from(rect.bottom) - i64::from(rect.top));
        if area < minimum {
            selected = Some(rect);
            minimum = area;
            ambiguous = false;
        } else if area == minimum && selected != Some(rect) {
            ambiguous = true;
        }
    }
    selected.filter(|_| !ambiguous)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    #[ignore = "requires a controlled Chrome window, covering overlay and staged Provider"]
    fn chrome_points_behind_frozen_overlay() {
        let fixture: Value =
            serde_json::from_str(&std::env::var("UIPILOT_CHROME_POINT_FIXTURE").unwrap()).unwrap();
        let overlay = fixture["overlay"].as_i64().unwrap() as isize;
        let root = fixture["root"].as_i64().unwrap() as isize;
        let (wake, replies) = std::sync::mpsc::channel();
        let worker = ProbeWorker::start(
            PathBuf::from(std::env::var_os("UIPILOT_SCREENSHOT_PROVIDER_EXE").unwrap()),
            vec![overlay],
            move || {
                let _ = wake.send(());
            },
        );
        for item in fixture["targets"].as_array().unwrap() {
            let number = |index: usize| item["bounds"][index].as_i64().unwrap() as i32;
            let point = PhysicalPoint {
                x: item["point"][0]
                    .as_i64()
                    .map_or(number(0) + number(2) / 2, |x| x as i32),
                y: item["point"][1]
                    .as_i64()
                    .map_or(number(1) + number(3) / 2, |y| y as i32),
            };
            let expected = PhysicalRect {
                left: number(0),
                top: number(1),
                right: number(0) + number(2),
                bottom: number(1) + number(3),
            };
            let start = Instant::now();
            let seq = worker.request(point);
            replies.recv_timeout(Duration::from_secs(6)).unwrap();
            let reply = worker.poll().unwrap();
            assert_eq!(reply.sequence, seq);
            assert_eq!(reply.target.map(|t| t.hwnd), Some(root));
            eprintln!(
                "chrome fixture {} expected={:?} actual={:?} elapsed_ms={}",
                item["role"],
                expected,
                reply.rect,
                start.elapsed().as_millis()
            );
            assert_eq!(reply.rect, Some(expected), "{}", item["role"]);
        }
    }

    #[test]
    fn seed_root_geometry_requires_exact_identity_and_valid_contained_bounds() {
        let target = ProbeTarget {
            hwnd: 42,
            pid: 12,
            rect: PhysicalRect {
                left: 10,
                top: 20,
                right: 110,
                bottom: 60,
            },
        };
        let opened = json!({"error":0,"backend":"uia","snapshot_id":1,"has_children":false,
            "ref":{"snapshot_id":1,"platform":"win32","automation_type":"UIA"},
            "display":{"native_window_handle":42,"process_id":12,"is_offscreen":false,
                "position_and_shape":{"x":10,"y":20,"w":100,"h":40}}});
        assert_eq!(decode_root_geometry(&opened, target), Ok(Some(target.rect)));
        for (field, value) in [
            ("native_window_handle", json!(43)),
            ("process_id", json!(13)),
        ] {
            let mut invalid = opened.clone();
            invalid["display"][field] = value;
            assert!(decode_root_geometry(&invalid, target).is_err());
        }
        for (field, value) in [
            ("x", json!(9)),
            ("w", json!(0)),
            ("h", json!(41)),
            ("x", json!(i32::MAX)),
        ] {
            let mut invalid = opened.clone();
            invalid["display"]["position_and_shape"][field] = value;
            assert_eq!(decode_root_geometry(&invalid, target), Ok(None));
        }
        for geometry in [Value::Null, json!({"x":0,"y":0,"w":0,"h":0})] {
            let mut parent = opened.clone();
            parent["has_children"] = json!(true);
            parent["display"]["position_and_shape"] = geometry;
            assert_eq!(decode_root_geometry(&parent, target), Ok(None));
        }
    }
    #[test]
    fn original_tree_capabilities_do_not_require_a_custom_point_api() {
        assert!(tree_capabilities(
            &json!({"win32_elementtree":true,"win32_inspect_tree_v2":true,"win32_observation_sessions":true})
        ));
        for missing in [
            "win32_elementtree",
            "win32_inspect_tree_v2",
            "win32_observation_sessions",
        ] {
            let mut capabilities = json!({"win32_elementtree":true,"win32_inspect_tree_v2":true,"win32_observation_sessions":true});
            capabilities.as_object_mut().unwrap().remove(missing);
            assert!(
                !tree_capabilities(&capabilities),
                "required capability: {missing}"
            );
        }
    }
    #[test]
    fn provider_child_disables_helper_targets_without_triggering_default_map() {
        let command = provider_command(Path::new("provider.exe"));
        let mapping = command
            .get_envs()
            .find(|(key, _)| *key == "UIAUTOMA_HELPER_INJECT_MAP")
            .and_then(|(_, value)| value)
            .expect("child must override inherited helper injection configuration");
        let mapping: std::collections::HashMap<String, Vec<String>> =
            serde_json::from_str(mapping.to_str().unwrap()).unwrap();
        assert!(
            !mapping.is_empty(),
            "the original Provider replaces an empty map with its defaults"
        );
        assert_eq!(mapping.len(), 2);
        assert!(mapping.contains_key("weixin") && mapping.contains_key("wxwork"));
        assert!(mapping.values().all(Vec::is_empty));
    }
    #[test]
    fn smallest_element_rejects_geometry_outside_native_root() {
        let bounds = PhysicalRect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let outside = PhysicalRect {
            left: -5,
            top: 10,
            right: 20,
            bottom: 30,
        };
        assert_eq!(
            smallest_at([outside, bounds], PhysicalPoint { x: 10, y: 20 }, bounds),
            Some(bounds)
        );
    }
    #[test]
    fn distinct_equal_minimum_rectangles_are_ambiguous_but_identical_ones_are_not() {
        let bounds = PhysicalRect {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        };
        let a = PhysicalRect {
            left: 10,
            top: 10,
            right: 30,
            bottom: 30,
        };
        let b = PhysicalRect {
            left: 15,
            top: 15,
            right: 35,
            bottom: 35,
        };
        let point = PhysicalPoint { x: 20, y: 20 };
        assert_eq!(smallest_at([a, b], point, bounds), None);
        assert_eq!(smallest_at([a, a], point, bounds), Some(a));
    }
    #[test]
    fn in_flight_a_keeps_only_latest_pending_position_and_failure_does_not_queue() {
        let mut m = Mailbox::default();
        let a = m.request(PhysicalPoint { x: 1, y: 1 });
        let in_flight = m.pending.take().unwrap();
        m.request(PhysicalPoint { x: 2, y: 2 });
        let c = m.request(PhysicalPoint { x: 3, y: 3 });
        assert_eq!(in_flight.sequence, a);
        assert_eq!(
            m.pending.take().unwrap(),
            Request {
                sequence: c,
                point: PhysicalPoint { x: 3, y: 3 }
            }
        );
        m.fail();
        let d = m.request(PhysicalPoint { x: 4, y: 4 });
        assert!(m.pending.is_none());
        assert_eq!(m.reply.unwrap().sequence, d);
        assert!(m.reply.unwrap().unavailable);
    }
    #[tokio::test]
    async fn response_reader_bounds_memory_and_rejects_multiple_messages() {
        let mut valid = &b"{\"id\":1}\n"[..];
        assert_eq!(read_response(&mut valid).await.unwrap()["id"], 1);
        let mut multiple = &b"{}\n{}\n"[..];
        assert!(read_response(&mut multiple).await.is_err());
        let oversized = vec![b' '; MAX_RESPONSE + 1];
        assert!(read_response(&mut oversized.as_slice()).await.is_err());
    }
    #[tokio::test]
    async fn cancellation_interrupts_unresponsive_io() {
        let shared = Arc::new(Shared::default());
        let other = shared.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(10)).await;
            other.cancelled.store(true, Ordering::Release);
        });
        let before = Instant::now();
        let result: Result<(), ()> = bounded(&shared, std::future::pending()).await;
        assert!(result.is_err());
        assert!(before.elapsed() < HARD_TIMEOUT);
    }

    #[test]
    #[ignore = "controlled native fixture subprocess for the original Provider integration test"]
    fn original_provider_native_fixture() {
        use windows::{
            core::w,
            Win32::{
                Foundation::{LPARAM, POINT, RECT, WPARAM},
                Graphics::Gdi::ClientToScreen,
                UI::{HiDpi::*, WindowsAndMessaging::*},
            },
        };
        let path = PathBuf::from(
            std::env::var_os("UIPILOT_ORIGINAL_PROVIDER_FIXTURE").expect("fixture output"),
        );
        unsafe {
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let root = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("UiPilot controlled fixture"),
                WS_POPUP,
                40,
                40,
                400,
                300,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let button = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                w!("Fixture"),
                WS_CHILD | WS_VISIBLE,
                20,
                20,
                100,
                40,
                Some(root),
                None,
                None,
                None,
            )
            .unwrap();
            let extra_children = std::env::var("UIPILOT_FIXTURE_EXTRA_CHILDREN")
                .ok()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(0);
            for _ in 0..extra_children {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("BUTTON"),
                    w!("Unrelated fixture item"),
                    WS_CHILD | WS_VISIBLE,
                    200,
                    200,
                    100,
                    30,
                    Some(root),
                    None,
                    None,
                    None,
                )
                .unwrap();
            }
            let listbox = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("LISTBOX"),
                w!(""),
                WS_CHILD | WS_VISIBLE,
                20,
                100,
                140,
                100,
                Some(root),
                None,
                None,
                None,
            )
            .unwrap();
            for name in [w!("First controlled item"), w!("Second controlled item")] {
                assert!(
                    SendMessageW(
                        listbox,
                        LB_ADDSTRING,
                        Some(WPARAM(0)),
                        Some(LPARAM(name.as_ptr() as isize))
                    )
                    .0 >= 0
                );
            }
            let overlap_a = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                w!("Overlap A"),
                WS_CHILD | WS_VISIBLE,
                200,
                20,
                160,
                100,
                Some(root),
                None,
                None,
                None,
            )
            .unwrap();
            let overlap_b = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                w!("Overlap B"),
                WS_CHILD | WS_VISIBLE,
                240,
                40,
                80,
                40,
                Some(root),
                None,
                None,
                None,
            )
            .unwrap();
            SetWindowPos(
                overlap_b,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            )
            .unwrap();
            let _ = ShowWindow(root, SW_SHOWNOACTIVATE);
            let overlay = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("UiPilot excluded fixture overlay"),
                WS_POPUP,
                0,
                0,
                800,
                600,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let _ = ShowWindow(overlay, SW_SHOWNOACTIVATE);
            let mut rect = RECT::default();
            GetWindowRect(button, &mut rect).unwrap();
            let mut item = RECT::default();
            assert_ne!(
                SendMessageW(
                    listbox,
                    LB_GETITEMRECT,
                    Some(WPARAM(1)),
                    Some(LPARAM(&mut item as *mut _ as isize))
                )
                .0,
                LB_ERR as isize
            );
            let mut item_start = POINT {
                x: item.left,
                y: item.top,
            };
            let mut item_end = POINT {
                x: item.right,
                y: item.bottom,
            };
            assert!(ClientToScreen(listbox, &mut item_start).as_bool());
            assert!(ClientToScreen(listbox, &mut item_end).as_bool());
            let native_rect = |hwnd| {
                let mut r = RECT::default();
                GetWindowRect(hwnd, &mut r).unwrap();
                json!({"left":r.left,"top":r.top,"right":r.right,"bottom":r.bottom})
            };
            std::fs::write(&path, serde_json::to_vec(&json!({"root":(root.0 as isize).to_string(),
                "overlay":(overlay.0 as isize).to_string(),"rect":{"left":rect.left,"top":rect.top,"right":rect.right,"bottom":rect.bottom},
                "button":(button.0 as isize).to_string(),"listbox":(listbox.0 as isize).to_string(),
                "item":{"left":item_start.x,"top":item_start.y,"right":item_end.x,"bottom":item_end.y},
                "overlap_a":native_rect(overlap_a),"overlap_b":native_rect(overlap_b)})).unwrap()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut message = MSG::default();
            while Instant::now() < deadline {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            let _ = DestroyWindow(overlay);
            let _ = DestroyWindow(root);
        }
    }

    #[test]
    #[ignore = "requires the staged original Provider; opens only the host-owned controlled fixture"]
    fn real_provider_roundtrip_hits_fixture_behind_overlay() {
        roundtrip_fixture(0);
    }

    #[test]
    #[ignore = "requires staged original Provider; dense host-owned native fixture"]
    fn real_provider_finds_element_without_collecting_unrelated_siblings() {
        roundtrip_fixture(300);
    }

    fn roundtrip_fixture(extra_children: usize) {
        unsafe {
            windows::Win32::UI::HiDpi::SetThreadDpiAwarenessContext(
                windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            );
        }
        let exe =
            PathBuf::from(std::env::var_os("UIPILOT_TEST_PROVIDER_EXE").expect("provider asset"));
        let path = std::env::temp_dir().join(format!(
            "uipilot-original-probe-fixture-{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let _fixture = OwnedChild(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "screenshot::probe::tests::original_provider_native_fixture",
                    "--ignored",
                    "--nocapture",
                ])
                .env("UIPILOT_ORIGINAL_PROVIDER_FIXTURE", &path)
                .env("UIPILOT_FIXTURE_EXTRA_CHILDREN", extra_children.to_string())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(0x08000000)
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(12);
        let fixture: Value = loop {
            if let Ok(data) = std::fs::read(&path) {
                if let Ok(value) = serde_json::from_slice(&data) {
                    break value;
                }
            }
            assert!(Instant::now() < deadline, "fixture did not start");
            std::thread::sleep(Duration::from_millis(10));
        };
        let number = |name: &str| fixture["rect"][name].as_i64().unwrap() as i32;
        let expected = PhysicalRect {
            left: number("left"),
            top: number("top"),
            right: number("right"),
            bottom: number("bottom"),
        };
        let point = PhysicalPoint {
            x: expected.left + 10,
            y: expected.top + 10,
        };
        let excluded = vec![fixture["overlay"].as_str().unwrap().parse().unwrap()];
        let (notifier, notified) = std::sync::mpsc::channel();
        // Exercise the bundled UIA protocol even on machines where MSAA
        // can already identify every native fixture control.
        let worker = ProbeWorker::start_with(
            exe,
            excluded.clone(),
            |_, _, _| None,
            move || {
                let _ = notifier.send(());
            },
        );
        let first_started = Instant::now();
        let sequence = worker.request(point);
        notified
            .recv_timeout(Duration::from_secs(8))
            .expect("reply must wake overlay");
        let reply = worker.poll().expect("notified reply");
        assert!(!reply.unavailable, "Provider handshake/transport failed");
        assert_eq!(reply.sequence, sequence);
        assert_eq!(reply.rect, Some(expected));
        assert_eq!(
            reply.target.unwrap().hwnd.to_string(),
            fixture["root"].as_str().unwrap()
        );
        assert!(target_is_current(reply.target.unwrap()));
        eprintln!(
            "original Provider initial collection: {} ms",
            first_started.elapsed().as_millis()
        );
        let cached_started = Instant::now();
        let sequence = worker.request(PhysicalPoint {
            x: point.x + 2,
            y: point.y + 2,
        });
        notified
            .recv_timeout(Duration::from_secs(2))
            .expect("cached reply");
        let reply = worker.poll().unwrap();
        assert_eq!(reply.sequence, sequence);
        assert_eq!(reply.rect, Some(expected));
        assert!(!reply.unavailable);
        assert!(cached_started.elapsed() < Duration::from_secs(1));
        eprintln!(
            "original Provider cached point: {} ms",
            cached_started.elapsed().as_millis()
        );
        let number = |key: &str| fixture["item"][key].as_i64().unwrap() as i32;
        let item = PhysicalRect {
            left: number("left"),
            top: number("top"),
            right: number("right"),
            bottom: number("bottom"),
        };
        let item_point = PhysicalPoint {
            x: item.left + 5,
            y: item.top + (item.bottom - item.top) / 2,
        };
        let item_started = Instant::now();
        let sequence = worker.request(item_point);
        notified
            .recv_timeout(Duration::from_secs(5))
            .expect("internal list item reply");
        let reply = worker.poll().unwrap();
        assert!(!reply.unavailable);
        assert_eq!(reply.sequence, sequence);
        assert_eq!(
            reply.rect,
            Some(item),
            "must resolve internal LISTBOX item, not its native HWND rectangle"
        );
        assert_eq!(
            reply.target.unwrap().hwnd.to_string(),
            fixture["root"].as_str().unwrap()
        );
        eprintln!(
            "original Provider internal LISTBOX item: {} ms",
            item_started.elapsed().as_millis()
        );
        let back_started = Instant::now();
        let sequence = worker.request(point);
        notified
            .recv_timeout(Duration::from_secs(2))
            .expect("return to cached button scope");
        let reply = worker.poll().unwrap();
        assert_eq!(reply.sequence, sequence);
        assert_eq!(reply.rect, Some(expected));
        assert!(!reply.unavailable);
        assert!(back_started.elapsed() < Duration::from_secs(1));
        eprintln!(
            "original Provider cached scope return: {} ms",
            back_started.elapsed().as_millis()
        );
        let overlap_rect = |key: &str| {
            let number = |edge: &str| fixture[key][edge].as_i64().unwrap() as i32;
            PhysicalRect {
                left: number("left"),
                top: number("top"),
                right: number("right"),
                bottom: number("bottom"),
            }
        };
        let a = overlap_rect("overlap_a");
        let b = overlap_rect("overlap_b");
        let a_point = PhysicalPoint {
            x: a.left + 5,
            y: a.top + 5,
        };
        let b_point = PhysicalPoint {
            x: b.left + 5,
            y: b.top + 5,
        };
        let sequence = worker.request(a_point);
        notified
            .recv_timeout(Duration::from_secs(5))
            .expect("overlapping sibling A reply");
        let reply = worker.poll().unwrap();
        assert_eq!(reply.sequence, sequence);
        assert_eq!(reply.rect, Some(a));
        assert!(
            a.contains(b_point),
            "historical rectangle covers the other native scope"
        );
        let a_scope = reply.scope.unwrap();
        assert!(scope_is_current(a_scope, a_point, &excluded));
        assert!(
            !scope_is_current(a_scope, b_point, &excluded),
            "old A hit must not be reused at B even inside A bounds"
        );
        let sequence = worker.request(b_point);
        notified
            .recv_timeout(Duration::from_secs(5))
            .expect("overlapping sibling B reply");
        let reply = worker.poll().unwrap();
        assert_eq!(reply.sequence, sequence);
        assert_eq!(reply.rect, Some(b));
        assert_ne!(reply.scope, Some(a_scope));
        drop(worker);
        let _ = std::fs::remove_file(path);
    }
}
