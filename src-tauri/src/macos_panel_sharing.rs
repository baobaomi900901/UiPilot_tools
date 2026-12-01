//! The main UI owns the receiver picker. Plugin payloads stay on the document channel.
use crate::{host_capabilities, public_plugins::panel_native_macos::cef_launcher};
use tauri::{ipc::Request, AppHandle, Manager, WebviewWindow};

fn main_app(window: &WebviewWindow, request: &Request<'_>) -> Result<AppHandle, &'static str> {
    host_capabilities::require_main(window)?;
    let tauri::ipc::InvokeBody::Json(value) = request.body() else {
        return Err("invalidRequest");
    };
    if !serde_json::to_vec(value).is_ok_and(|encoded| encoded.len() <= 65_536) {
        return Err("invalidRequest");
    }
    Ok(window.app_handle().clone())
}

#[tauri::command]
pub(crate) fn plugin_share_state(
    window: WebviewWindow,
    request: Request<'_>,
) -> Result<Option<serde_json::Value>, &'static str> {
    Ok(cef_launcher::share_state(&main_app(&window, &request)?))
}

#[tauri::command]
pub(crate) async fn plugin_share_select(
    window: WebviewWindow,
    transfer_id: String,
    plugin_id: String,
    receiver_id: String,
    request: Request<'_>,
) -> Result<(), &'static str> {
    let app = main_app(&window, &request)?;
    tauri::async_runtime::spawn_blocking(move || {
        cef_launcher::share_select(&app, &transfer_id, &plugin_id, &receiver_id)
    })
    .await
    .map_err(|_| "windowFailed")?
    .then_some(())
    .ok_or("expiredRequest")
}

#[tauri::command]
pub(crate) async fn plugin_share_end(
    window: WebviewWindow,
    transfer_id: String,
    request: Request<'_>,
) -> Result<(), &'static str> {
    let app = main_app(&window, &request)?;
    tauri::async_runtime::spawn_blocking(move || cef_launcher::share_end(&app, &transfer_id))
        .await
        .map_err(|_| "windowFailed")?
        .then_some(())
        .ok_or("expiredRequest")
}
