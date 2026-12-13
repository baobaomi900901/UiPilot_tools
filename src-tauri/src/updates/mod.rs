mod app_signature;
mod cache;
#[cfg(windows)]
mod eligibility;
#[cfg(windows)]
mod install;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as eligibility;
#[cfg(all(target_os = "macos", feature = "macos-update-adhoc"))]
pub(crate) use macos::distribution_check;
#[cfg(target_os = "macos")]
use macos as install;

#[cfg(windows)]
const PLATFORM: &str = "windows-x86_64";
#[cfg(windows)]
const APP_FEED: &str = "latest.json";
#[cfg(windows)]
const PLUGIN_FEED: &str = "plugins.json";
#[cfg(windows)]
const SUPPORTED: bool = cfg!(target_arch = "x86_64");
#[cfg(target_os = "macos")]
const PLATFORM: &str = "darwin-aarch64";
#[cfg(target_os = "macos")]
const APP_FEED: &str = "latest-darwin-aarch64.json";
#[cfg(target_os = "macos")]
const PLUGIN_FEED: &str = "plugins-macos.json";
#[cfg(target_os = "macos")]
const SUPPORTED: bool = cfg!(target_arch = "aarch64");
#[cfg(all(target_os = "macos", feature = "macos-update-fixture"))]
pub(crate) mod fixture;
pub(crate) mod service;
#[cfg(not(all(target_os = "macos", feature = "macos-update-fixture")))]
mod transport;
#[cfg(all(target_os = "macos", feature = "macos-update-fixture"))]
use fixture as transport;
pub(crate) use service::{verified_manual_entry, UpdateService};
pub(crate) mod catalog;
pub(crate) use catalog::Entry;
pub(crate) fn commit_guard() -> Result<impl Drop + Send, ()> {
    static BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            BUSY.store(false, std::sync::atomic::Ordering::Release);
        }
    }
    BUSY.compare_exchange(
        false,
        true,
        std::sync::atomic::Ordering::Acquire,
        std::sync::atomic::Ordering::Relaxed,
    )
    .map(|_| Guard)
    .map_err(|_| ())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct OfficialTarget {
    pub id: String,
    pub version: String,
    pub instance: String,
    pub bound: bool,
}

pub(crate) struct OfficialArchive {
    pub target: OfficialTarget,
    pub entry: catalog::Entry,
    pub bytes: Vec<u8>,
}
