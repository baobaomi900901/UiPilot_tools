use std::{
    fmt,
    path::PathBuf,
};

#[cfg(windows)]
use std::fmt::Write;
#[cfg(windows)]
use windows::Win32::Security::Cryptography::{
    BCryptCloseAlgorithmProvider, BCryptHash, BCryptOpenAlgorithmProvider, BCRYPT_ALG_HANDLE,
    BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM,
};

#[cfg(windows)]
mod action;
#[cfg(windows)]
mod appsfolder;
mod cache;
#[cfg(windows)]
mod discovery;
#[cfg(windows)]
mod icon;
#[cfg(windows)]
pub(crate) use icon::process_icon;
mod rank;
#[cfg(target_os = "macos")]
mod macos_names;
#[cfg(target_os = "macos")]
pub(crate) mod macos_backend;
#[cfg(windows)]
mod shortcut;
#[cfg(windows)]
mod windows_backend;
#[cfg(windows)]
pub(crate) use windows_backend::visible_application_pids;

#[cfg(windows)]
pub(crate) use action::{execute_application, ApplicationActionOutcome};
#[cfg(all(windows, any(test, not(feature = "test-instrumentation"))))]
pub(crate) use cache::start_initial_refresh;
pub(crate) use cache::AppCache;
#[cfg(windows)]
pub(crate) use icon::thumbnail_from_path;

pub(crate) fn rank(applications: &[Application], query: &str) -> Vec<Application> {
    rank::rank(applications, query)
}

pub(crate) fn discover() -> Result<DiscoverySnapshot, DiscoveryError> {
    #[cfg(windows)]
    return discovery::discover();
    #[cfg(target_os = "macos")]
    macos_backend::discover()
}

pub(crate) fn registry_entry(
    application: &Application,
) -> (
    crate::model::ResultItem,
    crate::result_registry::ResultAction,
) {
    use crate::{model::{ResultItem, LauncherResultActivation}, result_registry::ResultAction};
    (
        ResultItem {
            result_actions: None,
            result_id: String::new(),
            activation: LauncherResultActivation::ExecuteResult,
            title: application.display_name.clone(),
            subtitle: Some(
                match application.entry_kind() {
                    ApplicationEntryKind::DesktopShortcut => "应用程序",
                    #[cfg(target_os = "macos")]
                    ApplicationEntryKind::Bundle => "应用程序",
                    ApplicationEntryKind::PackagedApp => "打包的应用程序",
                }
                .into(),
            ),
            icon: application.icon.clone(),
            plugin_icon_url: None,
            icon_kind: None,
            detail: None,
            favorite: None,
            has_default_action: true,
        },
        ResultAction::LaunchApplication {
            app_id: application.app_id.clone(),
            target: application.target.clone(),
        },
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RootKind {
    User,
    Common,
    UserTopLevel,
    CommonTopLevel,
}

// Han characters identify localized Chinese display names on both platform paths.
pub(crate) fn contains_han(name: &str) -> bool {
    name.chars().any(|c| matches!(c,
        '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{2EE5F}' | '\u{2F800}'..='\u{2FA1F}' | '\u{30000}'..='\u{323AF}'))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct StartMenuRoot {
    pub(crate) kind: RootKind,
    pub(crate) path: PathBuf,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum ApplicationLaunchTarget {
    #[cfg(target_os = "macos")]
    Bundle(macos_backend::BundleTarget),
    Shortcut {
        shortcut: PathBuf,
        executable: Option<PathBuf>,
    },
    PackagedApp {
        aumid: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ApplicationEntryKind {
    #[cfg(target_os = "macos")]
    Bundle,
    DesktopShortcut,
    PackagedApp,
}

impl ApplicationLaunchTarget {
    pub(crate) fn entry_kind(&self) -> ApplicationEntryKind {
        match self {
            #[cfg(target_os = "macos")]
            Self::Bundle(_) => ApplicationEntryKind::Bundle,
            Self::Shortcut { .. } => ApplicationEntryKind::DesktopShortcut,
            Self::PackagedApp { .. } => ApplicationEntryKind::PackagedApp,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Application {
    pub(crate) app_id: String,
    pub(crate) display_name: String,
    #[cfg(target_os = "macos")]
    pub(crate) search_aliases: Vec<String>,
    pub(crate) target: ApplicationLaunchTarget,
    pub(crate) icon: Option<String>,
    pub(crate) use_count: u64,
}

impl Application {
    pub(crate) fn entry_kind(&self) -> ApplicationEntryKind {
        self.target.entry_kind()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct DiscoveryDiagnostics {
    #[cfg(target_os = "macos")]
    pub(crate) limited_directories: u64,
    pub(crate) missing_roots: u64,
    pub(crate) inaccessible_entries: u64,
    pub(crate) reparse_entries: u64,
    pub(crate) non_unicode_entries: u64,
    pub(crate) invalid_shortcuts: u64,
    pub(crate) unmapped_executables: u64,
    pub(crate) invalid_packaged_names: u64,
    pub(crate) invalid_packaged_aumids: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DiscoverySnapshot {
    pub(crate) applications: Vec<Application>,
    pub(crate) diagnostics: DiscoveryDiagnostics,
}

impl RootKind {
    fn identity(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Common => "common",
            Self::UserTopLevel => "user-top-level",
            Self::CommonTopLevel => "common-top-level",
        }
    }

    fn recurses(self) -> bool {
        matches!(self, Self::User | Self::Common)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DiscoveryError {
    KnownFolderQuery,
    RootNotDirectory,
    RootUnavailable,
    RootReparsePoint,
    ComUnavailable,
    AppsFolderUnavailable,
    AppsFolderEnumeration,
    HashFailed,
    DuplicateAppId,
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::KnownFolderQuery => "known folder query failed",
            Self::RootNotDirectory => "start menu root is not a directory",
            Self::RootUnavailable => "start menu root is unavailable",
            Self::RootReparsePoint => "start menu root is a reparse point",
            Self::ComUnavailable => "COM is unavailable",
            Self::AppsFolderUnavailable => "AppsFolder is unavailable",
            Self::AppsFolderEnumeration => "AppsFolder enumeration failed",
            Self::HashFailed => "application identity hashing failed",
            Self::DuplicateAppId => "duplicate application identity",
        })
    }
}

impl std::error::Error for DiscoveryError {}

#[cfg(windows)]
struct AlgorithmHandle(BCRYPT_ALG_HANDLE);

#[cfg(windows)]
impl Drop for AlgorithmHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = BCryptCloseAlgorithmProvider(self.0, 0);
        }
    }
}

#[cfg(windows)]
fn app_id(root_kind: RootKind, relative_shortcut_path: &str) -> Result<String, DiscoveryError> {
    let preimage = format!(
        "start-menu-v1\0{}\0{}",
        root_kind.identity(),
        relative_shortcut_path.to_lowercase()
    );
    hashed_app_id(&preimage)
}

#[cfg(windows)]
fn packaged_app_id(aumid: &str) -> Result<String, DiscoveryError> {
    hashed_app_id(&format!("packaged-aumid-v1\0{}", aumid.to_lowercase()))
}

#[cfg(windows)]
fn hashed_app_id(preimage: &str) -> Result<String, DiscoveryError> {
    let mut raw_handle = BCRYPT_ALG_HANDLE::default();
    let open_status = unsafe {
        BCryptOpenAlgorithmProvider(
            &mut raw_handle,
            BCRYPT_SHA256_ALGORITHM,
            None,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
    };
    if open_status.is_err() {
        return Err(DiscoveryError::HashFailed);
    }
    let handle = AlgorithmHandle(raw_handle);
    let mut digest = [0_u8; 32];
    let hash_status = unsafe { BCryptHash(handle.0, None, preimage.as_bytes(), &mut digest) };
    if hash_status.is_err() {
        return Err(DiscoveryError::HashFailed);
    }

    let mut result = String::with_capacity(68);
    result.push_str("app-");
    for byte in digest {
        write!(result, "{byte:02x}").expect("writing to a String cannot fail");
    }
    Ok(result)
}

#[cfg(all(test, windows))]
mod tests {
    use std::path::PathBuf;

    use super::{app_id, packaged_app_id, ApplicationEntryKind, ApplicationLaunchTarget, RootKind};

    #[test]
    fn app_id_has_fixed_vectors_and_case_only_stability() {
        assert_eq!(
            app_id(RootKind::User, "Tools\\WeChat.lnk").unwrap(),
            "app-8fe952e53691106c491156368e5c9b70bd56a3fc0b2a43455a9a40c765d56f9f",
        );
        assert_eq!(
            app_id(RootKind::Common, "tools\\wechat.lnk").unwrap(),
            "app-567d9db3933c49330028523bda654c90a540288b10f56b10f6375cc6ddb1fae0",
        );
        assert_eq!(
            app_id(RootKind::User, "Tools\\WeChat.lnk"),
            app_id(RootKind::User, "tools\\wechat.LNK"),
        );
        assert_ne!(
            app_id(RootKind::User, "Tools\\WeChat.lnk"),
            app_id(RootKind::User, "Other\\WeChat.lnk"),
        );

        assert_eq!(
            app_id(RootKind::UserTopLevel, "WeChat.lnk").unwrap(),
            "app-e684e7a96f1d6ae34db93d8c136b6bacdab085480613eaa465f1c2a272b63bc5",
        );
        assert_eq!(
            app_id(RootKind::CommonTopLevel, "wechat.LNK").unwrap(),
            "app-c3e23407846549d3c69673779157f1daac00a7f503aa5770aabf4809e16214f3",
        );

        let mut scoped = vec![
            app_id(RootKind::User, "WeChat.lnk").unwrap(),
            app_id(RootKind::Common, "WeChat.lnk").unwrap(),
            app_id(RootKind::UserTopLevel, "WeChat.lnk").unwrap(),
            app_id(RootKind::CommonTopLevel, "WeChat.lnk").unwrap(),
        ];
        scoped.sort();
        scoped.dedup();
        assert_eq!(scoped.len(), 4);
    }

    #[test]
    fn packaged_app_id_has_fixed_vector_and_ignores_aumid_case() {
        let aumid = "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App";

        assert_eq!(
            packaged_app_id(aumid).unwrap(),
            "app-2fd98ca12c5a7f7424b3068943429ef5eacf4bccd48a90d588d01df4dd4d4145",
        );
        assert_eq!(
            packaged_app_id(aumid),
            packaged_app_id(&aumid.to_uppercase())
        );
        assert_ne!(
            packaged_app_id(aumid),
            app_id(
                RootKind::User,
                "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
            )
        );
    }

    #[test]
    fn entry_kind_is_derived_from_the_only_launch_target() {
        let shortcut = ApplicationLaunchTarget::Shortcut {
            shortcut: PathBuf::from(r"C:\Menu\Settings.lnk"),
            executable: None,
        };
        let packaged = ApplicationLaunchTarget::PackagedApp {
            aumid: "family!app".into(),
        };

        assert_eq!(shortcut.entry_kind(), ApplicationEntryKind::DesktopShortcut);
        assert_eq!(packaged.entry_kind(), ApplicationEntryKind::PackagedApp);
    }
}
