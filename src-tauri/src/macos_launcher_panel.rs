//! Main-window IPC for a renderer-qualified launcher Panel. No renderer currently
//! registers this presentation owner in the signed host.
use super::*;
use crate::public_plugins::launcher_runtime_macos::panel::launcher::{PanelIdentity, PanelLaunch};

pub(crate) trait PanelPresentation: Send + Sync {
    fn open(&self, ticket: PanelLaunch) -> Option<PanelIdentity>;
    fn current(&self, session: u64) -> bool;
    fn wake(&self, session: u64) -> bool;
    fn close(&self, session: u64);
}
type Presenter = Arc<dyn PanelPresentation>;

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Open {
    plugin_id: String,
    command_id: String,
    argument: String,
    invocation_id: String,
    query_sequence: u64,
    request_id: String,
    result_id: String,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Submit {
    session_epoch: String,
    argument: String,
    ui_intent_epoch: u64,
}
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Close {
    session_epoch: String,
}
fn number(s: &str) -> Result<u64, Error> {
    let id = s.parse::<u64>().map_err(|_| Error::stale())?;
    if id == 0 || id.to_string() != s {
        Err(Error::stale())
    } else {
        Ok(id)
    }
}
fn not_ready() -> Error {
    Error {
        code: "windowFailed",
        message: "此 Mac 版本暂不能打开插件面板",
    }
}

#[tauri::command]
pub(crate) async fn open_plugin_panel(
    window: WebviewWindow,
    input: Open,
) -> Result<PanelIdentity, Error> {
    require_main(&window).map_err(|_| Error::caller())?;
    let app = window.app_handle();
    let id = number(&input.invocation_id)?;
    if crate::macos_host::visible_invocation(app) != Some(id) {
        return Err(Error::stale());
    }
    let runtime = app.state::<Arc<MacApplications>>().runtime.clone();
    if !runtime.available() {
        return Err(not_ready());
    }
    let root = app
        .path()
        .app_data_dir()
        .map_err(|_| Error::unavailable())?;
    let owner = app.try_state::<Presenter>().map(|p| p.inner().clone());
    tauri::async_runtime::spawn_blocking(move || {
        let ticket = runtime
            .prepare_panel(
                &root,
                id,
                input.query_sequence,
                &input.plugin_id,
                &input.command_id,
                &input.argument,
                &input.request_id,
                &input.result_id,
            )
            .ok_or_else(Error::stale)?;
        owner
            .ok_or_else(not_ready)?
            .open(ticket)
            .ok_or_else(not_ready)
    })
    .await
    .map_err(|_| not_ready())?
}
#[tauri::command]
pub(crate) async fn submit_plugin_panel(
    window: WebviewWindow,
    input: Submit,
) -> Result<PanelIdentity, Error> {
    require_main(&window).map_err(|_| Error::caller())?;
    let app = window.app_handle();
    let session = number(&input.session_epoch)?;
    let owner = app
        .try_state::<Presenter>()
        .map(|p| p.inner().clone())
        .ok_or_else(not_ready)?;
    let runtime = app.state::<Arc<MacApplications>>().runtime.clone();
    let root = app
        .path()
        .app_data_dir()
        .map_err(|_| Error::unavailable())?;
    let theme = runtime_theme(
        app.state::<SettingsStore>().snapshot().theme,
        window.theme().ok(),
    );
    tauri::async_runtime::spawn_blocking(move || {
        if !owner.current(session) {
            return Err(Error::stale());
        }
        let (identity, _) = runtime
            .submit_mounted_panel(
                &root,
                session,
                input.ui_intent_epoch,
                &input.argument,
                theme,
            )
            .ok_or_else(Error::stale)?;
        if !owner.wake(session) {
            return Err(Error::stale());
        }
        Ok(identity)
    })
    .await
    .map_err(|_| not_ready())?
}
#[tauri::command]
pub(crate) fn close_plugin_panel(window: WebviewWindow, input: Close) -> Result<(), Error> {
    require_main(&window).map_err(|_| Error::caller())?;
    let session = number(&input.session_epoch)?;
    if let Some(owner) = window.try_state::<Presenter>() {
        owner.close(session);
    }
    Ok(())
}
