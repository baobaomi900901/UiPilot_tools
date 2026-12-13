//! The update service supplies immutable verified payloads. Only this host owns
//! the installed snapshot, its revision, the preview tokens and runtime leases.
use super::*;
use crate::public_plugins::{
    manifest::{parse_canonical_version, PublicPackageError},
    notifications_macos::UpdateHold,
    official_origin::{archive_matches, manifest_matches},
    package_macos::archive_package,
};
use crate::updates::{Entry, OfficialArchive, OfficialTarget};

pub(crate) struct OfficialPlugins {
    state: Arc<ManagementState>,
    root: PathBuf,
}
impl OfficialPlugins {
    pub(crate) fn new(state: Arc<ManagementState>, root: PathBuf) -> Self {
        Self { state, root }
    }

    pub(crate) fn checked_official_targets(
        &self,
    ) -> std::result::Result<Vec<OfficialTarget>, &'static str> {
        const BUSY: &str = "暂时无法读取已安装插件，请重试";
        if !self
            .root
            .join("plugin-management-v1")
            .try_exists()
            .map_err(|_| BUSY)?
        {
            return Ok(Vec::new());
        }
        self.state
            .with(&self.root, |m| Ok(m.host.official_targets()?))
            .map_err(|_| BUSY)
    }

    #[cfg(test)]
    pub(crate) fn official_targets(&self) -> Vec<OfficialTarget> {
        self.checked_official_targets().unwrap()
    }

    pub(crate) fn validate_official_archive(&self, bytes: &[u8], entry: &Entry) -> bool {
        if !archive_matches(bytes, entry) {
            return false;
        }
        let runtime = self.state.panel_runtime.get().and_then(Weak::upgrade);
        let roles = runtime
            .as_ref()
            .and_then(|r| r.signed_surfaces().or(r.main_results_only().then_some(0)));
        let candidate = self.state.network_candidate.load(Ordering::Acquire);
        // ZIP expansion must not block management while a background download completes.
        archive_package(
            bytes,
            &PublicPluginHost::current(PublicPlatform::Macos),
            candidate,
            roles,
        )
        .is_ok_and(|p| manifest_matches(p.manifest(), entry))
    }
}

pub(super) fn package_error(error: PublicPackageError) -> Error {
    match error {
        PublicPackageError::InvalidPackage => Error::InvalidPackage,
        PublicPackageError::IncompatiblePlatform => Error::IncompatiblePlatform,
        PublicPackageError::IncompatibleApi => Error::IncompatibleApi,
        PublicPackageError::UnsupportedPermission => Error::UnsupportedPermission,
    }
}

impl Management {
    fn archive_profile(&self) -> (bool, Option<u8>) {
        (
            self.network_candidate,
            self.signed_surfaces.or(self.main_results_only.then_some(0)),
        )
    }

    pub(super) fn archive(
        &self,
        bytes: &[u8],
        entry: Option<&Entry>,
    ) -> Result<(VerifiedPackage, InstallOrigin)> {
        if entry.is_some_and(|e| !archive_matches(bytes, e)) {
            return Err(Error::InvalidPackage);
        }
        let (candidate, roles) = self.archive_profile();
        let package = archive_package(
            bytes,
            &PublicPluginHost::current(PublicPlatform::Macos),
            candidate,
            roles,
        )
        .map_err(package_error)?;
        let origin = InstallOrigin::from_archive(package.manifest(), package.digest(), entry)
            .map_err(|_| Error::InvalidPackage)?;
        Ok((package, origin))
    }

    pub(crate) fn prepare_official(
        &mut self,
        archive: OfficialArchive,
        expected: &str,
    ) -> Result<Preview> {
        let current = self.expected(expected)?;
        let OfficialArchive {
            target,
            entry,
            bytes,
        } = archive;
        if self.selection.is_some() || self.pending.is_some() {
            return Err(Error::Busy);
        }
        if !self.batch.items.is_empty()
            && (self.batch.revision != expected
                || self
                    .batch
                    .items
                    .values()
                    .any(|p| !p.official || p.prepared.package().manifest().plugin_id == target.id))
        {
            return Err(Error::Stale);
        }
        let parse = |v: &str| parse_canonical_version(v).ok_or(Error::InvalidPackage);
        let next = parse(&entry.version)?;
        let old = parse(&target.version)?;
        if target.id != entry.plugin_id
            || next < old
            || (next == old && target.bound)
            || !self.host.official_targets()?.contains(&target)
        {
            return Err(Error::Stale);
        }
        let (package, origin) = self.archive(&bytes, Some(&entry))?;
        let preview = self.preview_package(current, package, origin, None, true)?;
        let item = self.pending.take().ok_or(Error::Stale)?;
        // A batch is kept at the revision displayed to the user. Only a
        // successful commit of a member of this batch can advance it.
        self.batch.revision = expected.into();
        self.batch.items.insert(preview.token.clone(), item);
        Ok(preview)
    }
}

struct AppHold {
    updating: Arc<AtomicBool>,
    _tasks: Option<UpdateHold>,
}
impl Drop for AppHold {
    fn drop(&mut self) {
        self._tasks.take();
        self.updating.store(false, Ordering::Release);
    }
}

impl ManagementState {
    // Called under the inventory mutex which also serializes document
    // attachment and execution. Timer and delayed-message calls have their
    // own authority, held until the inventory write or App handoff finishes.
    fn hold_activity(
        &self,
        manager: Option<&Management>,
        plugin: Option<&str>,
    ) -> Result<Option<UpdateHold>> {
        if manager.is_some_and(|m| m.host.active_for_update(plugin))
            || self
                .panels
                .try_lock()
                .map_or(true, |d| d.active_for_update())
            || self
                .windows
                .try_lock()
                .map_or(true, |d| d.active_for_update(plugin))
        {
            return Err(Error::PluginInUse);
        }
        match self.notifications.get() {
            Some(host) => host
                .hold_for_update(plugin, self.timers.get().map(Arc::as_ref))
                .map(Some)
                .ok_or(Error::PluginInUse),
            None if self.timers.get().is_none() => Ok(None),
            None => Err(Error::PluginInUse),
        }
    }

    pub(super) fn hold_replacement(
        &self,
        m: &mut Management,
        token: &str,
    ) -> Result<Option<UpdateHold>> {
        let p = m
            .pending
            .as_ref()
            .filter(|p| p.token == token)
            .ok_or(Error::Stale)?;
        if !p.official || m.host.source_only(&p.prepared) {
            return Ok(None);
        }
        let hold = self.hold_activity(Some(m), Some(&p.prepared.package().manifest().plugin_id));
        if hold.is_err() {
            // One failed item must not leave an active preview blocking siblings.
            m.pending = None;
        }
        hold
    }

    pub(crate) fn begin_app_update(
        &self,
    ) -> std::result::Result<impl Drop + Send + 'static, &'static str> {
        const BUSY: &str = "请先关闭插件窗口或面板，结束计时并等待后台任务完成，再重试安装";
        let state = self.inner.try_lock().map_err(|_| BUSY)?;
        if self.updating.load(Ordering::Acquire)
            || self.secret_write_pending.load(Ordering::Acquire)
            || state.as_ref().is_some_and(|m| m.selection.is_some())
            || self.staged_probe.try_lock().map_or(true, |probe| {
                probe
                    .upgrade()
                    .is_some_and(|active| active.load(Ordering::Acquire))
            })
        {
            return Err(BUSY);
        }
        let tasks = self.hold_activity(state.as_ref(), None).map_err(|_| BUSY)?;
        self.updating.store(true, Ordering::Release);
        Ok(AppHold {
            updating: self.updating.clone(),
            _tasks: tasks,
        })
    }
}
