//! Absolute path browsing from the macOS main launcher.
use crate::{
    apps::macos_backend,
    host_capabilities::require_main,
    macos_find_identity::FindPathIdentity,
    macos_find_results::{account_home, browse_thumbnail, open_directory},
    macos_host::visible_invocation,
};
use chrono::{DateTime, Utc};
use objc2::rc::autoreleasepool;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::NSURL;
use rustix::fs::{fstat, stat, statat, AtFlags, Dir, FileType, Stat};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::ErrorKind,
    path::{Path, PathBuf},
};
use tauri::{Manager, WebviewWindow};

const MAX_ENTRIES: usize = 20_000;
const MAX_ICONS: usize = 24;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    name: String,
    id: String,
    directory: bool,
    size_bytes: Option<String>,
    modified_at: Option<String>,
    created_at: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DirectoryListing {
    path: String,
    entries: Vec<Entry>,
    partial: bool,
}

#[derive(Deserialize)]
pub(crate) struct Target {
    name: String,
    id: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Artwork {
    name: String,
    icon: Option<String>,
    thumbnail: Option<String>,
}

struct Directory {
    path: PathBuf,
    fd: File,
    id: String,
}

impl Directory {
    fn open(path: &Path) -> Result<Self> {
        let resolved = fs::canonicalize(path).map_err(path_error)?;
        if !fs::metadata(&resolved).map_err(path_error)?.is_dir() {
            return Err("notDirectory");
        }
        let fd = open_directory(&resolved).map_err(|_| "denied")?;
        let id = entry_id(&fstat(&fd).map_err(|_| "unavailable")?);
        let directory = Self {
            path: path.into(),
            fd,
            id,
        };
        directory.check_current()?;
        Ok(directory)
    }

    fn check_current(&self) -> Result<()> {
        let current = stat(&self.path).map_err(|_| "changed")?;
        if entry_id(&current) != self.id {
            return Err("changed");
        }
        Ok(())
    }

    fn list(&self, expected_id: Option<&str>) -> Result<DirectoryListing> {
        if expected_id.is_some_and(|expected| self.id != expected) {
            return Err("changed");
        }
        let mut listing = DirectoryListing {
            path: self.path.to_str().ok_or("invalidPath")?.to_owned(),
            entries: Vec::new(),
            partial: false,
        };
        let entries = Dir::read_from(&self.fd).map_err(|_| "denied")?;
        for (index, item) in entries.enumerate() {
            if index >= MAX_ENTRIES {
                listing.partial = true;
                break;
            }
            let item = item.map_err(|_| "unavailable")?;
            let Ok(name) = item.file_name().to_str() else {
                continue;
            };
            if matches!(name, "." | "..") {
                continue;
            }
            // macOS resolves normal directory links and mount points with the
            // launcher's permissions. Broken links and special nodes are omitted.
            let Ok(stats) = statat(&self.fd, OsStr::new(name), AtFlags::empty()) else {
                continue;
            };
            let kind = FileType::from_raw_mode(stats.st_mode);
            if !matches!(kind, FileType::Directory | FileType::RegularFile) {
                continue;
            }
            listing.entries.push(Entry {
                name: name.to_owned(),
                id: entry_id(&stats),
                directory: kind == FileType::Directory,
                size_bytes: (kind == FileType::RegularFile).then(|| stats.st_size.to_string()),
                modified_at: timestamp(stats.st_mtime, stats.st_mtime_nsec),
                created_at: timestamp(stats.st_birthtime, stats.st_birthtime_nsec),
            });
        }
        self.check_current()?;
        Ok(listing)
    }

    fn target(&self, target: &Target) -> Result<(PathBuf, Stat)> {
        let name = component(&target.name)?;
        let stats = statat(&self.fd, name, AtFlags::empty()).map_err(|err| {
            if target.id.is_some() {
                "changed"
            } else {
                path_error(err.into())
            }
        })?;
        let id = entry_id(&stats);
        if target.id.as_ref().is_some_and(|expected| *expected != id) {
            return Err("changed");
        }
        if !matches!(
            FileType::from_raw_mode(stats.st_mode),
            FileType::Directory | FileType::RegularFile
        ) {
            return Err("invalidPath");
        }
        let path = fs::canonicalize(self.path.join(name)).map_err(path_error)?;
        let resolved = stat(&path).map_err(|_| "changed")?;
        if entry_id(&resolved) != id {
            return Err("changed");
        }
        self.check_current()?;
        Ok((path, stats))
    }
}

fn absolute_path(raw: &str) -> Result<&Path> {
    let path = Path::new(raw);
    if !path.is_absolute() || raw.len() > 4096 || raw.contains('\0') {
        return Err("invalidPath");
    }
    Ok(path)
}

fn path_error(error: std::io::Error) -> &'static str {
    match error.kind() {
        ErrorKind::PermissionDenied => "denied",
        ErrorKind::NotFound => "notFound",
        ErrorKind::NotADirectory => "notDirectory",
        _ => "unavailable",
    }
}

fn thumbnail(path: &Path, stats: &Stat) -> Option<String> {
    if FileType::from_raw_mode(stats.st_mode) != FileType::RegularFile {
        return None;
    }
    let parent = open_directory(path.parent()?).ok()?;
    let name = path.file_name()?;
    let identity = FindPathIdentity::capture(&parent, Path::new(name)).ok()?;
    if entry_id(&statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW).ok()?) != entry_id(stats) {
        return None;
    }
    browse_thumbnail(&parent, &identity, path)
}

fn component(value: &str) -> Result<&OsStr> {
    if value.len() > 1024 || matches!(value, "" | "." | "..") || value.contains(['/', '\0']) {
        return Err("invalidPath");
    }
    Ok(OsStr::new(value))
}

fn entry_id(stat: &Stat) -> String {
    format!(
        "{}:{}:{}:{}:{}",
        stat.st_dev, stat.st_ino, stat.st_birthtime, stat.st_birthtime_nsec, stat.st_gen
    )
}

fn timestamp(seconds: i64, nanoseconds: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp(seconds, nanoseconds.try_into().ok()?)
        .map(|date| date.to_rfc3339())
}

fn require_current(window: &WebviewWindow, invocation: u64) -> Result<()> {
    require_main(window)?;
    (visible_invocation(window.app_handle()) == Some(invocation))
        .then_some(())
        .ok_or("stale")
}

async fn run<T: Send + 'static>(
    window: WebviewWindow,
    invocation_id: String,
    work: impl FnOnce(&WebviewWindow, u64) -> Result<T> + Send + 'static,
) -> Result<T> {
    let id = invocation_id.parse().map_err(|_| "stale")?;
    require_current(&window, id)?;
    tauri::async_runtime::spawn_blocking(move || {
        require_current(&window, id)?;
        autoreleasepool(|_| work(&window, id))
    })
    .await
    .map_err(|_| "unavailable")?
}

#[tauri::command]
pub(crate) async fn mac_home_list(
    window: WebviewWindow,
    invocation_id: String,
    directory: Option<String>,
    expected_id: Option<String>,
) -> Result<DirectoryListing> {
    run(window, invocation_id, move |window, id| {
        let home;
        let path = match directory.as_deref() {
            Some(path) => absolute_path(path)?,
            None => {
                home = account_home().map_err(|_| "unavailable")?.1;
                &home
            }
        };
        let listing = Directory::open(path)?.list(expected_id.as_deref())?;
        require_current(window, id)?;
        Ok(listing)
    })
    .await
}

#[tauri::command]
pub(crate) async fn mac_home_artwork(
    window: WebviewWindow,
    invocation_id: String,
    directory: String,
    targets: Vec<Target>,
    preview: bool,
) -> Result<Vec<Artwork>> {
    if targets.len() > if preview { 1 } else { MAX_ICONS }
        || targets.iter().any(|target| target.id.is_none())
    {
        return Err("invalidPath");
    }
    run(window, invocation_id, move |window, id| {
        let parent = Directory::open(absolute_path(&directory)?)?;
        let mut items = Vec::with_capacity(targets.len());
        for target in targets {
            require_current(window, id)?;
            let Ok((path, stats)) = parent.target(&target) else {
                continue;
            };
            let artwork = autoreleasepool(|_| Artwork {
                name: target.name.clone(),
                icon: macos_backend::file_icon(&path),
                thumbnail: if preview {
                    thumbnail(&path, &stats)
                } else {
                    None
                },
            });
            if parent.target(&target).is_ok() {
                items.push(artwork);
            }
        }
        require_current(window, id)?;
        Ok(items)
    })
    .await
}

#[tauri::command]
pub(crate) async fn mac_home_open(
    window: WebviewWindow,
    invocation_id: String,
    directory: String,
    target: Target,
) -> Result<()> {
    run(window, invocation_id, move |window, id| {
        let parent = Directory::open(absolute_path(&directory)?)?;
        let (path, stats) = parent.target(&target)?;
        if FileType::from_raw_mode(stats.st_mode) != FileType::RegularFile {
            return Err("invalidPath");
        }
        let reference = NSURL::from_file_path(&path)
            .and_then(|url| url.fileReferenceURL())
            .filter(|url| url.isFileReferenceURL())
            .ok_or("unavailable")?;
        reference.removeAllCachedResourceValues();
        let resolved = reference
            .filePathURL()
            .and_then(|url| url.to_file_path())
            .ok_or("changed")?;
        let reference_id = stat(&resolved)
            .map(|stats| entry_id(&stats))
            .map_err(|_| "changed")?;
        if reference_id != entry_id(&stats) || entry_id(&parent.target(&target)?.1) != reference_id
        {
            return Err("changed");
        }
        require_current(window, id)?;
        NSWorkspace::sharedWorkspace()
            .openURL(&reference)
            .then_some(())
            .ok_or("unavailable")
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::symlink,
        sync::atomic::{AtomicU64, Ordering},
    };

    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture() -> Fixture {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "uipilot-open-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&path).unwrap();
        Fixture(path)
    }

    #[test]
    fn lists_root_and_resolves_an_absolute_directory_through_a_symlink() {
        let fixture = fixture();
        let contents = fixture.0.join("Test");
        fs::create_dir(&contents).unwrap();
        fs::write(contents.join("未索引.txt"), b"content").unwrap();
        let link = fixture.0.join("Link");
        symlink(&contents, &link).unwrap();
        let listing = Directory::open(&fixture.0).unwrap().list(None).unwrap();
        let row = listing
            .entries
            .iter()
            .find(|row| row.name == "Link")
            .unwrap();
        assert!(row.directory);
        let child = Directory::open(&link).unwrap().list(Some(&row.id)).unwrap();
        assert_eq!(child.path, link.to_str().unwrap());
        assert_eq!(child.entries[0].name, "未索引.txt");
        assert!(matches!(
            Directory::open(&contents.join("未索引.txt")),
            Err("notDirectory")
        ));
        let root = Directory::open(Path::new("/")).unwrap().list(None).unwrap();
        assert_eq!(root.path, "/");
        assert!(root
            .entries
            .iter()
            .any(|row| row.name == "Users" && row.directory));
        assert!(absolute_path("Test").is_err());
        assert!(absolute_path("/file\0name").is_err());
    }

    #[test]
    fn a_replacement_does_not_reuse_the_listed_identity() {
        let fixture = fixture();
        let path = fixture.0.join("report.txt");
        fs::write(&path, b"old").unwrap();
        let dir = Directory::open(&fixture.0).unwrap();
        let row = dir.list(None).unwrap().entries.remove(0);
        fs::rename(&path, fixture.0.join("old.txt")).unwrap();
        fs::write(&path, b"new").unwrap();
        let target = Target {
            name: row.name.clone(),
            id: Some(row.id),
        };
        assert!(matches!(dir.target(&target), Err("changed")));
        let typed = Target {
            name: row.name,
            id: None,
        };
        assert!(dir.target(&typed).is_ok());
    }
}
