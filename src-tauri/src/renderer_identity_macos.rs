//! Read-only signing acceptance. No CEF, plugin, or presentation code is linked here.
use plist::Value;
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Layout {
    name: String,
    id: String,
    framework_id: String,
    version: String,
    helpers: Vec<(String, String, String)>,
    libraries: Vec<String>,
}

fn names(directory: &Path) -> Option<BTreeSet<String>> {
    directory
        .read_dir()
        .ok()?
        .map(|entry| entry.ok()?.file_name().into_string().ok())
        .collect()
}

fn real(path: &Path) -> bool {
    path.canonicalize().ok().as_deref() == Some(path)
}

fn info(path: &Path, id: &str, exe: &str, version: Option<&str>) -> bool {
    if !real(path) {
        return false;
    }
    let Some(plist) = Value::from_file(path).ok() else {
        return false;
    };
    let string = |key| plist.as_dictionary()?.get(key)?.as_string();
    string("CFBundleIdentifier") == Some(id)
        && string("CFBundleExecutable") == Some(exe)
        && version.is_none_or(|expected| string("CFBundleShortVersionString") == Some(expected))
}

fn codesign(path: &Path, args: &[&str]) -> Option<std::process::Output> {
    let cmd = Command::new("/usr/bin/codesign")
        .env_clear()
        .args(args)
        .arg(path)
        .output()
        .ok()?;
    cmd.status.success().then_some(cmd)
}

fn host_rights(dict: &plist::Dictionary, signing_team: Option<&str>) -> bool {
    let bookmark = dict.get("com.apple.security.files.bookmarks.app-scope");
    if bookmark.is_some_and(|v| v.as_boolean() != Some(true)) {
        return false;
    }
    let identities = dict.len() - usize::from(bookmark.is_some());
    if identities == 0 {
        return true;
    }
    let Some(team) = signing_team else {
        return false;
    };
    let app = format!("{team}.com.uipilot.launcher");
    identities == 2
        && team.len() == 10
        && team.bytes().all(|v| v.is_ascii_uppercase() || v.is_ascii_digit())
        && dict.get("com.apple.developer.team-identifier").and_then(Value::as_string) == Some(team)
        && dict.get("com.apple.application-identifier").and_then(Value::as_string) == Some(app.as_str())
}

fn component(path: &Path, id: &str, profile: &str, team: Option<&str>) -> bool {
    if !real(path) {
        return false;
    }
    let Some(details) =
        codesign(path, &["-dvvv"]).and_then(|out| String::from_utf8(out.stderr).ok())
    else {
        return false;
    };
    if !details
        .lines()
        .any(|line| line == format!("Identifier={id}"))
        || !details
            .lines()
            .any(|line| line.starts_with("CodeDirectory ") && line.contains("runtime)"))
    {
        return false;
    }
    if let Some(expected) = team {
        if !details
            .lines()
            .any(|line| line == format!("TeamIdentifier={expected}"))
        {
            return false;
        }
    }
    let requirement=team.map(|team|format!("=identifier \"{id}\" and anchor apple generic and certificate leaf[subject.OU] = \"{team}\""));
    let mut args = vec!["--verify", "--strict", "--deep", "--all-architectures"];
    if let Some(req) = requirement.as_deref() {
        args.extend(["--test-requirement", req]);
    }
    if codesign(path, &args).is_none() {
        return false;
    }
    let Some(out) = codesign(path, &["-d", "--entitlements", "-", "--xml"]) else {
        return false;
    };
    let dict = if out.stdout.is_empty() {
        plist::Dictionary::new()
    } else {
        let Ok(Value::Dictionary(d)) = Value::from_reader_xml(out.stdout.as_slice()) else {
            return false;
        };
        d
    };
    let flag = match profile {
        "jit" => "com.apple.security.cs.allow-jit",
        "sandbox" => "com.apple.security.app-sandbox",
        "host" => {
            let signed_team = details.lines().find_map(|line| line.strip_prefix("TeamIdentifier="));
            return host_rights(&dict, signed_team);
        }
        "empty" => return dict.is_empty(),
        _ => return false,
    };
    dict.len() == 1 && dict.get(flag).and_then(Value::as_boolean) == Some(true)
}

fn inspect(app: &Path, team: Option<&str>) -> bool {
    let policy: Layout =
        serde_json::from_str(include_str!("../macos-plugin-renderer/layout.json")).unwrap();
    let root = app.join("Contents");
    let bundle = root.join("Helpers").join(format!("{}.app", policy.name));
    let contents = bundle.join("Contents");
    let frameworks = contents.join("Frameworks");
    let framework = frameworks.join("Chromium Embedded Framework.framework");
    let version = framework.join("Versions/A");
    for name in ["Resources", "Libraries", "Chromium Embedded Framework"] {
        if framework.join(name).read_link().ok() != Some(Path::new("Versions/A").join(name)) {
            return false;
        }
    }
    if !real(&version)
        || framework
            .join("Versions/Current")
            .read_link()
            .ok()
            .as_deref()
            != Some(Path::new("A"))
        || names(&framework.join("Versions"))
            != Some(BTreeSet::from(["A".to_owned(), "Current".to_owned()]))
    {
        return false;
    }
    if !info(
        &root.join("Info.plist"),
        "com.uipilot.launcher",
        "UiPilot_tools",
        None,
    ) || !info(&contents.join("Info.plist"), &policy.id, &policy.name, None)
        || !info(
            &version.join("Resources/Info.plist"),
            &policy.framework_id,
            "Chromium Embedded Framework",
            Some(&policy.version),
        )
    {
        return false;
    }
    let mut expected = BTreeSet::from(["Chromium Embedded Framework.framework".to_owned()]);
    for (suffix, id, profile) in &policy.helpers {
        let name = format!("{} Helper{suffix}", policy.name);
        let nested = format!("{name}.app");
        let helper = frameworks.join(&nested);
        let id = format!("{}.helper{id}", policy.id);
        expected.insert(nested);
        if !info(&helper.join("Contents/Info.plist"), &id, &name, None)
            || !real(&helper.join("Contents/MacOS").join(&name))
            || !component(&helper, &id, profile, team)
        {
            return false;
        }
    }
    if names(&frameworks) != Some(expected) {
        return false;
    }
    let mut expected = BTreeSet::from(["vk_swiftshader_icd.json".to_owned()]);
    for name in &policy.libraries {
        expected.insert(name.clone());
        if !component(&version.join("Libraries").join(name), name, "empty", team) {
            return false;
        }
    }
    if names(&version.join("Libraries")) != Some(expected)
        || !real(&contents.join("MacOS").join(&policy.name))
        || !real(&version.join("Chromium Embedded Framework"))
        || !component(&framework, &policy.framework_id, "empty", team)
        || !component(&bundle, &policy.id, "empty", team)
        || !component(app, "com.uipilot.launcher", "host", team)
    {
        return false;
    }
    let xpc = root.join("XPCServices");
    if xpc.symlink_metadata().is_ok() {
        let service = xpc.join("PluginRuntime.xpc");
        if names(&xpc) != Some(BTreeSet::from(["PluginRuntime.xpc".to_owned()]))
            || !info(
                &service.join("Contents/Info.plist"),
                "com.uipilot.launcher.plugin-runtime",
                "PluginRuntime",
                None,
            )
            || !component(
                &service,
                "com.uipilot.launcher.plugin-runtime",
                "sandbox",
                team,
            )
        {
            return false;
        }
    }
    true
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub(crate) struct SignedIdentity {
    pub(crate) host: PathBuf,
    pub(crate) host_hash: String,
    pub(crate) browser: PathBuf,
    pub(crate) team: String,
    pub(crate) hash: String,
}

fn cdhash(path: &Path) -> Option<String> {
    codesign(path, &["-dvvv"])
        .and_then(|out| String::from_utf8(out.stderr).ok())
        .and_then(|s| {
            s.lines()
                .find_map(|line| line.strip_prefix("CDHash="))
                .map(str::to_owned)
        })
        .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(crate) fn current_app() -> Result<PathBuf, &'static str> {
    let Some(exe) = std::env::current_exe()
        .ok()
        .and_then(|path| path.canonicalize().ok())
    else {
        return Err("invalidRendererBundle");
    };
    let Some(app) = exe.ancestors().nth(3) else {
        return Err("invalidRendererBundle");
    };
    if app.extension() != Some(OsStr::new("app"))
        || PathBuf::from(app).join("Contents/MacOS/UiPilot_tools") != exe
    {
        return Err("invalidRendererBundle");
    }
    Ok(app.to_path_buf())
}

pub(crate) fn inspect_layout(app: &Path) -> bool {
    inspect(app, None)
}

pub(crate) fn verify(app: &Path) -> Result<SignedIdentity, &'static str> {
    let team = codesign(app, &["-dvvv"])
        .and_then(|out| String::from_utf8(out.stderr).ok())
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("TeamIdentifier="))
                .map(str::to_owned)
        });
    let policy: Layout =
        serde_json::from_str(include_str!("../macos-plugin-renderer/layout.json")).unwrap();
    let bundle = app
        .join("Contents/Helpers")
        .join(format!("{}.app", policy.name));
    let hash = cdhash(&bundle).ok_or("invalidRendererBundle")?;
    let host_hash = cdhash(app).ok_or("invalidRendererBundle")?;
    if !team.as_ref().is_some_and(|s| {
        s.len() == 10
            && s.bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    }) || !inspect(app, team.as_deref())
    {
        return Err("blockedSigningIdentity");
    }
    if cdhash(&bundle).as_ref() != Some(&hash) || cdhash(app).as_ref() != Some(&host_hash) {
        return Err("rendererBundleChanged");
    }
    Ok(SignedIdentity {
        host: app.join("Contents/MacOS/UiPilot_tools"),
        host_hash,
        browser: bundle.join("Contents/MacOS").join(policy.name),
        team: team.unwrap(),
        hash,
    })
}

#[cfg(test)]
mod entitlement_tests {
    use super::*;
    #[test]
    fn keychain_identity_matches_exact_signed_host_and_preserves_bookmark() {
        let team = "A123456789";
        let mut d = plist::Dictionary::new();
        d.insert("com.apple.developer.team-identifier".into(), team.into());
        d.insert("com.apple.application-identifier".into(), format!("{team}.com.uipilot.launcher").into());
        assert!(host_rights(&d, Some(team)));
        assert!(!host_rights(&d, None));
        assert!(!host_rights(&d, Some("Z123456789")));
        d.insert("com.apple.security.files.bookmarks.app-scope".into(), true.into());
        assert!(host_rights(&d, Some(team)));
        d.insert("keychain-access-groups".into(), Value::Array(vec![]));
        assert!(!host_rights(&d, Some(team)));
    }
}
