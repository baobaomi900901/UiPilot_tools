use super::super::{manifest::parse_canonical_version, replacement::Replacement};
use super::*;
use crate::updates::{catalog::Entry, OfficialArchive, OfficialTarget};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};

type Error = PublicPluginManagementError;

pub(super) struct OfficialRequest {
    target: OfficialTarget,
    entry: Entry,
    switch_source: bool,
    pub(super) revision: String,
}

fn target(config: &EffectivePluginConfig) -> Option<OfficialTarget> {
    if !config.installed
        || !matches!(
            config.plugin_id.as_str(),
            "com.uipilot.notes" | "com.uipilot.clipboard-history" | "com.uipilot.pomodoro"
        )
    {
        return None;
    }
    let digest = config.package_digest.as_deref()?;
    let legacy = || {
        (
            format!("legacy-{}-{digest}", config.inventory_revision),
            false,
        )
    };
    let (instance, bound) = match &config.origin {
        InstallOrigin::Development => return None,
        InstallOrigin::Legacy => legacy(),
        InstallOrigin::Archive { instance } => (instance.clone(), false),
        InstallOrigin::Official {
            instance,
            id,
            version,
            archive,
            snapshot,
        } if config.plugin_id == *id
            && config.version == *version
            && snapshot == digest
            && archive.len() == 64
            && archive
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            && instance.len() == 32
            && instance.bytes().all(|b| b.is_ascii_hexdigit()) =>
        {
            (instance.clone(), true)
        }
        InstallOrigin::Official { .. } => legacy(),
    };
    Some(OfficialTarget {
        id: config.plugin_id.clone(),
        version: config.version.clone(),
        instance,
        bound,
    })
}

fn archive_matches(bytes: &[u8], entry: &Entry) -> bool {
    entry.size == bytes.len() as u64 && format!("{:x}", Sha256::digest(bytes)) == entry.sha256
}

fn manifest_matches(manifest: &PublicManifestV1, entry: &Entry) -> bool {
    manifest.plugin_id == entry.plugin_id
        && manifest.version == entry.version
        && manifest.minimum_host_version == entry.minimum_host_version
        && manifest.supported_platforms.len() == entry.supported_platforms.len()
        && manifest.supported_platforms.iter().all(|platform| {
            let name = match platform {
                super::super::PublicPlatform::Windows => "windows",
                super::super::PublicPlatform::Macos => "macos",
            };
            entry.supported_platforms.iter().any(|item| item == name)
        })
}

impl PendingActivation {
    // Only a reviewed official switch can reuse an active installation. A matching
    // version alone says nothing about the bytes currently installed.
    pub(super) fn source_only(&self) -> bool {
        self.official_revision.is_some()
            && matches!(self.origin, InstallOrigin::Official { .. })
            && self.previous_config.as_ref().is_some_and(|config| {
                config.enabled
                    && config.fault.is_none()
                    && config.version == self.prepared.manifest.version
                    && config.package_digest.as_deref() == Some(self.prepared.digest.as_str())
                    && target(config).is_some_and(|installed| !installed.bound)
            })
    }
}

impl ActivationData {
    // Only approvals from the same batch can follow our own inventory edits.
    pub(super) fn advance_official_revision(&mut self, previous: Option<&str>, next: u64) {
        if let Some(previous) = previous {
            for sibling in self.pending.values_mut() {
                if sibling.official_revision.as_deref() == Some(previous) {
                    sibling.official_revision = Some(next.to_string());
                }
            }
        }
    }
}

impl PublicPluginManager {
    pub(super) fn bind_official_source(
        &self,
        pending: &PendingActivation,
        mutation: std::sync::MutexGuard<'_, ()>,
        effects: &mut ManagementEffects,
        observation: &mut Option<diagnostics::Attempt<'_>>,
    ) -> Result<PublicActivationCommit, Error> {
        let id = &pending.prepared.manifest.plugin_id;
        let bundle = self
            .bundles
            .confirmed_bundle(id)?
            .ok_or(Error::Unavailable)?;
        if Some(&bundle.config) != pending.previous_config.as_ref()
            || bundle.runtime.digest != pending.prepared.digest
        {
            return Err(Error::StaleInventory);
        }
        let reservation = self
            .bundles
            .reserve_inventory(id)
            .map_err(|error| match error {
                ReservationError::Busy => Error::StaleInventory,
                other => other.into(),
            })?;
        let prepared = self.state.prepare_origin(id, pending.origin.clone())?;
        drop(mutation);
        self.make_state_durable_observed(&reservation, &prepared, Some(effects), observation)?;
        let result = (|| {
            let _mutation = self.lock_mutation()?;
            let mut data = self.lock_data()?;
            let config = self.state.publish_prepared(prepared)?;
            reservation.publish(Some(bundle.with_config(config.clone())))?;
            data.advance_official_revision(
                pending.official_revision.as_deref(),
                config.inventory_revision,
            );
            Ok(PublicActivationCommit {
                mutation: mutation_from_config(&config),
                runtime: bundle.runtime.candidate(
                    bundle.activation_id,
                    bundle.admission_epoch,
                    bundle.runtime_recovery_needed,
                ),
                previous_runtime_label: None,
                source_only: true,
            })
        })();
        if result.is_err() {
            self.close_network_authority_with_effects(id, Some(effects));
        } else {
            diagnostics::phase(observation, Phase::Complete, CommitOutcome::Committed);
        }
        result
    }

    pub(crate) fn official_targets(&self) -> Vec<OfficialTarget> {
        self.state
            .configs()
            .unwrap_or_default()
            .iter()
            .filter_map(|config| {
                let item = target(config)?;
                if self.windows_builtins.reserved_for_install(&item.id)
                    || self.owner_cleanup.is_blocked(&item.id).unwrap_or(true)
                    || self.installed_manifest(config).is_err()
                {
                    return None;
                }
                Some(item)
            })
            .collect()
    }

    pub(crate) fn validate_official_archive(&self, bytes: &[u8], entry: &Entry) -> bool {
        archive_matches(bytes, entry)
            && stage_public_package(
                PublicPackageSource::ArchiveBytes(bytes.to_vec()),
                &self.staging_root,
                &self.host,
            )
            .is_ok_and(|prepared| manifest_matches(&prepared.manifest, entry))
    }

    pub(crate) fn prepare_official(
        &self,
        caller: &str,
        archive: OfficialArchive,
        switch_source: bool,
        revision: String,
        now: Instant,
    ) -> Result<PublicPluginPrepareSummary, Error> {
        let OfficialArchive {
            entry,
            bytes,
            target,
        } = archive;
        let request = OfficialRequest {
            entry,
            target,
            switch_source,
            revision,
        };
        self.prepare_source(
            caller,
            PublicPackageSource::ArchiveBytes(bytes),
            None,
            Some(request),
            now,
        )
    }

    pub(super) fn validate_target(
        &self,
        request: &OfficialRequest,
        manifest: &PublicManifestV1,
    ) -> Result<(), Error> {
        self.check_install_revision(Some(&request.revision))?;
        let current = self
            .state
            .config(&manifest.plugin_id)?
            .as_ref()
            .and_then(target)
            .ok_or(Error::StaleInventory)?;
        if current != request.target || current.bound == request.switch_source {
            return Err(Error::StaleInventory);
        }
        let installed = parse_canonical_version(&current.version).ok_or(Error::InvalidPackage)?;
        let candidate = parse_canonical_version(&manifest.version).ok_or(Error::InvalidPackage)?;
        if candidate < installed || (candidate == installed && !request.switch_source) {
            return Err(Error::RefreshVersionMismatch);
        }
        Ok(())
    }

    pub(super) fn stage_install(
        &self,
        source: PublicPackageSource,
        request: Option<&OfficialRequest>,
    ) -> Result<(PreparedPublicPlugin, InstallOrigin), Error> {
        let bytes = match source {
            PublicPackageSource::DevelopmentDirectory(_) => {
                let prepared = stage_public_package(source, &self.staging_root, &self.host)?;
                return Ok((prepared, InstallOrigin::Development));
            }
            PublicPackageSource::Archive(path) => package::read_archive(&path)?,
            PublicPackageSource::ArchiveBytes(bytes) => bytes,
        };
        // The digest and ZIP reader must observe the same immutable snapshot.
        let entry = match request {
            Some(request) => Some(request.entry.clone()),
            None => crate::updates::verified_manual_entry(&bytes),
        };
        if entry.as_ref().is_some_and(|e| !archive_matches(&bytes, e)) {
            return Err(Error::InvalidPackage);
        }
        let prepared = stage_public_package(
            PublicPackageSource::ArchiveBytes(bytes),
            &self.staging_root,
            &self.host,
        )?;
        let mut nonce = [0u8; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| Error::Unavailable)?;
        let instance = format!("{:032x}", u128::from_be_bytes(nonce));
        let origin = match entry {
            None => InstallOrigin::Archive { instance },
            Some(entry) => {
                if !manifest_matches(&prepared.manifest, &entry) {
                    return Err(Error::InvalidPackage);
                }
                InstallOrigin::Official {
                    instance,
                    id: entry.plugin_id,
                    version: entry.version,
                    archive: entry.sha256,
                    snapshot: prepared.digest.clone(),
                }
            }
        };
        Ok((prepared, origin))
    }

    pub(crate) fn protect_replacement(
        &self,
        token: &str,
        active: impl FnOnce(&str) -> bool,
    ) -> Result<Option<Replacement>, Error> {
        let (id, revision, source_only) = {
            let data = self.lock_data()?;
            let pending = data.pending.get(token).ok_or(Error::InvalidToken)?;
            let Some(revision) = &pending.official_revision else {
                return Ok(None);
            };
            if pending.expires_at <= Instant::now() {
                return Err(Error::ExpiredToken);
            }
            (
                pending.prepared.manifest.plugin_id.clone(),
                revision.clone(),
                pending.source_only(),
            )
        };
        self.check_install_revision(Some(&revision))?;
        if source_only {
            return Ok(None);
        }
        let guard = Replacement::claim(&id).ok_or(Error::PluginInUse)?;
        if active(&id) || self.timer_service().blocks_replacement(&id) {
            return Err(Error::PluginInUse);
        }
        Ok(Some(guard))
    }
}
