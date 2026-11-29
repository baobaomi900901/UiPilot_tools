//! Local acceptance host only. Each installed Panel has a separately attested
//! browser process, anonymous socket and pixel file. No page chooses a path.
use super::*;
use crate::macos_apps::launcher_panel::{Bounds, KeyOutcome, PanelPresentation, Presenter};
use crate::public_plugins::{
    launcher_runtime_macos::{
        panel::launcher::{PanelIdentity, PanelLaunch},
        LauncherRuntime,
    },
    panel_keys::HostKeyEnqueueInput,
    webview_audio_guard::{WebViewGuardAuthority, WebViewGuardOwner},
};
use serde_json::{json, Value};
use std::{
    ffi::CString,
    fs::File,
    io::{Read, Write},
    net::Shutdown,
    os::fd::{AsRawFd, FromRawFd},
    os::unix::{ffi::OsStrExt, net::UnixStream},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};
unsafe extern "C" {
    fn uipilot_renderer_panel_start(
        exe: *const i8,
        dir: *const i8,
        pixels: i32,
        pid: *mut i32,
    ) -> i32;
    fn uipilot_renderer_panel_stop(pid: i32) -> bool;
    fn uipilot_panel_view_mapping_size() -> usize;
    fn uipilot_panel_view_open(
        window: *mut c_void,
        fd: i32,
        input: unsafe extern "C" fn(*const c_void, *const u8, usize) -> bool,
        owner: *const c_void,
        release: unsafe extern "C" fn(*const c_void),
    ) -> *mut c_void;
    fn uipilot_panel_view_bounds(view: *mut c_void, x: f64, y: f64, w: f64, h: f64) -> bool;
    fn uipilot_panel_view_close(view: *mut c_void);
}

struct Browser {
    pid: i32,
    pipe: UnixStream,
    origin: String,
    pixels: File,
    _home: tempfile::TempDir,
}
impl Drop for Browser {
    fn drop(&mut self) {
        let _ = self.pipe.shutdown(Shutdown::Both);
        unsafe {
            uipilot_renderer_panel_stop(self.pid);
        }
    }
}
fn receive(mut pipe: &UnixStream) -> Option<Value> {
    let mut size = [0u8; 4];
    pipe.read_exact(&mut size).ok()?;
    let size = u32::from_be_bytes(size) as usize;
    if !(1..=65536).contains(&size) {
        return None;
    }
    let mut bytes = vec![0; size];
    pipe.read_exact(&mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}
impl Browser {
    fn open(executable: &Path) -> Option<Self> {
        let home = tempfile::tempdir().ok()?;
        let pixels = tempfile::tempfile_in(home.path()).ok()?;
        pixels
            .set_len(unsafe { uipilot_panel_view_mapping_size() } as u64)
            .ok()?;
        let fd = unsafe { libc::fcntl(pixels.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5) };
        if fd < 0 {
            return None;
        }
        let inherited = unsafe { File::from_raw_fd(fd) };
        let exe = CString::new(executable.as_os_str().as_bytes()).ok()?;
        let dir = CString::new(home.path().canonicalize().ok()?.as_os_str().as_bytes()).ok()?;
        let mut pid = -1;
        let fd = unsafe {
            uipilot_renderer_panel_start(
                exe.as_ptr(),
                dir.as_ptr(),
                inherited.as_raw_fd(),
                &mut pid,
            )
        };
        if fd < 0 {
            return None;
        }
        let mut child = Self {
            pid,
            pipe: unsafe { UnixStream::from_raw_fd(fd) },
            origin: String::new(),
            pixels,
            _home: home,
        };
        child
            .pipe
            .set_read_timeout(Some(Duration::from_secs(8)))
            .ok()?;
        child
            .pipe
            .set_write_timeout(Some(Duration::from_secs(2)))
            .ok()?;
        let blank = receive(&child.pipe)?;
        let origin = blank["origin"].as_str()?;
        if blank.as_object()?.len() != 2
            || blank["op"] != "blank"
            || origin.len() != 36
            || !origin.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                }
            })
        {
            return None;
        }
        child.origin = origin.into();
        Some(child)
    }
}
struct Active {
    epoch: u64,
    endpoint: Endpoint,
    app: AppHandle,
    view: AtomicUsize,
    origin: String,
    writer: Mutex<UnixStream>,
    shutdown: UnixStream,
    stopped: AtomicBool,
    sender: std::sync::mpsc::SyncSender<Value>,
    focus: Mutex<Option<(u64, std::sync::mpsc::SyncSender<bool>)>>,
    focus_seq: AtomicU64,
}
impl Active {
    fn current(&self) -> bool {
        !self.stopped.load(Ordering::Acquire)
            && self
                .endpoint
                .host
                .panels
                .lock()
                .is_ok_and(|p| p.attached_entry(&self.endpoint.doc).is_some())
    }
    fn send(&self, message: Value) -> bool {
        self.current() && self.sender.try_send(message).is_ok()
    }
    fn write(&self, mut message: Value) -> bool {
        message["origin"] = Value::String(self.origin.clone());
        let Ok(raw) = serde_json::to_vec(&message) else {
            return false;
        };
        if raw.len() > 8 * 1024 * 1024 {
            return false;
        }
        let Ok(mut pipe) = self.writer.lock() else {
            return false;
        };
        pipe.write_all(&(raw.len() as u32).to_be_bytes())
            .and_then(|_| pipe.write_all(&raw))
            .is_ok()
    }
    fn stop(&self) {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self.shutdown.shutdown(Shutdown::Both);
        if let Ok(mut panels) = self.endpoint.host.panels.lock() {
            panels.close_document(&self.endpoint.doc);
        }
        let view = self.view.swap(0, Ordering::SeqCst);
        if view != 0 {
            let _ = self.app.run_on_main_thread(move || unsafe {
                uipilot_panel_view_close(view as *mut c_void)
            });
        }
    }
    fn focus(&self) -> Option<String> {
        let req = self
            .focus_seq
            .fetch_add(1, Ordering::Relaxed)
            .checked_add(1)?;
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        self.focus.lock().ok()?.replace((req, tx));
        self.app
            .emit_to(
                "main",
                "uipilot-plugin-panel-focus-host-input",
                json!({"sessionEpoch":self.epoch.to_string(),"focusRequestId":req.to_string()}),
            )
            .ok()?;
        let focused = rx.recv_timeout(Duration::from_secs(2)).ok() == Some(true);
        self.focus.lock().ok()?.take();
        (focused && self.current()).then(|| "null".into())
    }
    fn dispatch(&self, body: &str) -> Option<String> {
        if !self.current() {
            return None;
        }
        if body == "host.focus" {
            return self.focus();
        }
        let (op, data) = match body {
            "keys.ready" => (9, body),
            "ready" => (2, body),
            "take" => (3, body),
            "keys.take" => (10, body),
            s if s.starts_with("keys.done\n") => (26, &s[10..]),
            s if s.starts_with("status\n") => (11, &s[7..]),
            s if s.starts_with("storage\n") => (39, &s[8..]),
            s if s.starts_with('{') => (4, s),
            _ => return None,
        };
        if data.len() > Endpoint::limit(op) {
            return None;
        }
        let (kind, out) = self.endpoint.route(op, data.as_bytes())?;
        (kind == 1 && self.current())
            .then(|| String::from_utf8(out).ok())
            .flatten()
    }
}
unsafe extern "C" fn input(owner: *const c_void, bytes: *const u8, len: usize) -> bool {
    if owner.is_null() || bytes.is_null() || len > 8192 {
        return false;
    }
    let active = unsafe { &*owner.cast::<Active>() };
    let input = unsafe { std::slice::from_raw_parts(bytes, len) };
    serde_json::from_slice(input)
        .ok()
        .is_some_and(|packet| active.send(packet))
}
struct Owner {
    app: AppHandle,
    root: PathBuf,
    exe: PathBuf,
    runtime: Arc<LauncherRuntime>,
    host: Arc<ManagementState>,
    next: AtomicU64,
    warm: Mutex<Option<Browser>>,
    active: Mutex<Option<Arc<Active>>>,
}
impl Owner {
    fn get(&self, id: u64) -> Option<Arc<Active>> {
        self.active
            .lock()
            .ok()?
            .as_ref()
            .filter(|s| s.epoch == id)
            .cloned()
    }
}
unsafe extern "C" fn release_owner(p: *const c_void) {
    drop(unsafe { Arc::from_raw(p.cast::<Active>()) });
}

impl PanelPresentation for Owner {
    fn ready(&self) -> bool {
        self.runtime.available()
    }
    fn open(&self, ticket: PanelLaunch) -> Option<PanelIdentity> {
        if !self.ready() {
            return None;
        }
        let epoch = self
            .next
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_add(1))
            .ok()?;
        let browser = self
            .warm
            .lock()
            .ok()?
            .take()
            .or_else(|| Browser::open(&self.exe))?;
        let authority = Arc::new(WebViewGuardAuthority::default());
        let guard = authority
            .issue(WebViewGuardOwner::Content {
                label: format!("cef-panel-{epoch}"),
                plugin_id: ticket.command.plugin.clone(),
                session_generation: epoch,
            })
            .ok()?;
        // This phase transition is available only following the authenticated
        // CEF blank callback. WebKit native navigation proof remains separate.
        if !authority.admit_renderer_navigation(&guard) {
            return None;
        }
        let destination = PanelDestination {
            authority,
            guard,
            session: epoch,
        };
        let (doc, identity) = self.runtime.mount_panel(&self.root, ticket, &destination)?;
        let (tx, rx) = std::sync::mpsc::sync_channel(32);
        let state = Arc::new(Active {
            epoch,
            endpoint: Endpoint {
                doc,
                host: self.host.clone(),
                share: None,
            },
            app: self.app.clone(),
            view: AtomicUsize::new(0),
            origin: browser.origin.clone(),
            writer: Mutex::new(browser.pipe.try_clone().ok()?),
            shutdown: browser.pipe.try_clone().ok()?,
            stopped: AtomicBool::new(false),
            sender: tx,
            focus: Mutex::new(None),
            focus_seq: AtomicU64::new(0),
        });
        let admitted = (|| {
            let rows = self
                .host
                .panels
                .lock()
                .ok()?
                .renderer_assets(&state.endpoint.doc)?;
            if !state.write(json!({"op":"mount","resources":rows})) {
                return None;
            }
            let pixels = browser.pixels.try_clone().ok()?;
            let (created, wait) = std::sync::mpsc::sync_channel(1);
            let owner = state.clone();
            let app = self.app.clone();
            self.app
                .run_on_main_thread(move || {
                    let view = app
                        .get_webview_window("main")
                        .and_then(|w| w.ns_window().ok())
                        .map_or(0, |win| {
                            let p = Arc::into_raw(owner.clone()).cast::<c_void>();
                            let view = unsafe {
                                uipilot_panel_view_open(
                                    win.cast(),
                                    pixels.as_raw_fd(),
                                    input,
                                    p,
                                    release_owner,
                                )
                            };
                            if view.is_null() {
                                unsafe { release_owner(p) };
                            }
                            view as usize
                        });
                    if view != 0 {
                        owner.view.store(view, Ordering::SeqCst);
                    }
                    if created.send(view != 0).is_err() && view != 0 {
                        let close = owner.view.swap(0, Ordering::SeqCst);
                        if close != 0 {
                            unsafe { uipilot_panel_view_close(close as *mut c_void) };
                        }
                    }
                })
                .ok()?;
            if !wait.recv_timeout(Duration::from_secs(2)).ok()? {
                return None;
            }
            let previous = {
                let mut active = self.active.lock().ok()?;
                if !state.current() || active.as_ref().is_some_and(|row| row.epoch >= epoch) {
                    return None;
                }
                active.replace(state.clone())
            };
            if let Some(old) = previous {
                old.stop();
            }
            Some(())
        })();
        if admitted.is_none() {
            state.stop();
            return None;
        }
        let worker = Arc::downgrade(&state);
        std::thread::spawn(move || loop {
            let Some(active) = worker.upgrade() else {
                break;
            };
            if !active.current() {
                active.stop();
                break;
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(packet) if !active.write(packet.clone()) => {
                    active.stop();
                    break;
                }
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => (),
                Err(_) => break,
            }
        });
        let (confirmed, result) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut confirmed = Some(confirmed);
            let mut sequence = 0u64;
            loop {
                if !state.current() {
                    break;
                }
                let mut poll = libc::pollfd {
                    fd: browser.pipe.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                if unsafe { libc::poll(&mut poll, 1, 100) } == 0 {
                    continue;
                }
                let Some(packet) = receive(&browser.pipe) else {
                    break;
                };
                if packet["origin"] != state.origin {
                    break;
                }
                match packet["op"].as_str() {
                    Some("loaded") if confirmed.is_some() => {
                        let _ = confirmed.take().unwrap().send(());
                    }
                    Some("call") if packet["id"].as_u64() == sequence.checked_add(1) => {
                        sequence += 1;
                        let Some(body) = packet["body"].as_str() else {
                            break;
                        };
                        let value = state.dispatch(body);
                        if !state.send(json!({"op":"reply","id":sequence,"ok":value.is_some(),"value":value.unwrap_or_default()})){break;}
                    }
                    _ => break,
                }
            }
            state.stop();
            let _ = state.app.emit_to(
                "main",
                "uipilot-plugin-panel-reset",
                json!({"sessionEpoch":epoch.to_string()}),
            );
        });
        if result.recv_timeout(Duration::from_secs(8)).is_err() {
            self.close(epoch);
            return None;
        }
        self.current(epoch).then_some(identity)
    }
    fn current(&self, id: u64) -> bool {
        self.get(id).is_some_and(|s| s.current())
    }
    fn close(&self, id: u64) {
        let retired = self.active.lock().ok().and_then(|mut slot| {
            if slot.as_ref()?.epoch == id {
                slot.take()
            } else {
                None
            }
        });
        if let Some(s) = retired {
            s.stop();
        }
    }
    fn wake(&self, id: u64) -> bool {
        self.get(id).is_some_and(|s| s.send(json!({"op":"wake"})))
    }
    fn bounds(&self, id: u64, r: Bounds) -> bool {
        let Some(s) = self.get(id) else { return false };
        let w = r.width.ceil() as u32;
        let h = r.height.ceil() as u32;
        if w > 2048 || h > 1536 || !s.send(json!({"op":"resize","width":w,"height":h})) {
            return false;
        }
        let app = self.app.clone();
        app.run_on_main_thread(move || {
            let view = s.view.load(Ordering::SeqCst);
            if view != 0
                && s.current()
                && !unsafe {
                    uipilot_panel_view_bounds(view as *mut c_void, r.x, r.y, r.width, r.height)
                }
            {
                s.stop();
            }
        })
        .is_ok()
    }
    fn key(&self, id: u64, key: HostKeyEnqueueInput) -> KeyOutcome {
        let Some(s) = self.get(id) else {
            return KeyOutcome::Noop;
        };
        let route = (|| {
            let mut panels = self.host.panels.lock().ok()?;
            panels.queue_key(&s.endpoint.doc, key)?;
            panels.last_key_route(&s.endpoint.doc)
        })();
        if let Some(route_sequence) = route.filter(|_| s.send(json!({"op":"keys"}))) {
            KeyOutcome::Enqueued { route_sequence }
        } else {
            KeyOutcome::Noop
        }
    }
    fn focus_ack(&self, id: u64, req: u64, focused: bool) {
        if let Some(s) = self.get(id) {
            if let Ok(mut slot) = s.focus.lock() {
                if slot.as_ref().is_some_and(|(n, _)| *n == req) {
                    let _ = slot.take().unwrap().1.try_send(focused);
                }
            }
        }
    }
}
pub(crate) fn register(app: &AppHandle, runtime: Arc<LauncherRuntime>, host: Arc<ManagementState>) {
    let Some(root) = app.path().app_data_dir().ok() else {
        return;
    };
    let Some(contents) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent()?.parent().map(Path::to_owned))
    else {
        return;
    };
    let exe =
        contents.join("Helpers/UiPilot Plugin Renderer.app/Contents/MacOS/UiPilot Plugin Renderer");
    // A missing or mismatched component must not advertise effective presentation.
    let Some(browser) = Browser::open(&exe) else {
        return;
    };
    let owner: Presenter = Arc::new(Owner {
        app: app.clone(),
        root,
        exe,
        runtime,
        host,
        next: AtomicU64::new(1),
        warm: Mutex::new(Some(browser)),
        active: Mutex::new(None),
    });
    app.manage(owner);
}
