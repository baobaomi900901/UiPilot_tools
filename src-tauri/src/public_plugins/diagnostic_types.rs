use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PublicPluginManagementError {
    RefreshTargetMismatch,
    RefreshVersionMismatch,
    StaleInventory,
    InvalidPackage,
    IncompatiblePlatform,
    IncompatibleApi,
    UnsupportedPermission,
    PermissionDenied,
    RuntimeNotReady,
    #[cfg(target_os = "windows")]
    InstallNotCommitted,
    #[cfg(target_os = "windows")]
    PluginInUse,
    NameConflict,
    InvalidToken,
    ExpiredToken,
    InvalidCaller,
    DataCleanupPending,
    #[serde(rename = "pluginUnavailable")]
    Unavailable,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PublicPluginFault {
    RuntimeUnavailable,
    ConsecutiveFailures,
    CommandNameConflict,
}
