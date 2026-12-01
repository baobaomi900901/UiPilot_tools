use std::{
    ffi::CString,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
};

extern "C" {
    fn uipilot_renderer_smoke_live(
        executable: *const libc::c_char,
        home: *const libc::c_char,
        team: *const libc::c_char,
        hash: *const libc::c_char,
        mode: u32,
        timeout_ms: u32,
        starts: *mut u32,
        call: Option<
            extern "C" fn(
                *const libc::c_void,
                *const libc::c_char,
                i32,
                u32,
                *mut u8,
                usize,
            ) -> usize,
        >,
        owner: *const libc::c_void,
    ) -> i32;
}
struct FixedInputs {
    material: super::renderer_material::TemplatesMaterial,
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    store: std::sync::Mutex<Option<uipilot_lib::FixedRendererTemplatesStore>>,
}

pub(super) fn run(mode: u32) -> (&'static str, u32, i32) {
    if mode == 3 && !cfg!(feature = "macos-plugin-runtime-acceptance") {
        return ("runtimeAcceptanceBuildRequired", 0, 2);
    }
    let candidate = match super::renderer_preflight::verified() {
        Ok(candidate) => candidate,
        Err(status) => return (status, 0, 3),
    };
    if mode == 3 && !uipilot_lib::plugin_runtime_preflight() {
        return ("blockedRuntimeIdentity", 0, 3);
    }
    let Ok(home) = tempfile::Builder::new()
        .prefix("uipilot-render-smoke-")
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/private/tmp")
    else {
        return ("privateDirectoryUnavailable", 0, 3);
    };
    let exe = CString::new(candidate.browser.as_os_str().as_bytes()).unwrap();
    let dir = CString::new(home.path().as_os_str().as_bytes()).unwrap();
    let team = CString::new(candidate.team).unwrap();
    let hash = CString::new(candidate.hash).unwrap();
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    let store = if mode == 3 {
        match uipilot_lib::FixedRendererTemplatesStore::prepare(home.path()) {
            Some(store) => Some(store),
            None => return ("privateDirectoryUnavailable", 0, 3),
        }
    } else {
        None
    };
    let inputs = FixedInputs {
        material: candidate.material,
        #[cfg(feature = "macos-plugin-runtime-acceptance")]
        store: std::sync::Mutex::new(store),
    };
    let mut starts = 0;
    let result = unsafe {
        uipilot_renderer_smoke_live(
            exe.as_ptr(),
            dir.as_ptr(),
            team.as_ptr(),
            hash.as_ptr(),
            mode,
            20_000,
            &mut starts,
            if mode == 3 { Some(first_update) } else { None },
            (&inputs as *const FixedInputs).cast(),
        )
    };
    if home.close().is_err() {
        return ("privateDirectoryCleanupFailed", starts, 3);
    }
    match result {
        0 if mode == 3 => ("signedTemplatesRuntimeRendererClosed", starts, 0),
        0 if mode == 2 => ("signedTemplatesRendererClosed", starts, 0),
        0 if mode == 1 => ("signedMediaRendererClosed", starts, 0),
        0 => ("signedBlankRendererClosed", starts, 0),
        2 => ("rendererPeerRejected", starts, 3),
        3 => ("rendererDeadline", starts, 3),
        4 => ("rendererCleanupFailed", starts, 3),
        _ => ("rendererSmokeFailed", starts, 3),
    }
}

extern "C" fn first_update(
    owner: *const libc::c_void,
    request: *const libc::c_char,
    fd: i32,
    remaining: u32,
    out: *mut u8,
    capacity: usize,
) -> usize {
    #[cfg(not(feature = "macos-plugin-runtime-acceptance"))]
    {
        let _ = (owner, request, fd, remaining, out, capacity);
        0
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    {
        use std::{
            os::fd::{AsFd, BorrowedFd},
            time::{Duration, Instant},
        };
        std::panic::catch_unwind(|| -> Option<usize> {
            if owner.is_null()
                || request.is_null()
                || out.is_null()
                || fd < 0
                || remaining <= 300
                || capacity != 1024
            {
                return None;
            }
            let inputs = unsafe { &*owner.cast::<FixedInputs>() };
            let store = inputs.store.lock().ok()?.take()?;
            let module = inputs.material.get("dist/runtime.js")?.to_vec();
            let suffix =
                std::str::from_utf8(unsafe { std::slice::from_raw_parts(request.cast(), 16) })
                    .ok()?;
            if !suffix.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let id = format!("public-request-{suffix}");
            let peer = unsafe { BorrowedFd::borrow_raw(fd) }
                .as_fd()
                .try_clone_to_owned()
                .ok()?;
            let budget = Duration::from_millis(u64::from((remaining - 300).min(5000)));
            let deadline = Instant::now() + budget;
            let (send, recv) = std::sync::mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("uipilot-fixed-templates".into())
                .spawn(move || {
                    let result = store.first(&module, &id, peer, deadline);
                    let _ = send.send(result);
                })
                .ok()?;
            let reply = recv
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .ok()??;
            if Instant::now() >= deadline || reply.is_empty() || reply.len() > capacity {
                return None;
            }
            unsafe {
                std::ptr::copy_nonoverlapping(reply.as_ptr(), out, reply.len());
            }
            Some(reply.len())
        })
        .ok()
        .flatten()
        .unwrap_or(0)
    }
}

#[cfg(feature = "macos-plugin-signed-installed-acceptance")]
#[path = "renderer_installed_acceptance.rs"]
pub(super) mod installed;
