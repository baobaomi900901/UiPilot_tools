//! The same signed archive identities are used on both desktops. The instance
//! changes on reinstall even when the version and package bytes are unchanged.
use super::{
    manifest::{PublicManifestV1, PublicPlatform},
    PublicPluginManagementError as Error,
};
use crate::updates::{Entry, OfficialTarget};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum InstallOrigin {
    #[default]
    Legacy,
    Development,
    Archive {
        instance: String,
    },
    Official {
        instance: String,
        id: String,
        version: String,
        archive: String,
        snapshot: String,
    },
}

impl InstallOrigin {
    pub(super) fn legacy(&self) -> bool {
        matches!(self, Self::Legacy)
    }
}

pub(super) fn archive_matches(bytes: &[u8], entry: &Entry) -> bool {
    entry.size == bytes.len() as u64 && format!("{:x}", Sha256::digest(bytes)) == entry.sha256
}

pub(super) fn manifest_matches(manifest: &PublicManifestV1, entry: &Entry) -> bool {
    manifest.plugin_id == entry.plugin_id
        && manifest.version == entry.version
        && manifest.minimum_host_version == entry.minimum_host_version
        && manifest.supported_platforms.len() == entry.supported_platforms.len()
        && manifest.supported_platforms.iter().all(|platform| {
            let name = match platform {
                PublicPlatform::Windows => "windows",
                PublicPlatform::Macos => "macos",
            };
            entry.supported_platforms.iter().any(|item| item == name)
        })
}

impl InstallOrigin {
    pub(super) fn from_archive(
        manifest: &PublicManifestV1,
        digest: &str,
        entry: Option<&Entry>,
    ) -> Result<Self, Error> {
        let mut nonce = [0u8; 16];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| Error::Unavailable)?;
        let instance = format!("{:032x}", u128::from_be_bytes(nonce));
        match entry {
            None => Ok(Self::Archive { instance }),
            Some(entry) if manifest_matches(manifest, entry) => Ok(Self::Official {
                instance,
                id: entry.plugin_id.clone(),
                version: entry.version.clone(),
                archive: entry.sha256.clone(),
                snapshot: digest.into(),
            }),
            Some(_) => Err(Error::InvalidPackage),
        }
    }

    pub(super) fn target(
        &self,
        plugin: &str,
        release: &str,
        revision: u64,
        digest: &str,
    ) -> Option<OfficialTarget> {
        if !matches!(
            plugin,
            "com.uipilot.notes" | "com.uipilot.clipboard-history" | "com.uipilot.pomodoro"
        ) {
            return None;
        }
        let legacy = || (format!("legacy-{revision}-{digest}"), false);
        let (instance, bound) = match self {
            Self::Development => return None,
            Self::Legacy => legacy(),
            Self::Archive { instance } => (instance.clone(), false),
            Self::Official {
                instance,
                id,
                version,
                archive,
                snapshot,
            } if id == plugin
                && version == release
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
            Self::Official { .. } => legacy(),
        };
        Some(OfficialTarget {
            id: plugin.into(),
            version: release.into(),
            instance,
            bound,
        })
    }
}
