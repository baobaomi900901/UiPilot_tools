use std::path::{Path, PathBuf};
use tauri::utils::{config::BundleType, platform::bundle_type};
use windows::{
    core::PCWSTR,
    Win32::System::Registry::{
        RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY,
    },
};

const BINARY: &str = "UiPilot_tools.exe";
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\UiPilot_tools";

struct Registration {
    install_location: String,
    restore_location: String,
    main: String,
    version: String,
}

impl Registration {
    fn read(publisher: &str) -> Option<Self> {
        if publisher.is_empty()
            || publisher.contains(['\\', '/'])
            || read_string(UNINSTALL, "Publisher")? != publisher
        {
            return None;
        }
        // NSIS RestorePreviousInstallLocation uses the default MANUPRODUCTKEY
        // value, not the uninstall entry's quoted InstallLocation.
        let key = format!(r"Software\{publisher}\UiPilot_tools");
        Some(Self {
            install_location: read_string(UNINSTALL, "InstallLocation")?,
            restore_location: read_string(&key, "")?,
            main: read_string(UNINSTALL, "MainBinaryName")?,
            version: read_string(UNINSTALL, "DisplayVersion")?,
        })
    }

    fn matches(
        &self,
        executable: &Path,
        version: &str,
        canonicalize: impl Fn(&Path) -> Option<PathBuf>,
    ) -> bool {
        let Some(location) = self
            .install_location
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
        else {
            return false;
        };
        let Some(current) = canonicalize(executable) else {
            return false;
        };
        self.main == BINARY
            && self.version == version
            && executable.file_name().is_some_and(|s| s == BINARY)
            && [location, &self.restore_location].iter().all(|dir| {
                let dir = Path::new(dir);
                dir.is_absolute() && canonicalize(&dir.join(BINARY)).as_ref() == Some(&current)
            })
    }
}

fn read_string(key: &str, name: &str) -> Option<String> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let key = wide(key);
    let name = wide(name);
    let mut value = vec![0_u16; 32_768];
    let mut bytes = std::mem::size_of_val(value.as_slice()) as u32;
    // Both inputs are terminated and the output buffer is sized in bytes.
    unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
        .ok()
        .ok()?;
    }
    let text = value.get(..bytes as usize / 2)?.strip_suffix(&[0])?;
    (!text.contains(&0))
        .then(|| String::from_utf16(text).ok())
        .flatten()
}

// Match the manufacturer's key selected by the pinned Tauri NSIS bundler.
fn nsis_publisher<'a>(
    bundle: Option<BundleType>,
    publisher: Option<&'a str>,
    identifier: &'a str,
) -> Option<&'a str> {
    matches!(bundle, Some(BundleType::Nsis)).then(|| {
        publisher.unwrap_or_else(|| identifier.split('.').nth(1).unwrap_or(identifier))
    })
}

pub(super) fn eligible(app: &tauri::AppHandle) -> bool {
    let version = &app.package_info().version;
    if cfg!(any(
        debug_assertions,
        feature = "test-instrumentation",
        not(target_arch = "x86_64")
    )) || !version.pre.is_empty()
        || !version.build.is_empty()
    {
        return false;
    }
    let config = app.config();
    let Some(publisher) = nsis_publisher(
        bundle_type(),
        config.bundle.publisher.as_deref(),
        &config.identifier,
    ) else {
        return false;
    };
    let (Some(registration), Ok(exe)) = (Registration::read(publisher), std::env::current_exe()) else {
        return false;
    };
    registration.matches(&exe, &version.to_string(), |p| p.canonicalize().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_install_requires_nsis_marker_and_uses_the_build_publisher() {
        let id = "com.uipilot.launcher";
        assert_eq!(nsis_publisher(None, None, id), None);
        assert_eq!(nsis_publisher(Some(BundleType::Msi), None, id), None);
        assert_eq!(
            nsis_publisher(Some(BundleType::Nsis), None, id),
            Some("uipilot")
        );
        assert_eq!(
            nsis_publisher(Some(BundleType::Nsis), Some("Publisher"), id),
            Some("Publisher")
        );
    }

    #[test]
    fn update_install_requires_registered_binary_and_restored_destination() {
        let dir = Path::new(r"D:\工具 安装目录");
        let binary = dir.join("UiPilot_tools.exe");
        let mut reg = Registration {
            install_location: format!("\"{}\"", dir.display()),
            restore_location: dir.display().to_string(),
            main: "UiPilot_tools.exe".into(),
            version: "1.2.3".into(),
        };
        let check = |registration: &Registration, path: &Path, version| {
            registration.matches(path, version, |path| Some(path.to_path_buf()))
        };
        assert!(check(&reg, &binary, "1.2.3"));
        assert!(!check(&reg, &binary, "1.2.4"));
        assert!(!check(&reg, &dir.join("other.exe"), "1.2.3"));
        assert!(!check(
            &reg,
            Path::new(r"C:\portable\UiPilot_tools.exe"),
            "1.2.3"
        ));
        assert!(!reg.matches(&binary, "1.2.3", |_| None));
        reg.restore_location = r"C:\unrelated".into();
        assert!(!check(&reg, &binary, "1.2.3"));
        reg.restore_location = dir.display().to_string();
        reg.install_location.clear();
        assert!(!check(&reg, &binary, "1.2.3"));
    }
}
