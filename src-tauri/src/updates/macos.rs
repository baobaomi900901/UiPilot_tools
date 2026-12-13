//! macOS policy around Tauri's version-bound, same-volume installer.
use super::{app_signature, catalog::Result};
use crate::public_plugins::management_macos::ManagementState;
use serde::Deserialize;
use std::{
    ffi::{CStr, CString, OsStr},
    fs,
    io::Read,
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
    sync::Arc,
};
use tauri::{AppHandle, Manager};

const BAD_APP: &str = "更新包的应用身份、版本或签名不匹配";
const BAD_PATH: &str = "请将应用复制到本机可写目录后重新打开";
const PROXY: &str = "无法读取系统 HTTPS 代理，请检查网络设置";
const FIXTURE_ID: &str = "com.uipilot.updates.fixture";
const MAX_ENTRIES: usize = 50_000;
const MAX_UNPACKED: u64 = 2 * 1024 * 1024 * 1024;

unsafe extern "C" {
    fn uipilot_update_proxy(out: *mut u8, capacity: usize) -> usize;
    fn uipilot_update_identity(path: *const libc::c_char, installed: bool) -> bool;
}

#[derive(Deserialize)]
struct ProxySettings {
    host: String,
    port: u16,
    exceptions: Vec<String>,
}

fn proxy(raw: &[u8]) -> Result<reqwest::Proxy> {
    let settings: ProxySettings = serde_json::from_slice(raw).map_err(|_| PROXY)?;
    let host = url::Host::parse(&settings.host).map_err(|_| PROXY)?;
    if settings.port == 0 {
        return Err(PROXY);
    }
    let bypass = settings
        .exceptions
        .iter()
        .filter(|s| !s.is_empty() && s.as_str() != "<local>")
        .map(|s| s.strip_prefix("*.").unwrap_or(s))
        .collect::<Vec<_>>()
        .join(",");
    let proxy =
        reqwest::Proxy::https(format!("http://{host}:{}", settings.port)).map_err(|_| PROXY)?;
    Ok(proxy
        .no_proxy(reqwest::NoProxy::from_env().or_else(|| reqwest::NoProxy::from_string(&bypass))))
}

pub(super) fn with_system_proxy(builder: reqwest::ClientBuilder) -> Result<reqwest::ClientBuilder> {
    // Keep explicit URL credentials in reqwest. Never print proxy values.
    if ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .iter()
        .any(|k| std::env::var_os(k).is_some_and(|s| !s.is_empty()))
    {
        return Ok(builder);
    }
    let mut bytes = vec![0; 65536];
    // The native bridge only copies when the buffer is large enough.
    let len = unsafe { uipilot_update_proxy(bytes.as_mut_ptr(), bytes.len()) };
    if len == 0 {
        return Ok(builder);
    }
    Ok(builder.proxy(proxy(bytes.get(..len).ok_or(PROXY)?)?))
}

fn app_path(exe: &Path) -> Option<&Path> {
    let bin = exe.parent()?;
    let contents = bin.parent()?;
    let app = contents.parent()?;
    (exe.is_absolute()
        && bin.ends_with("MacOS")
        && contents.ends_with("Contents")
        && app.extension() == Some(OsStr::new("app"))
        && !app.starts_with("/Volumes")
        && !app
            .components()
            .any(|c| matches!(c, Component::ParentDir) || c.as_os_str() == "AppTranslocation"))
    .then_some(app)
}

fn real_local_install(path: &Path) -> bool {
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let mut data = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // statfs initializes its output on success; Apple returns a NUL-terminated device name.
    if unsafe { libc::statfs(c.as_ptr(), data.as_mut_ptr()) } != 0 {
        return false;
    }
    let stat = unsafe { data.assume_init() };
    let mount = unsafe { CStr::from_ptr(stat.f_mntonname.as_ptr()) }.to_bytes();
    stat.f_flags as i32 & (libc::MNT_RDONLY | libc::MNT_LOCAL) == libc::MNT_LOCAL
        && !mount.starts_with(b"/Volumes/")
        && !mount.windows(16).any(|w| w == b"AppTranslocation")
}

pub(super) fn apple_identity(path: &Path, installed: bool) -> bool {
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // Synchronous Security.framework check. The C string stays live for the entire call.
    unsafe { uipilot_update_identity(path.as_ptr(), installed) }
}

pub(super) fn checked_binary(root: &Path, id: &str, version: &str) -> Result<PathBuf> {
    let info = plist::Value::from_file(root.join("Contents/Info.plist")).map_err(|_| BAD_APP)?;
    let dict = info.as_dictionary().ok_or(BAD_APP)?;
    let value = |k: &str| dict.get(k).and_then(plist::Value::as_string);
    let name = value("CFBundleExecutable").ok_or(BAD_APP)?;
    if value("CFBundleIdentifier") != Some(id)
        || value("CFBundleShortVersionString") != Some(version)
        || value("CFBundlePackageType") != Some("APPL")
        || Path::new(name).file_name() != Some(OsStr::new(name))
    {
        return Err(BAD_APP);
    }
    let exe = root.join("Contents/MacOS").join(name);
    if exe.canonicalize().as_ref().ok() != Some(&exe) {
        return Err(BAD_APP);
    }
    let mut header = [0u8; 8];
    fs::File::open(&exe)
        .and_then(|mut f| f.read_exact(&mut header))
        .map_err(|_| BAD_APP)?;
    // Only a native, thin MH_MAGIC_64 / CPU_TYPE_ARM64 executable is published in phase one.
    if header != [0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1] {
        return Err(BAD_APP);
    }
    Ok(exe)
}

#[cfg(feature = "macos-update-adhoc")]
#[used]
#[link_section = "__TEXT,__uipupd"]
static ADHOC_BUILD: [u8; 16] = *b"UIPILOT-UPD-AD01";

// Read-only packaging probe. Never starts the launcher or installs an update.
#[cfg(feature = "macos-update-adhoc")]
pub(crate) fn distribution_check() -> bool {
    let Ok(exe) = tauri::utils::platform::current_exe() else {
        return false;
    };
    let Some(root) = app_path(&exe) else {
        return false;
    };
    !cfg!(debug_assertions)
        && super::SUPPORTED
        && real_local_install(root)
        && checked_binary(root, "com.uipilot.launcher", env!("UIPILOT_HOST_RELEASE")).as_ref()
            == Ok(&exe)
        && apple_identity(root, true)
        && apple_identity(root, false)
}

pub(super) fn installed(app: &AppHandle) -> Result<PathBuf> {
    let exe = tauri::utils::platform::current_exe().map_err(|_| BAD_PATH)?;
    let root = app_path(&exe).ok_or(BAD_PATH)?;
    let id = app.config().identifier.as_str();
    let version = &app.package_info().version;
    if !super::SUPPORTED
        || cfg!(any(
            debug_assertions,
            feature = "macos-plugin-local-qa",
            feature = "macos-g0-validator"
        ))
        || cfg!(feature = "macos-update-fixture") != (id == FIXTURE_ID)
        || !version.pre.is_empty()
        || !version.build.is_empty()
        || !real_local_install(root)
        || root.canonicalize().as_deref().ok() != Some(root)
        || checked_binary(root, id, &version.to_string())? != exe
        || !apple_identity(root, true)
    {
        return Err(BAD_PATH);
    }
    Ok(root.to_owned())
}

pub(super) fn eligible(app: &AppHandle) -> bool {
    installed(app).is_ok()
}

fn safe_link(path: &Path, target: &Path) -> bool {
    let mut depth = path.components().count().saturating_sub(2);
    for component in target.components() {
        match component {
            Component::Normal(_) => depth += 1,
            Component::CurDir => (),
            Component::ParentDir if depth > 0 => depth -= 1,
            _ => return false,
        }
    }
    !target.as_os_str().is_empty()
}

// Preflight the exact authenticated buffer. Never unpack through a symlink.
// The Tauri installer will strip a single top-level directory from these same bytes.
fn unpack(bytes: &[u8], dest: &Path) -> Result<PathBuf> {
    let decoder = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(decoder.take(MAX_UNPACKED + 128 * 1024 * 1024));
    let mut root: Option<PathBuf> = None;
    let mut seen = std::collections::HashSet::new();
    let mut links = Vec::new();
    let mut total = 0u64;
    for (i, entry) in archive.entries().map_err(|_| BAD_APP)?.enumerate() {
        let mut entry = entry.map_err(|_| BAD_APP)?;
        let path = entry.path().map_err(|_| BAD_APP)?.into_owned();
        if i >= MAX_ENTRIES
            || !path.components().all(|c| matches!(c, Component::Normal(_)))
            || !seen.insert(path.clone())
        {
            return Err(BAD_APP);
        }
        let base = Path::new(path.iter().next().ok_or(BAD_APP)?);
        if base.extension() != Some(OsStr::new("app"))
            || root.get_or_insert(base.to_owned()) != base
        {
            return Err(BAD_APP);
        }
        let kind = entry.header().entry_type();
        if path == base && !kind.is_dir() {
            return Err(BAD_APP);
        }
        total = total
            .checked_add(entry.size())
            .filter(|n| *n <= MAX_UNPACKED)
            .ok_or(BAD_APP)?;
        if kind.is_symlink() {
            let target = entry
                .link_name()
                .map_err(|_| BAD_APP)?
                .ok_or(BAD_APP)?
                .into_owned();
            if !safe_link(&path, &target) {
                return Err(BAD_APP);
            }
            links.push((path, target));
        } else if kind.is_file() || kind.is_dir() {
            if entry.header().mode().map_err(|_| BAD_APP)? & 0o6000 != 0
                || !entry.unpack_in(dest).map_err(|_| BAD_APP)?
            {
                return Err(BAD_APP);
            }
        } else {
            return Err(BAD_APP);
        }
    }
    let app = dest.join(root.ok_or(BAD_APP)?);
    for (path, target) in &links {
        let full = dest.join(path);
        let parent = full.parent().ok_or(BAD_APP)?;
        if parent.canonicalize().as_deref().ok() != Some(parent) {
            return Err(BAD_APP);
        }
        std::os::unix::fs::symlink(target, full).map_err(|_| BAD_APP)?;
    }
    for (path, _) in links {
        if !dest
            .join(&path)
            .canonicalize()
            .is_ok_and(|p| p.starts_with(&app))
        {
            return Err(BAD_APP);
        }
    }
    Ok(app)
}

pub(super) fn preflight(app: &AppHandle, version: &str, bytes: &[u8]) -> Result<()> {
    let temp = tempfile::tempdir().map_err(|_| "无法创建更新暂存目录，请检查可用空间")?;
    let stage = unpack(bytes, &temp.path().canonicalize().map_err(|_| BAD_APP)?)?;
    checked_binary(&stage, &app.config().identifier, version)?;
    if !apple_identity(&stage, false) {
        return Err(BAD_APP);
    }
    Ok(())
}

pub(super) fn install(
    app: &AppHandle,
    key: &str,
    raw: &serde_json::Value,
    bytes: &[u8],
) -> Result<()> {
    let current = installed(app)?;
    let update = app_signature::verified(app, key, raw, bytes, || {}).map_err(|_| BAD_APP)?;
    preflight(app, &update.version, bytes)?;
    let plugins = app.state::<Arc<ManagementState>>();
    let _active = plugins.begin_app_update()?;
    if installed(app)? != current {
        return Err(BAD_PATH);
    }
    finish_install(update.install(bytes), || app.restart())
}

// Only a completed swap can trigger the normal shutdown hooks and LaunchServices.
fn finish_install(
    result: std::result::Result<(), tauri_plugin_updater::Error>,
    restart: impl FnOnce(),
) -> Result<()> {
    result.map_err(|err| match err {
        tauri_plugin_updater::Error::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            "未获安装授权，请检查应用目录权限后重试"
        }
        tauri_plugin_updater::Error::PreviousAppNotRestored(_) => {
            "无法复位应用，旧版已备份，请联系维护者恢复"
        }
        _ => "安装未完成，请检查可用空间和应用占用后重试",
    })?;
    restart();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};

    #[test]
    fn denied_authorization_or_swap_failure_never_restarts_the_app() {
        use std::io::ErrorKind;
        use tauri_plugin_updater::Error;
        let mut count = 0;
        for (failure, expected) in [
            (Error::Io(ErrorKind::PermissionDenied.into()), "安装授权"),
            (Error::Io(ErrorKind::Other.into()), "安装未完成"),
            (
                Error::PreviousAppNotRestored(PathBuf::from("backup")),
                "已备份",
            ),
        ] {
            let message = finish_install(Err(failure), || count += 1).unwrap_err();
            assert!(message.contains(expected));
        }
        assert_eq!(count, 0);
        finish_install(Ok(()), || count += 1).unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn preserves_custom_bundle_path_and_rejects_images_and_translocation() {
        for base in [
            "/Applications",
            "/Users/demo/Applications",
            "/Users/demo/自定义 应用",
        ] {
            let app = Path::new(base).join("My Launcher.app");
            assert_eq!(
                app_path(&app.join("Contents/MacOS/Launcher")),
                Some(app.as_path())
            );
        }
        for path in [
            "/Volumes/Installer/UiPilot.app/Contents/MacOS/bin",
            "/private/var/folders/tmp/AppTranslocation/UUID/d/Ui.app/Contents/MacOS/bin",
            "/Applications/Foo.app/Contents/Other/bin",
            "/Applications/Foo/Contents/MacOS/bin",
            "foo.app/Contents/MacOS/bin",
            "/Applications/../Foo.app/Contents/MacOS/bin",
        ] {
            assert_eq!(app_path(Path::new(path)), None);
        }
        assert!(real_local_install(&std::env::temp_dir()));
    }

    #[test]
    fn https_system_proxy_has_a_typed_address_and_exceptions() {
        assert!(
            proxy(br#"{"host":"127.0.0.1","port":7890,"exceptions":["*.local","<local>"]}"#)
                .is_ok()
        );
        for bad in [
            r#"{"host":"user@host","port":88,"exceptions":[]}"#,
            r#"{"host":"host","port":0,"exceptions":[]}"#,
            r#"{"host":"host","port":70000,"exceptions":[]}"#,
        ] {
            assert!(proxy(bad.as_bytes()).is_err());
        }
    }

    #[test]
    fn package_verification_checks_native_executable_identity_version_and_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().canonicalize().unwrap().join("Test.app");
        let bin = app.join("Contents/MacOS/Launch");
        fs::create_dir_all(bin.parent().unwrap()).unwrap();
        let mut info = plist::Dictionary::new();
        for (k, v) in [
            ("CFBundleIdentifier", "org.test"),
            ("CFBundleShortVersionString", "1.0.0"),
            ("CFBundleExecutable", "Launch"),
            ("CFBundlePackageType", "APPL"),
        ] {
            info.insert(k.into(), v.into());
        }
        plist::to_file_xml(app.join("Contents/Info.plist"), &info).unwrap();
        fs::write(&bin, [0xcf, 0xfa, 0xed, 0xfe, 7, 0, 0, 1]).unwrap();
        assert!(checked_binary(&app, "org.test", "1.0.0").is_err());
        fs::write(&bin, [0xcf, 0xfa, 0xed, 0xfe, 12, 0, 0, 1]).unwrap();
        assert_eq!(checked_binary(&app, "org.test", "1.0.0").unwrap(), bin);
        assert!(checked_binary(&app, "org.other", "1.0.0").is_err());
        assert!(checked_binary(&app, "org.test", "2.0.0").is_err());
        assert!(!apple_identity(&app, false));
        let other = dir.path().join("other");
        fs::rename(&bin, &other).unwrap();
        std::os::unix::fs::symlink(other, &bin).unwrap();
        assert!(checked_binary(&app, "org.test", "1.0.0").is_err());
    }

    fn archive(entries: &[(&str, Option<&str>)]) -> Vec<u8> {
        let mut ar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
        for (name, target) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_mode(0o755);
            if let Some(link) = target {
                h.set_entry_type(tar::EntryType::Symlink);
                h.set_size(0);
                ar.append_link(&mut h, name, link).unwrap();
            } else {
                h.set_size(4);
                ar.append_data(&mut h, name, &b"test"[..]).unwrap();
            }
        }
        ar.into_inner().unwrap().finish().unwrap()
    }

    #[test]
    fn only_one_app_and_internal_framework_links_can_be_extracted() {
        let target = "New.app/Contents/Frameworks/Browser Framework/Versions/A/Browser";
        let link = "New.app/Contents/Frameworks/Browser Framework/Browser";
        let check = |entries: &[(&str, Option<&str>)]| {
            let temp = tempfile::tempdir().unwrap();
            let path = temp.path().canonicalize().unwrap();
            unpack(&archive(entries), &path).is_ok()
        };
        assert!(check(&[(target, None), (link, Some("Versions/A/Browser"))]));
        assert!(!check(&[(target, None), (target, None)]));
        assert!(!check(&[(target, None), ("Other.app/Extra", None)]));
        assert!(!check(&[("bad/Contents/file", None)]));
        assert!(!check(&[(target, None), (link, Some("/tmp/evil"))]));
        assert!(!check(&[
            (target, None),
            (link, Some("../../../../outside"))
        ]));
        assert!(!check(&[(link, Some("Versions/A/Browser"))]));
        assert!(!check(&[
            ("New.app/Contents/Frameworks", Some("Elsewhere")),
            (target, None)
        ]));
    }
}
