use std::{
    ffi::CString,
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
};

extern "C" {
    fn uipilot_renderer_smoke(
        executable: *const libc::c_char,
        home: *const libc::c_char,
        team: *const libc::c_char,
        hash: *const libc::c_char,
        mode: u32,
        timeout_ms: u32,
        starts: *mut u32,
    ) -> i32;
}
pub(super) fn run(mode: u32) -> (&'static str, u32, i32) {
    let candidate = match super::renderer_preflight::verified() {
        Ok(candidate) => candidate,
        Err(status) => return (status, 0, 3),
    };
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
    let mut starts = 0;
    let result = unsafe {
        uipilot_renderer_smoke(
            exe.as_ptr(),
            dir.as_ptr(),
            team.as_ptr(),
            hash.as_ptr(),
            mode,
            20_000,
            &mut starts,
        )
    };
    if home.close().is_err() {
        return ("privateDirectoryCleanupFailed", starts, 3);
    }
    match result {
        0 if mode == 2 => ("signedTemplatesRendererClosed", starts, 0),
        0 if mode == 1 => ("signedMediaRendererClosed", starts, 0),
        0 => ("signedBlankRendererClosed", starts, 0),
        2 => ("rendererPeerRejected", starts, 3),
        3 => ("rendererDeadline", starts, 3),
        4 => ("rendererCleanupFailed", starts, 3),
        _ => ("rendererSmokeFailed", starts, 3),
    }
}
