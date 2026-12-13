//! Shared foundations, not an enabled macOS plugin host.
#![allow(dead_code)]

fn invoked_at_rfc3339() -> String {
    let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
    format_invoked_at(now)
}

fn format_invoked_at(now: time::OffsetDateTime) -> String {
    now.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".into())
}

#[test]
fn invoked_at_preserves_the_local_calendar_day_and_offset() {
    let utc = time::OffsetDateTime::from_unix_timestamp(86_399).unwrap();
    let offset = time::UtcOffset::from_hms(8, 0, 0).unwrap();
    assert_eq!(format_invoked_at(utc.to_offset(offset)), "1970-01-02T07:59:59+08:00");
    assert_eq!(format_invoked_at(utc), "1970-01-01T23:59:59Z");
}

pub(crate) use crate::manifest;
pub(crate) use manifest::PublicPlatform;
#[path = "public_plugins/diagnostic_types.rs"]
mod diagnostic_types;
use diagnostic_types::{PublicPluginFault, PublicPluginManagementError};
#[path = "public_plugins/diagnostics.rs"]
pub(crate) mod diagnostics;
pub(crate) use manifest::PublicPackageError;
#[path = "public_plugins/panel_keys.rs"]
pub(crate) mod panel_keys;
#[path = "public_plugins/data_scope.rs"]
mod data_scope;
#[path = "public_plugins/delayed_messages.rs"]
mod delayed_messages;
#[path = "public_plugins/alarm_asset.rs"]
mod alarm_asset;
#[path = "public_plugins/timers.rs"]
mod timers;
#[path = "public_plugins/timer_macos.rs"]
pub(crate) mod timer_macos;
#[path = "public_plugins/timer_audio_macos.rs"]
mod timer_audio_macos;
#[path = "public_plugins/notifications_macos.rs"]
pub(crate) mod notifications_macos;
#[path = "public_plugins/icon.rs"]
mod icon;
#[path = "public_plugins/package_macos.rs"]
mod package_macos;
/// Read the same immutable archive and capability profile as the local QA install preview.
#[cfg(feature = "macos-plugin-local-qa")]
pub fn local_qa_validate_archive(path: &std::path::Path) -> (i32, serde_json::Value) {
    use serde_json::json;
    if !crate::plugin_runtime_local_qa_preflight() {
        return (3, json!({"status": "localQaIdentityRejected"}));
    }
    let host = manifest::PublicPluginHost::current(PublicPlatform::Macos);
    let package = std::path::absolute(path)
        .map_err(|_| PublicPackageError::InvalidPackage)
        .and_then(|path| package_macos::read_archive_profile(&path, &host, true));
    match package {
        Ok(package) => (0, json!({
            "status": "localQaPackageValid",
            "pluginId": package.manifest().plugin_id,
            "version": package.manifest().version,
            "snapshotDigest": package.digest(),
        })),
        Err(error) => (4, json!({
            "status": "localQaPackageRejected",
            "reason": match error {
                PublicPackageError::InvalidPackage => "invalidPackage",
                PublicPackageError::IncompatiblePlatform => "incompatiblePlatform",
                PublicPackageError::IncompatibleApi => "incompatibleApi",
                PublicPackageError::UnsupportedPermission => "unsupportedPermission",
            },
        })),
    }
}

#[path = "public_plugins/package_rules.rs"]
mod package_rules;
pub(crate) use data_scope::PluginDataScope;
use data_scope::{authorize_plugin_scope, valid_json_value};
#[path = "public_plugins/lifecycle_macos.rs"]
mod lifecycle_macos;
#[cfg(test)]
pub(crate) use lifecycle_macos::tests::Temp as PluginTestDirectory;
#[path = "public_plugins/private_file_macos.rs"]
mod private_file_macos;
#[path = "public_plugins/runtime_data_macos.rs"]
pub(crate) mod runtime_data_macos;
#[path = "public_plugins/settings_macos.rs"]
mod settings_macos;
#[path = "public_plugins/settings_values.rs"]
mod settings_values;
#[path = "public_plugins/storage_macos.rs"]
mod storage;
#[path = "public_plugins/storage_document.rs"]
mod storage_document;

#[path = "public_plugins/call_session.rs"]
mod call_session;
#[path = "public_plugins/data_call_gate.rs"]
mod data_call_gate;
#[path = "public_plugins/main_result_contract.rs"]
mod main_result_contract;
#[path = "public_plugins/main_result_macos.rs"]
mod main_result_macos;
#[path = "public_plugins/network/mod.rs"]
pub(crate) mod network;
#[path = "public_plugins/request_contract.rs"]
mod request_contract;
#[cfg(feature="macos-plugin-local-qa")]
pub(crate) use request_contract::uptime_ns;
#[path = "public_plugins/file_open.rs"]
mod file_open;
#[path = "public_plugins/content_json.rs"]
mod content_json;
pub(crate) use request_contract::{PluginImageInput, PluginRequestContext};
#[path = "public_plugins/baidu_ocr.rs"]
pub(crate) mod baidu_ocr;
#[path = "public_plugins/host_services.rs"]
pub(crate) mod host_services;
#[path = "public_plugins/runtime_error.rs"]
mod runtime_error;
pub(crate) use runtime_error::PluginRuntimeError;
#[path="public_plugins/result_action.rs"]
pub(crate) mod result_action;
#[derive(Clone,Debug,Eq,PartialEq)]
pub(crate) struct PublicPluginRoute {
    pub(crate) result_publication:Option<result_action::ResultActionLease>,
    pub(crate) command_id:String,
    pub(crate) plugin_id:String,
    pub(crate) generation:u64,
    pub(crate) revision:String,
    pub(crate) command_label:String,
    pub(crate) input:String,
    pub(crate) icon_url:Option<String>,
    pub(crate) theme:request_contract::PluginInvocationTheme,
}
#[path = "public_plugins/runtime_result_macos.rs"]
mod runtime_result_macos;
#[path = "public_plugins/sensitive_bytes.rs"]
mod sensitive_bytes;
#[path = "public_plugins/webview_audio_guard.rs"]
mod webview_audio_guard;

#[cfg(test)]
mod tests {
    #[test]
    fn manifest_alias_is_the_existing_host_type() {
        fn same_type(
            value: super::manifest::PublicManifestV1,
        ) -> crate::manifest::PublicManifestV1 {
            value
        }
        let _: fn(super::manifest::PublicManifestV1) -> crate::manifest::PublicManifestV1 =
            same_type;
        assert_eq!(
            super::manifest::public_manifest_v1_schema(),
            crate::manifest::public_manifest_v1_schema(),
        );
    }
}

#[cfg(test)]
#[path = "public_plugins/lifecycle_registry_macos_tests.rs"]
mod lifecycle_registry_macos_tests;

#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[path = "public_plugins/cef_renderer_macos.rs"]
pub(crate) mod cef_renderer_macos;
#[cfg(feature = "macos-plugin-signed-presentation")]
#[path = "public_plugins/cef_renderer_signed_macos.rs"]
pub(crate) mod cef_renderer_signed_macos;
#[cfg(feature = "macos-plugin-runtime-acceptance")]
#[path = "public_plugins/panel_native_macos.rs"]
pub(crate) mod panel_native_macos;
#[path = "public_plugins/window_document_macos.rs"]
mod window_document_macos;
#[path = "public_plugins/panel_document_macos.rs"]
pub(crate) mod panel_document_macos;

#[path = "public_plugins/share_macos.rs"]
pub(crate) mod share_macos;

#[path = "public_plugins/official_origin.rs"]
mod official_origin;
#[path = "public_plugins/management_macos.rs"]
pub(crate) mod management_macos;

#[path = "public_plugins/launcher_runtime_macos.rs"]
pub(crate) mod launcher_runtime_macos;

#[path = "public_plugins/runtime_modules.rs"]
mod runtime_modules;

#[path = "public_plugins/host_command_names.rs"]
mod host_command_names;

/// Owner-private host service inventory and separately stored opt-in local credentials.
pub(crate) struct HostCredentialMetadata(private_file_macos::PrivateRoot, private_file_macos::PrivateFile);
impl HostCredentialMetadata {
    pub(crate) fn open(parent: &std::path::Path, login_keychain: bool) -> Result<Self, ()> {
        use private_file_macos::*;
        let namespace = if login_keychain { "host-credentials-login-v1" } else { "host-credentials-v1" };
        let path = ensure_child(parent, namespace, true).map_err(|_| ())?;
        let root = PrivateRoot::open(&path).map_err(|_| ())?;
        let file = PrivateFile::open_kind(&root, "inventory", true, FileKind::HostCredentials)
            .map_err(|_| ())?.ok_or(())?;
        Ok(Self(root, file))
    }
    pub(crate) fn read(&self) -> Result<Option<Vec<u8>>, ()> {
        let bytes = self.1.read(&self.0).map_err(|_| ())?;
        if let Some(bytes) = &bytes {
            storage_document::validate_bounded_mac_json(bytes, 16384).ok_or(())?;
        }
        Ok(bytes)
    }
    pub(crate) fn commit(&mut self, previous: Option<&[u8]>, bytes: &[u8]) -> Result<(), ()> {
        self.1.commit(&self.0, previous, bytes).map_err(|_| ())
    }

    pub(crate) fn read_local(
        &self,
        owner: &str,
    ) -> Result<Option<crate::macos_keychain::SecretBytes>, ()> {
        use private_file_macos::*;
        let Some(file) = PrivateFile::open_kind(&self.0, owner, false, FileKind::HostCredentialSecret)
            .map_err(|_| ())? else { return Ok(None); };
        file.read(&self.0)
            .map(|bytes| bytes.map(crate::macos_keychain::SecretBytes::new))
            .map_err(|_| ())
    }

    pub(crate) fn write_local(
        &self,
        owner: &str,
        value: &crate::macos_keychain::SecretBytes,
    ) -> Result<(), ()> {
        use private_file_macos::*;
        let mut file = PrivateFile::open_kind(&self.0, owner, true, FileKind::HostCredentialSecret)
            .map_err(|_| ())?.ok_or(())?;
        let previous = file.read(&self.0).map_err(|_| ())?
            .map(crate::macos_keychain::SecretBytes::new);
        file.commit(&self.0, previous.as_ref().map(|bytes| bytes.as_bytes()), value.as_bytes())
            .map_err(|_| ())
    }

    pub(crate) fn delete_local(&self, owner: &str) -> Result<(), ()> {
        use private_file_macos::*;
        PrivateFile::remove_document(&self.0, owner, FileKind::HostCredentialSecret).map_err(|_| ())
    }
}
