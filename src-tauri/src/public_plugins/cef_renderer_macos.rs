//! Authenticated blank-page handshakes and prewarming for macOS plugin renderers.
//! Only the injected authority can start and attest a child. A verified blank is
//! single-use and is reclaimed on every failure after the spawn.
use serde_json::Value;
use std::{
    fs::File,
    io::{Read, Write},
    net::Shutdown,
    os::{
        fd::{AsRawFd, BorrowedFd, FromRawFd},
        unix::net::UnixStream,
    },
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

pub(super) trait RendererAuthority: Send + Sync {
    fn pixel_bytes(&self) -> usize;
    fn permits_profile(&self, _window: bool, _flags: u8, _image_epoch: u64) -> bool {
        true
    }
    /// Return only after verifying this specific child and its connection.
    fn start_verified(
        &self,
        cache: &Path,
        pixels: BorrowedFd<'_>,
        independent: bool,
    ) -> Result<VerifiedPeer, &'static str>;
}

pub(super) struct VerifiedPeer {
    pipe: UnixStream,
    validate: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    reap: Option<Box<dyn FnOnce() -> Result<(), &'static str> + Send>>,
}
impl VerifiedPeer {
    pub(super) fn new(
        pipe: UnixStream,
        reap: impl FnOnce() -> Result<(), &'static str> + Send + 'static,
    ) -> Self {
        Self {
            pipe,
            validate: None,
            reap: Some(Box::new(reap)),
        }
    }
    #[cfg(feature = "macos-plugin-signed-presentation")]
    pub(super) fn with_document_validation(
        mut self,
        validate: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        self.validate = Some(Box::new(validate));
        self
    }
    fn close(&mut self) -> Result<(), &'static str> {
        let Some(reap) = self.reap.take() else {
            return Ok(());
        };
        let _ = self.pipe.shutdown(Shutdown::Both);
        reap()
    }
}
impl Drop for VerifiedPeer {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[derive(Clone)]
pub(super) struct RendererLauncher(Arc<dyn RendererAuthority>);
pub(super) const PREWARM_KEYS: u8 = 1;

pub(super) fn default_entry(window: bool) -> &'static str {
    if window { "dist/window.html" } else { "dist/panel.html" }
}

/// Encode each validated package-name component as a URL path segment.
/// This preserves a literal percent, hash, space or non-ASCII filename without
/// treating it as a new URL, authority, fragment or escaped directory.
pub(super) fn wire_asset_path(path: &str) -> Option<String> {
    super::package_rules::canonical_relative_path(path).ok()?;
    let mut url = url::Url::parse("https://package.invalid/").ok()?;
    url.path_segments_mut().ok()?.extend(path.split('/'));
    Some(url.path().strip_prefix('/')?.to_owned())
}

pub(super) struct Browser {
    process: VerifiedPeer,
    pub(super) flags: u8,
    pub(super) entry: String,
    pub(super) origin: String,
    pub(super) pixels: File,
    _home: tempfile::TempDir,
}
impl Browser {
    pub(super) fn checkout_valid(&self) -> bool {
        peer_live(self.pipe())
            && self
                .process
                .validate
                .as_ref()
                .is_none_or(|validate| validate())
    }
    pub(super) fn pipe(&self) -> &UnixStream {
        &self.process.pipe
    }
    pub(super) fn close(mut self) -> Result<(), &'static str> {
        self.process.close()
    }
}

impl RendererLauncher {
    pub(super) fn new(authority: impl RendererAuthority + 'static) -> Self {
        Self(Arc::new(authority))
    }
    pub(super) fn open(&self, independent: bool) -> Option<Browser> {
        self.open_checked(independent).ok()
    }
    pub(super) fn open_checked(&self, independent: bool) -> Result<Browser, &'static str> {
        self.open_profile(independent, if independent { 0 } else { PREWARM_KEYS }, 0)
    }
    pub(super) fn open_profile(
        &self,
        independent: bool,
        flags: u8,
        image_epoch: u64,
    ) -> Result<Browser, &'static str> {
        self.open_entry(independent, flags, image_epoch, default_entry(independent))
    }

    pub(super) fn open_entry(
        &self, independent: bool, flags: u8, image_epoch: u64, entry: &str,
    ) -> Result<Browser, &'static str> {
        if super::package_rules::validate_package_resource_path(entry) != Ok("text/html") {
            return Err("documentEntry");
        }
        let path = wire_asset_path(entry).ok_or("documentEntry")?;
        let custom_entry = entry != default_entry(independent);
        if flags > 127
            || ((flags & 16) != 0) != (image_epoch != 0)
            || (independent && flags > 3)
            || !self.0.permits_profile(independent, flags, image_epoch)
        {
            return Err("sdkProfile");
        }
        let home = tempfile::tempdir().map_err(|_| "localSetup")?;
        let pixels = tempfile::tempfile_in(home.path()).map_err(|_| "localSetup")?;
        let size = self.0.pixel_bytes();
        if size == 0 {
            return Err("localSetup");
        }
        pixels.set_len(size as u64).map_err(|_| "localSetup")?;
        let fd = unsafe { libc::fcntl(pixels.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 5) };
        if fd < 0 {
            return Err("localSetup");
        }
        let inherited = unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) };
        let cache = home.path().canonicalize().map_err(|_| "localSetup")?;
        let mut process =
            self.0
                .start_verified(&cache, std::os::fd::AsFd::as_fd(&inherited), independent)?;
        let socket = &mut process.pipe;
        socket
            .set_read_timeout(Some(Duration::from_secs(8)))
            .map_err(|_| "localSetup")?;
        socket
            .set_write_timeout(Some(Duration::from_secs(2)))
            .map_err(|_| "localSetup")?;
        socket
            .write_all(&[flags | if custom_entry { 128 } else { 0 }])
            .and_then(|_| socket.write_all(&image_epoch.to_be_bytes()))
            .map_err(|_| "sdkProfile")?;
        if custom_entry {
            let length = u16::try_from(path.len()).map_err(|_| "documentEntry")?;
            socket.write_all(&length.to_be_bytes()).and_then(|_| socket.write_all(path.as_bytes()))
                .map_err(|_| "documentEntry")?;
        }
        let blank = receive_packet(socket)?;
        let origin = blank["origin"].as_str().ok_or("blankMalformed")?;
        if blank.as_object().ok_or("blankMalformed")?.len() != 2
            || blank["op"] != "blank"
            || origin.len() != 36
            || !origin.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                }
            })
        {
            return Err("blankMalformed");
        }
        Ok(Browser {
            flags,
            origin: origin.into(),
            entry: entry.to_owned(),
            pixels,
            process,
            _home: home,
        })
    }
}
pub(super) fn peer_live(pipe: &UnixStream) -> bool {
    let mut event = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    let status = unsafe { libc::poll(&mut event, 1, 0) };
    if status < 0 || event.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0 {
        return false;
    }
    if event.revents & libc::POLLIN != 0 {
        let mut byte = 0u8;
        let n = unsafe {
            libc::recv(
                pipe.as_raw_fd(),
                (&mut byte as *mut u8).cast(),
                1,
                libc::MSG_PEEK | libc::MSG_DONTWAIT,
            )
        };
        if n == 0 {
            return false;
        }
    }
    true
}

pub(super) fn receive_packet(mut pipe: &UnixStream) -> Result<Value, &'static str> {
    let read_error = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::UnexpectedEof => "eof",
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => "timeout",
        _ => "socketRead",
    };
    let mut size = [0u8; 4];
    pipe.read_exact(&mut size).map_err(read_error)?;
    let size = u32::from_be_bytes(size) as usize;
    // The private JSON envelope escapes the SDK's already bounded message.
    // The largest request is speech (100,000 bytes), plus JSON encoding.
    if !(1..=256 * 1024).contains(&size) {
        return Err("invalidLength");
    }
    let mut bytes = vec![0; size];
    pipe.read_exact(&mut bytes).map_err(read_error)?;
    serde_json::from_slice(&bytes).map_err(|_| "invalidJson")
}
// Only unused, authenticated blank browsers can enter this slot. A document
// always consumes its browser, even if navigation or mounting subsequently fails.
enum SpareState<T> {
    Empty,
    Starting,
    Ready(T),
}

pub(super) struct RendererSpare<T> {
    state: Mutex<SpareState<T>>,
    finished: std::sync::Condvar,
}

impl<T: Send + 'static> RendererSpare<T> {
    pub(super) fn ready(value: T) -> Arc<Self> {
        Self::from_optional(Some(value))
    }

    pub(super) fn from_optional(value: Option<T>) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(value.map_or(SpareState::Empty, SpareState::Ready)),
            finished: std::sync::Condvar::new(),
        })
    }

    pub(super) fn take(&self) -> Result<Option<T>, ()> {
        self.take_with_timeout(Duration::from_secs(8))
    }

    fn take_with_timeout(&self, timeout: Duration) -> Result<Option<T>, ()> {
        let state = self.state.lock().map_err(|_| ())?;
        let (mut state, _) = self
            .finished
            .wait_timeout_while(state, timeout, |s| matches!(s, SpareState::Starting))
            .map_err(|_| ())?;
        // Leave the outstanding producer intact. A timed-out open must not
        // spawn a competing renderer or assign this blank to a stale ticket.
        if matches!(*state, SpareState::Starting) {
            return Err(());
        }
        match std::mem::replace(&mut *state, SpareState::Empty) {
            SpareState::Ready(value) => Ok(Some(value)),
            _ => Ok(None),
        }
    }

    pub(super) fn replenish(self: &Arc<Self>, open: impl FnOnce() -> Option<T> + Send + 'static) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if !matches!(*state, SpareState::Empty) {
            return;
        }
        *state = SpareState::Starting;
        let weak = Arc::downgrade(self);
        let job = std::thread::Builder::new()
            .name("uipilot-renderer-spare".into())
            .spawn(move || {
                let browser = open();
                if let Some(pool) = weak.upgrade() {
                    if let Ok(mut state) = pool.state.lock() {
                        *state = browser.map_or(SpareState::Empty, SpareState::Ready);
                        pool.finished.notify_all();
                    }
                }
            });
        if job.is_err() {
            *state = SpareState::Empty;
            self.finished.notify_all();
        }
    }
}

#[cfg(test)]
mod panel_spare_tests {
    use super::RendererSpare;
    use std::sync::mpsc;

    #[test]
    fn window_checkout_never_uses_panel_blank_and_failed_refill_retries_on_demand() {
        let panel = RendererSpare::ready("panel");
        let window = RendererSpare::ready("window-1");
        assert_eq!(window.take().unwrap(), Some("window-1"));
        window.replenish(|| None);
        assert_eq!(window.take().unwrap(), None);
        window.replenish(|| Some("window-2"));
        assert_eq!(window.take().unwrap(), Some("window-2"));
        assert_eq!(panel.take().unwrap(), Some("panel"));
    }

    #[test]
    fn spare_is_fresh_single_use_and_coalesces_pending_refills() {
        let pool = RendererSpare::ready(1);
        assert_eq!(pool.take().unwrap(), Some(1));
        let (release, wait) = mpsc::channel();
        pool.replenish(move || wait.recv().ok());
        assert!(pool.take_with_timeout(std::time::Duration::ZERO).is_err());
        let waiter = pool.clone();
        let thread = std::thread::spawn(move || waiter.take());
        pool.replenish(|| panic!("duplicate blank build"));
        release.send(2).unwrap();
        assert_eq!(thread.join().unwrap(), Ok(Some(2)));
        assert_eq!(pool.take().unwrap(), None);
        pool.replenish(|| None);
        assert_eq!(pool.take().unwrap(), None);
        pool.replenish(|| Some(3));
        assert_eq!(pool.take().unwrap(), Some(3));
    }
}

#[cfg(test)]
mod renderer_process_tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    };

    struct TestAuthority {
        handshake: Option<Value>,
        seen: Arc<Mutex<Vec<(bool, [u8; 9])>>>,
        reaped: Arc<AtomicUsize>,
    }
    impl RendererAuthority for TestAuthority {
        fn pixel_bytes(&self) -> usize {
            4096
        }
        fn start_verified(
            &self,
            cache: &Path,
            pixels: BorrowedFd<'_>,
            independent: bool,
        ) -> Result<VerifiedPeer, &'static str> {
            assert!(cache.is_dir());
            assert!(pixels.as_raw_fd() >= 5);
            let response = self.handshake.clone().ok_or("attestation")?;
            let (pipe, mut peer) = UnixStream::pair().unwrap();
            let seen = self.seen.clone();
            std::thread::spawn(move || {
                let mut profile = [0; 9];
                peer.read_exact(&mut profile).unwrap();
                seen.lock().unwrap().push((independent, profile));
                let response = serde_json::to_vec(&response).unwrap();
                peer.write_all(&(response.len() as u32).to_be_bytes())
                    .unwrap();
                peer.write_all(&response).unwrap();
            });
            let reaped = self.reaped.clone();
            Ok(VerifiedPeer::new(pipe, move || {
                reaped.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }))
        }
    }
    #[cfg(feature = "macos-plugin-signed-presentation")]
    #[test]
    fn an_idle_verified_peer_must_still_be_current_at_document_checkout() {
        use std::sync::atomic::AtomicBool;
        let (pipe, peer) = UnixStream::pair().unwrap();
        let valid = Arc::new(AtomicBool::new(true));
        let checked = valid.clone();
        let reaped = Arc::new(AtomicUsize::new(0));
        let retired = reaped.clone();
        let process = VerifiedPeer::new(pipe, move || {
            retired.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
        .with_document_validation(move || checked.load(Ordering::SeqCst));
        let home = tempfile::tempdir().unwrap();
        let browser = Browser {
            process,
            flags: 0,
            origin: "fixture".into(),
            entry: default_entry(false).to_owned(),
            pixels: tempfile::tempfile_in(home.path()).unwrap(),
            _home: home,
        };
        assert!(browser.checkout_valid());
        valid.store(false, Ordering::SeqCst);
        assert!(!browser.checkout_valid());
        valid.store(true, Ordering::SeqCst);
        drop(peer);
        assert!(!browser.checkout_valid());
        drop(browser);
        assert_eq!(reaped.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn installed_document_paths_remain_on_the_attested_origin() {
        assert_eq!(wire_asset_path("dist/panel.html").as_deref(), Some("dist/panel.html"));
        assert_eq!(
            wire_asset_path("screens/验收 #1%/panel.html").as_deref(),
            Some("screens/%E9%AA%8C%E6%94%B6%20%231%25/panel.html")
        );
        assert_eq!(wire_asset_path("screens/%2F.js").as_deref(), Some("screens/%252F.js"));
        for path in ["../outside.html", "x/../outside.html", "/absolute.html", "https://other.test/a.html", "x//a.html"] {
            assert!(wire_asset_path(path).is_none());
        }
    }

    #[test]
    fn shared_lifecycle_sends_profile_only_to_an_attested_peer_and_reaps_once() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reaped = Arc::new(AtomicUsize::new(0));
        let backend = |handshake| {
            RendererLauncher::new(TestAuthority {
                handshake,
                seen: seen.clone(),
                reaped: reaped.clone(),
            })
        };
        assert_eq!(backend(None).open_checked(false).err(), Some("attestation"));
        let uuid = "f9f8163e-c802-48a5-993a-d20a83e93e36";
        let launcher = backend(Some(serde_json::json!({"op":"blank","origin":uuid})));
        assert_eq!(launcher.open_profile(true, 16, 1).err(), Some("sdkProfile"));
        assert!(seen.lock().unwrap().is_empty());
        let panel = launcher.open_profile(false, 17, 15).unwrap();
        assert_eq!(panel.origin, uuid);
        assert_eq!(panel.pixels.metadata().unwrap().len(), 4096);
        drop(panel);
        launcher.open_profile(true, 3, 0).unwrap().close().unwrap();
        let malformed = backend(Some(
            serde_json::json!({"op":"blank","origin":uuid,"extra":true}),
        ));
        assert_eq!(malformed.open_checked(false).err(), Some("blankMalformed"));
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            &[
                (false, [17, 0, 0, 0, 0, 0, 0, 0, 15]),
                (true, [3, 0, 0, 0, 0, 0, 0, 0, 0]),
                (false, [1, 0, 0, 0, 0, 0, 0, 0, 0])
            ]
        );
        assert_eq!(reaped.load(Ordering::SeqCst), 3);
    }
}
