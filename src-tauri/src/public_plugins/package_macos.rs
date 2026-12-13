//! Internal immutable package snapshots, not an installer or execution grant.
//! Sources are read-only; execution must consume these owned bytes, never reopen
//! the development path. Stable-stat observations are not a filesystem-wide CAS.
use super::{
    icon,
    manifest::{
        parse_manifest_profile, PublicManifestV1, PublicOutputMode, PublicPackageError, PublicPluginHost,
    },
    package_rules::*,
    storage_document::validate_mac_json,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    fs::File,
    io::{Cursor, Read},
    path::Path,
    sync::Arc,
};
use zip::{CompressionMethod, ZipArchive};
#[path = "package_zip_macos.rs"]
mod zip_preflight;
pub(super) const MAX_SNAPSHOT_BYTES: usize = 5 * 1024 * 1024;
type Result<T> = std::result::Result<T, PublicPackageError>;
fn checked<T, E>(result: std::result::Result<T, E>) -> Result<T> {
    result.map_err(|_| PublicPackageError::InvalidPackage)
}
#[derive(Clone)]
pub(super) struct VerifiedPackage {
    manifest: PublicManifestV1,
    digest: String,
    resources: BTreeMap<String, Vec<u8>>,
    encoded: Vec<u8>,
}
impl VerifiedPackage {
    pub(super) fn readiness_profile(&self) -> (bool, bool, bool) {
        let manifest = self.manifest();
        (manifest.panel.as_ref().is_some_and(|p| p.runtime_actions),
         manifest.window.as_ref().is_some_and(|w| w.runtime_actions),manifest.runtime.result_actions)
    }
    pub(super) fn runtime_modules(&self) -> Result<super::runtime_modules::RuntimeModuleGraph> {
        super::runtime_modules::RuntimeModuleGraph::new(
            &self.manifest.runtime.entry,
            // These URI characters cannot occur in Runtime module specifiers.
            // A Panel/Window asset with such a package name stays on its own
            // document origin and must not invalidate an unrelated Runtime graph.
            self.resources().filter(|(path, _)| path.ends_with(".js") && !path.contains(['%', '#', '?'])),
        ).map_err(|_| PublicPackageError::InvalidPackage)
    }
    pub(super) fn manifest(&self) -> &PublicManifestV1 {
        &self.manifest
    }
    pub(super) fn digest(&self) -> &str {
        &self.digest
    }
    pub(super) fn resource(&self, path: &str) -> Option<&[u8]> {
        self.resources.get(path).map(Vec::as_slice)
    }
    pub(super) fn resources(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.resources
            .iter()
            .map(|(p, b)| (p.as_str(), b.as_slice()))
    }
    pub(super) fn encode_snapshot(&self) -> &[u8] {
        &self.encoded
    }
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Snapshot {
    schema: u32,
    digest: String,
    directories: Vec<String>,
    resources: Vec<Resource>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Resource {
    path: String,
    base64: String,
}
#[derive(Default)]
struct Tree {
    entries: HashSet<String>,
    directories: BTreeMap<String, String>,
    resources: BTreeMap<String, Vec<u8>>,
    total: u64,
}
impl Tree {
    fn insert(&mut self, path: &str, bytes: Option<Vec<u8>>) -> Result<()> {
        let path = canonical_relative_path(path)?;
        if !self.entries.insert(fold_path(&path)) {
            return Err(PublicPackageError::InvalidPackage);
        }
        register_parent_directories(&path, &mut self.directories)?;
        match bytes {
            None => register_directory(&path, &mut self.directories)?,
            Some(bytes) => {
                validate_package_resource_path(&path)?;
                if bytes.len() as u64 > MAX_FILE_BYTES || self.resources.len() >= MAX_FILES {
                    return Err(PublicPackageError::InvalidPackage);
                }
                self.total = self
                    .total
                    .checked_add(bytes.len() as u64)
                    .filter(|n| *n <= MAX_TOTAL_BYTES)
                    .ok_or(PublicPackageError::InvalidPackage)?;
                self.resources.insert(path, bytes);
            }
        }
        Ok(())
    }
    fn validate_assets(&self) -> Result<()> {
        for (path, bytes) in &self.resources {
            match validate_package_resource_path(path)? {
                "image/png" => {
                    if path != icon::ICON_PATH {
                        return Err(PublicPackageError::InvalidPackage);
                    }
                    icon::validate_png(bytes)?;
                }
                "text/css" => {
                    validate_css_text(path, checked(std::str::from_utf8(bytes))?, &|p| {
                        self.resources.contains_key(p)
                    })?
                }
                _ => {}
            }
        }
        Ok(())
    }
    fn finish(self, host: &PublicPluginHost, candidate: bool) -> Result<VerifiedPackage> {
        self.finish_with_surfaces(host, candidate, None)
    }

    fn finish_with_surfaces(
        self, host: &PublicPluginHost, candidate: bool, signed_surfaces: Option<u8>,
    ) -> Result<VerifiedPackage> {
        if self
            .resources
            .keys()
            .any(|p| self.directories.contains_key(&fold_path(p)))
        {
            return Err(PublicPackageError::InvalidPackage);
        }
        let manifest_bytes = self
            .resources
            .get("plugin.json")
            .ok_or(PublicPackageError::InvalidPackage)?;
        validate_mac_json(manifest_bytes).ok_or(PublicPackageError::InvalidPackage)?;
        // Product enabling of one CEF surface must never enable any other candidate capability.
        let product_candidate = signed_surfaces.is_some_and(|roles| {
            serde_json::from_slice::<PublicManifestV1>(manifest_bytes).is_ok_and(|manifest|
                manifest.signed_main_result_package() || signed_package_surface(&manifest, roles).is_some())
        });
        let mac_https_candidate = candidate || product_candidate;
        let manifest = parse_manifest_profile(manifest_bytes, host, mac_https_candidate)?;
        let basic = mac_https_candidate.then(|| super::manifest::basic_mac_surface(&manifest)).flatten();
        let history=mac_https_candidate && super::manifest::is_mac_history_panel(&manifest);
        let file_window=mac_https_candidate && super::manifest::is_mac_file_window(&manifest);
        if basic.is_none() && !history && !file_window && ((manifest.runtime.result_actions && !mac_https_candidate)
            || manifest.window.is_some()
            || manifest.panel.is_some()
            || manifest
                .normalized_commands()
                .any(|(_, c)| c.output_mode != PublicOutputMode::MainResult))
        {
            return Err(PublicPackageError::UnsupportedPermission);
        }
        if !self.resources.contains_key(&manifest.runtime.entry)
            || (self.resources.contains_key(super::alarm_asset::ALARM_PATH)
                != (basic == Some(PublicOutputMode::Window)
                    && manifest.permissions.contains(&super::manifest::PublicPermission::TimerControl)))
        {
            return Err(PublicPackageError::InvalidPackage);
        }
        let package=self.seal_package(manifest)?;
        if history || basic == Some(PublicOutputMode::Panel) { PanelContent::from_installed(&package)?; }
        if file_window || basic == Some(PublicOutputMode::Window) { WindowContent::from_installed(&package,false,false,0)?; }
        Ok(package)
    }
    fn seal_package(self, manifest: PublicManifestV1) -> Result<VerifiedPackage> {
        self.validate_assets()?;
        let directories: Vec<String> = self
            .directories
            .into_values()
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let digest = seal(&directories, &self.resources);
        let snapshot = Snapshot {
            schema: 1,
            digest: digest.clone(),
            directories,
            resources: self
                .resources
                .iter()
                .map(|(path, bytes)| Resource {
                    path: path.clone(),
                    base64: STANDARD.encode(bytes),
                })
                .collect(),
        };
        let encoded = checked(serde_json::to_vec(&snapshot))?;
        if encoded.len() > MAX_SNAPSHOT_BYTES {
            return Err(PublicPackageError::InvalidPackage);
        }
        Ok(VerifiedPackage {
            manifest,
            digest,
            resources: self.resources,
            encoded,
        })
    }
}
/// Owned content for the private Panel document controller. This type cannot be
/// installed, restored as an executable package, or used as a Runtime module graph.
struct ViewAssets(BTreeMap<String,Vec<u8>>);
impl ViewAssets {
    fn from_installed(package:&VerifiedPackage,entry:&str)->Result<Self> {
        let runtime=&package.manifest().runtime.entry;
        if package.resource(entry).is_none() || package.resource(runtime).is_none() {return Err(PublicPackageError::InvalidPackage);}
        Ok(Self(package.resources().filter(|(path,_)| *path!=runtime && (*path==entry || path.ends_with(".css") || path.ends_with(".js")))
            .map(|(path,bytes)|(path.to_owned(),bytes.to_vec())).collect()))
    }
    fn resource(&self,path:&str)->Option<(&'static str,&[u8])> {
        Some((validate_package_resource_path(path).ok()?,self.0.get(path)?))
    }
}
pub(super) struct WindowContent {
    pub(super) title:String,
    pub(super) plugin_id:String,
    pub(super) entry:String,
    pub(super) actions:bool,
    pub(super) files_declared:bool,
    pub(super) files_granted:bool,
    pub(super) alarm:Option<super::alarm_asset::ValidatedAlarmAsset>,
    assets:ViewAssets,
}
impl WindowContent {
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    pub(super) fn renderer_paths(&self)->impl Iterator<Item=&str>{
        self.assets.0.keys().map(String::as_str)
    }
    pub(super) fn from_installed(package:&VerifiedPackage,files_granted:bool,timer_granted:bool,generation:u64)->Result<Self>{
        let manifest=package.manifest();
        let window=manifest.window.as_ref().ok_or(PublicPackageError::UnsupportedPermission)?;
        let declared=manifest.permissions.contains(&super::manifest::PublicPermission::TimerControl);
        let bytes=package.resource(super::alarm_asset::ALARM_PATH);
        if declared != bytes.is_some(){return Err(PublicPackageError::InvalidPackage);}
        let alarm=bytes.map(super::alarm_asset::PreparedAlarmAsset::from_snapshot).transpose()?
            .filter(|_|timer_granted).map(|a|a.activate(&manifest.plugin_id,generation,generation,package.digest()));
        Ok(Self{alarm,title:manifest.name.clone(),plugin_id:manifest.plugin_id.clone(),entry:window.entry.clone(),actions:window.runtime_actions,
            files_declared:manifest.permissions.contains(&super::manifest::PublicPermission::FilesOpenText),files_granted,
            assets:ViewAssets::from_installed(package,&window.entry)?})
    }
    pub(super) fn resource(&self,path:&str)->Option<(&'static str,&[u8])>{self.assets.resource(path)}
}
pub(super) struct PanelContent {
    pub(super) plugin_id: String,
    pub(super) entry: String,
    pub(super) speech_declared: bool,
    pub(super) speech_granted: bool,
    pub(super) clipboard_declared: bool,
    pub(super) clipboard_granted: bool,
    pub(super) storage: Option<Arc<super::storage::WindowStorage>>,
    pub(super) history: Option<Arc<crate::clipboard_history::PanelHistory>>,
    pub(super) history_paste: bool,
    pub(super) paste_authority:Option<crate::panel_effects::EffectLease>,
    pub(super) pending_history: Option<Arc<crate::clipboard_history::macos_owner::PendingPanel>>,
    pub(super) runtime_actions: bool,
    pub(super) image_input: bool,
    pub(super) share_source: bool,
    pub(super) share_receiver: bool,
    pub(super) host_keys: Vec<super::manifest::PanelHostKeyDeclaration>,
    pub(super) host_key_focus: super::manifest::PanelHostKeyFocus,
    files: ViewAssets,
}
impl PanelContent {
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    pub(super) fn renderer_paths(&self) -> impl Iterator<Item=&str> {
        self.files.0.keys().map(String::as_str)
    }
    // Only the host's inventory can provide an installed, immutable package.
    pub(super) fn from_installed(package: &VerifiedPackage) -> Result<Self> {
        let manifest = package.manifest();
        let panel = manifest.panel.as_ref().ok_or(PublicPackageError::UnsupportedPermission)?;
        let files=ViewAssets::from_installed(package,&panel.entry)?;
        Ok(Self { plugin_id: manifest.plugin_id.clone(), entry: panel.entry.clone(), speech_declared:manifest.permissions.contains(&super::manifest::PublicPermission::SpeechSpeak),speech_granted:false, clipboard_declared:manifest.permissions.contains(&super::manifest::PublicPermission::ClipboardWrite), clipboard_granted:false, storage: None, history_paste: false, paste_authority:None, pending_history: None, history: None, runtime_actions:panel.runtime_actions, image_input: panel.runtime_actions && manifest.legacy_command().is_some_and(|c| c.input_capabilities.contains(&super::manifest::PublicInputCapability::ImageOcr)), share_source: manifest.share.as_ref().is_some_and(|s| s.source == Some(true)), share_receiver: manifest.share.as_ref().and_then(|s| s.receivers.as_ref()).is_some_and(|r| !r.is_empty()), host_keys: panel.canonical_host_keys(), host_key_focus: panel.host_key_focus(), files })
    }
    #[cfg(test)]
    pub(super) fn released_fixture(path: &Path, archive:bool, host:&PublicPluginHost) -> Result<VerifiedPackage> {
        let tree = if archive { archive_tree(path)? } else { directory_tree(path)? };
        let manifest = parse_manifest_profile(tree.resources.get("plugin.json").ok_or(PublicPackageError::InvalidPackage)?, host, false)?;
        tree.seal_package(manifest)
    }
    #[cfg(test)]
    pub(super) fn read(path: &Path, archive: bool, host: &PublicPluginHost) -> Result<Self> {
        Self::from_installed(&Self::released_fixture(path,archive,host)?)
    }

    pub(super) fn resource(&self, path: &str) -> Option<(&'static str, &[u8])> {
        self.files.resource(path)
    }
}
fn seal(directories: &[String], resources: &BTreeMap<String, Vec<u8>>) -> String {
    let mut hash = Sha256::new();
    hash.update(b"UIPILOT-MAC-PACKAGE-SNAPSHOT\0SHA256-V1\0");
    hash.update((directories.len() as u32).to_le_bytes());
    for path in directories {
        hash.update((path.len() as u32).to_le_bytes());
        hash.update(path.as_bytes());
    }
    hash.update((resources.len() as u32).to_le_bytes());
    for (path, bytes) in resources {
        hash.update((path.len() as u32).to_le_bytes());
        hash.update(path.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    format!("{:x}", hash.finalize())
}
pub(super) fn restore_snapshot(bytes: &[u8], host: &PublicPluginHost) -> Result<VerifiedPackage> {
    if bytes.len() > MAX_SNAPSHOT_BYTES {
        return Err(PublicPackageError::InvalidPackage);
    }
    validate_mac_json(bytes).ok_or(PublicPackageError::InvalidPackage)?;
    let snapshot: Snapshot = checked(serde_json::from_slice(bytes))?;
    if snapshot.schema != 1
        || snapshot.resources.len() > MAX_FILES
        || snapshot.directories.len() > MAX_DIRECTORIES
    {
        return Err(PublicPackageError::InvalidPackage);
    }
    let mut tree = Tree::default();
    for directory in snapshot.directories {
        tree.insert(&directory, None)?;
    }
    for resource in snapshot.resources {
        if resource.base64.len() > ((MAX_FILE_BYTES as usize + 2) / 3) * 4 {
            return Err(PublicPackageError::InvalidPackage);
        }
        tree.insert(
            &resource.path,
            Some(checked(STANDARD.decode(resource.base64))?),
        )?;
    }
    let verified = tree.finish(host, true)?;
    if verified.digest() != snapshot.digest {
        return Err(PublicPackageError::InvalidPackage);
    }
    Ok(verified)
}
const DIR_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const FILE_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);
#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    dev: u64,
    ino: u64,
    size: i64,
    mtime: i64,
    mnano: i64,
    ctime: i64,
    cnano: i64,
    mode: u32,
    links: u64,
}
fn stamp(file: &File) -> Result<Stamp> {
    let s = checked(fs::fstat(file))?;
    Ok(Stamp {
        dev: s.st_dev as u64,
        ino: s.st_ino as u64,
        size: s.st_size,
        mtime: s.st_mtime,
        mnano: s.st_mtime_nsec as i64,
        ctime: s.st_ctime,
        cnano: s.st_ctime_nsec as i64,
        mode: s.st_mode as u32,
        links: s.st_nlink as u64,
    })
}
struct Held {
    file: Arc<File>,
    parent: Option<Arc<File>>,
    name: String,
    stamp: Stamp,
}
impl Held {
    fn verify(&self) -> Result<()> {
        if stamp(&self.file)? != self.stamp {
            return Err(PublicPackageError::InvalidPackage);
        }
        if let Some(parent) = &self.parent {
            let named = checked(fs::statat(
                &**parent,
                self.name.as_str(),
                AtFlags::SYMLINK_NOFOLLOW,
            ))?;
            if (named.st_dev as u64, named.st_ino as u64) != (self.stamp.dev, self.stamp.ino) {
                return Err(PublicPackageError::InvalidPackage);
            }
        }
        Ok(())
    }
}
fn read_held(file: &File, limit: u64) -> Result<Vec<u8>> {
    let before = stamp(file)?;
    if FileType::from_raw_mode(before.mode as _) != FileType::RegularFile
        || before.links != 1
        || before.size < 0
        || before.size as u64 > limit
    {
        return Err(PublicPackageError::InvalidPackage);
    }
    let mut bytes = Vec::new();
    checked(file.take(limit + 1).read_to_end(&mut bytes))?;
    if bytes.len() as u64 > limit || bytes.len() as i64 != before.size || stamp(file)? != before {
        return Err(PublicPackageError::InvalidPackage);
    }
    Ok(bytes)
}
fn scan(directory: Arc<File>, prefix: &str, tree: &mut Tree, held: &mut Vec<Held>) -> Result<()> {
    let entries = checked(fs::Dir::read_from(&*directory))?;
    for entry in entries {
        let entry = checked(entry)?;
        let name = checked(entry.file_name().to_str())?;
        if matches!(name, "." | "..") {
            continue;
        }
        let path = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        canonical_relative_path(&path)?;
        let named = checked(fs::statat(&*directory, name, AtFlags::SYMLINK_NOFOLLOW))?;
        let directory_kind = FileType::from_raw_mode(named.st_mode) == FileType::Directory;
        if !directory_kind && FileType::from_raw_mode(named.st_mode) != FileType::RegularFile {
            return Err(PublicPackageError::InvalidPackage);
        }
        let file = Arc::new(File::from(checked(fs::openat(
            &*directory,
            name,
            if directory_kind {
                DIR_FLAGS
            } else {
                FILE_FLAGS
            },
            Mode::empty(),
        ))?));
        let before = stamp(&file)?;
        if (before.dev, before.ino) != (named.st_dev as u64, named.st_ino as u64) {
            return Err(PublicPackageError::InvalidPackage);
        }
        held.push(Held {
            file: file.clone(),
            parent: Some(directory.clone()),
            name: name.into(),
            stamp: before,
        });
        if directory_kind {
            tree.insert(&path, None)?;
            scan(file, &path, tree, held)?;
        } else {
            tree.insert(&path, Some(read_held(&file, MAX_FILE_BYTES)?))?;
        }
    }
    Ok(())
}
pub(super) fn read_directory(path: &Path, host: &PublicPluginHost) -> Result<VerifiedPackage> {
    read_directory_profile(path, host, false)
}
pub(super) fn read_directory_profile(path: &Path, host: &PublicPluginHost, mac_https_candidate: bool) -> Result<VerifiedPackage> {
    directory_tree(path)?.finish(host, mac_https_candidate)
}
fn directory_tree(path: &Path) -> Result<Tree> {
    let root = Arc::new(File::from(checked(
        crate::atomic_file::open_data_directory(path, false),
    )?));
    let before = stamp(&root)?;
    let mut held = vec![Held {
        file: root.clone(),
        parent: None,
        name: String::new(),
        stamp: before,
    }];
    let mut tree = Tree::default();
    scan(root, "", &mut tree, &mut held)?;
    #[cfg(test)]
    BEFORE_VALIDATE.with(|slot| {
        if let Some(hook) = slot.borrow_mut().take() {
            hook();
        }
    });
    for entry in &held {
        entry.verify()?;
    }
    let named = File::from(checked(crate::atomic_file::open_data_directory(
        path, false,
    ))?);
    if stamp(&named)? != before {
        return Err(PublicPackageError::InvalidPackage);
    }
    Ok(tree)
}
pub(super) fn read_archive(path: &Path, host: &PublicPluginHost) -> Result<VerifiedPackage> {
    read_archive_profile(path, host, false)
}
pub(super) const SIGNED_PANEL_ROLE: u8 = 1;
pub(super) const SIGNED_WINDOW_ROLE: u8 = 2;

pub(super) fn signed_surface_available(roles: u8, mode: PublicOutputMode) -> bool {
    match mode {
        PublicOutputMode::Panel => roles & SIGNED_PANEL_ROLE != 0,
        PublicOutputMode::Window => roles & SIGNED_WINDOW_ROLE != 0,
        _ => false,
    }
}

pub(super) fn signed_package_surface(
    manifest: &PublicManifestV1, roles: u8,
) -> Option<PublicOutputMode> {
    manifest.signed_surface().filter(|mode| signed_surface_available(roles, *mode))
}

pub(super) fn read_signed_surface_source(
    path: &Path, host: &PublicPluginHost, directory: bool, roles: u8,
) -> Result<VerifiedPackage> {
    let tree = if directory { directory_tree(path)? } else { archive_tree(path)? };
    tree.finish_with_surfaces(host, false, Some(roles))
}
pub(super) fn read_archive_profile(path: &Path, host: &PublicPluginHost, mac_https_candidate: bool) -> Result<VerifiedPackage> {
    archive_tree(path)?.finish(host, mac_https_candidate)
}
fn archive_tree(path: &Path) -> Result<Tree> {
    archive_tree_bytes(&read_archive_bytes(path)?)
}

// Read once. Signature matching and ZIP validation both consume this same buffer.
pub(super) fn read_archive_bytes(path: &Path) -> Result<Vec<u8>> {
    if path.extension().and_then(|s| s.to_str()) != Some("uipilot-plugin") {
        return Err(PublicPackageError::InvalidPackage);
    }
    let parent_path = path.parent().ok_or(PublicPackageError::InvalidPackage)?;
    let name = path.file_name().ok_or(PublicPackageError::InvalidPackage)?;
    let parent = File::from(checked(crate::atomic_file::open_data_directory(
        parent_path,
        false,
    ))?);
    let parent_stamp = stamp(&parent)?;
    let file = File::from(checked(fs::openat(
        &parent,
        name,
        FILE_FLAGS,
        Mode::empty(),
    ))?);
    let before = stamp(&file)?;
    let bytes = read_held(&file, MAX_TOTAL_BYTES)?;
    let named = checked(fs::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW))?;
    let current_parent = File::from(checked(crate::atomic_file::open_data_directory(
        parent_path,
        false,
    ))?);
    if (named.st_dev as u64, named.st_ino as u64) != (before.dev, before.ino)
        || stamp(&current_parent)? != parent_stamp
    {
        return Err(PublicPackageError::InvalidPackage);
    }
    Ok(bytes)
}
pub(super) fn archive_package(
    bytes: &[u8], host: &PublicPluginHost, candidate: bool, roles: Option<u8>,
) -> Result<VerifiedPackage> {
    archive_tree_bytes(bytes)?.finish_with_surfaces(host, candidate && roles.is_none(), roles)
}
fn archive_tree_bytes(bytes: &[u8]) -> Result<Tree> {
    if bytes.len() as u64 > MAX_TOTAL_BYTES {
        return Err(PublicPackageError::InvalidPackage);
    }
    let (count, central_start) = zip_preflight::standard_directory(bytes)?;
    let mut archive = checked(ZipArchive::new(Cursor::new(bytes)))?;
    if archive.len() != count
        || archive.central_directory_start() != central_start as u64
        || archive.offset() != 0
    {
        return Err(PublicPackageError::InvalidPackage);
    }
    if archive.len() > MAX_FILES + MAX_DIRECTORIES {
        return Err(PublicPackageError::InvalidPackage);
    }
    let mut tree = Tree::default();
    for index in 0..archive.len() {
        let mut entry = checked(archive.by_index(index))?;
        if entry.encrypted()
            || !matches!(
                entry.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            )
            || invalid_unix_mode(entry.unix_mode(), entry.is_dir())
        {
            return Err(PublicPackageError::InvalidPackage);
        }
        let raw = checked(std::str::from_utf8(entry.name_raw()))?.to_owned();
        if entry.is_dir() {
            if entry.size() != 0 {
                return Err(PublicPackageError::InvalidPackage);
            }
            tree.insert(
                raw.strip_suffix('/')
                    .ok_or(PublicPackageError::InvalidPackage)?,
                None,
            )?;
            continue;
        }
        canonical_relative_path(&raw)?;
        validate_package_resource_path(&raw)?;
        if entry.size() > MAX_FILE_BYTES {
            return Err(PublicPackageError::InvalidPackage);
        }
        let expected = entry.size();
        let mut bytes = Vec::new();
        checked(
            entry
                .by_ref()
                .take(MAX_FILE_BYTES + 1)
                .read_to_end(&mut bytes),
        )?;
        if bytes.len() as u64 != expected || bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(PublicPackageError::InvalidPackage);
        }
        tree.insert(&raw, Some(bytes))?;
    }
    Ok(tree)
}
#[cfg(test)]
thread_local! {static BEFORE_VALIDATE:std::cell::RefCell<Option<Box<dyn FnOnce()>>>=std::cell::RefCell::new(None);}
#[cfg(test)]
#[path = "package_macos_tests.rs"]
mod tests;

#[cfg(all(test, feature="macos-plugin-runtime-acceptance"))]
#[path="cef_updates_macos_tests.rs"]
mod cef_updates;

#[cfg(all(test, feature = "macos-plugin-runtime-acceptance"))]
pub(super) fn write_cef_reference_package(sample: &str, path: &Path) {
    assert!(matches!(sample, "templates" | "win" | "panel" | "return"));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let tree = format!("bccecb134ed06e9692a8322be9d8a9b39e03c4a3:examples/public-plugins/com.uipilot.demo-{sample}/package");
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git").current_dir(root).arg("--no-replace-objects").args(args).output().unwrap();
        assert!(output.status.success());
        output.stdout
    };
    for file in String::from_utf8(git(&["ls-tree", "-r", "--name-only", &tree])).unwrap().lines() {
        let destination = path.join(super::package_rules::canonical_relative_path(file).unwrap());
        std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
        std::fs::write(destination, git(&["show", &format!("{tree}/{file}")])).unwrap();
    }
}

#[cfg(test)]
mod panel_content_tests {
    use super::*;
    use crate::manifest::PublicPlatform;

    // Standalone CEF probe input. Only the pinned public Git objects can produce these bytes.
    #[test]
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    #[ignore = "explicit CEF content spike"]
    fn export_cef_reference_surfaces() {
        export_surfaces("templates");
    }

    #[test]
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    #[ignore = "explicit frozen three-demo CEF test"]
    fn export_three_demo_surfaces() {
        export_surfaces("panel");
    }

    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    fn export_surfaces(panel_sample: &str) {
        let temp = tempfile::tempdir_in("/private/tmp").unwrap();
        let host = PublicPluginHost::current(PublicPlatform::Windows);
        for (sample, surface) in [(panel_sample, "panel"), ("win", "window")] {
            let path = temp.path().join(sample);
            super::write_cef_reference_package(sample, &path);
            let package = PanelContent::released_fixture(&path, false, &host).unwrap();
            if panel_sample == "templates" {
                cef_updates::updates(&package, surface == "panel", temp.path());
            } else if surface == "window" {
                cef_updates::demo_window_updates(&package, temp.path());
            }
            let panel = (surface == "panel").then(|| PanelContent::from_installed(&package).unwrap());
            let window = (surface == "window").then(|| WindowContent::from_installed(&package,false,false,1).unwrap());
            let mut assets = BTreeMap::new();
            for (name, original) in package.resources() {
                let asset = panel.as_ref().and_then(|p| p.resource(name))
                    .or_else(|| window.as_ref().and_then(|w| w.resource(name)));
                if let Some((mime, bytes)) = asset {
                    assert_eq!(bytes, original);
                    assets.insert(name, (mime, STANDARD.encode(bytes)));
                }
            }
            assert!(!assets.contains_key("dist/runtime.js") && !assets.contains_key("plugin.json"));
            println!("CEF_REFERENCE {}", serde_json::json!({"surface":surface,"assets":assets}));
        }
    }

    #[test]
    fn content_reads_original_panel_assets_without_admitting_the_windows_package() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/public-plugins/com.uipilot.demo-panel/package")
            .canonicalize().unwrap();
        let windows = PublicPluginHost::current(PublicPlatform::Windows);
        let mac = PublicPluginHost::current(PublicPlatform::Macos);
        assert!(PanelContent::read(&path, false, &mac).is_err());
        let content = PanelContent::read(&path, false, &windows).unwrap();
        assert_eq!(content.plugin_id, "com.uipilot.demo-panel");
        assert_eq!(content.entry, "dist/panel.html");
        for (relative, mime) in [
            ("dist/panel.html","text/html"),
            ("dist/panel.js","text/javascript"),
            ("dist/panel.css","text/css")
        ] {
            assert_eq!(content.resource(relative),Some((mime,std::fs::read(path.join(relative)).unwrap().as_slice())));
        }
        assert!(content.resource("plugin.json").is_none());
        assert!(content.resource("dist/runtime.js").is_none());
        assert!(read_directory(&path, &windows).is_err());
    }
}
