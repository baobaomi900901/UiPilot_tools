mod app_signature;
mod cache;
mod eligibility;
mod install;
pub(crate) mod service;
mod transport;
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
