#[used]
#[link_section = "__TEXT,__uiprdoc"]
static BUILD_MARKER: [u8; 16] = *b"UIPILOT-DOC-0001";

// Uses the signed role's actual installed-document channel, before mounting a document.
use std::ffi::CString;
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::{ffi::OsStrExt, fs::PermissionsExt, net::UnixStream};
use std::time::Duration;

extern "C" {
    fn uipilot_renderer_signed_document_start(
        executable: *const libc::c_char,
        dir: *const libc::c_char,
        pixels: i32,
        independent: bool,
        leader: *mut libc::pid_t,
        team: *const libc::c_char,
        hash: *const libc::c_char,
    ) -> i32;
    fn uipilot_renderer_panel_stop(pid: libc::pid_t) -> i32;
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Blank {
    op: String,
    origin: String,
}

fn blank(socket: &mut UnixStream) -> Option<()> {
    let timeout = Some(Duration::from_secs(8));
    socket.set_read_timeout(timeout).ok()?;
    socket.set_write_timeout(timeout).ok()?;
    socket.write_all(&[0; 9]).ok()?;
    let mut prefix = [0; 4];
    socket.read_exact(&mut prefix).ok()?;
    let length = u32::from_be_bytes(prefix) as usize;
    let mut bytes = [0; 128];
    let body = bytes.get_mut(..length)?;
    socket.read_exact(body).ok()?;
    let response: Blank = serde_json::from_slice(body).ok()?;
    let origin = response.origin.as_bytes();
    let valid = origin.len() == 36
        && origin.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_digit() || (b'a'..=b'f').contains(c)
            }
        });
    (response.op == "blank" && valid).then_some(())
}

pub(crate) fn probe() -> (&'static str, u32, i32) {
    let candidate = match super::super::renderer_preflight::verified() {
        Ok(candidate) => candidate,
        Err(status) => return (status, 0, 3),
    };
    let exe = CString::new(candidate.browser.as_os_str().as_bytes()).unwrap();
    let team = CString::new(candidate.team).unwrap();
    let hash = CString::new(candidate.hash).unwrap();
    let mut starts = 0;
    for independent in [false, true] {
        let Ok(home) = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .prefix("uip-doc-")
            .tempdir_in("/private/tmp")
        else {
            return ("privateDirectoryUnavailable", starts, 3);
        };
        let Ok(file) = tempfile::tempfile_in(home.path()) else {
            return ("pixelSlotUnavailable", starts, 3);
        };
        if file.set_len(24 + 2048 * 1536 * 4).is_err() {
            return ("pixelSlotUnavailable", starts, 3);
        }
        // Keep the pixel source clear of the child's socket/pixel target descriptors.
        let fd = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5) };
        if fd < 0 {
            return ("pixelSlotUnavailable", starts, 3);
        }
        let pixels = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
        let dir = CString::new(home.path().as_os_str().as_bytes()).unwrap();
        let mut leader = -1;
        let fd = unsafe {
            uipilot_renderer_signed_document_start(
                exe.as_ptr(),
                dir.as_ptr(),
                pixels.as_raw_fd(),
                independent,
                &mut leader,
                team.as_ptr(),
                hash.as_ptr(),
            )
        };
        if fd < 0 {
            return ("rendererPeerRejected", starts, 3);
        }
        starts += 1;
        let mut socket = unsafe { UnixStream::from_raw_fd(fd) };
        let ready = blank(&mut socket).is_some();
        drop(socket);
        if unsafe { uipilot_renderer_panel_stop(leader) } != 0 || home.close().is_err() {
            return ("rendererCleanupFailed", starts, 3);
        }
        if !ready {
            return ("installedBlankRejected", starts, 3);
        }
    }
    ("signedInstalledPanelWindowBlankReady", starts, 0)
}
