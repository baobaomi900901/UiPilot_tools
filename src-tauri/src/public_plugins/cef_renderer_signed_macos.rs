//! Normal signed startup uses the running host's own bundle, including on every
//! later spawn. No caller can provide an executable path, signing ID or hash.
use super::cef_renderer_macos::{RendererAuthority, RendererLauncher, VerifiedPeer};
#[path = "../renderer_identity_macos.rs"]
mod identity;
use identity::SignedIdentity;
use std::{
    ffi::CString,
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::Path,
};

unsafe extern "C" {
    fn uipilot_renderer_host_attest(path: *const i8, team: *const i8, hash: *const i8) -> bool;
    fn uipilot_renderer_signed_document_start(
        path: *const i8,
        home: *const i8,
        pixels: i32,
        window: bool,
        leader: *mut i32,
        team: *const i8,
        hash: *const i8,
    ) -> i32;
    fn uipilot_renderer_signed_document_current(
        leader: i32,
        path: *const i8,
        team: *const i8,
        hash: *const i8,
    ) -> bool;
    fn uipilot_renderer_panel_stop(pid: i32) -> i32;
}

fn verified() -> Result<SignedIdentity, &'static str> {
    let app = identity::current_app()?;
    let role = identity::verify(&app)?;
    if !crate::plugin_runtime_preflight() {
        return Err("signedRuntimeRejected");
    }
    let plist = role
        .browser
        .parent()
        .and_then(Path::parent)
        .ok_or("invalidRendererBundle")?
        .join("Info.plist");
    let info = plist::Value::from_file(plist).map_err(|_| "invalidRendererBundle")?;
    if info
        .as_dictionary()
        .and_then(|d| d.get("UiPilotInstalledDocumentProtocol"))
        .and_then(plist::Value::as_unsigned_integer)
        != Some(1)
    {
        return Err("installedProtocolUnavailable");
    }
    let host =
        CString::new(role.host.as_os_str().as_bytes()).map_err(|_| "invalidRendererBundle")?;
    let team = CString::new(role.team.as_str()).map_err(|_| "invalidRendererBundle")?;
    let hash = CString::new(role.host_hash.as_str()).map_err(|_| "invalidRendererBundle")?;
    if !unsafe { uipilot_renderer_host_attest(host.as_ptr(), team.as_ptr(), hash.as_ptr()) } {
        return Err("signedHostRejected");
    }
    Ok(role)
}

struct SignedAuthority(SignedIdentity);
pub(super) fn launcher() -> Option<RendererLauncher> {
    if std::env::args_os().count() != 1 {
        return None;
    }
    Some(RendererLauncher::new(SignedAuthority(verified().ok()?)))
}

impl RendererAuthority for SignedAuthority {
    fn permits_profile(&self, window: bool, flags: u8, image_epoch: u64) -> bool {
        if window {
            return image_epoch == 0 && matches!(flags, 0 | 2 | 3);
        }
        match flags {
            110 => image_epoch == 0,
            offline if offline & !(1 | 2 | 32 | 64) == 0 => image_epoch == 0,
            55 => image_epoch != 0,
            _ => false,
        }
    }
    fn pixel_bytes(&self) -> usize {
        // Shared with the existing signed installed-document channel (panel_pixels.h).
        24 + 2048 * 1536 * 4
    }
    fn start_verified(
        &self,
        cache: &Path,
        pixels: BorrowedFd<'_>,
        independent: bool,
    ) -> Result<VerifiedPeer, &'static str> {
        let role = verified()?;
        if role != self.0 {
            return Err("rendererBundleChanged");
        }
        let exe = CString::new(role.browser.as_os_str().as_bytes())
            .map_err(|_| "invalidRendererBundle")?;
        let home = CString::new(cache.as_os_str().as_bytes())
            .map_err(|_| "privateDirectoryUnavailable")?;
        let team = CString::new(role.team.as_str()).map_err(|_| "invalidRendererBundle")?;
        let hash = CString::new(role.hash.as_str()).map_err(|_| "invalidRendererBundle")?;
        let mut leader = -1;
        let fd = unsafe {
            uipilot_renderer_signed_document_start(
                exe.as_ptr(),
                home.as_ptr(),
                pixels.as_raw_fd(),
                independent,
                &mut leader,
                team.as_ptr(),
                hash.as_ptr(),
            )
        };
        if fd < 0 {
            return Err("signedPeerRejected");
        }
        let pipe = unsafe { UnixStream::from_raw_fd(fd) };
        Ok(VerifiedPeer::new(pipe, move || {
            if unsafe { uipilot_renderer_panel_stop(leader) } == 0 {
                Ok(())
            } else {
                Err("rendererCleanupFailed")
            }
        })
        .with_document_validation(move || {
            verified().as_ref() == Ok(&role)
                && unsafe {
                    uipilot_renderer_signed_document_current(
                        leader,
                        exe.as_ptr(),
                        team.as_ptr(),
                        hash.as_ptr(),
                    )
                }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // Run this selector from the actual Cargo test executable copied into an
    // isolated, fully sealed ad-hoc product app. It exercises the same authority
    // check used by normal startup before any renderer or Tauri window exists.
    #[test]
    #[ignore = "requires an ad-hoc signed, staged renderer bundle at the test executable path"]
    fn signed_installed_authority_rejects_ad_hoc_product() {
        let app = identity::current_app().unwrap();
        assert!(identity::inspect_layout(&app));
        assert_eq!(verified().unwrap_err(), "blockedSigningIdentity");
    }

    #[test]
    fn unpackaged_signed_presentation_cannot_mint_a_renderer_authority() {
        assert!(verified().is_err());
        assert!(launcher().is_none());
    }
}
