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

impl PublicPluginManager {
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
        let (id, revision) = {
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
            )
        };
        self.check_install_revision(Some(&revision))?;
        let guard = Replacement::claim(&id).ok_or(Error::PluginInUse)?;
        if active(&id) || self.timer_service().blocks_replacement(&id) {
            return Err(Error::PluginInUse);
        }
        Ok(Some(guard))
    }
}
