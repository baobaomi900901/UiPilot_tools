//! Resources compiled into the Windows host. The two owners keep their existing
//! data namespaces. A durable takeover switches their executable resources to host bytes.
use super::*;
use sha2::{Digest, Sha256};

struct Package {
    id: &'static str,
    manifest: &'static [u8],
    resources: &'static [(&'static str, &'static [u8])],
}

macro_rules! package {
    ($id:literal, $($file:literal),+ $(,)?) => {
        Package {
            id: $id,
            manifest: include_bytes!(concat!("../../../../examples/public-plugins/", $id, "/package/plugin.json")),
            resources: &[$(($file, include_bytes!(concat!("../../../../examples/public-plugins/", $id, "/package/", $file)))),+],
        }
    };
}

const PACKAGES: &[Package] = &[
    package!(
        "com.uipilot.ocr",
        "dist/panel-model.js",
        "dist/panel.css",
        "dist/panel.html",
        "dist/panel.js",
        "dist/providers.js",
        "dist/runtime.js"
    ),
    package!(
        "com.uipilot.translate",
        "dist/languages.js",
        "dist/panel-capabilities.js",
        "dist/panel-model.js",
        "dist/panel.css",
        "dist/panel.html",
        "dist/panel.js",
        "dist/providers.js",
        "dist/runtime.js",
        "icon.png"
    ),
];

#[derive(Default)]
pub(super) struct WindowsBuiltins {
    enabled: bool,
    active: BTreeSet<&'static str>,
}

impl WindowsBuiltins {
    pub(super) fn for_host(host: &PublicPluginHost) -> Self {
        Self {
            enabled: host.platform == super::super::PublicPlatform::Windows,
            active: BTreeSet::new(),
        }
    }

    pub(super) fn reserved_for_install(&self, id: &str) -> bool {
        self.enabled && PACKAGES.iter().any(|package| package.id == id)
    }

    pub(super) fn owns(&self, id: &str) -> bool {
        self.active.contains(id)
    }

    pub(super) fn migrate(
        &mut self,
        packages_root: &Path,
        state: &PluginStateStore,
        cleanup: &PluginOwnerCleanupStore,
        host: &PublicPluginHost,
    ) -> Result<(), PublicPluginManagementError> {
        if !self.enabled {
            return Ok(());
        }
        for package in PACKAGES {
            if cleanup
                .is_blocked(package.id)
                .map_err(|_| PublicPluginManagementError::Unavailable)?
            {
                state.defer_builtin_until_restart(package.id)?;
                continue;
            }
            let digest = package.digest();
            let previous = state.config(package.id)?;
            if previous.as_ref().is_some_and(|config| {
                config.installed && config.package_digest.as_ref() == Some(&digest)
            }) {
                self.active.insert(package.id);
                continue;
            }
            let manifest = package.manifest(host)?;
            let grants = match previous.as_ref().filter(|config| config.installed) {
                Some(config) => {
                    let mut grants = config.permission_grants.clone();
                    grants.retain(|permission| manifest.permissions.contains(permission));
                    if !network_authorization_matches(config, &manifest) {
                        grants.remove(&PublicPermission::NetworkHttps);
                    }
                    grants
                }
                None => manifest
                    .permissions
                    .iter()
                    .copied()
                    .filter(|permission| {
                        matches!(
                            permission,
                            PublicPermission::UiPanel
                                | PublicPermission::ClipboardWrite
                                | PublicPermission::NetworkHttps
                                | PublicPermission::SpeechSpeak
                                | PublicPermission::CredentialsYoudaoTranslation
                                | PublicPermission::CredentialsBaiduOcr
                        )
                    })
                    .collect(),
            };
            let generation = previous
                .as_ref()
                .map_or(0, |config| config.active_generation)
                .checked_add(1)
                .ok_or(PublicPluginManagementError::Unavailable)?;
            let commit = state.prepare_builtin_activation(&manifest, grants, generation, digest)?;
            match state.persist_prepared(&commit) {
                DurableStateOutcome::Committed => {
                    state.publish_prepared(commit)?;
                    self.active.insert(package.id);
                }
                DurableStateOutcome::NotCommitted => {
                    // Leave an installed, verified legacy package on its ordinary
                    // grant and inventory paths until a later launch can migrate it.
                    let valid_legacy = previous
                        .as_ref()
                        .filter(|config| config.installed)
                        .and_then(|config| {
                            let digest = config.package_digest.as_ref()?;
                            let root = package_destination(packages_root, package.id, digest);
                            let (manifest, _, _) =
                                package::load_existing(&root, host, digest).ok()?;
                            Some(
                                manifest.plugin_id == package.id
                                    && manifest.version == config.version,
                            )
                        })
                        .unwrap_or(false);
                    if !valid_legacy {
                        state.defer_builtin_until_restart(package.id)?;
                    }
                }
                DurableStateOutcome::Unknown => {
                    return Err(PublicPluginManagementError::Unavailable)
                }
            }
        }
        Ok(())
    }

    pub(super) fn load(
        &self,
        root: &Path,
        id: &str,
        host: &PublicPluginHost,
        digest: &str,
        generation: u64,
    ) -> Result<
        (RuntimeSnapshot, Option<super::super::PreparedAlarmAsset>),
        PublicPluginManagementError,
    > {
        if let Some(package) = PACKAGES
            .iter()
            .find(|package| self.owns(id) && package.id == id)
        {
            if package.digest() != digest {
                return Err(PublicPluginManagementError::InvalidPackage);
            }
            let resources = package
                .resources
                .iter()
                .map(|&(path, bytes)| {
                    let mime = super::super::package_rules::validate_package_resource_path(path)?;
                    Ok((
                        path.to_owned(),
                        RuntimeResource {
                            mime,
                            bytes: bytes.to_vec(),
                        },
                    ))
                })
                .collect::<Result<_, PublicPackageError>>()?;
            return Ok((
                RuntimeSnapshot {
                    manifest: package.manifest(host)?,
                    digest: digest.into(),
                    label: runtime_label(id, generation)
                        .ok_or(PublicPluginManagementError::InvalidPackage)?,
                    generation,
                    resources,
                },
                None,
            ));
        }
        load_runtime_snapshot(
            &package_destination(root, id, digest),
            host,
            digest,
            generation,
        )
    }
}

impl Package {
    fn manifest(
        &self,
        host: &PublicPluginHost,
    ) -> Result<PublicManifestV1, PublicPluginManagementError> {
        let mut manifest = super::super::manifest::parse_manifest(self.manifest, host)?;
        if manifest.plugin_id != self.id {
            return Err(PublicPluginManagementError::InvalidPackage);
        }
        if self.id == "com.uipilot.translate" {
            manifest.permissions.retain(|permission| {
                !matches!(
                    permission,
                    PublicPermission::CredentialsBaiduOcr | PublicPermission::CredentialsDeepseek
                )
            });
        }
        Ok(manifest)
    }

    fn digest(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(b"UiPilot Windows built-in package v1");
        for (path, bytes) in
            std::iter::once(("plugin.json", self.manifest)).chain(self.resources.iter().copied())
        {
            hash.update((path.len() as u64).to_le_bytes());
            hash.update(path.as_bytes());
            hash.update((bytes.len() as u64).to_le_bytes());
            hash.update(bytes);
        }
        format!("{:x}", hash.finalize())
    }
}
