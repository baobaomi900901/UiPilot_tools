use std::time::{Duration, Instant};

use objc2_app_kit::NSRunningApplication;

use super::Process;

const SZOMB: u32 = 5; // Darwin sys/proc.h: exited, awaiting collection.

pub(super) struct Target {
    identity: Identity,
    path: String,
}

#[derive(PartialEq, Eq)]
struct Identity {
    pid: libc::pid_t,
    uid: libc::uid_t,
    start: (u64, u64),
}

fn info(pid: libc::pid_t) -> Option<libc::proc_bsdinfo> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    (read == size).then(|| unsafe { info.assume_init() })
}

fn protected_pids() -> Vec<libc::pid_t> {
    let mut protected = Vec::new();
    let mut pid = std::process::id() as libc::pid_t;
    while pid > 1 && !protected.contains(&pid) {
        protected.push(pid);
        let Some(info) = info(pid) else {
            break;
        };
        pid = info.pbi_ppid as libc::pid_t;
    }
    protected
}

fn identity(pid: libc::pid_t, data: &libc::proc_bsdinfo, uid: libc::uid_t) -> Option<Identity> {
    (pid > 1
        && uid != 0
        && data.pbi_pid == pid as u32
        && data.pbi_uid == uid
        && data.pbi_ruid == uid
        && data.pbi_start_tvsec != 0)
        .then_some(Identity {
            pid,
            uid,
            start: (data.pbi_start_tvsec, data.pbi_start_tvusec),
        })
}

fn executable(pid: libc::pid_t) -> Option<String> {
    let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let len = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    (len > 0).then_some(())?;
    Some(String::from_utf8_lossy(buf.split(|byte| *byte == 0).next()?).into_owned())
}

fn is_host_or_system(path: &str) -> bool {
    path.starts_with("/System/")
        || path.starts_with("/usr/libexec/")
        || std::env::current_exe()
            .ok()
            .and_then(|p| {
                let contents = p.parent()?.parent()?;
                (contents.file_name()? == "Contents")
                    .then(|| std::path::Path::new(path).starts_with(contents))
            })
            .unwrap_or(false)
}

pub(super) fn birth(target: &Target) -> [u64; 2] {
    [target.identity.start.0, target.identity.start.1]
}

pub(super) fn list() -> Result<Vec<Process>, &'static str> {
    let uid = unsafe { libc::geteuid() };
    let mut pids = Vec::<libc::pid_t>::new();
    loop {
        let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
        if count < 0 {
            return Err("unavailable");
        }
        let capacity = (count as usize + 128).max(pids.len().saturating_mul(2));
        let bytes = capacity
            .checked_mul(std::mem::size_of::<libc::pid_t>())
            .and_then(|n| i32::try_from(n).ok())
            .ok_or("unavailable")?;
        pids.resize(capacity, 0);
        let written = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if written < 0 {
            return Err("unavailable");
        }
        if (written as usize) < pids.len() {
            pids.truncate(written as usize);
            break;
        }
    }
    let protected = protected_pids();
    Ok(pids
        .into_iter()
        .filter_map(|pid| {
            if protected.contains(&pid) {
                return None;
            }
            let data = info(pid)?;
            let observed = identity(pid, &data, uid)?;
            let path = executable(pid)?;
            if is_host_or_system(&path)
                || info(pid)
                    .and_then(|data| identity(pid, &data, uid))
                    .as_ref()
                    != Some(&observed)
            {
                return None;
            }
            let name = std::path::Path::new(&path)
                .file_name()?
                .to_string_lossy()
                .into_owned();
            Some((
                pid as u32,
                name,
                Some(path.clone()),
                Target {
                    identity: observed,
                    path,
                },
            ))
        })
        .collect())
}

pub(super) fn stop(
    Target {
        identity: target,
        path,
    }: Target,
    force: bool,
    current: impl FnOnce() -> bool,
) -> Result<(), &'static str> {
    let matches = || {
        info(target.pid)
            .and_then(|data| identity(target.pid, &data, target.uid))
            .as_ref()
            == Some(&target)
    };
    if protected_pids().contains(&target.pid) || is_host_or_system(&path) {
        return Err("denied");
    }
    let application = objc2::rc::autoreleasepool(|_| {
        NSRunningApplication::runningApplicationWithProcessIdentifier(target.pid)
    });
    if !current() {
        return Err("stale");
    }
    if executable(target.pid).as_deref() != Some(path.as_str()) || !matches() {
        return Err("exited");
    }
    if let Some(application) = application {
        let requested = if force {
            application.forceTerminate()
        } else {
            application.terminate()
        };
        if !requested {
            return Err(if matches() { "denied" } else { "exited" });
        }
    } else {
        let signal = if force { libc::SIGKILL } else { libc::SIGTERM };
        if unsafe { libc::kill(target.pid, signal) } != 0 {
            return Err(match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::ESRCH) => "exited",
                Some(libc::EPERM) => "denied",
                _ => "unavailable",
            });
        }
    }
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if !matches() || info(target.pid).is_some_and(|data| data.pbi_status == SZOMB) {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("pending");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_and_stops_only_a_current_owned_test_child() {
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("15")
            .spawn()
            .unwrap();
        let find_child = || {
            let rows = list().unwrap();
            assert!(!rows.iter().any(|row| row.0 == std::process::id()));
            rows.into_iter()
                .find(|row| row.0 == child.id())
                .expect("owned child in native list")
                .3
        };
        let first = find_child();
        assert_eq!(stop(first, true, || false), Err("stale"));
        let second = find_child();
        let result = stop(second, false, || true);
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait().unwrap();
        assert_eq!(result, Ok(()));
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(libc::SIGTERM));
    }
}
