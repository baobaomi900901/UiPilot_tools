//! Fixed stages for a normal local-QA launcher session. The only identifiers in
//! the log come from the host's invocation, query and Runtime request counters.
use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

use rustix::fs::{openat, Mode, OFlags};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::{fd::AsRawFd, unix::fs::MetadataExt},
    path::Path,
    sync::OnceLock,
};

static LOG: OnceLock<File> = OnceLock::new();

fn private_file(dir: &std::os::fd::OwnedFd, name: &str, flags: OFlags) -> io::Result<File> {
    let file = File::from(openat(
        dir,
        name,
        flags | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?);
    let stat = file.metadata()?;
    if !stat.is_file()
        || stat.uid() != unsafe { libc::geteuid() }
        || stat.nlink() != 1
        || stat.mode() & 0o7777 != 0o600
    {
        return Err(io::Error::other("invalid local timing file"));
    }
    Ok(file)
}

fn open_log(root: &Path, verify: impl FnOnce() -> bool) -> io::Result<File> {
    let dir = crate::atomic_file::open_data_directory(root, false)?;
    let marker = private_file(&dir, "window-timing.enabled", OFlags::RDONLY)?;
    let mut contents = Vec::new();
    marker.take(9).read_to_end(&mut contents)?;
    if contents != b"enabled\n" || !verify() {
        return Err(io::Error::other("local timing disabled"));
    }
    private_file(
        &dir,
        "window-timing.jsonl",
        OFlags::CREATE | OFlags::WRONLY | OFlags::APPEND,
    )
}

pub(crate) fn enable_from_profile(root: &Path) {
    if std::env::args_os().len() != 1 {
        return;
    }
    let Ok(file) = open_log(root, crate::plugin_runtime_local_qa_preflight) else {
        return;
    };
    if LOG.set(file).is_err() {
        return;
    }
    // Both native producers borrow this process-lifetime CLOEXEC descriptor.
    let fd = LOG.get().unwrap().as_raw_fd();
    unsafe {
        uipilot_window_trace_output(fd);
        uipilot_cef_trace_output(fd);
    }
    MANUAL.store(true, Ordering::Release);
    event("sessionStart", serde_json::json!({}));
}

static MANUAL: AtomicBool = AtomicBool::new(false);
static RUNNING: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

pub fn enable() -> bool {
    if !std::env::args_os()
        .skip(1)
        .eq([std::ffi::OsString::from("--plugin-local-qa-window-timing")])
        || !crate::plugin_runtime_local_qa_preflight()
    {
        return false;
    }
    MANUAL.store(true, Ordering::Release);
    event("sessionStart", serde_json::json!({}));
    true
}
pub(crate) fn manual() -> bool {
    MANUAL.load(Ordering::Acquire)
}
pub(crate) fn active() -> bool {
    manual() || crate::local_launcher_smoke::active()
}
pub(crate) fn now() -> u64 {
    crate::public_plugins::uptime_ns() / 1000
}
pub(crate) fn at(time: u64, stage: &'static str, mut fields: serde_json::Value) {
    fields["windowTrace"] = stage.into();
    fields["uptimeUs"] = time.into();
    if let Some(mut file) = LOG.get() {
        let _ = file.write_all(format!("{fields}\n").as_bytes());
    } else {
        eprintln!("{fields}");
    }
}
pub(crate) fn event(stage: &'static str, fields: serde_json::Value) {
    at(now(), stage, fields);
}
pub(crate) fn number(id: &str) -> Option<u64> {
    let hex = id.strip_prefix("public-request-")?;
    if hex.len() != 16
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    u64::from_str_radix(hex, 16).ok().filter(|n| *n != 0)
}

unsafe extern "C" {
    fn uipilot_window_trace_output(fd: i32);
    fn uipilot_cef_trace_output(fd: i32);
    fn uipilot_window_trace_request(id: u64);
}
pub(crate) struct Running(u64);
impl Running {
    pub(crate) fn new(id: u64) -> Self {
        if let Ok(mut ids) = RUNNING.lock() {
            ids.insert(id);
        }
        // submit_until samples this thread-local on the same synchronous worker,
        // then captures the scalar for its private XPC callbacks.
        unsafe { uipilot_window_trace_request(id) };
        Self(id)
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        unsafe { uipilot_window_trace_request(0) };
        if let Ok(mut ids) = RUNNING.lock() {
            ids.remove(&self.0);
        }
    }
}
pub(crate) fn scheduling(id: &str) -> bool {
    active() && number(id).is_some_and(|n| RUNNING.lock().is_ok_and(|ids| ids.contains(&n)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persistence_requires_private_marker_verified_identity_and_safe_log() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let marker = root.join("window-timing.enabled");
        let log = root.join("window-timing.jsonl");
        assert!(open_log(&root, || panic!("missing opt-in")).is_err());
        std::fs::write(&marker, b"enabled\n").unwrap();
        std::fs::set_permissions(&marker, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(open_log(&root, || false).is_err());
        assert!(!log.exists());
        open_log(&root, || true)
            .unwrap()
            .write_all(b"one\n")
            .unwrap();
        open_log(&root, || true)
            .unwrap()
            .write_all(b"two\n")
            .unwrap();
        assert_eq!(std::fs::read(&log).unwrap(), b"one\ntwo\n");
        std::fs::remove_file(&log).unwrap();
        symlink(&marker, &log).unwrap();
        assert!(open_log(&root, || true).is_err());
        std::fs::remove_file(&log).unwrap();
        std::fs::hard_link(&marker, &log).unwrap();
        assert!(open_log(&root, || true).is_err());
        std::fs::remove_file(&log).unwrap();
        let alias = root.join("alias");
        symlink(&root, &alias).unwrap();
        assert!(open_log(&alias, || true).is_err());
    }
    #[test]
    fn only_nonzero_host_request_numbers_can_be_logged() {
        assert_eq!(number("public-request-000000000000002a"), Some(42));
        for value in [
            "private input",
            "public-request-0000000000000000",
            "public-request-00000000000000AF",
            "public-request-42",
            "public-request-000000000000002a\n",
        ] {
            assert_eq!(number(value), None);
        }
    }
}
