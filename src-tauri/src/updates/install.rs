use super::{app_signature, eligibility};
use crate::{
    file_search::everything_runtime::EverythingRuntimeSupervisor, lifecycle::LifecycleCoordinator,
};
use std::sync::Arc;
use tauri::{AppHandle, Manager};

/// Called by the blocking install worker with the signed bytes and confirmed
/// cache identity held by the service. Never accept installer options over IPC.
pub(super) fn install(
    app: &AppHandle,
    public_key: &str,
    raw_json: &serde_json::Value,
    bytes: &[u8],
) -> Result<(), String> {
    if !eligibility::eligible(app) || !bytes.starts_with(b"MZ") {
        return Err("仅支持在原安装目录升级 Windows Setup 版本".into());
    }
    let runtime = Arc::clone(app.state::<Arc<EverythingRuntimeSupervisor>>().inner());
    // Updater 2.14 invokes this *before* UAC. Replace the default
    // cleanup_before_exit which would irreversibly clear the tray and WebViews.
    let update = app_signature::verified(app, public_key, raw_json, bytes, move || {
        runtime.pause_for_update();
    })?;
    app.state::<Arc<LifecycleCoordinator>>()
        .install_update(app, || {
            handoff(
                || eligibility::eligible(app),
                || {
                    // install verifies the exact same byte slice again and starts
                    // NSIS with /P /UPDATE /R. Success exits the current process.
                    update
                        .install(bytes)
                        .map_err(|_| "未能启动安装器，请检查授权后重试".into())
                },
            )
        })
}

fn handoff(
    eligible: impl FnOnce() -> bool,
    launch: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    if !eligible() {
        return Err("安装位置已更改，请检查当前安装版本".into());
    }
    launch()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn update_install_rechecks_registration_after_preparation() {
        let launched = Cell::new(false);
        let failed = handoff(
            || false,
            || {
                launched.set(true);
                Ok(())
            },
        );
        assert!(failed.is_err());
        assert!(!launched.get());
    }

    #[test]
    fn update_install_decline_and_launch_failure_are_retryable() {
        for reason in ["拒绝授权", "启动失败"] {
            let result = handoff(|| true, || Err(reason.to_owned()));
            assert_eq!(result.unwrap_err(), reason);
        }
    }
}
