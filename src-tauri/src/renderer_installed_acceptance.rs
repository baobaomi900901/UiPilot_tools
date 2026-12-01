#[used]
#[link_section = "__TEXT,__uiprdoc"]
static BUILD_MARKER: [u8; 16] = *b"UIPILOT-DOC-0001";

// Fixed acceptance of the signed installed-document transport.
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
    fn uipilot_renderer_signed_document_current(
        leader: libc::pid_t,
        executable: *const libc::c_char,
        team: *const libc::c_char,
        hash: *const libc::c_char,
    ) -> bool;
    fn uipilot_renderer_panel_stop(pid: libc::pid_t) -> i32;
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Blank {
    op: String,
    origin: String,
}

fn blank(socket: &mut UnixStream, host_keys: bool) -> Option<String> {
    let timeout = Some(Duration::from_secs(8));
    socket.set_read_timeout(timeout).ok()?;
    socket.set_write_timeout(timeout).ok()?;
    let mut profile = [0; 9];
    profile[0] = u8::from(host_keys);
    socket.write_all(&profile).ok()?;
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
    (response.op == "blank" && valid).then_some(response.origin)
}

pub(crate) fn probe() -> (&'static str, u32, i32) {
    let candidate = match super::super::renderer_preflight::verified() {
        Ok(candidate) => candidate,
        Err(status) => return (status, 0, 3),
    };
    if !uipilot_lib::plugin_runtime_preflight() {
        return ("blockedRuntimeIdentity", 0, 3);
    }
    let exe = CString::new(candidate.browser.as_os_str().as_bytes()).unwrap();
    let team = CString::new(candidate.team).unwrap();
    let hash = CString::new(candidate.hash).unwrap();
    let mut panel_origin = None;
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
        let ready = blank(&mut socket, !independent)
            .and_then(|origin| {
                if independent {
                    if panel_origin.as_deref() == Some(origin.as_str()) {
                        return None;
                    }
                    return workbench(&mut socket, &origin, home.path());
                }
                panel(&mut socket, &origin, &candidate.material, home.path())?;
                panel_origin = Some(origin);
                Some(())
            })
            .is_some()
            && unsafe {
                uipilot_renderer_signed_document_current(
                    leader,
                    exe.as_ptr(),
                    team.as_ptr(),
                    hash.as_ptr(),
                )
            };
        drop(socket);
        if unsafe { uipilot_renderer_panel_stop(leader) } != 0 || home.close().is_err() {
            return ("rendererCleanupFailed", starts, 3);
        }
        if !ready {
            return ("installedDocumentRejected", starts, 3);
        }
    }
    ("signedInstalledPanelAndWindowAcknowledged", starts, 0)
}

fn send(socket: &mut UnixStream, packet: serde_json::Value) -> Option<()> {
    let body = serde_json::to_vec(&packet).ok()?;
    socket
        .write_all(&(u32::try_from(body.len()).ok()?).to_be_bytes())
        .ok()?;
    socket.write_all(&body).ok()
}

fn packet(socket: &mut UnixStream, deadline: std::time::Instant) -> Option<serde_json::Value> {
    socket
        .set_read_timeout(Some(
            deadline.checked_duration_since(std::time::Instant::now())?,
        ))
        .ok()?;
    let mut length = [0; 4];
    socket.read_exact(&mut length).ok()?;
    let mut buffer = [0; 1024];
    let body = buffer.get_mut(..u32::from_be_bytes(length) as usize)?;
    socket
        .set_read_timeout(Some(
            deadline.checked_duration_since(std::time::Instant::now())?,
        ))
        .ok()?;
    socket.read_exact(body).ok()?;
    serde_json::from_slice(body).ok()
}

// Uses only the fixed, digest-verified package bytes from this preflight and the
// existing fixed XPC capability. No installed inventory or user credentials are read.
fn panel(
    socket: &mut UnixStream,
    origin: &str,
    material: &crate::renderer_material::TemplatesMaterial,
    root: &std::path::Path,
) -> Option<()> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde_json::json;
    use std::os::fd::AsFd;
    use std::time::Instant;
    use uipilot_lib::FixedRendererTemplatesStore;
    let store = FixedRendererTemplatesStore::prepare(root)?;
    let mut rows = Vec::new();
    for path in [
        "dist/panel.html",
        "dist/panel.js",
        "dist/panel.css",
        "dist/ui/action-panel.js",
        "dist/ui/form.js",
        "dist/ui/ui.css",
        "dist/ui/ui.js",
    ] {
        let mime = match path.rsplit_once('.')?.1 {
            "html" => "text/html",
            "css" => "text/css",
            "js" => "text/javascript",
            _ => return None,
        };
        rows.push(
            json!({"path":path,"mime":mime,"policy":FixedRendererTemplatesStore::PANEL_POLICY,
            "cache":"no-store","options":"nosniff","content":STANDARD.encode(material.get(path)?)}),
        );
    }
    let deadline = Instant::now() + Duration::from_secs(12);
    send(
        socket,
        json!({"op":"mount","origin":origin,"resources":rows}),
    )?;
    first_update(
        Surface::Panel,
        socket,
        origin,
        deadline,
        |socket, request| {
            store.first(
                material.get("dist/runtime.js")?,
                request,
                socket.as_fd().try_clone_to_owned().ok()?,
                deadline.min(Instant::now() + Duration::from_secs(5)),
            )
        },
    )
}

fn workbench(socket: &mut UnixStream, origin: &str, root: &std::path::Path) -> Option<()> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::os::fd::AsFd;
    use std::time::Instant;
    use uipilot_lib::FixedRendererTemplatesStore;
    macro_rules! asset {
        ($name:literal, $mime:literal, $digest:literal) => {
            (
                concat!("dist/", $name),
                $mime,
                include_bytes!(concat!(
                    "../../examples/public-plugins/com.uipilot.demo-json-workbench/package/dist/",
                    $name
                ))
                .as_slice(),
                $digest,
            )
        };
    }
    let mut rows = Vec::new();
    for (path, mime, bytes, digest) in [
        asset!(
            "window.html",
            "text/html",
            "7d182bdcfda5dabae4c1fbdf52c6f5b6680ae6cc92e667452a7b1f884afbcd7e"
        ),
        asset!(
            "window.js",
            "text/javascript",
            "e0280ba6bb6ee1b63d3aad89c081c9822ad5e46f07d9f32276f2cf0eab514faf"
        ),
        asset!(
            "window.css",
            "text/css",
            "ed77558a6dd141d8dfa1e8ba9d4505b820458fa186b9e257f1f7d762d9b4354d"
        ),
    ] {
        if format!("{:x}", Sha256::digest(bytes)) != digest {
            return None;
        }
        rows.push(
            json!({"path":path,"mime":mime,"policy":FixedRendererTemplatesStore::PANEL_POLICY,
            "cache":"no-store","options":"nosniff","content":STANDARD.encode(bytes)}),
        );
    }
    let store = FixedRendererTemplatesStore::prepare(root)?;
    let deadline = Instant::now() + Duration::from_secs(12);
    send(
        socket,
        json!({"op":"mount","origin":origin,"resources":rows}),
    )?;
    first_update(
        Surface::Window,
        socket,
        origin,
        deadline,
        |socket, request| {
            store.workbench_first(
                request,
                socket.as_fd().try_clone_to_owned().ok()?,
                deadline.min(Instant::now() + Duration::from_secs(5)),
            )
        },
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Surface {
    Panel,
    Window,
}

fn first_update(
    surface: Surface,
    socket: &mut UnixStream,
    origin: &str,
    deadline: std::time::Instant,
    run: impl FnOnce(&UnixStream, &str) -> Option<Vec<u8>>,
) -> Option<()> {
    use serde_json::json;
    let mut run = Some(run);
    let nonce: String = origin
        .bytes()
        .filter(|c| *c != b'-')
        .take(16)
        .map(char::from)
        .collect();
    let request = format!("public-request-{nonce}");
    let mut loaded = false;
    let take_id = if surface == Surface::Panel { 3 } else { 1 };
    let mut step = 1;
    let mut pending_take = false;
    loop {
        let message = packet(socket, deadline)?;
        if message["origin"] != origin {
            return None;
        }
        if message["op"] == "loaded" && !loaded && message.as_object()?.len() == 2 {
            loaded = true;
        } else {
            if message["op"] != "call" || message["id"] != step || message.as_object()?.len() != 4 {
                return None;
            }
            let body = message["body"].as_str()?;
            if surface == Surface::Panel && matches!((step, body), (1, "keys.ready") | (2, "ready"))
            {
                send(
                    socket,
                    json!({"op":"reply","origin":origin,"id":step,"ok":true,"value":"true"}),
                )?;
            } else if step == take_id && body == "take" {
                pending_take = true;
            } else if step == take_id + 1 && loaded && !pending_take && run.is_none() {
                let matched = match surface {
                    Surface::Panel => {
                        serde_json::from_str::<serde_json::Value>(body).ok()?
                            == json!({"requestId":request,"sessionEpoch":"1"})
                    }
                    Surface::Window => body.strip_prefix("ack\n") == Some(request.as_str()),
                };
                if !matched {
                    return None;
                }
                return send(
                    socket,
                    json!({"op":"reply","origin":origin,"id":step,"ok":true,"value":"true"}),
                );
            } else {
                return None;
            }
            step += 1;
        }
        if pending_take && loaded {
            pending_take = false;
            let update = run.take()?(socket, &request)?;
            send(
                socket,
                json!({"op":"reply","origin":origin,"id":take_id,"ok":true,"value":std::str::from_utf8(&update).ok()?}),
            )?;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::Instant;

    #[test]
    fn signed_window_update_requires_live_document_take_and_exact_ack() {
        let origin = "12345678-1234-1234-1234-123456789abc";
        let request = "public-request-1234567812341234";
        let deadline = || Instant::now() + Duration::from_secs(2);
        for (take_first, ack_origin, ack_request, ack_sequence, ok) in [
            (true, origin, request, 2, true),
            (false, origin, request, 2, true),
            (false, "stale-document", request, 2, false),
            (false, origin, "public-request-0000000000000001", 2, false),
            (false, origin, request, 1, false),
        ] {
            let (mut host, mut renderer) = UnixStream::pair().unwrap();
            let peer = std::thread::spawn(move || {
                let take = json!({"op":"call","origin":origin,"id":1,"body":"take"});
                let loaded = json!({"op":"loaded","origin":origin});
                let messages = if take_first {
                    [take, loaded]
                } else {
                    [loaded, take]
                };
                for message in messages {
                    send(&mut renderer, message).unwrap();
                }
                let reply = packet(&mut renderer, deadline()).unwrap();
                assert_eq!(reply["id"], 1);
                assert_eq!(reply["origin"], origin);
                assert_eq!(reply["value"], "{}");
                send(
                    &mut renderer,
                    json!({"op":"call","origin":ack_origin,"id":ack_sequence,
                    "body":format!("ack\n{ack_request}")}),
                )
                .unwrap();
                if ok {
                    assert_eq!(packet(&mut renderer, deadline()).unwrap()["value"], "true");
                }
            });
            let mut ran = false;
            let result = first_update(Surface::Window, &mut host, origin, deadline(), |_, id| {
                assert_eq!(id, request);
                ran = true;
                Some(b"{}".to_vec())
            });
            assert!(ran);
            assert_eq!(result.is_some(), ok);
            peer.join().unwrap();
        }

        let (mut host, mut renderer) = UnixStream::pair().unwrap();
        send(&mut renderer, json!({"op":"loaded","origin":origin})).unwrap();
        send(
            &mut renderer,
            json!({"op":"call","origin":"retired","id":1,"body":"take"}),
        )
        .unwrap();
        assert!(first_update(
            Surface::Window,
            &mut host,
            origin,
            deadline(),
            |_, _| panic!("stale take ran Runtime")
        )
        .is_none());
    }

    #[test]
    fn signed_installed_first_update_binds_doc_order_and_ack() {
        let origin = "12345678-1234-1234-1234-123456789abc";
        let request = "public-request-1234567812341234";
        for (wrong_origin, early, ack_epoch, should_run, success) in [
            (false, false, "1", true, true),
            (false, false, "2", true, false),
            (true, false, "1", false, false),
            (false, true, "1", false, false),
        ] {
            let (mut host, mut peer) = UnixStream::pair().unwrap();
            let call_origin = if wrong_origin { "wrong" } else { origin };
            for (id, op) in [(1, "keys.ready"), (2, "ready"), (3, "take")] {
                send(
                    &mut peer,
                    json!({"op":"call","origin":call_origin,"id":id,"body":op}),
                )
                .unwrap();
            }
            let ack = json!({"requestId":request,"sessionEpoch":ack_epoch}).to_string();
            let loaded = json!({"op":"loaded","origin":origin});
            if !early {
                send(&mut peer, loaded.clone()).unwrap();
            }
            send(
                &mut peer,
                json!({"op":"call","origin":origin,"id":4,"body":ack}),
            )
            .unwrap();
            if early {
                send(&mut peer, loaded).unwrap();
            }
            let mut ran = false;
            let result = first_update(
                Surface::Panel,
                &mut host,
                origin,
                Instant::now() + Duration::from_secs(1),
                |_, id| {
                    assert_eq!(id, request);
                    ran = true;
                    Some(b"{}".to_vec())
                },
            );
            assert_eq!((ran, result.is_some()), (should_run, success));
        }
    }
}
