//! Only the main UI may initiate a built-in share or claim the chosen translation.
use crate::settings::BuiltinFeature;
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

fn invocation(app: &AppHandle, value: &str) -> Result<u64, &'static str> {
    let id = value.parse::<u64>().map_err(|_| "invalidRequest")?;
    if value != id.to_string() || crate::macos_host::visible_invocation(app) != Some(id) {
        return Err("expiredRequest");
    }
    Ok(id)
}

#[tauri::command]
pub(crate) async fn mac_builtin_share_begin(
    window: WebviewWindow,
    invocation_id: String,
    feature: BuiltinFeature,
    text: String,
    dark: bool,
    request: Request<'_>,
) -> Result<serde_json::Value, &'static str> {
    let app = main_app(&window, &request)?;
    let id = invocation(&app, &invocation_id)?;
    if !matches!(feature, BuiltinFeature::Ocr | BuiltinFeature::Translate) {
        return Err("invalidRequest");
    }
    tauri::async_runtime::spawn_blocking(move || {
        cef_launcher::share_builtin_begin(&app, id, feature, text, dark)
    })
    .await
    .map_err(|_| "windowFailed")?
    .ok_or("expiredRequest")
}

#[tauri::command]
pub(crate) async fn mac_builtin_share_take_translation(
    window: WebviewWindow,
    invocation_id: String,
    transfer_id: String,
    request: Request<'_>,
) -> Result<String, &'static str> {
    let app = main_app(&window, &request)?;
    let id = invocation(&app, &invocation_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        cef_launcher::share_take_translation(&app, &transfer_id, id)
    })
    .await
    .map_err(|_| "windowFailed")?
    .ok_or("expiredRequest")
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
