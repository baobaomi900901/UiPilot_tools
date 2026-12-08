//! A host-selected local directory pins file identity without reading file contents.
#[cfg(test)]
use super::macos_store::tests::Temp;
use super::macos_store::StoreError;
use rustix::fs::{self, AtFlags, Mode, OFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    os::{fd::OwnedFd, unix::ffi::OsStrExt},
    path::{Component, Path, PathBuf},
    sync::Arc,
};

type Result<T> = std::result::Result<T, StoreError>;
pub(super) const MAX_FILES: usize = 64;
pub(super) const MAX_URL: usize = 8192;
pub(super) const MAX_OFFER: usize = 64 * 1024;
const MAX_DEPTH: usize = 32;
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    device: i32,
    inode: u64,
    birth_seconds: i64,
    birth_nanos: i64,
    directory: bool,
}
impl Identity {
    fn of(stat: fs::Stat) -> Result<Self> {
        let directory = match fs::FileType::from_raw_mode(stat.st_mode) {
            fs::FileType::Directory => true,
            fs::FileType::RegularFile => false,
            _ => return Err(StoreError::InvalidInput),
        };
        Ok(Self {
            device: stat.st_dev,
            inode: stat.st_ino,
            birth_seconds: stat.st_birthtime,
            birth_nanos: stat.st_birthtime_nsec,
            directory,
        })
    }
}

// Names in the common history document are relative to this scope; each chain pins intermediate directories.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct FileProof {
    root: Identity,
    chains: Vec<Vec<Option<Identity>>>,
}

fn checked_components(path: &Path) -> Result<Vec<&std::ffi::OsStr>> {
    if path.as_os_str().as_bytes().len() > 4096 || path.to_str().is_none() {
        return Err(StoreError::InvalidInput);
    }
    let parts = path
        .components()
        .map(|part| match part {
            Component::Normal(s) => Ok(s),
            _ => Err(StoreError::InvalidInput),
        })
        .collect::<Result<Vec<_>>>()?;
    if parts.is_empty() || parts.len() > MAX_DEPTH || parts.iter().any(|p| p.as_bytes().len() > 255)
    {
        return Err(StoreError::InvalidInput);
    }
    // Reject alternate serialized spellings that Path::components would silently normalize.
    if parts.iter().collect::<PathBuf>().as_os_str() != path.as_os_str() {
        return Err(StoreError::InvalidInput);
    }
    Ok(parts)
}

fn url_path(url: &str) -> Result<PathBuf> {
    if url.len() > MAX_URL
        || url
            .bytes()
            .any(|b| b <= b' ' || b == 127 || matches!(b, b'?' | b'#' | b'\\'))
    {
        return Err(StoreError::InvalidInput);
    }
    let address = url
        .strip_prefix("file://")
        .ok_or(StoreError::InvalidInput)?;
    let (host, body) = address.split_once('/').ok_or(StoreError::InvalidInput)?;
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
        return Err(StoreError::InvalidInput);
    }
    let mut path = PathBuf::from("/");
    let body = body.strip_suffix('/').unwrap_or(body);
    for segment in body.split('/') {
        let mut decoded = Vec::new();
        let mut bytes = segment.bytes();
        while let Some(byte) = bytes.next() {
            let b = if byte == b'%' {
                let mut hex = || {
                    bytes
                        .next()
                        .and_then(|c| char::from(c).to_digit(16))
                        .ok_or(StoreError::InvalidInput)
                };
                (hex()? * 16 + hex()?) as u8
            } else {
                byte
            };
            if matches!(b, 0..=31 | 127 | b'/') {
                return Err(StoreError::InvalidInput);
            }
            decoded.push(b)
        }
        let name = std::str::from_utf8(&decoded).map_err(|_| StoreError::InvalidInput)?;
        if matches!(name, "" | "." | "..") {
            return Err(StoreError::InvalidInput);
        }
        path.push(name);
    }
    Ok(path)
}

#[cfg(feature = "macos-plugin-runtime-acceptance")]
pub(crate) struct PickerIdentity(Identity);
#[cfg(feature = "macos-plugin-runtime-acceptance")]
impl PickerIdentity {
    pub(crate) fn sample(path: &Path) -> Option<Self> {
        let stat = fs::statat(fs::CWD, path, AtFlags::SYMLINK_NOFOLLOW).ok()?;
        let id = Identity::of(stat).ok()?;
        id.directory.then_some(Self(id))
    }
}
pub(crate) struct FileScope {
    #[cfg(test)]
    fixture: Option<Temp>,
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    picker_access: Option<crate::macos_plugin_management::PickedSource>,
    selected: PathBuf,
    ancestors: Vec<Identity>,
    fd: OwnedFd,
    root: Identity,
}

fn open_selected(path: &Path) -> Result<(OwnedFd, Vec<Identity>)> {
    let relative = path
        .strip_prefix("/")
        .map_err(|_| StoreError::InvalidInput)?;
    if Path::new("/").join(relative).as_os_str() != path.as_os_str() {
        return Err(StoreError::InvalidInput);
    }
    let parts = checked_components(relative)?;
    let mut fd = fs::open("/", DIRECTORY, Mode::empty()).map_err(|_| StoreError::Storage)?;
    let mut ancestry = Vec::new();
    for component in parts {
        fd = fs::openat(&fd, component, DIRECTORY, Mode::empty())
            .map_err(|_| StoreError::Storage)?;
        ancestry.push(Identity::of(
            fs::fstat(&fd).map_err(|_| StoreError::Storage)?,
        )?);
    }
    use std::os::fd::AsRawFd;
    let mut stat = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: fstatfs initializes stat on a successful query of this live fd.
    if unsafe { libc::fstatfs(fd.as_raw_fd(), stat.as_mut_ptr()) } != 0 {
        return Err(StoreError::Storage);
    }
    let stat = unsafe { stat.assume_init() };
    let kind = stat
        .f_fstypename
        .iter()
        .copied()
        .map(|c| c as u8)
        .take_while(|c| *c != 0);
    if stat.f_flags & libc::MNT_LOCAL as u32 == 0 || kind.eq(b"autofs".iter().copied()) {
        return Err(StoreError::InvalidInput);
    }
    Ok((fd, ancestry))
}
impl FileScope {
    /// Only a host-native selection may supply this object to an active history grant.
    pub(crate) fn from_host_selection(selected: &Path) -> Option<Self> {
        let (fd, ancestors) = open_selected(selected).ok()?;
        let root = ancestors.last()?.clone();
        Some(Self {
            fd,
            ancestors,
            #[cfg(feature = "macos-plugin-runtime-acceptance")]
            picker_access: None,
            selected: selected.to_owned(),
            root,
            #[cfg(test)]
            fixture: None,
        })
    }
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    pub(crate) fn from_picker(selected: crate::macos_plugin_management::PickedSource) -> Option<Self> {
        let mut scope = Self::from_host_selection(&selected.path().ok()?)?;
        if selected.picker_identity.as_ref()?.0 != scope.root {
            return None;
        }
        scope.picker_access = Some(selected);
        Some(scope)
    }
    pub(crate) fn available_root(&self) -> bool {
        self.check_root().is_ok()
    }
    #[cfg(test)]
    pub(crate) fn new() -> Arc<Self> {
        let temp = Temp::new();
        let mut result = Self::from_host_selection(&temp.0).unwrap();
        result.fixture = Some(temp);
        Arc::new(result)
    }
    pub(crate) fn root(&self) -> &Path {
        &self.selected
    }

    fn check_root(&self) -> Result<()> {
        let (_, ancestry) = open_selected(&self.selected)?;
        if ancestry != self.ancestors {
            return Err(StoreError::Storage);
        }
        Ok(())
    }
    fn chain(&self, path: &Path) -> Result<Vec<Option<Identity>>> {
        let parts = checked_components(path)?;
        let mut dir = rustix::io::dup(&self.fd).map_err(|_| StoreError::Storage)?;
        let mut chain = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            if i + 1 == parts.len() {
                let id = match fs::statat(&dir, *part, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(stat) => Some(Identity::of(stat)?),
                    Err(rustix::io::Errno::NOENT) => None,
                    _ => return Err(StoreError::Storage),
                };
                if id.as_ref().is_some_and(|id| id.device != self.root.device) {
                    return Err(StoreError::InvalidInput);
                }
                chain.push(id);
            } else {
                dir = fs::openat(&dir, *part, DIRECTORY, Mode::empty())
                    .map_err(|_| StoreError::InvalidInput)?;
                let id = Identity::of(fs::fstat(&dir).map_err(|_| StoreError::Storage)?)?;
                if id.device != self.root.device {
                    return Err(StoreError::InvalidInput);
                }
                chain.push(Some(id));
            }
        }
        Ok(chain)
    }
    pub(super) fn capture(&self, urls: &[String]) -> Result<(Vec<PathBuf>, FileProof)> {
        if urls.is_empty()
            || urls.len() > MAX_FILES
            || urls
                .iter()
                .try_fold(0usize, |n, u| n.checked_add(u.len()))
                .is_none_or(|n| n > MAX_OFFER)
        {
            return Err(StoreError::InvalidInput);
        }
        self.check_root()?;
        let mut paths = Vec::new();
        let mut chains = Vec::new();
        for url in urls {
            let absolute = url_path(url)?;
            let relative = absolute
                .strip_prefix(self.root())
                .map_err(|_| StoreError::InvalidInput)?
                .to_owned();
            chains.push(self.chain(&relative)?);
            paths.push(relative);
        }
        self.check_root()?;
        Ok((
            paths,
            FileProof {
                root: self.root.clone(),
                chains,
            },
        ))
    }
    pub(super) fn available(&self, paths: &[PathBuf], proof: &FileProof) -> bool {
        self.root == proof.root
            && self.check_root().is_ok()
            && paths.len() == proof.chains.len()
            && paths.iter().zip(&proof.chains).all(|(p, prior)| {
                prior.last().is_some_and(Option::is_some)
                    && self.chain(p).is_ok_and(|now| &now == prior)
            })
            && self.check_root().is_ok()
    }
}

/// Host-only copy receipt. Both the root grant and each object identity must survive preparation.
pub(super) struct FileCopy {
    pub scope: Arc<FileScope>,
    pub paths: Vec<PathBuf>,
    pub proof: FileProof,
    pub binding: crate::panel_effects::EffectLease,
}
impl FileCopy {
    pub fn urls(&self) -> Result<Vec<String>> {
        use objc2_foundation::{NSString, NSURL};
        if !self.scope.available(&self.paths, &self.proof) {
            return Err(StoreError::InvalidInput);
        }
        let mut total = 0;
        self.paths
            .iter()
            .zip(&self.proof.chains)
            .map(|(path, chain)| {
                let is_dir = chain
                    .last()
                    .and_then(Option::as_ref)
                    .ok_or(StoreError::InvalidInput)?
                    .directory;
                let absolute = self.scope.root().join(path);
                let path = NSString::from_str(absolute.to_str().ok_or(StoreError::InvalidInput)?);
                let url = NSURL::fileURLWithPath_isDirectory(&path, is_dir);
                let encoded = url
                    .absoluteString()
                    .ok_or(StoreError::InvalidInput)?
                    .to_string();
                total += encoded.len();
                if encoded.len() > MAX_URL || total > MAX_OFFER {
                    return Err(StoreError::InvalidInput);
                }
                Ok(encoded)
            })
            .collect()
    }
}

impl FileProof {
    pub(super) fn validate(&self, paths: &[PathBuf]) -> Result<()> {
        if !self.root.directory
            || paths.is_empty()
            || paths.len() > MAX_FILES
            || paths.len() != self.chains.len()
            || paths
                .iter()
                .map(|p| p.as_os_str().as_bytes().len())
                .sum::<usize>()
                > MAX_OFFER
        {
            return Err(StoreError::Corrupt);
        }
        for (path, chain) in paths.iter().zip(&self.chains) {
            if checked_components(path)?.len() != chain.len() {
                return Err(StoreError::Corrupt);
            }
            for (i, identity) in chain.iter().enumerate() {
                if i + 1 < chain.len() && !identity.as_ref().is_some_and(|id| id.directory) {
                    return Err(StoreError::Corrupt);
                }
                if identity
                    .as_ref()
                    .is_some_and(|id| id.device != self.root.device)
                {
                    return Err(StoreError::Corrupt);
                }
            }
        }
        Ok(())
    }
    pub(super) fn fingerprint(&self, paths: &[PathBuf]) -> Result<String> {
        let mut digest = Sha256::new();
        digest.update(b"files\0macos-scoped-identities-v1\0");
        for path in paths {
            digest.update(path.as_os_str().as_bytes());
            digest.update([0]);
        }
        digest.update(serde_json::to_vec(self).map_err(|_| StoreError::Corrupt)?);
        Ok(format!("{:x}", digest.finalize()))
    }
}

pub(super) fn read_offer(
    board: &objc2_app_kit::NSPasteboard,
    expected: isize,
) -> Result<Vec<String>> {
    use objc2_foundation::NSString;
    if board.changeCount() != expected {
        return Err(StoreError::InvalidInput);
    }
    let items = board.pasteboardItems().ok_or(StoreError::InvalidInput)?;
    if items.is_empty() || items.len() > MAX_FILES {
        return Err(StoreError::InvalidInput);
    }
    let kind = NSString::from_str("public.file-url");
    for item in items.iter() {
        let types = super::macos_observer::offer_types(&item).map_err(|_| StoreError::InvalidInput)?;
        if !types.iter().any(|t| t == "public.file-url")
            || types.iter().any(|t| super::macos_observer::suppress_history(t)) {
            return Err(StoreError::InvalidInput);
        }
    }
    let mut urls = Vec::new();
    let mut total = 0;
    for item in items.iter() {
        let data = item.dataForType(&kind).ok_or(StoreError::InvalidInput)?;
        if data.len() == 0 || data.len() > MAX_URL {
            return Err(StoreError::InvalidInput);
        }
        total += data.len();
        if total > MAX_OFFER {
            return Err(StoreError::InvalidInput);
        }
        urls.push(String::from_utf8(data.to_vec()).map_err(|_| StoreError::InvalidInput)?);
    }
    if board.changeCount() != expected {
        return Err(StoreError::InvalidInput);
    }
    Ok(urls)
}

#[test]
fn private_file_url_bounds_and_exact_macos_path_fingerprints() {
    let scope = FileScope::new();
    let prefix = format!("file://{}", scope.root().display());
    for invalid in [
        "https://example.invalid/a",
        "file://remote.example/a",
        "file:///a/%2F",
        "file:///a/%00",
        "file:///a/%2e%2e",
        "file:///a/%XY",
        "file:///a?q",
        "file:///a#b",
    ] {
        assert!(url_path(invalid).is_err());
    }
    let a = format!("{prefix}/A%2520");
    let b = format!("{prefix}/a%2520");
    let (pa, proof_a) = scope.capture(std::slice::from_ref(&a)).unwrap();
    let (pb, proof_b) = scope.capture(std::slice::from_ref(&b)).unwrap();
    assert_eq!(pa[0], Path::new("A%20"));
    assert_ne!(
        proof_a.fingerprint(&pa).unwrap(),
        proof_b.fingerprint(&pb).unwrap()
    );
    assert!(scope.capture(&vec![a.clone(); MAX_FILES + 1]).is_err());
    assert!(scope
        .capture(&[a, "file:///outside-scope".to_string()])
        .is_err());
}

#[test]
#[ignore = "only writes a unique AppKit pasteboard"]
fn scoped_file_history_rejects_mixed_and_nonlocal_items_as_one_offer() {
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSString};
    let scope = FileScope::new();
    let board = NSPasteboard::pasteboardWithUniqueName();
    let valid = format!("file://{}/first", scope.root().display());
    for (ty, value) in [
        ("public.utf8-plain-text", "unrelated"),
        ("public.file-url", "https://example.invalid/file"),
        ("public.file-url", "file://remote.example/file"),
        ("public.file-url", "file:///outside-scope"),
    ] {
        let items = [NSPasteboardItem::new(), NSPasteboardItem::new()];
        for (item, (kind, content)) in items
            .iter()
            .zip([("public.file-url", valid.as_str()), (ty, value)])
        {
            assert!(item.setString_forType(&NSString::from_str(content), &NSString::from_str(kind)));
        }
        let offers: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = items
            .iter()
            .map(|i| ProtocolObject::from_ref(&**i))
            .collect();
        board.clearContents();
        assert!(board.writeObjects(&NSArray::from_slice(&offers)));
        assert!(read_offer(&board, board.changeCount())
            .and_then(|urls| scope.capture(&urls))
            .is_err());
    }
    // SAFETY: this test exclusively owns the unique pasteboard.
    unsafe {
        let _: () = objc2::msg_send![&*board, releaseGlobally];
    }
}

#[test]
fn signed_history_folder_rechecks_selected_ancestors() {
    let outer = FileScope::new();
    let ancestor = outer.root().join("outer");
    let selected = ancestor.join("selected");
    std::fs::create_dir_all(&selected).unwrap();
    let scope = FileScope::from_host_selection(&selected).unwrap();
    let leaf = selected.join("leaf");
    std::fs::write(&leaf, b"fixture").unwrap();
    let urls = [format!("file://{}", leaf.display())];
    let (paths, proof) = scope.capture(&urls).unwrap();
    assert!(scope.available(&paths, &proof));
    let moved = outer.root().join("previous");
    std::fs::rename(&ancestor, &moved).unwrap();
    std::fs::create_dir(&ancestor).unwrap();
    std::fs::rename(moved.join("selected"), &selected).unwrap();
    assert!(!scope.available(&paths, &proof));
    assert!(scope.capture(&urls).is_err());
}
