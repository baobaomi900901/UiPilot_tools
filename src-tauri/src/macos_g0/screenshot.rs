//! Geometry-only Provider consumer for the normal screenshot overlay.
use super::{
    comparison, contract, dto, finder_preview,
    model::{self, AlphaCoverage, CgWindow, Display, Snapshot, SurfaceCandidate, SurfaceEvidence},
    native, sampling,
    process::{exact, Provider},
};
pub(crate) use dto::{Point, Rect};
use dto::{App, Directory, Reference};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};
use tauri::WebviewWindow;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

const PROVIDER_SHA: &str = env!("UIPILOT_EMBEDDED_PROVIDER_SHA");
const FINDER_SHA: &str = env!("UIPILOT_EMBEDDED_FINDER_SHA");
const RPC: Duration = Duration::from_millis(850);

fn embedded_helper(name: &str, pin: &str) -> Option<PathBuf> {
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
    let helper = contents.join("Helpers").join(name);
    if helper.canonicalize().ok()? != helper {
        return None;
    }
    let mut file = std::fs::File::open(&helper).ok()?;
    if file.metadata().ok()?.len() > 32 * 1024 * 1024 {
        return None;
    }
    let mut digest = Sha256::new();
    std::io::copy(&mut file, &mut digest).ok()?;
    (format!("{:x}", digest.finalize()) == pin).then_some(helper)
}

pub(crate) async fn freeze_snapshot() -> Option<Snapshot> {
    for attempt in 0..3 {
        let snapshot = tauri::async_runtime::spawn_blocking(native::snapshot_for_freeze).await.ok()?;
        if let Ok(snapshot) = snapshot {
            if snapshot.complete {
                return Some(snapshot);
            }
            #[cfg(feature = "macos-plugin-local-qa")]
            if crate::local_launcher_smoke::screenshot_tracing() {
                crate::local_launcher_smoke::screenshot_trace(&format!("freezeIncomplete:{:?}", snapshot.cg_diagnostics));
            }
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(18)).await;
        }
    }
    None
}

pub(crate) struct FrozenWindows {
    before: Snapshot,
    after: Snapshot,
}

impl FrozenWindows {
    pub(crate) fn new(before: Snapshot, after: Snapshot) -> Option<Self> {
        (before.displays == after.displays).then_some(Self { before, after })
    }

    pub(crate) fn at(&self, point: Point) -> Option<Rect> {
        let first = model::front(&self.before, point)?;
        let last = model::front(&self.after, point)?;
        (first == last && first.layer == 0 && first.pid != std::process::id()
            && first.launch_id.is_some() && first.bounds.valid()).then_some(first.bounds)
    }
}

pub(crate) async fn finder_helper() -> Option<PathBuf> {
    tauri::async_runtime::spawn_blocking(|| embedded_helper("mac-acc-hover-preview", FINDER_SHA)).await.ok()?
}

pub(crate) fn surface_candidate(before: &Snapshot) -> Option<SurfaceCandidate> {
    let surface = sampling::surface_candidate(before, true, native::is_same_notification_center).ok()?;
    before.windows.iter().any(|window| {
        window.onscreen && window.layer == 0 && window.bounds.valid()
            && window.bounds.x < surface.display.bounds.x + surface.display.bounds.width
            && surface.display.bounds.x < window.bounds.x + window.bounds.width
            && window.bounds.y < surface.display.bounds.y + surface.display.bounds.height
            && surface.display.bounds.y < window.bounds.y + window.bounds.height
            && window.launch_id.as_deref().is_some_and(|launch| native::is_same_system_finder(window.pid, launch))
    }).then_some(surface)
}

pub(crate) async fn surface_alpha(surface: SurfaceCandidate, cancel: CancellationToken) -> Option<AlphaCoverage> {
    native::capture_surface_alpha(surface, move || !cancel.is_cancelled()).await.ok().map(|alpha| alpha.coverage)
}

pub(crate) fn surface_evidence(before: &Snapshot, after: &Snapshot, surface: SurfaceCandidate,
    first: AlphaCoverage, second: AlphaCoverage) -> Option<SurfaceEvidence> {
    if !surface.matches(before) || !surface.matches(after) || before.displays != after.displays {
        return None;
    }
    let evidence = SurfaceEvidence::new(surface, first, second)?;
    (!evidence.fully_covered()).then_some(evidence)
}

pub(crate) fn pointer_location() -> Point { native::pointer_location() }

pub(crate) fn event_clock() -> f64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    if unsafe { libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut time) } != 0 { return f64::NAN; }
    time.tv_sec as f64 + time.tv_nsec as f64 * 1e-9
}

pub(crate) fn event_point(event: &objc2_app_kit::NSEvent) -> Option<Point> { native::event_point(event) }

pub(crate) struct Elements {
    before: Snapshot,
    after: Snapshot,
    cancel: CancellationToken,
    finder: Option<PathBuf>,
    surface: Option<SurfaceEvidence>,
    provider: Mutex<Connection>,
}

#[derive(Default)]
enum Connection {
    #[default]
    Unstarted,
    Running(Box<Worker>),
    Retired,
}

#[derive(Debug, Clone)]
pub(crate) struct Hit {
    pub rect: Rect,
    app: App,
    evidence: Evidence,
    cg_id: u32,
}

impl Hit {
    fn from_probe(probe: dto::Probe, app: App, window: &dto::Window, cg_id: u32, point: Point) -> Option<Self> {
        let (rect, raw_bounds) = probe.clipped_bounds.zip(probe.bounds)?;
        if rect == window.bounds || !rect.contains(point) {
            return None;
        }
        Some(Self {
            rect, app, cg_id,
            evidence: Evidence::Strict(VerifiedGeometry { window_bounds: window.bounds, raw_bounds }),
        })
    }
}

/// The RPC validates its own directory revision and opaque window ref.
/// The lock compares independent, validated geometry across requests instead.
#[derive(Debug, Clone, PartialEq)]
struct VerifiedGeometry {
    window_bounds: Rect,
    raw_bounds: Rect,
}

#[derive(Debug, Clone)]
enum Evidence {
    Strict(VerifiedGeometry),
    Finder(Box<FinderEvidence>),
}

#[derive(Debug, Clone)]
struct FinderEvidence {
    catalog: Directory,
    surface: bool,
}

impl Hit {
    pub fn lockable(&self) -> bool { matches!(self.evidence, Evidence::Strict(_)) }

    fn same_crop(&self, fresh: &Self) -> bool {
        self.app == fresh.app && self.cg_id == fresh.cg_id && self.rect == fresh.rect
    }

    pub fn same_strict_target(&self, fresh: &Self) -> bool {
        self.same_crop(fresh) && matches!((&self.evidence, &fresh.evidence),
            (Evidence::Strict(old), Evidence::Strict(new)) if old == new)
    }

    pub fn same_offer(&self, fresh: &Self) -> bool {
        if self.same_strict_target(fresh) { return true; }
        self.same_crop(fresh) && matches!((&self.evidence, &fresh.evidence),
            (Evidence::Finder(old), Evidence::Finder(new)) if old.surface == new.surface
                && finder_preview::same_excluded_catalog(&old.catalog, &new.catalog))
    }

    pub fn matches_confirmation(&self, fresh: &Self) -> bool {
        if self.lockable() { return self.same_strict_target(fresh); }
        self.same_offer(fresh) || fresh.lockable() && self.same_crop(fresh)
    }

    #[cfg(test)]
    pub(crate) fn synthetic_verified(rect: Rect) -> Self {
        Self {
            rect,
            app: App { pid: 11, launch_id: "p11-1-1".into() },
            cg_id: 70,
            evidence: Evidence::Strict(VerifiedGeometry {
                raw_bounds: rect,
                window_bounds: Rect { x: 0., y: 0., width: 1024., height: 768. },
            }),
        }
    }

    #[cfg(test)]
    pub(crate) fn synthetic_preview(rect: Rect) -> Self {
        let mut hit = Self::synthetic_verified(rect);
        let examples: serde_json::Value =
            serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/examples.json"))).unwrap();
        let source = examples["examples"].as_array().unwrap().iter()
            .find(|e| e["definition"] == "windows_response" && e["value"]["result"]["status"] == "available").unwrap();
        let mut catalog: Directory = serde_json::from_value(source["value"]["result"].clone()).unwrap();
        catalog.raw_count = Some(catalog.windows.len() as u64 + 1);
        catalog.excluded_count = Some(1);
        hit.evidence = Evidence::Finder(Box::new(FinderEvidence { catalog, surface: false }));
        hit
    }
}

struct Worker {
    provider: Provider,
    apps: HashMap<u32, App>,
    directory: Option<(Reference, Directory)>,
}

impl Elements {
    pub fn new(before: Snapshot, after: Snapshot, displays: &[crate::macos_capture::Display],
        cancel: CancellationToken, finder: Option<PathBuf>, surface: Option<SurfaceEvidence>) -> Option<Self> {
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
        Some(Self { before, after, cancel, finder, surface, provider: Mutex::default() })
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
        self.cancel.cancel();
        let connection = std::mem::take(&mut *self.provider.lock().await);
        if let Connection::Running(worker) = connection {
            worker.provider.shutdown().await;
        }
    }

    pub async fn probe(&self, id: u32, point: Point, masks: HashMap<u32, u32>, token: &str, sequence: u64, expected: Option<&Hit>) -> Option<Hit> {
        let click = expected.is_some();
        let preview = expected.filter(|expected| !expected.lockable());
        // A click can wait for the one active hover to finish. Hover work never queues.
        let mut connection = if click {
            tokio::time::timeout(Duration::from_millis(1100), self.provider.lock()).await.ok()?
        } else {
            self.provider.try_lock().ok()?
        };
        if self.cancel.is_cancelled() {
            return None;
        }
        let current = current_snapshot(masks.clone()).await.or_else(|| {
            #[cfg(feature = "macos-plugin-local-qa")]
            crate::local_launcher_smoke::screenshot_trace("currentSnapshotUnavailable");
            None
        })?;
        #[cfg(feature = "macos-plugin-local-qa")]
        if crate::local_launcher_smoke::screenshot_tracing() {
            for observation in [&self.after, &current] {
                if let Err(reason) = model::stable_window_at_reason(&self.before, observation, point) {
                    crate::local_launcher_smoke::screenshot_trace(&format!("stableWindow:{reason}:{:?}", observation.cg_diagnostics));
                }
            }
        }
        let strict_target = model::stable_window_at(&self.before, &self.after, point)
            .filter(|target| model::stable_window_at(&self.before, &current, point) == Some(*target));
        let surface = self.surface.as_ref().filter(|_| strict_target.is_none()
            && (!click || preview.is_some_and(|offer| matches!(&offer.evidence, Evidence::Finder(e) if e.surface))));
        let target = match surface {
            Some(proof) => proof.target(&self.before, &self.after, &current, point).ok()?,
            None => strict_target?,
        };
        if (surface.is_some() || preview.is_some())
            && !native::is_same_system_finder(target.pid, target.launch_id.as_deref()?) {
            return None;
        }
        if target.pid == std::process::id() || expected.is_some_and(|offer| offer.cg_id != target.id
            || offer.app.pid != target.pid || Some(offer.app.launch_id.as_str()) != target.launch_id.as_deref())
        {
            return None;
        }
        if matches!(*connection, Connection::Unstarted) {
            #[cfg(feature = "macos-plugin-local-qa")]
            crate::local_launcher_smoke::screenshot_trace("providerStart");
            *connection = Connection::Retired;
            let helper = tauri::async_runtime::spawn_blocking(|| embedded_helper("mac-acc-provider", PROVIDER_SHA)).await.ok()??;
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
                Err(error) => {
                    #[cfg(feature = "macos-plugin-local-qa")]
                    if crate::local_launcher_smoke::screenshot_tracing() {
                        crate::local_launcher_smoke::screenshot_trace(&format!("providerHandshake:{error}"));
                    }
                    let _ = error;
                    provider.shutdown().await;
                    return None;
                }
            }
        }
        let Connection::Running(worker) = &mut *connection else { return None; };
        #[cfg(feature = "macos-plugin-local-qa")]
        crate::local_launcher_smoke::screenshot_trace("providerReady");
        let tag = format!("shot/{}/{sequence}", &token[..12]);
        let started = Instant::now();
        let hit = async {
            if let Some(app) = worker.apps.get(&target.pid)
                .filter(|app| Some(app.launch_id.as_str()) == target.launch_id.as_deref()).cloned() {
                worker.ensure_directory(&app).await?;
                if click { worker.refresh_directory(&app).await?; }
                let finder = self.finder.as_ref().filter(|_| {
                    comparison::eligible(true, true, true, true, true, &app, &worker.directory.as_ref().unwrap().1)
                        && native::is_same_system_finder(target.pid, &app.launch_id)
                });
                match (finder, preview, click) {
                    (Some(path), Some(offer), true) => return worker.confirm_finder_rectangle(
                        path, offer, &self.before, target, surface.is_some(), self.cancel.clone()).await,
                    (Some(path), None, false) => return worker.finder_preview(
                        path, token, sequence, &self.before, point, target, surface.is_some(), self.cancel.clone()).await,
                    _ => {}
                }
                if surface.is_none() {
                    return worker.sample(&self.before, point, target, &tag, app).await;
                }
            }
            Ok(None)
        }.await;
        let (candidate, directory) = match hit {
            Ok(value) => {
                #[cfg(feature = "macos-plugin-local-qa")]
                if value.is_none() {
                    crate::local_launcher_smoke::screenshot_trace("providerReturnedNoElement");
                }
                value?
            }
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
        if !candidate.rect.inside(self.display(id)?.bounds) || self.cancel.is_cancelled() {
            return None;
        }
        let latest = current_snapshot(masks).await?;
        if candidate.lockable() {
            return model::publication_is_valid(&directory, &self.before, &self.after, &latest, point, candidate.rect)
                .then_some(candidate);
        }
        if started.elapsed() > Duration::from_millis(1500)
            || !native::is_same_system_finder(candidate.app.pid, &candidate.app.launch_id) {
            return None;
        }
        let visible = match surface {
            Some(proof) => proof.rect_visible(&self.before, &self.after, &latest, point, target, candidate.rect).is_ok(),
            None => model::stable_visible_rect(&self.before, &self.after, point, candidate.rect)
                && model::stable_visible_rect(&self.before, &latest, point, candidate.rect),
        };
        visible.then_some(candidate)
    }
}

fn current_preview_catalog(painted: &Directory, fresh: &Directory) -> bool {
    fresh.directory_revision > painted.directory_revision && finder_preview::same_excluded_catalog(painted, fresh)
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
    async fn ensure_directory(&mut self, app: &App) -> Result<(), String> {
        if self.directory.as_ref().is_some_and(|(_, directory)| directory.app != *app) {
            self.reset_directory().await?;
        }
        if self.directory.is_none() {
            self.directory = Some(self.open_directory(app).await?);
        }
        Ok(())
    }

    async fn refresh_directory(&mut self, app: &App) -> Result<(), String> {
        let (root, previous) = self.directory.take().ok_or("missing window directory")?;
        let refreshed = self.read_directory(app, &root).await;
        match refreshed {
            Ok(directory) if directory.directory_revision > previous.directory_revision => {
                self.directory = Some((root, directory));
                Ok(())
            }
            Ok(directory) if !directory.directory_complete => {
                self.close_directory(&root.session_id).await?;
                Err("rpc:directory_incomplete".into())
            }
            Ok(_) => Err("directory revision did not advance".into()),
            Err(error) => {
                if error.starts_with("rpc:") && error != "rpc:permission_denied" {
                    self.close_directory(&root.session_id).await?;
                }
                Err(error)
            }
        }
    }

    async fn reset_directory(&mut self) -> Result<(), String> {
        if let Some((root, _)) = self.directory.take() {
            self.close_directory(&root.session_id).await?;
        }
        Ok(())
    }

    async fn close_directory(&mut self, session: &str) -> Result<(), String> {
        self.provider.call("session.close", json!({ "session_id": session }), RPC).await?;
        Ok(())
    }

    async fn open_directory(&mut self, app: &App) -> Result<(Reference, Directory), String> {
        let response = self.provider.call("tree.open", json!({ "app": app }), RPC).await?;
        let value = contract::parse(&response)?;
        let result = &value["result"];
        exact(result, &["session_id", "generation", "root_ref"])?;
        let reference = serde_json::to_vec(&result["root_ref"]).map_err(|_| "root reference")?;
        let root: Reference = serde_json::from_value(contract::validate("ref", &reference)?).map_err(|_| "root DTO")?;
        if result["session_id"] != root.session_id || result["generation"].as_u64() != Some(root.generation) {
            return Err("root identity mismatch".into());
        }
        match self.read_directory(app, &root).await {
            Ok(directory) => Ok((root, directory)),
            Err(error) if error.starts_with("rpc:") => {
                self.close_directory(&root.session_id).await?;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    async fn read_directory(&mut self, app: &App, root: &Reference) -> Result<Directory, String> {
        let response = self.provider.call("screenshot.windows", json!({
            "session_id": root.session_id,
            "generation": root.generation,
            "expected_contract_revision": "g0-candidate-2",
            "expected_domain_id": "axwindow_rooted_v1",
            "expected_association_policy": "reject_if_exclusions_v1"
        }), RPC).await;
        dto::directory(&response?, app, root)
    }

    async fn sample(&mut self, frozen: &Snapshot, point: Point, target: &CgWindow, tag: &str, app: App)
        -> Result<Option<(Hit, Directory)>, String> {
        let (_, directory) = self.directory.as_ref().unwrap();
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
        let Some(hit) = Hit::from_probe(probe, app, window, target.id, point) else { return Ok(None); };
        let directory = directory.clone();
        self.require_trust().await?;
        Ok(Some((hit, directory)))
    }

    async fn require_trust(&mut self) -> Result<(), String> {
        let permission = self.provider.call("permission.status", json!({}), RPC).await?;
        let permission = contract::parse(&permission)?;
        exact(&permission["result"], &["trusted"])?;
        if permission["result"]["trusted"] != true {
            return Err("AX permission unavailable".into());
        }
        Ok(())
    }

    async fn confirm_finder_rectangle(&mut self, path: &std::path::Path, offer: &Hit, frozen: &Snapshot,
        target: &CgWindow, surface: bool, cancel: CancellationToken) -> Result<Option<(Hit, Directory)>, String> {
        let Evidence::Finder(evidence) = &offer.evidence else { return Ok(None); };
        let (_, directory) = self.directory.as_ref().unwrap();
        if surface != evidence.surface || !current_preview_catalog(&evidence.catalog, directory)
            || model::finder_preview_competitors(directory, frozen, target).is_none()
        {
            return Ok(None);
        }
        let catalog = directory.clone();
        let permission = comparison::run_child(path, &["--permission-status".into()], cancel).await;
        if !permission.is_ok_and(|bytes| finder_preview::trusted(&bytes)) {
            return Ok(None);
        }
        self.require_trust().await?;
        // The geometry comes from the host's painted offer, never a new helper sample.
        let mut hit = offer.clone();
        hit.evidence = Evidence::Finder(Box::new(FinderEvidence { catalog: catalog.clone(), surface }));
        Ok(Some((hit, catalog)))
    }

    async fn finder_preview(&mut self, path: &std::path::Path, token: &str, sequence: u64, frozen: &Snapshot,
        point: Point, target: &CgWindow, surface: bool, cancel: CancellationToken) -> Result<Option<(Hit, Directory)>, String> {
        let (root, directory) = self.directory.as_ref().unwrap();
        let Some(competing) = model::finder_preview_competitors(directory, frozen, target) else { return Ok(None); };
        let Some(session) = comparison::session_uuid(token) else { return Ok(None); };
        let root = root.clone();
        let original = directory.clone();
        let Ok(args) = comparison::sample_args(&session, sequence, &original.app, point, target.bounds) else { return Ok(None); };
        let budget = cancel.child_token();
        let expiry = budget.clone();
        let _finished = budget.clone().drop_guard();
        tokio::spawn(async move {
            tokio::select! {
                _ = expiry.cancelled() => {},
                _ = tokio::time::sleep(Duration::from_millis(1350)) => expiry.cancel(),
            }
        });
        let get_rect = || async {
            let bytes = comparison::run_child(path, &args, budget.clone()).await.ok()?;
            finder_preview::decode(&bytes, &session, sequence, point, target.bounds).ok()
        };
        let Some(rect) = get_rect().await else { return Ok(None); };
        if rect == target.bounds || (surface || competing) && get_rect().await != Some(rect) {
            return Ok(None);
        }
        let fresh = self.read_directory(&original.app, &root).await?;
        let matching = fresh.directory_revision > original.directory_revision
            && finder_preview::same_excluded_catalog(&original, &fresh);
        self.directory = Some((root, fresh.clone()));
        if !matching { return Ok(None); }
        let permission = comparison::run_child(path, &["--permission-status".into()], budget.clone()).await;
        if !permission.is_ok_and(|bytes| finder_preview::trusted(&bytes)) {
            return Ok(None);
        }
        self.require_trust().await?;
        Ok(Some((Hit {
            rect, app: original.app, cg_id: target.id,
            evidence: Evidence::Finder(Box::new(FinderEvidence { catalog: fresh.clone(), surface })),
        }, fresh)))
    }
}


#[cfg(test)]
mod click_tests {
    use super::*;

    #[test]
    fn finder_pixel_confirmation_requires_a_new_unchanged_excluded_catalog() {
        let offer = Hit::synthetic_preview(Rect { x: 0., y: 0., width: 40., height: 20. });
        let Evidence::Finder(evidence) = offer.evidence else { panic!("preview fixture"); };
        let painted = evidence.catalog;
        let mut fresh = painted.clone();
        assert!(!current_preview_catalog(&painted, &fresh));
        fresh.directory_revision = painted.directory_revision.map(|revision| revision + 1);
        assert!(current_preview_catalog(&painted, &fresh));
        fresh.excluded_count = Some(0);
        assert!(!current_preview_catalog(&painted, &fresh));
    }

    #[test]
    fn independent_strict_probes_at_nearby_points_accept_new_refs_only_for_same_geometry() {
        let examples: serde_json::Value =
            serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/examples.json"))).unwrap();
        let template = examples["examples"].as_array().unwrap().iter()
            .find(|sample| sample["definition"] == "probe_response" && sample["value"]["result"]["status"] == "candidate")
            .unwrap()["value"].clone();
        let result = &template["result"];
        let app = serde_json::from_value::<App>(result["app"].clone()).unwrap();
        let outer = serde_json::from_value::<Rect>(result["window_bounds"].clone()).unwrap();
        let clipped = serde_json::from_value::<Rect>(result["clipped_bounds"].clone()).unwrap();
        let make = |window_ref: &str, revision: u64, x: f64, cg_id: u32| {
            let mut response = template.clone();
            response["result"]["request_tag"] = json!(format!("test-{revision}"));
            response["result"]["window_ref"]["element_ref"] = json!(window_ref);
            response["result"]["directory_revision"] = json!(revision);
            let window = dto::Window {
                reference: serde_json::from_value(response["result"]["window_ref"].clone()).unwrap(),
                bounds: outer, minimized: false, geometry_state: "available".into(),
            };
            let point = Point { x: clipped.x + x * clipped.width, y: clipped.y + clipped.height / 2. };
            let request = dto::request(&format!("test-{revision}"), &app, &window, revision, point, vec![]);
            let probe = dto::probe(&serde_json::to_vec(&response).unwrap(), &request).unwrap();
            Hit::from_probe(probe, app.clone(), &window, cg_id, point).unwrap()
        };
        let hover = make("r1-21", 8, 0.4, 111);
        let fresh = make("r1-52", 9, 0.5, 111);
        assert!(hover.same_strict_target(&fresh));
        assert!(!hover.same_strict_target(&make("r1-52", 9, 0.5, 222)));

        let mut different = fresh;
        let Evidence::Strict(ref mut geometry) = different.evidence else { panic!("strict fixture"); };
        geometry.raw_bounds.width += 1.;
        assert!(!hover.same_strict_target(&different));
        let preview = Hit::synthetic_preview(hover.rect);
        assert!(!hover.matches_confirmation(&preview));
    }
}
