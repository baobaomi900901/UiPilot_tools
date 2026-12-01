//! Local identity policy adapter. Build selection owns this module; the shared
//! lifecycle never chooses executable paths or substitutes another identity.
use super::RendererLauncher;
use crate::public_plugins::cef_renderer_macos::{RendererAuthority, VerifiedPeer};
use std::{
    ffi::{CStr, CString},
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::{Path, PathBuf},
};
unsafe extern "C" {
    fn uipilot_renderer_panel_start(
        exe: *const i8,
        dir: *const i8,
        pixels: i32,
        independent: bool,
        pid: *mut i32,
        detail: *mut *const i8,
    ) -> i32;
    fn uipilot_renderer_panel_stop(pid: i32) -> i32;
    fn uipilot_panel_view_mapping_size() -> usize;
}
struct LocalAuthority {
    executable: PathBuf,
}
pub(super) fn launcher() -> Option<RendererLauncher> {
    Some(RendererLauncher::new(LocalAuthority {
        executable: renderer_path()?,
    }))
}
impl RendererAuthority for LocalAuthority {
    fn pixel_bytes(&self) -> usize {
        unsafe { uipilot_panel_view_mapping_size() }
    }
    fn start_verified(
        &self,
        cache: &Path,
        pixels: BorrowedFd<'_>,
        independent: bool,
    ) -> Result<VerifiedPeer, &'static str> {
        let exe = CString::new(self.executable.as_os_str().as_bytes()).map_err(|_| "localSetup")?;
        let dir = CString::new(cache.as_os_str().as_bytes()).map_err(|_| "localSetup")?;
        let mut pid = -1;
        let mut detail = std::ptr::null();
        let fd = unsafe {
            uipilot_renderer_panel_start(
                exe.as_ptr(),
                dir.as_ptr(),
                pixels.as_raw_fd(),
                independent,
                &mut pid,
                &mut detail,
            )
        };
        if fd < 0 {
            return Err(match fd {
                -2 => "spawn",
                -3 => "launchGroup",
                -4 if !detail.is_null() => unsafe { CStr::from_ptr(detail) }
                    .to_str()
                    .unwrap_or("attestation"),
                -4 => "attestation",
                -5 => "resume",
                _ => "socketSetup",
            });
        }
        let pipe = unsafe { UnixStream::from_raw_fd(fd) };
        Ok(VerifiedPeer::new(pipe, move || {
            match unsafe { uipilot_renderer_panel_stop(pid) } {
                0 => Ok(()),
                -1 => Err("stopGroup"),
                -2 => Err("stopExit"),
                -3 => Err("stopAlone"),
                _ => Err("stopReap"),
            }
        }))
    }
}

fn renderer_path() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    Some(
        executable
            .parent()?
            .parent()?
            .join("Helpers/UiPilot Plugin Renderer.app/Contents/MacOS/UiPilot Plugin Renderer"),
    )
}
