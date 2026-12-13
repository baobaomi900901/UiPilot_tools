//! Compiled only into the separate offline lab application. There is no IPC or
//! environment option for switching a production build to a local source.
use super::{
    catalog::{self, Result, MAX_MANIFEST},
    APP_FEED, PLUGIN_FEED,
};
use crate::atomic_file;
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use tauri::AppHandle;
use tauri_plugin_updater::UpdaterExt;

pub(crate) const FLAG: &str = "--verify-isolated-update";
const FAILED: &str = "隔离更新样本无效";
const REPO: &str = "uipilot-test/app";

pub(super) fn resource(name: &str, limit: u64) -> Result<Vec<u8>> {
    if !catalog::valid_repo(&format!("file/{name}")) {
        return Err(FAILED);
    }
    let exe = tauri::utils::platform::current_exe().map_err(|_| FAILED)?;
    let path = exe
        .parent()
        .and_then(|p| p.parent())
        .ok_or(FAILED)?
        .join("Resources/UpdateFixture")
        .join(name);
    atomic_file::read_optional_bounded(&path, limit as usize)
        .map_err(|_| FAILED)?
        .ok_or(FAILED)
}

pub(super) async fn manifest(repo: &str, name: &str) -> Result<Option<Vec<u8>>> {
    if !matches!(
        (repo, name),
        (REPO, APP_FEED) | ("uipilot-test/plugins", PLUGIN_FEED)
    ) {
        return Err(FAILED);
    }
    resource(name, MAX_MANIFEST as u64).map(Some)
}
pub(super) async fn fetch(
    url: &str,
    max: u64,
    expected: u64,
    mut progress: impl FnMut(u64) -> Result<()> + Clone,
) -> Result<Vec<u8>> {
    if expected > max {
        return Err(FAILED);
    }
    let bytes = resource(url.rsplit('/').next().ok_or(FAILED)?, expected)?;
    if bytes.len() as u64 != expected {
        return Err(FAILED);
    }
    progress(expected)?;
    Ok(bytes)
}

const COPY: &str = "测试 安装位置.app";
const TEMP_PREFIX: &str = "uipilot-update-rehearsal-";

fn wait_for(path: &Path) -> Result<()> {
    let started = Instant::now();
    while !path.is_file() {
        if started.elapsed() > Duration::from_secs(25) {
            return Err("等待隔离程序启动或重启超时");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

// Called only by the fixture verifier. Its target is always a newly created,
// private clone, never the running app or an argument from the caller.
pub(super) fn install_copy(
    app: &AppHandle,
    key: &str,
    metadata: serde_json::Value,
    bytes: &[u8],
) -> Result<()> {
    let scratch = tempfile::Builder::new()
        .prefix(TEMP_PREFIX)
        .tempdir()
        .map_err(|_| FAILED)?;
    let parent = scratch.path().canonicalize().map_err(|_| FAILED)?;
    let target = parent.join(COPY);
    let data = parent.join("UserData");
    fs::write(&data, b"preferences").map_err(|_| FAILED)?;
    let current = super::macos::installed(app)?;
    if !std::process::Command::new("/usr/bin/ditto")
        .arg(&current)
        .arg(&target)
        .status()
        .map_err(|_| FAILED)?
        .success()
    {
        return Err(FAILED);
    }
    let old = super::macos::checked_binary(&target, &app.config().identifier, "1.0.0")?;
    let endpoint = format!("https://github.com/{REPO}/releases/latest/download/{APP_FEED}");
    let update = app
        .updater_builder()
        .pubkey(key)
        .target(super::PLATFORM)
        .executable_path(&old)
        .endpoints(vec![endpoint.parse().map_err(|_| FAILED)?])
        .and_then(|b| b.build())
        .and_then(|u| u.restore_update(metadata))
        .map_err(|_| FAILED)?
        .ok_or(FAILED)?;
    if update.install(b"tampered bytes").is_ok() || !super::macos::apple_identity(&target, true) {
        return Err(FAILED);
    }
    let mut child = std::process::Command::new(&old)
        .arg(FLAG)
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|_| FAILED)?;
    wait_for(&parent.join("started"))?;
    update.install(bytes).map_err(|_| "隔离安装失败")?;
    let bin = super::macos::checked_binary(&target, &app.config().identifier, &update.version)?;
    if !bin.starts_with(&target) || !super::macos::apple_identity(&target, false) {
        return Err(FAILED);
    }
    fs::File::create_new(parent.join("installed")).map_err(|_| FAILED)?;
    wait_for(&parent.join("restarted"))?;
    if !child.wait().map_err(|_| FAILED)?.success()
        || fs::read(&data).map_err(|_| FAILED)? != b"preferences"
    {
        return Err(FAILED);
    }
    println!("Isolated live swap, Tauri restart and preserved settings passed");
    Ok(())
}

// Only the temporary clone participates in the restart handshake. It has no
// install command and no access to an arbitrary caller-supplied path.
fn cloned_bundle(app: &AppHandle) -> Result<Option<PathBuf>> {
    let bundle = super::macos::installed(app)?;
    if !bundle.ends_with(COPY) {
        return Ok(None);
    }
    let dir = bundle.parent().ok_or(FAILED)?;
    let temp = std::env::temp_dir().canonicalize().map_err(|_| FAILED)?;
    if dir.parent() != Some(&temp)
        || !dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|s| s.starts_with(TEMP_PREFIX))
        || atomic_file::read_optional_bounded(&dir.join("UserData"), 16)
            .map_err(|_| FAILED)?
            .as_deref()
            != Some(b"preferences")
    {
        return Err(FAILED);
    }
    Ok(Some(dir.to_owned()))
}

pub(crate) fn run(mut context: tauri::Context<tauri::Wry>) -> ! {
    context.config_mut().app.windows.clear();
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            if app.config().identifier != "com.uipilot.updates.fixture" {
                std::process::exit(2)
            }
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let cloned = cloned_bundle(app.handle())?;
            if let Some(dir) = cloned
                .as_ref()
                .filter(|_| app.package_info().version.to_string() == "1.0.0")
            {
                let dir = dir.clone();
                fs::File::create_new(dir.join("started"))?;
                let app = app.handle().clone();
                tauri::async_runtime::spawn_blocking(move || {
                    if wait_for(&dir.join("installed")).is_err() {
                        std::process::exit(1);
                    }
                    app.restart();
                });
                return Ok(());
            }
            let temp = tempfile::tempdir()?;
            let root: PathBuf = temp.path().canonicalize()?;
            let result =
                tauri::async_runtime::block_on(super::service::verify_fixture(app.handle(), root));
            match result {
                Ok(()) => println!(
                    "Isolated update checks passed for {}",
                    app.package_info().version
                ),
                Err(reason) => {
                    eprintln!("Isolated update check failed: {reason}");
                    std::process::exit(1)
                }
            }
            if let Some(dir) = cloned {
                fs::File::create_new(dir.join("restarted"))?;
            }
            drop(temp);
            std::process::exit(0)
        })
        .run(context)
        .expect("fixture runtime");
    std::process::exit(1)
}
