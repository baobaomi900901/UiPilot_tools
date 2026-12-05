//! Geometry-only Provider consumer for the normal screenshot overlay.
use super::{
    contract, dto,
    model::{self, CgWindow, Display, Snapshot},
    native,
    process::{exact, Provider},
};
pub(crate) use dto::{Point, Rect};
use dto::{App, Directory, Reference};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use tauri::WebviewWindow;
use tokio::sync::Mutex;

const PROVIDER_SHA: &str = "83c9e8c44ed4550bfe292724a81e28973f894df9abcca738a4dc044dd00e982c";
const RPC: Duration = Duration::from_millis(850);

fn embedded_provider() -> Option<PathBuf> {
    if cfg!(uipilot_g0_offline_fixture) {
        return None;
    }
    let executable = std::env::current_exe().ok()?.canonicalize().ok()?;
    let macos = executable.parent()?;
    let contents = macos.parent()?;
    if macos.file_name()?.to_str()? != "MacOS"
        || contents.file_name()?.to_str()? != "Contents"
        || contents.parent()?.extension()?.to_str()? != "app"
    {
        return None;
    }
    let helper = contents.join("Helpers/mac-acc-provider");
    if helper.canonicalize().ok()? != helper {
        return None;
    }
    let mut file = std::fs::File::open(&helper).ok()?;
    if file.metadata().ok()?.len() > 32 * 1024 * 1024 {
        return None;
    }
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest).ok()?;
    (format!("{:x}", digest.finalize()) == PROVIDER_SHA).then_some(helper)
}

pub(crate) async fn freeze_snapshot() -> Option<Snapshot> {
    for attempt in 0..3 {
        let snapshot = tauri::async_runtime::spawn_blocking(native::snapshot_for_freeze).await.ok()?;
        if let Ok(snapshot) = snapshot {
            if snapshot.complete {
                return Some(snapshot);
            }
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(18)).await;
        }
    }
    None
}

pub(crate) fn pointer_location() -> Point { native::pointer_location() }

pub(crate) struct Elements {
    before: Snapshot,
    after: Snapshot,
    retired: AtomicBool,
    provider: Mutex<Connection>,
}

#[derive(Default)]
enum Connection {
    #[default]
    Unstarted,
    Running(Box<Worker>),
    Retired,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Hit {
    pub rect: Rect,
    app: App,
    window: Reference,
    cg_id: u32,
}

struct Worker {
    provider: Provider,
    apps: HashMap<u32, App>,
    directory: Option<Directory>,
}

impl Elements {
    pub fn new(before: Snapshot, after: Snapshot, displays: &[crate::macos_capture::Display]) -> Option<Self> {
        let displays = displays.iter().map(|display| {
            let bounds = display.bounds;
            Display {
                id: display.id,
                bounds: Rect { x: bounds.x, y: bounds.y, width: bounds.width, height: bounds.height },
                pixel_width: display.pixel_width,
                pixel_height: display.pixel_height,
                rotation: display.rotation,
            }
        }).collect::<Vec<_>>();
        if before.displays != displays || after.displays != displays {
            return None;
        }
        Some(Self { before, after, retired: AtomicBool::new(false), provider: Mutex::default() })
    }

    pub fn mask_id(&self, id: u32, window: &WebviewWindow) -> Option<u32> {
        native::overlay_identity(window, self.display(id)?)
    }

    pub fn intercepts(&self, id: u32, window: &WebviewWindow, point: Point) -> bool {
        self.display(id).is_some_and(|display| native::overlay_receives_point(window, display, point))
    }

    fn display(&self, id: u32) -> Option<&Display> {
        self.before.displays.iter().find(|d| d.id == id)
    }

    pub async fn close(&self) {
        self.retired.store(true, Ordering::Release);
        let connection = std::mem::take(&mut *self.provider.lock().await);
        if let Connection::Running(worker) = connection {
            worker.provider.shutdown().await;
        }
    }

    pub async fn probe(&self, id: u32, point: Point, masks: HashMap<u32, u32>, tag: &str, click: bool) -> Option<Hit> {
        // A click can wait for the one active hover to finish. Hover work never queues.
        let mut connection = if click {
            tokio::time::timeout(Duration::from_millis(1100), self.provider.lock()).await.ok()?
        } else {
            self.provider.try_lock().ok()?
        };
        if self.retired.load(Ordering::Acquire) {
            return None;
        }
        let current = current_snapshot(masks.clone()).await?;
        model::stable_window_at(&self.before, &self.after, point)?;
        let target = model::stable_window_at(&self.before, &current, point)?;
        if target.pid == std::process::id() {
            return None;
        }
        if matches!(*connection, Connection::Unstarted) {
            *connection = Connection::Retired;
            let helper = tauri::async_runtime::spawn_blocking(embedded_provider).await.ok()??;
            let mut provider = Provider::spawn(&helper).ok()?;
            let apps = async {
                let handshake = provider.handshake().await?;
                if handshake["trusted"] != true || handshake["ping_trusted"] != true {
                    return Err("AX permission unavailable".to_owned());
                }
                read_apps(&mut provider).await
            }.await;
            match apps {
                Ok(apps) => *connection = Connection::Running(Box::new(Worker { provider, apps, directory: None })),
                Err(_) => {
                    provider.shutdown().await;
                    return None;
                }
            }
        }
        let Connection::Running(worker) = &mut *connection else { return None; };
        let hit = worker.sample(&self.before, point, target, tag).await;
        let (candidate, directory) = match hit {
            Ok(value) => value?,
            Err(error) if error.starts_with("rpc:") && error != "rpc:permission_denied" => {
                // Drop stale directory state before the next request.
                worker.reset_directory().await.ok()?;
                return None;
            }
            Err(_) => {
                if let Connection::Running(worker) = std::mem::replace(&mut *connection, Connection::Retired) {
                    worker.provider.shutdown().await;
                }
                return None;
            }
        };
        if !candidate.rect.inside(self.display(id)?.bounds) || self.retired.load(Ordering::Acquire) {
            return None;
        }
        let latest = current_snapshot(masks).await?;
        model::publication_is_valid(&directory, &self.before, &self.after, &latest, point, candidate.rect)
            .then_some(candidate)
    }
}

async fn current_snapshot(masks: HashMap<u32, u32>) -> Option<Snapshot> {
    tauri::async_runtime::spawn_blocking(move || {
        model::strip_verified_masks(native::snapshot()?, &masks, std::process::id())
    }).await.ok()?.ok()
}

async fn read_apps(provider: &mut Provider) -> Result<HashMap<u32, App>, String> {
    let response = provider.call("apps.list", json!({}), RPC).await?;
    let value = contract::parse(&response)?;
    exact(&value["result"], &["apps"])?;
    let apps = value["result"]["apps"].as_array().filter(|v| v.len() <= 1024).ok_or("app directory limit")?;
    let mut by_pid = HashMap::new();
    for item in apps {
        let fields = item.as_object().ok_or("app DTO")?;
        if fields.keys().any(|k| !["pid", "launch_id", "name", "scope", "bundle_id"].contains(&k.as_str()))
            || !item["name"].as_str().is_some_and(|s| s.len() <= 1024)
            || !matches!(item["scope"].as_str(), Some("application" | "session"))
            || item.get("bundle_id").is_some_and(|v| v.as_str().is_none_or(|s| s.len() > 1024))
        {
            return Err("invalid app DTO".into());
        }
        let app = json!({ "pid": item["pid"], "launch_id": item["launch_id"] });
        let app = contract::validate("app", &serde_json::to_vec(&app).map_err(|_| "app DTO")?)?;
        let app: App = serde_json::from_value(app).map_err(|_| "app DTO")?;
        if by_pid.insert(app.pid, app).is_some() {
            return Err("duplicate app identity".into());
        }
    }
    Ok(by_pid)
}

impl Worker {
    async fn reset_directory(&mut self) -> Result<(), String> {
        if let Some(previous) = self.directory.take() {
            self.close_directory(&previous.session_id).await?;
        }
        Ok(())
    }

    async fn close_directory(&mut self, session: &str) -> Result<(), String> {
        self.provider.call("session.close", json!({ "session_id": session }), RPC).await?;
        Ok(())
    }

    async fn open_directory(&mut self, app: &App) -> Result<Directory, String> {
        let response = self.provider.call("tree.open", json!({ "app": app }), RPC).await?;
        let value = contract::parse(&response)?;
        let result = &value["result"];
        exact(result, &["session_id", "generation", "root_ref"])?;
        let reference = serde_json::to_vec(&result["root_ref"]).map_err(|_| "root reference")?;
        let root: Reference = serde_json::from_value(contract::validate("ref", &reference)?).map_err(|_| "root DTO")?;
        if result["session_id"] != root.session_id || result["generation"].as_u64() != Some(root.generation) {
            return Err("root identity mismatch".into());
        }
        let response = self.provider.call("screenshot.windows", json!({
            "session_id": root.session_id,
            "generation": root.generation,
            "expected_contract_revision": "g0-candidate-2",
            "expected_domain_id": "axwindow_rooted_v1",
            "expected_association_policy": "reject_if_exclusions_v1"
        }), RPC).await;
        match response {
            Ok(response) => dto::directory(&response, app, &root),
            Err(error) if error.starts_with("rpc:") => {
                self.close_directory(&root.session_id).await?;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn sample(&mut self, frozen: &Snapshot, point: Point, target: &CgWindow, tag: &str) -> Result<Option<(Hit, Directory)>, String> {
        let Some(app) = self.apps.get(&target.pid).filter(|app| Some(app.launch_id.as_str()) == target.launch_id.as_deref()).cloned() else {
            return Ok(None);
        };
        if self.directory.as_ref().is_some_and(|directory| directory.app != app) {
            self.reset_directory().await?;
        }
        if self.directory.is_none() {
            self.directory = Some(self.open_directory(&app).await?);
        }
        let directory = self.directory.as_ref().unwrap();
        let Ok(window) = model::associate(directory, frozen, point) else { return Ok(None); };
        let Some(revision) = directory.directory_revision else { return Ok(None); };
        let request = dto::request(tag, &app, window, revision, point, vec![std::process::id(), self.provider.pid()]);
        let response = self.provider.call("screenshot.probe", request["params"].clone(), RPC).await?;
        let probe = dto::probe(&response, &request)?;
        if probe.status != "candidate" {
            if matches!(probe.reason.as_deref(), Some("directory_changed" | "directory_unreadable" | "directory_baseline_missing" | "directory_revision_mismatch")) {
                self.reset_directory().await?;
            }
            return Ok(None);
        }
        let Some(rect) = probe.clipped_bounds else { return Ok(None); };
        if rect == window.bounds || !rect.contains(point) {
            return Ok(None);
        }
        let permission = self.provider.call("permission.status", json!({}), RPC).await?;
        let permission = contract::parse(&permission)?;
        exact(&permission["result"], &["trusted"])?;
        if permission["result"]["trusted"] != true {
            return Err("AX permission unavailable".into());
        }
        Ok(Some((Hit { rect, app, window: window.reference.clone(), cg_id: target.id }, directory.clone())))
    }
}
