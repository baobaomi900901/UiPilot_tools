use super::{
    app_signature,
    cache::{self, Cache, Record},
    catalog::{self, asset, digest, version, Result, INVALID, MAX_MANIFEST, MAX_PLUGIN, MAX_SETUP},
    commit_guard, eligibility, install, transport, Entry, OfficialArchive, OfficialTarget,
};
#[cfg(target_os = "macos")]
use crate::public_plugins::management_macos::OfficialPlugins as PublicPluginService;
#[cfg(windows)]
use crate::public_plugins::PublicPluginService;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex, RwLock},
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};

const APP_REPO: &str = match option_env!("UIPILOT_APP_RELEASE_REPO") {
    Some(v) => v,
    None => "",
};
const PLUGIN_REPO: &str = match option_env!("UIPILOT_PLUGIN_RELEASE_REPO") {
    Some(v) => v,
    None => "",
};
const APP_KEY: &str = match option_env!("UIPILOT_APP_UPDATE_PUBKEY") {
    Some(v) => v,
    None => "",
};
const PLUGIN_KEY: &str = match option_env!("UIPILOT_PLUGIN_UPDATE_PUBKEY") {
    Some(v) => v,
    None => "",
};
const STALE: &str = "更新已发生变化，请重新检查";
const BUSY: &str = "更新正在进行中";
const APP: &str = "app";
const CURRENT: &str = env!("UIPILOT_HOST_RELEASE");

static DIRECTORY: LazyLock<RwLock<Vec<Entry>>> = LazyLock::new(Default::default);

pub(crate) fn verified_manual_entry(archive: &[u8]) -> Option<Entry> {
    let hash = digest(archive);
    DIRECTORY
        .read()
        .ok()?
        .iter()
        .find(|e| e.size == archive.len() as u64 && e.sha256 == hash)
        .cloned()
}

#[derive(Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Candidate {
    candidate_id: String,
    version: String,
    notes: String,
    status: &'static str,
    later: bool,
    progress: Option<u64>,
    plugin_id: String,
    current_version: String,
    minimum_host_version: String,
    switch_source: bool,
}
impl Candidate {
    fn app(v: &str, notes: &str, id: &str) -> Self {
        Self {
            candidate_id: id.into(),
            version: v.into(),
            notes: notes.into(),
            status: "available",
            ..Default::default()
        }
    }
}

#[derive(Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Status {
    revision: u64,
    automatic: bool,
    busy: bool,
    current_version: String,
    plugins: Vec<Candidate>,
    app: Option<Candidate>,
    newer: Vec<Candidate>,
    message: String,
    app_error: Option<&'static str>,
    plugin_error: Option<&'static str>,
    #[serde(skip)]
    dismissed: HashSet<String>,
    #[serde(skip)]
    epoch: u64,
}
impl Status {
    fn candidates(&self) -> impl Iterator<Item = &Candidate> {
        self.app.iter().chain(&self.plugins).chain(&self.newer)
    }
    fn candidates_mut(&mut self) -> impl Iterator<Item = &mut Candidate> {
        self.app
            .iter_mut()
            .chain(&mut self.plugins)
            .chain(&mut self.newer)
    }
    fn ready(&self, id: &str) -> bool {
        self.candidates()
            .any(|c| c.status == "ready" && c.candidate_id == id)
    }
    fn begin(&mut self, requested: Option<&str>) {
        self.busy = true;
        self.message.clear();
        if let Some(id) = requested {
            let is_app = self
                .candidates()
                .find(|c| c.candidate_id == id)
                .map(|c| c.plugin_id.is_empty());
            match is_app {
                Some(true) => self.app_error = None,
                Some(false) => self.plugin_error = None,
                None => {}
            }
        } else {
            self.app_error = None;
            self.plugin_error = None;
        }
    }
    fn has_errors(&self) -> bool {
        self.app_error.is_some() || self.plugin_error.is_some()
    }
    fn checked_without_offers(&mut self, app_published: bool) {
        if !self.has_errors() && self.app.is_none() && self.plugins.is_empty() {
            self.message = if app_published {
                "当前已是最新版本"
            } else {
                "暂无可用更新"
            }
            .into();
        }
    }
    fn cancel_downloads(&mut self) {
        for item in self.candidates_mut() {
            if item.status == "downloading" {
                item.status = "available";
                item.progress = None;
            }
        }
    }
    fn publish(&mut self, mut c: Candidate) {
        c.later = self.dismissed.contains(&c.candidate_id);
        self.newer.retain(|item| item.plugin_id != c.plugin_id);
        // Only a verified replacement can take the install action away from the old package.
        if c.status != "ready"
            && self
                .candidates()
                .any(|item| item.plugin_id == c.plugin_id && item.status == "ready")
        {
            self.newer.push(c);
            return;
        }
        if c.plugin_id.is_empty() {
            self.app = Some(c);
            return;
        }
        self.plugins.retain(|p| p.plugin_id != c.plugin_id);
        self.plugins.push(c);
        self.plugins.sort_by(|a, b| a.plugin_id.cmp(&b.plugin_id));
    }
}

#[derive(Clone)]
struct Offer {
    view: Candidate,
    manifest: Arc<Vec<u8>>,
    target: Option<OfficialTarget>,
    url: String,
    size: u64,
    hash: String,
}
fn validate_app_asset(repo: &str, v: &str, url: &str) -> Result<()> {
    #[cfg(windows)]
    let (tag, name) = (format!("v{v}"), format!("UiPilot_tools_{v}_x64-setup.exe"));
    #[cfg(target_os = "macos")]
    let (tag, name) = (
        format!("macos-v{v}"),
        format!("UiPilot_{v}_aarch64.app.tar.gz"),
    );
    asset(url, repo, &name)?;
    if url != format!("https://github.com/{repo}/releases/download/{tag}/{name}") {
        return Err(INVALID);
    }
    Ok(())
}
impl Offer {
    fn key(&self) -> &str {
        self.target.as_ref().map_or(APP, |t| t.id.as_str())
    }
    fn app(manifest: Arc<Vec<u8>>) -> Result<Option<Self>> {
        let json: Value = serde_json::from_slice(&manifest).map_err(|_| INVALID)?;
        let v = json["version"]
            .as_str()
            .ok_or(INVALID)?
            .trim_start_matches('v');
        if version(v)? <= version(CURRENT)? {
            return Ok(None);
        }
        let entry = &json["platforms"][super::PLATFORM];
        let url = entry["url"].as_str().ok_or(INVALID)?;
        validate_app_asset(APP_REPO, v, url)?;
        let hash = entry["sha256"].as_str().ok_or(INVALID)?;
        let size = entry["size"].as_u64().ok_or(INVALID)?;
        if hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || !(1..=MAX_SETUP).contains(&size)
            || entry["signature"].as_str().is_none()
        {
            return Err(INVALID);
        }
        let view = Candidate::app(
            v,
            json["notes"].as_str().unwrap_or_default(),
            &format!("app:{v}:{hash}"),
        );
        Ok(Some(Self {
            view,
            manifest,
            target: None,
            url: url.into(),
            size,
            hash: hash.into(),
        }))
    }
    fn plugin(manifest: Arc<Vec<u8>>, entry: &Entry, t: OfficialTarget) -> Result<Option<Self>> {
        let new = version(&entry.version)?;
        let old = version(&t.version)?;
        if new < old || (new == old && t.bound) {
            return Ok(None);
        }
        let view = Candidate {
            candidate_id: digest(
                format!(
                    "{}:{}:{}:{}:{}",
                    t.id, t.instance, t.version, entry.version, entry.sha256
                )
                .as_bytes(),
            ),
            plugin_id: t.id.clone(),
            version: entry.version.clone(),
            current_version: t.version.clone(),
            notes: entry.notes.clone(),
            minimum_host_version: entry.minimum_host_version.clone(),
            status: if version(&entry.minimum_host_version)? > version(CURRENT)? {
                "incompatible"
            } else {
                "available"
            },
            switch_source: !t.bound,
            ..Default::default()
        };
        Ok(Some(Self {
            view,
            manifest,
            target: Some(t),
            url: entry.url.clone(),
            size: entry.size,
            hash: entry.sha256.clone(),
        }))
    }
}

pub(crate) struct UpdateService {
    app: AppHandle,
    cache: Cache,
    plugins: Arc<PublicPluginService>,
    status: Mutex<Status>,
    offers: Mutex<HashMap<String, Offer>>,
    work: tokio::sync::Mutex<()>,
    policy: tokio::sync::watch::Sender<()>,
    interrupt: tokio::sync::watch::Sender<()>,
    installing: tokio::sync::Mutex<()>,
    enabled: bool,
}
impl UpdateService {
    pub(crate) fn start(app: &AppHandle, plugins: &Arc<PublicPluginService>) {
        let Ok(path) = app.path().app_cache_dir() else {
            return;
        };
        let cache = Cache(path.join("updates"));
        // Each offline rehearsal has its own ephemeral trust roots. Never reuse
        // another rehearsal's anti-rollback history or verified installers.
        #[cfg(all(target_os = "macos", feature = "macos-update-fixture"))]
        let cache = Cache(cache.0.join(digest(PLUGIN_KEY.as_bytes())));
        let service = Self::create(app, plugins, cache);
        app.manage(service.clone());
        if !service.enabled {
            return;
        }
        tauri::async_runtime::spawn(async move {
            {
                let _owner = service.work.lock().await;
                let restore = service.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || restore.recover()).await;
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
            loop {
                let result = service.run(None).await;
                let failed = result.is_err() || service.status.lock().unwrap().has_errors();
                tokio::time::sleep(Duration::from_secs(if failed { 1800 } else { 21600 })).await;
            }
        });
    }
    fn create(app: &AppHandle, plugins: &Arc<PublicPluginService>, cache: Cache) -> Arc<Self> {
        let automatic =
            match crate::atomic_file::read_optional_bounded(&cache.0.join("automatic"), 1) {
                Ok(Some(b)) => b == b"1",
                Ok(None) => true,
                Err(_) => false,
            };
        let enabled = !tauri::is_dev()
            && super::SUPPORTED
            && catalog::valid_repo(APP_REPO)
            && catalog::valid_repo(PLUGIN_REPO)
            && !APP_KEY.is_empty()
            && !PLUGIN_KEY.is_empty()
            && eligibility::eligible(app);
        Arc::new(Self {
            app: app.clone(),
            plugins: plugins.clone(),
            cache,
            enabled,
            status: Mutex::new(Status {
                automatic,
                current_version: CURRENT.into(),
                ..Default::default()
            }),
            offers: Default::default(),
            work: Default::default(),
            policy: tokio::sync::watch::channel(()).0,
            interrupt: tokio::sync::watch::channel(()).0,
            installing: Default::default(),
        })
    }
    pub(crate) fn enabled(&self) -> bool {
        self.enabled
    }
    pub(super) fn snapshot(&self) -> Option<Status> {
        self.enabled.then(|| self.status.lock().unwrap().clone())
    }
    fn change(&self, update: impl FnOnce(&mut Status)) {
        {
            let mut state = self.status.lock().unwrap();
            update(&mut state);
            state.revision += 1;
        }
        let _ = self.app.emit_to("main", "updates://changed", ());
    }
    fn accept_catalog(&self, bytes: &[u8]) -> Result<Vec<Entry>> {
        let next = catalog::verify(bytes, PLUGIN_KEY, PLUGIN_REPO)?;
        let path = self.cache.0.join("catalog.json");
        if let Some(prior) =
            crate::atomic_file::read_optional_bounded(&path, MAX_MANIFEST).map_err(|_| INVALID)?
        {
            let old = catalog::verify(&prior, PLUGIN_KEY, PLUGIN_REPO)?;
            if !old.accepts(&next) {
                return Err("插件目录版本已过期");
            }
        }
        cache::write(&path, bytes)?;
        *DIRECTORY.write().unwrap() = next.plugins.clone();
        Ok(next.plugins)
    }
    fn targets(&self) -> Result<Vec<OfficialTarget>> {
        #[cfg(windows)]
        return Ok(self.plugins.official_targets());
        #[cfg(target_os = "macos")]
        self.plugins.checked_official_targets()
    }
    fn read_plugin(&self, t: &OfficialTarget) -> Result<(Offer, OfficialArchive)> {
        let (record, bytes) = self.cache.read(&t.id, MAX_PLUGIN)?;
        if record.instance.as_deref() != Some(t.instance.as_str()) {
            return Err(STALE);
        }
        let directory = catalog::verify(&record.manifest, PLUGIN_KEY, PLUGIN_REPO)?;
        let entry = directory
            .plugins
            .into_iter()
            .find(|e| e.plugin_id == t.id)
            .ok_or(STALE)?;
        let mut offer =
            Offer::plugin(Arc::new(record.manifest), &entry, t.clone())?.ok_or(STALE)?;
        if offer.view.status == "incompatible"
            || entry.version != record.version
            || entry.size != bytes.len() as u64
            || entry.sha256 != record.digest
            || !self.plugins.validate_official_archive(&bytes, &entry)
        {
            return Err(INVALID);
        }
        offer.view.status = "ready";
        Ok((
            offer,
            OfficialArchive {
                target: t.clone(),
                entry,
                bytes,
            },
        ))
    }
    pub(crate) fn official_archive(
        &self,
        plugin_id: &str,
        candidate_id: &str,
        switch_source: bool,
    ) -> Result<OfficialArchive> {
        if !self.enabled || !self.status.lock().unwrap().ready(candidate_id) {
            return Err(STALE);
        }
        let target = self
            .targets()?
            .into_iter()
            .find(|t| t.id == plugin_id && t.bound != switch_source)
            .ok_or(STALE)?;
        let (offer, archive) = self.read_plugin(&target)?;
        if offer.view.candidate_id != candidate_id {
            return Err(STALE);
        }
        Ok(archive)
    }
    fn read_app(&self) -> Result<(Offer, Record, Vec<u8>, Value)> {
        let (record, bytes) = self.cache.read(APP, MAX_SETUP)?;
        let mut offer = Offer::app(Arc::new(record.manifest.clone()))?.ok_or(STALE)?;
        if offer.hash != record.digest
            || offer.view.version != record.version
            || offer.size != bytes.len() as u64
        {
            return Err(INVALID);
        }
        let json: Value = serde_json::from_slice(&record.manifest).map_err(|_| INVALID)?;
        app_signature::verify(&self.app, APP_KEY, &json, &bytes).map_err(|_| INVALID)?;
        offer.view.status = "ready";
        Ok((offer, record, bytes, json))
    }
    fn recover(&self) {
        self.cache.clean_abandoned(super::cache::owner_exited);
        if let Ok(Some(bytes)) = crate::atomic_file::read_optional_bounded(
            &self.cache.0.join("catalog.json"),
            MAX_MANIFEST,
        ) {
            if let Ok(catalog) = catalog::verify(&bytes, PLUGIN_KEY, PLUGIN_REPO) {
                *DIRECTORY.write().unwrap() = catalog.plugins;
            }
        }
        match self.read_app() {
            Ok((offer, _, _bytes, _)) => {
                #[cfg(target_os = "macos")]
                // Keep the package on disk if staging fails temporarily (e.g. low space).
                if super::macos::preflight(&self.app, &offer.view.version, &_bytes).is_ok() {
                    self.remember(offer);
                }
                #[cfg(windows)]
                self.remember(offer);
            }
            Err(_) => self.cache.remove(APP),
        }
        for target in self.targets().unwrap_or_default() {
            if let Ok((offer, _)) = self.read_plugin(&target) {
                self.remember(offer);
            } else {
                self.cache.remove(&target.id)
            }
        }
    }
    fn remember(&self, offer: Offer) {
        let mut offers = self.offers.lock().unwrap();
        offers.retain(|_, previous| {
            previous.key() != offer.key()
                || (previous.view.status == "ready" && offer.view.status != "ready")
        });
        offers.insert(offer.view.candidate_id.clone(), offer.clone());
        drop(offers);
        self.change(|s| s.publish(offer.view));
    }
    pub(crate) fn refresh_installed(&self) {
        if !self.enabled {
            return;
        }
        let Ok(targets) = self.targets() else { return };
        let mut offers = self.offers.lock().unwrap();
        offers.retain(|_, o| {
            if let Some(target) = &o.target {
                if !targets.contains(target) {
                    self.cache.remove(&target.id);
                    return false;
                }
            }
            true
        });
        let valid: HashSet<_> = offers.keys().cloned().collect();
        drop(offers);
        self.change(|s| {
            s.plugins.retain(|p| valid.contains(&p.candidate_id));
            s.newer.retain(|p| valid.contains(&p.candidate_id));
        });
    }
    async fn check(&self) -> Vec<Offer> {
        let (app_feed, plugin_feed) = tokio::join!(
            transport::manifest(APP_REPO, super::APP_FEED),
            transport::manifest(PLUGIN_REPO, super::PLUGIN_FEED)
        );
        let app_published = matches!(app_feed, Ok(Some(_)));
        let mut offers = vec![];
        let app_error = match app_feed
            .and_then(|raw| raw.map_or(Ok(None), |bytes| Offer::app(Arc::new(bytes))))
        {
            Ok(offer) => {
                offers.extend(offer);
                None
            }
            Err(e) => Some(e),
        };
        let plugin_error = plugin_feed
            .and_then(|raw| {
                let Some(bytes) = raw else { return Ok(()) };
                let entries = self.accept_catalog(&bytes)?;
                let manifest = Arc::new(bytes);
                for target in self.targets()? {
                    if let Some(entry) = entries.iter().find(|e| e.plugin_id == target.id) {
                        offers.extend(Offer::plugin(manifest.clone(), entry, target)?);
                    }
                }
                Ok(())
            })
            .err();
        self.change(|s| {
            s.app_error = app_error;
            s.plugin_error = plugin_error;
            if offers.is_empty() {
                s.checked_without_offers(app_published);
            }
        });
        offers
    }

    async fn download(&self, offer: &Offer, epoch: Option<u64>) -> Result<()> {
        let mut last = None;
        let mut policy = self.policy.subscribe();
        let still_current = || epoch.is_none_or(|e| self.status.lock().unwrap().epoch == e);
        if !still_current() {
            return Err("已停止自动下载");
        }
        let request = transport::fetch(
            &offer.url,
            if offer.target.is_some() {
                MAX_PLUGIN
            } else {
                MAX_SETUP
            },
            offer.size,
            move |n| {
                if epoch.is_some_and(|e| self.status.lock().unwrap().epoch != e) {
                    return Err("已停止自动下载");
                }
                let pct = n * 100 / offer.size;
                if last != Some(pct) {
                    last = Some(pct);
                    self.change(|s| {
                        if let Some(c) = s
                            .candidates_mut()
                            .find(|c| c.candidate_id == offer.view.candidate_id)
                        {
                            c.progress = Some(pct)
                        }
                    });
                }
                Ok(())
            },
        );
        let payload = tokio::select! {
            value = request => value?,
            _ = policy.changed(), if epoch.is_some() => return Err("已停止自动下载"),
        };
        if digest(&payload) != offer.hash {
            return Err("更新包校验失败");
        }
        #[cfg(target_os = "macos")]
        if offer.target.is_none() {
            // Don't evict an earlier verified installer for a wrong-team or broken bundle.
            let raw = serde_json::from_slice(&offer.manifest).map_err(|_| INVALID)?;
            app_signature::verify(&self.app, APP_KEY, &raw, &payload)
                .map_err(|_| "更新签名无效")?;
            super::macos::preflight(&self.app, &offer.view.version, &payload)?;
        }
        let _lease = commit_guard().map_err(|_| BUSY)?;
        if let Some(t) = &offer.target {
            let directory = catalog::verify(&offer.manifest, PLUGIN_KEY, PLUGIN_REPO)?;
            let entry = directory
                .plugins
                .iter()
                .find(|e| e.plugin_id == t.id)
                .ok_or(STALE)?;
            if !self.targets()?.contains(t)
                || !self.plugins.validate_official_archive(&payload, entry)
            {
                return Err(STALE);
            }
        } else {
            #[cfg(windows)]
            {
                let raw = serde_json::from_slice(&offer.manifest).map_err(|_| INVALID)?;
                app_signature::verify(&self.app, APP_KEY, &raw, &payload)
                    .map_err(|_| "更新签名无效")?;
            }
        }
        if epoch.is_some_and(|e| self.status.lock().unwrap().epoch != e) {
            return Err("已停止自动下载");
        }
        let meta = Record {
            schema: 1,
            platform: super::PLATFORM.into(),
            version: offer.view.version.clone(),
            completed_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| INVALID)?
                .as_secs(),
            size: offer.size,
            manifest: (*offer.manifest).clone(),
            instance: offer.target.as_ref().map(|t| t.instance.clone()),
            digest: offer.hash.clone(),
            attempted: false,
        };
        self.cache
            .save_if(offer.key(), &meta, &payload, still_current)?;
        let mut ready = offer.clone();
        ready.view.status = "ready";
        self.remember(ready);
        Ok(())
    }

    async fn run(&self, requested: Option<&str>) -> Result<()> {
        let mut interrupt = self.interrupt.subscribe();
        let _work = self.work.try_lock().map_err(|_| BUSY)?;
        self.refresh_installed();
        self.change(|s| s.begin(requested));
        let result = tokio::select! {
            result = self.process(requested) => result,
            _ = interrupt.changed() => {
                self.change(Status::cancel_downloads);
                Ok(())
            }
        };
        self.refresh_installed();
        self.change(|s| {
            s.busy = false;
            if let Err(e) = result {
                s.message = e.into()
            }
        });
        result
    }
    async fn process(&self, requested: Option<&str>) -> Result<()> {
        let candidates = if let Some(id) = requested {
            let offer = self.offers.lock().unwrap().get(id).cloned().ok_or(STALE)?;
            if !self
                .status
                .lock()
                .unwrap()
                .candidates()
                .any(|c| c.candidate_id == id && matches!(c.status, "available" | "failed"))
            {
                return Err(STALE);
            }
            vec![offer]
        } else {
            self.check().await
        };
        for offer in candidates {
            let c = &offer.view;
            let current = self
                .status
                .lock()
                .unwrap()
                .candidates()
                .find(|item| item.plugin_id == c.plugin_id)
                .cloned();
            let keep = current.as_ref().filter(|v| v.status == "ready");
            if keep.is_some_and(|old| version(&old.version) >= version(&c.version)) {
                continue;
            }
            self.remember(offer.clone());
            let (auto, epoch) = {
                let s = self.status.lock().unwrap();
                (s.automatic, s.epoch)
            };
            if c.status == "incompatible" || (requested.is_none() && (!auto || c.switch_source)) {
                continue;
            }
            self.change(|s| {
                s.publish(Candidate {
                    status: "downloading",
                    ..c.clone()
                })
            });
            if let Err(e) = self
                .download(&offer, requested.is_none().then_some(epoch))
                .await
            {
                self.change(|s| {
                    s.publish(Candidate {
                        status: if s.epoch != epoch {
                            "available"
                        } else {
                            "failed"
                        },
                        ..c.clone()
                    });
                    if requested.is_some() || s.epoch == epoch {
                        if c.plugin_id.is_empty() {
                            s.app_error = Some(e);
                        } else {
                            s.plugin_error.get_or_insert(e);
                        }
                    }
                });
            }
        }
        // Channel failures are in the snapshot. Only reject IPC for action-level errors.
        Ok(())
    }
    async fn install(self: Arc<Self>, id: String) -> Result<()> {
        let _installation = self.installing.try_lock().map_err(|_| BUSY)?;
        // A verified local Setup stays usable during a slow background request.
        if !self
            .status
            .lock()
            .unwrap()
            .app
            .as_ref()
            .is_some_and(|app| app.status == "ready" && app.candidate_id == id)
        {
            return Err(STALE);
        }
        self.interrupt.send_replace(());
        let _work = self.work.lock().await;
        let service = self.clone();
        tauri::async_runtime::spawn_blocking(move || service.install_cached(&id))
            .await
            .map_err(|_| STALE)?
    }
    fn install_cached(&self, id: &str) -> Result<()> {
        let _lease = commit_guard().map_err(|_| BUSY)?;
        let app_ready = self
            .status
            .lock()
            .unwrap()
            .app
            .as_ref()
            .is_some_and(|c| c.status == "ready" && c.candidate_id == id);
        if !app_ready || !eligibility::eligible(&self.app) {
            return Err(STALE);
        }
        let (offer, mut meta, bytes, json) = self.read_app().inspect_err(|_| {
            self.cache.remove(APP);
            self.offers.lock().unwrap().remove(id);
            self.change(|s| {
                s.app = s
                    .newer
                    .iter()
                    .position(|c| c.plugin_id.is_empty())
                    .map(|i| s.newer.remove(i));
            });
        })?;
        if offer.view.candidate_id != id {
            return Err(STALE);
        }
        meta.attempted = true;
        self.cache.save(APP, &meta, &bytes)?;
        #[cfg(windows)]
        return install::install(&self.app, APP_KEY, &json, &bytes)
            .map_err(|_| "安装未完成，可稍后重试");
        #[cfg(target_os = "macos")]
        install::install(&self.app, APP_KEY, &json, &bytes)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Action {
    action: String,
    candidate_id: Option<String>,
    enabled: Option<bool>,
}

fn service(window: &tauri::WebviewWindow) -> Result<Arc<UpdateService>> {
    crate::host_capabilities::require_main(window)?;
    window
        .try_state::<Arc<UpdateService>>()
        .map(|s| s.inner().clone())
        .ok_or(STALE)
}

#[tauri::command]
pub(crate) fn update_status(window: tauri::WebviewWindow) -> Result<Option<Status>> {
    Ok(service(&window)?.snapshot())
}

#[tauri::command]
pub(crate) async fn update_action(window: tauri::WebviewWindow, input: Action) -> Result<()> {
    let updates = service(&window)?;
    if !updates.enabled {
        return Err(STALE);
    }
    match (input.action.as_str(), input.candidate_id, input.enabled) {
        ("automatic", None, Some(enabled)) => {
            cache::write(
                &updates.cache.0.join("automatic"),
                if enabled { b"1" } else { b"0" },
            )?;
            updates.change(|s| {
                s.automatic = enabled;
                s.epoch += 1;
            });
            updates.policy.send_replace(());
            Ok(())
        }
        ("check", None, None) => updates.run(None).await,
        ("download", Some(id), None) => updates.run(Some(&id)).await,
        ("later", Some(id), None) => {
            updates.change(|s| {
                if s.ready(&id) {
                    s.dismissed.insert(id.clone());
                    for c in s.candidates_mut() {
                        if c.candidate_id == id {
                            c.later = true
                        }
                    }
                }
            });
            Ok(())
        }
        ("install", Some(id), None) => updates.install(id).await,
        _ => Err(STALE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_platform_asset_at_the_exact_version_tag_can_be_downloaded() {
        let repo = "org/releases";
        let win="https://github.com/org/releases/releases/download/v2.3.1/UiPilot_tools_2.3.1_x64-setup.exe";
        let mac="https://github.com/org/releases/releases/download/macos-v2.3.1/UiPilot_2.3.1_aarch64.app.tar.gz";
        let (own, foreign) = if cfg!(windows) {
            (win, mac)
        } else {
            (mac, win)
        };
        assert!(validate_app_asset(repo, "2.3.1", own).is_ok());
        for bad in [
            foreign.to_string(),
            own.replace("org/", "other/"),
            own.replace("2.3.1", "2.3.2"),
            format!("{own}?token=unexpected"),
        ] {
            assert!(validate_app_asset(repo, "2.3.1", &bad).is_err());
        }
        let current = serde_json::json!({"version":CURRENT});
        assert!(Offer::app(Arc::new(serde_json::to_vec(&current).unwrap()))
            .unwrap()
            .is_none());
    }
    #[test]
    fn newer_download_preserves_ready_app_or_plugin_until_verified() {
        for plugin_id in ["", "plugin"] {
            let mut state = Status::default();
            let mut first = Candidate::app("1.2.3", "", "old");
            first.plugin_id = plugin_id.into();
            first.status = "ready";
            state.dismissed.insert("old".into());
            state.publish(first);
            let mut next = Candidate::app("1.3.0", "", "new");
            next.plugin_id = plugin_id.into();
            for phase in ["available", "downloading", "failed"] {
                next.status = phase;
                state.publish(next.clone());
                assert!(state.ready("old"));
                assert!(state.candidates().next().unwrap().later);
                assert!(!state.ready("new"));
                assert_eq!(state.newer.len(), 1);
                assert_eq!(state.newer[0].status, phase);
                assert!(state.candidates().any(|item| item.candidate_id == "new"));
                if phase == "downloading" {
                    state.cancel_downloads();
                    assert_eq!(state.newer[0].status, "available");
                }
            }
            next.status = "ready";
            state.publish(next);
            assert!(state.newer.is_empty());
            assert!(!state.ready("old"));
            assert!(state.ready("new"));
            assert!(!state.candidates().next().unwrap().later);
        }
    }

    #[test]
    fn errors_are_scoped_to_the_request_and_never_report_false_success() {
        let mut status = Status::default();
        status.app_error = Some("app check");
        status.plugin_error = Some("plugin check");
        status.checked_without_offers(true);
        assert!(status.message.is_empty());
        let json = serde_json::to_value(&status).unwrap();
        assert_eq!(json["appError"], "app check");
        assert_eq!(json["pluginError"], "plugin check");
        status.publish(Candidate::app("2.0.0", "", "app-id"));
        status.begin(Some("app-id"));
        assert_eq!(status.app_error, None);
        assert_eq!(status.plugin_error, Some("plugin check"));
        status.begin(None);
        assert!(!status.has_errors());
    }

    #[test]
    fn empty_channel_and_current_release_have_distinct_feedback() {
        let mut status = Status::default();
        status.checked_without_offers(false);
        assert_eq!(status.message, "暂无可用更新");
        status.checked_without_offers(true);
        assert_eq!(status.message, "当前已是最新版本");
        status.message.clear();
        status.app = Some(Candidate {
            status: "ready",
            ..Default::default()
        });
        status.checked_without_offers(false);
        assert!(status.message.is_empty());
    }

    #[test]
    fn update_ipc_rejects_authority_and_limits_capabilities_to_main() {
        for field in ["url", "path", "publicKey", "installerArgs", "version"] {
            let mut input = serde_json::json!({"action":"install","candidateId":"current"});
            input[field] = "unexpected".into();
            assert!(serde_json::from_value::<Action>(input).is_err());
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("capabilities");
        let mut count = 0;
        for file in std::fs::read_dir(root).unwrap() {
            let path = file.unwrap().path();
            if !path.extension().is_some_and(|e| e == "json") {
                continue;
            }
            let cap: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            for permission in [
                "allow-update-status",
                "allow-update-action",
                "allow-prepare-official-plugin-update",
            ] {
                if cap["permissions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|p| p == permission)
                {
                    assert!(matches!(
                        path.file_name().and_then(|n| n.to_str()),
                        Some("main.json" | "macos-main.json")
                    ));
                    assert!(cap.get("remote").is_none());
                    assert_eq!(cap["webviews"], serde_json::json!(["main"]));
                    count += 1;
                }
            }
        }
        assert_eq!(count, 6);
    }
    #[test]
    fn interrupt_preserves_ready_package_and_resets_partial_download() {
        let mut state = Status::default();
        state.app = Some(Candidate {
            status: "ready",
            candidate_id: "old".into(),
            ..Default::default()
        });
        state.plugins.push(Candidate {
            status: "downloading",
            progress: Some(58),
            ..Default::default()
        });
        state.cancel_downloads();
        assert!(state.ready("old"));
        assert_eq!(state.plugins[0].status, "available");
        assert_eq!(state.plugins[0].progress, None);
    }
    #[test]
    fn old_confirmation_cannot_apply_replacement() {
        let mut state = Status::default();
        let mut first = Candidate::app("1.2.3", "notes", "id-one");
        first.status = "ready";
        state.app = Some(first.clone());
        assert!(state.ready("id-one"));
        first.candidate_id = "id-two".into();
        state.app = Some(first);
        assert!(!state.ready("id-one"));
    }
    #[test]
    fn installation_and_plugin_commit_exclude_each_other() {
        let lease = crate::updates::commit_guard().unwrap();
        assert!(crate::updates::commit_guard().is_err());
        drop(lease);
        assert!(crate::updates::commit_guard().is_ok());
    }
}

#[cfg(all(target_os = "macos", feature = "macos-update-fixture"))]
#[path = "fixture_plugins.rs"]
mod fixture_plugins;

#[cfg(all(target_os = "macos", feature = "macos-update-fixture"))]
pub(super) async fn verify_fixture(app: &AppHandle, root: std::path::PathBuf) -> Result<()> {
    use crate::public_plugins::management_macos::ManagementState;
    let state = Arc::new(ManagementState::default());
    let plugins = Arc::new(PublicPluginService::new(state, root.clone()));
    let fresh = || UpdateService::create(app, &plugins, Cache(root.join("isolated")));
    let service = fresh();
    if !service.enabled() {
        return Err("隔离应用未通过签名、架构、安装位置或更新配置预检");
    }
    service.run(None).await?;
    let state = service.snapshot().ok_or(INVALID)?;
    if let Some(error) = state.app_error.or(state.plugin_error) {
        return Err(error);
    }
    if CURRENT == "1.0.1" && state.app.is_none() && state.message == "当前已是最新版本" {
        return Ok(());
    }
    let ready = state
        .app
        .filter(|c| c.status == "ready" && c.version == "1.0.1")
        .ok_or("未找到已下载的测试更新")?;
    fixture_plugins::verify(app).await?;
    let recovered = fresh();
    recovered.recover();
    if !recovered
        .snapshot()
        .is_some_and(|s| s.ready(&ready.candidate_id))
    {
        return Err("离线恢复失败");
    }
    let (_, _, bytes, manifest) = recovered.read_app()?;
    super::fixture::install_copy(app, APP_KEY, manifest, &bytes)
}
