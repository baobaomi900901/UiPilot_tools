use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File, Metadata},
    io::{self, Read},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Component, Path, PathBuf},
};

#[path = "macos_icon.rs"]
mod icon;
use block2::RcBlock;
use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSError, NSString, NSURL};
use rustix::fs::{open, Mode, OFlags};
use sha2::{Digest, Sha256};

use super::{
    Application, ApplicationLaunchTarget, DiscoveryDiagnostics, DiscoveryError, DiscoverySnapshot,
};

const MAX_ROOT_ENTRIES: usize = 65_536;
const MAX_DIRECTORY_ENTRIES: usize = 8_192;
const MAX_DEPTH: usize = 8;
const PLIST_LIMIT: usize = 1024 * 1024;
const ICON_LIMIT: usize = 8 * 1024 * 1024;
const MAX_PNG_BYTES: usize = 49_134;

#[derive(Clone, Debug, Eq, PartialEq)]
struct FileIdentity {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
}

impl From<&Metadata> for FileIdentity {
    fn from(meta: &Metadata) -> Self {
        Self { device: meta.dev(), inode: meta.ino(), size: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()) }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BundleTarget {
    root: PathBuf,
    path: PathBuf,
    identifier: String,
    directory: FileIdentity,
    executable: FileIdentity,
    info: FileIdentity,
}

fn bounded_file(path: &Path, limit: usize) -> Option<(Vec<u8>, FileIdentity)> {
    if fs::canonicalize(path).ok()? != path { return None; }
    let file = File::from(open(path, OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK, Mode::empty()).ok()?);
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit as u64 { return None; }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(limit as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= limit).then(|| (bytes, (&meta).into()))
}

fn component(name: &str) -> bool {
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(Component::Normal(part)) if part == name)
        && components.next().is_none() && !name.contains('\0')
}

fn inspect(root: &Path, path: &Path) -> Option<(BundleTarget, plist::Dictionary)> {
    if !path.starts_with(root) || fs::canonicalize(path).ok()? != path { return None; }
    let dir = fs::symlink_metadata(path).ok()?;
    if !dir.is_dir() { return None; }
    let contents = path.join("Contents");
    let (bytes, info) = bounded_file(&contents.join("Info.plist"), PLIST_LIMIT)?;
    let plist = super::macos_names::bounded_dictionary(&bytes)?;
    let identifier = plist.get("CFBundleIdentifier")?.as_string()?.trim();
    let exe = plist.get("CFBundleExecutable")?.as_string()?;
    if identifier.len() > 255 || identifier.split('.').any(|part| {
        part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
        || !component(exe) || plist.get("CFBundlePackageType").is_some_and(|v| v.as_string() != Some("APPL"))
    { return None; }
    let executable = contents.join("MacOS").join(exe);
    if fs::canonicalize(&executable).ok()? != executable { return None; }
    let meta = fs::symlink_metadata(&executable).ok()?;
    if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 { return None; }
    let target = BundleTarget {
        root: root.to_owned(), path: path.to_owned(), identifier: identifier.to_owned(),
        directory: (&dir).into(), executable: (&meta).into(), info,
    };
    Some((target, plist))
}

fn bundle_icon(path: &Path, plist: &plist::Dictionary) -> Option<String> {
    let Some(name) = plist.get("CFBundleIconFile") else {
        // Asset-catalog applications need the system's named app-icon lookup.
        // This is read-only and does not load the application executable.
        let name = plist.get("CFBundleIconName")?.as_string()?;
        if !component(name) { return None; }
        return icon::asset(path);
    };
    let name = name.as_string()?;
    if !component(name) { return None; }
    // Honor the declared filename even when its extension is unconventional;
    // decode by content. CFBundleIconFile may also omit the .icns extension.
    let resources = path.join("Contents/Resources");
    let (bytes, _) = bounded_file(&resources.join(name), ICON_LIMIT)
        .or_else(|| bounded_file(&resources.join(format!("{name}.icns")), ICON_LIMIT))?;
    icon::decode(&bytes)
}

pub(crate) fn process_icon(bundle: &Path) -> Option<String> {
    let (_, info) = inspect(bundle.parent()?, bundle)?;
    bundle_icon(bundle, &info)
}

#[cfg(not(feature = "macos-g0-validator"))]
pub(crate) fn file_icon(path: &Path) -> Option<String> {
    icon::asset(path)
}

pub(crate) fn process_chinese_name(executable: &Path) -> Option<String> {
    let bin = executable.parent()?;
    let contents = bin.parent()?;
    if bin.file_name()? != "MacOS" || contents.file_name()? != "Contents" {
        return None;
    }
    let bundle = contents.parent()?;
    if !bundle.extension()?.eq_ignore_ascii_case("app") {
        return None;
    }
    let (_, info) = inspect(bundle.parent()?, bundle)?;
    if info.get("CFBundleExecutable")?.as_string()? != executable.file_name()?.to_str()? {
        return None;
    }
    super::macos_names::chinese_display_name(bundle, &info)
}

pub(crate) fn application(root: &Path, path: &Path) -> Option<Application> {
    let (target, plist) = inspect(root, path)?;
    let (display_name, search_aliases) = super::macos_names::read(path, &plist)?;
    let digest = Sha256::digest(format!("macos-bundle-v1\0{}", target.identifier.to_lowercase()));
    Some(Application { app_id: format!("app-{digest:x}"), display_name, search_aliases,
        target: ApplicationLaunchTarget::Bundle(target), icon: bundle_icon(path, &plist), use_count: 0 })
}

pub(crate) fn discover() -> Result<DiscoverySnapshot, DiscoveryError> {
    let mut roots = vec![PathBuf::from("/System/Applications"), PathBuf::from("/Applications")];
    if let Some(home) = std::env::home_dir() { roots.push(home.join("Applications")); }
    discover_roots(&roots)
}

fn discover_roots(roots: &[PathBuf]) -> Result<DiscoverySnapshot, DiscoveryError> {
    discover_limited(roots, MAX_ROOT_ENTRIES, MAX_DIRECTORY_ENTRIES)
}

fn discover_limited(roots: &[PathBuf], root_limit: usize, directory_limit: usize) -> Result<DiscoverySnapshot, DiscoveryError> {
    let mut diagnostics = DiscoveryDiagnostics::default();
    let mut accepted = BTreeMap::new();
    let mut accessible = false;
    for root in roots {
        if fs::canonicalize(root).ok().as_deref() != Some(root) {
            diagnostics.missing_roots += 1;
            continue;
        }
        let mut candidates = Vec::new();
        let mut remaining = root_limit;
        let mut directories = VecDeque::from([(root.clone(), 0)]);
        while let Some((directory, depth)) = directories.pop_front() {
            if remaining == 0 { break; }
            let Ok(entries) = fs::read_dir(&directory) else {
                diagnostics.inaccessible_entries += 1;
                continue;
            };
            let limit = directory_limit.min(remaining);
            let batch: Vec<_> = entries.take(limit + 1).collect();
            remaining = remaining.saturating_sub(batch.len());
            if batch.len() > limit {
                // read_dir order is unspecified. Skip this directory as a unit, retaining
                // completed siblings/roots, instead of selecting an arbitrary prefix.
                diagnostics.limited_directories += 1;
                continue;
            }
            accessible = true;
            let mut sorted = Vec::new();
            for item in batch {
                match item {
                    Ok(entry) => sorted.push(entry),
                    Err(_) => diagnostics.inaccessible_entries += 1,
                }
            }
            sorted.sort_by_key(|entry| entry.file_name());
            for entry in sorted {
                let Ok(kind) = entry.file_type() else { diagnostics.inaccessible_entries += 1; continue; };
                if kind.is_symlink() { diagnostics.reparse_entries += 1; continue; }
                if !kind.is_dir() { continue; }
                let path = entry.path();
                if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app")) {
                    candidates.push(path);
                } else if depth < MAX_DEPTH && !entry.file_name().to_string_lossy().starts_with('.') {
                    directories.push_back((path, depth + 1));
                }
            }
        }
        candidates.sort();
        for path in candidates {
            if let Some(app) = application(root, &path) { accepted.entry(app.app_id.clone()).or_insert(app); }
        }
    }
    if !accessible { return Err(DiscoveryError::RootUnavailable); }
    Ok(DiscoverySnapshot { applications: accepted.into_values().collect(), diagnostics })
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum OpenOutcome { LaunchRequested, ActivationRequested }

pub(crate) enum OpenAttempt {
    Confirmed(OpenOutcome),
    SubmittedUnconfirmed,
}

fn with_verified_url<T>(target: &BundleTarget, open: impl FnOnce(&NSURL) -> io::Result<T>) -> io::Result<T> {
    fn unavailable() -> io::Error { io::Error::other("application entry unavailable") }
    let reference = NSURL::from_file_path(&target.path)
        .and_then(|url| url.fileReferenceURL()).ok_or_else(unavailable)?;
    let path = reference.filePathURL().and_then(|url| url.to_file_path()).ok_or_else(unavailable)?;
    if target.path != path || inspect(&target.root, &path).map(|(current, _)| current).as_ref() != Some(target) {
        return Err(unavailable());
    }
    open(&reference)
}

pub(crate) fn open_application(target: &BundleTarget, admit: &dyn Fn() -> io::Result<()>) -> io::Result<OpenAttempt> {
    with_verified_url(target, |reference| {
        let running = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(&target.identifier));
        let existing = running.iter().any(|app| !app.isTerminated()
            && app.bundleURL().and_then(|url| url.to_file_path()).as_ref() == Some(&target.path));
        let configuration = NSWorkspaceOpenConfiguration::configuration();
        configuration.setActivates(true);
        // A running copy with the same identifier must not receive this request.
        configuration.setCreatesNewApplicationInstance(!existing && running.iter().any(|app| !app.isTerminated()));
        let expected = target.path.clone();
        let (sent, received) = std::sync::mpsc::sync_channel(1);
        let done = RcBlock::new(move |app: *mut NSRunningApplication, error: *mut NSError| {
            // AppKit supplies the NSRunningApplication for the duration of this callback.
            let actual = unsafe { app.as_ref() }.and_then(|app| app.bundleURL())
                .and_then(|url| url.to_file_path());
            let _ = sent.send(error.is_null() && actual.as_ref() == Some(&expected));
        });
        admit()?;
        NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(
            reference, &configuration, Some(&done));
        if received.recv_timeout(std::time::Duration::from_secs(30)) != Ok(true) {
            return Ok(OpenAttempt::SubmittedUnconfirmed);
        }
        Ok(OpenAttempt::Confirmed(if existing { OpenOutcome::ActivationRequested } else { OpenOutcome::LaunchRequested }))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use std::sync::atomic::{AtomicU64, Ordering};
    use base64::{engine::general_purpose::STANDARD, Engine};
    static NEXT: AtomicU64 = AtomicU64::new(0);

    pub(crate) struct Fixture(pub(crate) PathBuf);
    impl Fixture {
        pub(crate) fn new() -> Self {
            let root = std::env::temp_dir().canonicalize().unwrap()
                .join(format!("uipilot-app-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&root).unwrap();
            Self(root)
        }
        pub(crate) fn bundle(&self, relative: &str, id: &str, name: &str) -> PathBuf {
            let path = self.0.join(relative);
            let contents = path.join("Contents");
            fs::create_dir_all(contents.join("MacOS")).unwrap();
            let mut plist = plist::Dictionary::new();
            for (key, value) in [("CFBundleIdentifier", id), ("CFBundleExecutable", "test"),
                ("CFBundlePackageType", "APPL"), ("CFBundleDisplayName", name)] {
                plist.insert(key.into(), plist::Value::String(value.into()));
            }
            plist::Value::Dictionary(plist).to_file_binary(contents.join("Info.plist")).unwrap();
            let exe = contents.join("MacOS/test");
            fs::write(&exe, b"test-only marker").unwrap();
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
            path
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    fn icon_fixture(bytes: &[u8], filename: &str) -> (Fixture, PathBuf) {
        let f = Fixture::new();
        let path = f.bundle("Icon.app", "com.fixture.icon", "Icon");
        let resources = path.join("Contents/Resources");
        fs::create_dir(&resources).unwrap();
        fs::write(resources.join(filename), bytes).unwrap();
        let info = path.join("Contents/Info.plist");
        let mut plist = plist::Value::from_file(&info).unwrap().into_dictionary().unwrap();
        plist.insert("CFBundleIconFile".into(), filename.into());
        plist::Value::Dictionary(plist).to_file_binary(info).unwrap();
        (f, path)
    }

    fn assert_normalized_icon(icon: &str) {
        let bytes = STANDARD.decode(icon.strip_prefix("data:image/png;base64,").unwrap()).unwrap();
        assert!(bytes.len() <= MAX_PNG_BYTES);
        let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).unwrap();
        assert!(image.width() > 0 && image.height() > 0);
        assert!(image.width() <= 128 && image.height() <= 128);
    }

    #[test]
    fn jpeg2000_only_icns_produces_a_launcher_icon() {
        // Synthetic solid blue fixture; no third-party artwork or application data.
        for name in ["icon.icns", "legacy-name.ico"] {
            let (f, path) = icon_fixture(include_bytes!("../../tests/fixtures/macos-icons/jpeg2000.icns"), name);
            let app = application(&f.0, &path).unwrap();
            assert_normalized_icon(app.icon.as_deref().expect("JPEG 2000 ICNS must be decoded"));
        }
    }

    #[test]
    fn icns_extension_can_be_omitted_even_when_the_icon_name_contains_dots() {
        for name in ["icon", "my.app.icon"] {
            let (f, path) = icon_fixture(include_bytes!("../../tests/fixtures/macos-icons/jpeg2000.icns"), &format!("{name}.icns"));
            let info = path.join("Contents/Info.plist");
            let mut plist = plist::Value::from_file(&info).unwrap().into_dictionary().unwrap();
            plist.insert("CFBundleIconFile".into(), name.into());
            plist::Value::Dictionary(plist).to_file_binary(info).unwrap();
            assert_normalized_icon(application(&f.0, &path).unwrap().icon.as_deref().unwrap());
        }
    }

    #[test]
    fn large_png_representations_and_direct_png_are_resized() {
        let image = image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(512, 512, image::Rgba([36, 128, 220, 255])));
        let mut output = std::io::Cursor::new(Vec::new());
        image.write_to(&mut output, image::ImageFormat::Png).unwrap();
        let png = output.into_inner();
        let mut icns = b"icns".to_vec();
        icns.extend_from_slice(&((png.len() + 16) as u32).to_be_bytes());
        icns.extend_from_slice(b"ic09");
        icns.extend_from_slice(&((png.len() + 8) as u32).to_be_bytes());
        icns.extend_from_slice(&png);
        for (bytes, name) in [(&icns, "icon.icns"), (&png, "icon.png")] {
            let (f, path) = icon_fixture(bytes, name);
            assert_normalized_icon(application(&f.0, &path).unwrap().icon.as_deref().expect("large icon must be resized"));
        }
    }

    #[test]
    fn icon_resources_cannot_escape_through_names_or_symlinks() {
        let (f, path) = icon_fixture(b"unused", "icon.icns");
        let info = path.join("Contents/Info.plist");
        let mut plist = plist::Value::from_file(&info).unwrap().into_dictionary().unwrap();
        plist.insert("CFBundleIconFile".into(), "../outside.icns".into());
        assert!(bundle_icon(&path, &plist).is_none());
        let resources = path.join("Contents/Resources");
        fs::remove_file(resources.join("icon.icns")).unwrap();
        let outside = f.0.join("outside.icns");
        fs::write(&outside, include_bytes!("../../tests/fixtures/macos-icons/jpeg2000.icns")).unwrap();
        symlink(&outside, resources.join("icon.icns")).unwrap();
        plist.insert("CFBundleIconFile".into(), "icon.icns".into());
        assert!(bundle_icon(&path, &plist).is_none());
        plist.remove("CFBundleIconFile");
        plist.insert("CFBundleIconName".into(), "../outside".into());
        assert!(bundle_icon(&path, &plist).is_none());
    }

    #[test]
    #[ignore = "read-only installed Tabby and asset-catalog icon validation; no application launch"]
    fn installed_jpeg2000_and_asset_catalog_icons_are_available() {
        for (root, path) in [
            ("/Applications", "/Applications/Tabby.app"),
            ("/System/Applications", "/System/Applications/System Settings.app"),
        ] {
            let app = objc2::rc::autoreleasepool(|_| application(Path::new(root), Path::new(path))).unwrap();
            assert_normalized_icon(app.icon.as_deref().expect("installed application must have an icon"));
            eprintln!("Read-only application icon verified: {}", app.display_name);
        }
    }

    #[test]
    fn roots_and_paths_break_ties_and_nested_bundles_and_links_are_skipped() {
        let f = Fixture::new();
        f.bundle("system/Utilities/A.app", "com.fixture.one", "中文 优先");
        f.bundle("system/Utilities/Z.app", "com.fixture.one", "同目录重复项");
        f.bundle("common/Other.app", "com.fixture.one", "共享重复项");
        f.bundle("user/Other.app", "com.fixture.two", "中文 优先");
        f.bundle("system/Utilities/A.app/Contents/Hidden.app", "com.fixture.hidden", "nested");
        f.bundle("outside/Escape.app", "com.fixture.escape", "escaped");
        let bad = f.bundle("user/Broken.app", "com.fixture.broken", "bad");
        fs::remove_file(bad.join("Contents/MacOS/test")).unwrap();
        symlink(f.0.join("outside"), f.0.join("user/escape")).unwrap();
        symlink(f.0.join("user"), f.0.join("user/loop")).unwrap();
        let roots = ["system", "common", "user"].map(|root| f.0.join(root));
        let apps = discover_roots(&roots).unwrap().applications;
        assert_eq!(apps.len(), 2);
        assert_eq!(apps.iter().filter(|app| app.display_name == "中文 优先").count(), 2);
        let expected = application(&roots[0], &f.0.join("system/Utilities/A.app")).unwrap();
        assert!(apps.contains(&expected));
        assert_eq!(expected.app_id.len(), 68);
        assert!(expected.icon.is_none());
        assert_eq!(super::super::rank(&apps, "中文").len(), 2);
        assert!(discover_roots(&[f.0.join("absent")]).is_err());
    }

    #[test]
    fn oversized_roots_and_siblings_cannot_discard_results_from_other_directories() {
        let f = Fixture::new();
        f.bundle("system/Calc.app", "com.fixture.calc", "Calc");
        f.bundle("common/Tools/Notes.app", "com.fixture.notes", "Notes");
        for dir in ["common/Many", "user"] {
            let path = f.0.join(dir);
            fs::create_dir_all(&path).unwrap();
            for entry in ["z", "y", "x", "w"] { fs::write(path.join(entry), b"").unwrap(); }
        }
        let roots = ["system", "common", "user"].map(|root| f.0.join(root));
        let scan = discover_limited(&roots, 20, 3).unwrap();
        assert_eq!(scan.applications.len(), 2);
        assert_eq!(scan.diagnostics.limited_directories, 2);
        assert_eq!(discover_limited(&roots, 20, 3).unwrap().applications, scan.applications);
        assert!(discover_limited(&[f.0.join("user")], 3, 3).is_err());
    }

    #[test]
    fn replacement_and_deletion_reject_the_target_before_open() {
        let f = Fixture::new();
        let path = f.bundle("Space 中文.app", "com.fixture.open", "Space 中文");
        let (target, _) = inspect(&f.0, &path).unwrap();
        with_verified_url(&target, |url| { assert!(url.isFileReferenceURL()); Ok(()) }).unwrap();
        let exe = path.join("Contents/MacOS/test");
        fs::rename(&exe, path.join("old-executable")).unwrap();
        fs::write(&exe, b"replacement").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(with_verified_url::<()>(&target, |_| panic!("replacement must not open")).is_err());
        fs::rename(&path, f.0.join("moved.app")).unwrap();
        assert!(with_verified_url::<()>(&target, |_| panic!("absent bundle must not open")).is_err());
        symlink(f.0.join("moved.app"), &path).unwrap();
        assert!(with_verified_url::<()>(&target, |_| panic!("link must not open")).is_err());
    }

    #[test]
    fn real_system_roots_return_searchable_bundles_without_opening_them() {
        let apps = objc2::rc::autoreleasepool(|_| discover()).unwrap().applications;
        assert!(!apps.is_empty());
        assert!(apps.iter().any(|app| matches!(&app.target, ApplicationLaunchTarget::Bundle(target)
            if target.root == Path::new("/System/Applications"))));
        let icons = apps.iter().filter(|app| app.icon.is_some()).count();
        eprintln!("Mac application discovery returned {} unique bundles and {} icons", apps.len(), icons);
        for app in apps.iter().filter(|app| app.icon.is_none()) {
            eprintln!("No application icon: {}", app.display_name);
        }
    }

    #[test]
    #[ignore = "read-only smoke against the macOS system Calculator bundle"]
    fn system_calculator_ranks_first_in_english_and_simplified_chinese() {
        let apps = objc2::rc::autoreleasepool(|_| discover()).unwrap().applications;
        let calculator = apps.iter().find(|app| matches!(&app.target, ApplicationLaunchTarget::Bundle(target)
            if target.path == Path::new("/System/Applications/Calculator.app"))).unwrap();
        for query in ["Calculator", "计算器"] {
            let results = super::super::rank(&apps, query);
            eprintln!("{query}: first={:?}, expected={:?}", results.first().map(|app| &app.display_name), calculator.display_name);
            assert_eq!(results.first().map(|app| &app.app_id), Some(&calculator.app_id));
        }
    }
}
