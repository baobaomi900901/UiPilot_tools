//! Main-window IPC for a renderer-qualified launcher Panel. No renderer currently
//! registers this presentation owner in the signed host.
use super::*;
use crate::public_plugins::launcher_runtime_macos::panel::launcher::{PanelIdentity, PanelLaunch};

pub(crate) trait PanelPresentation: Send + Sync {
    fn ready(&self) -> bool;
    fn open(&self, ticket: PanelLaunch) -> Option<PanelIdentity>;
    fn current(&self, session: u64) -> bool;
    fn wake(&self, session: u64) -> bool;
    fn image_target(&self, session: u64) -> Option<Arc<crate::macos_launcher_image_session::PanelImages>>;
    fn image_changed(&self, session: u64) -> bool;
    fn open_actions(&self, session:u64, source:&str, ticket:&str) -> bool;
    fn close(&self, session: u64);
    fn bounds(&self, session: u64, bounds: Bounds) -> bool;
    fn key(&self, session: u64, key: HostKeyEnqueueInput) -> KeyOutcome;
    fn focus_ack(&self, session: u64, request: u64, focused: bool);

}
pub(crate) type Presenter = Arc<dyn PanelPresentation>;

use crate::public_plugins::launcher_runtime_macos::panel::{
    WindowLaunch, transfer::{WindowTransfers, TRANSFER_LIFETIME},
};

pub(super) fn panel_ready(app: &AppHandle) -> bool {
    app.try_state::<Presenter>().is_some_and(|owner| owner.ready())
}
pub(super) fn window_ready(app: &AppHandle) -> bool {
    app.try_state::<Arc<WindowTransfers>>().is_some_and(|owner| owner.ready())
}

pub(super) async fn prepare_window(app: &AppHandle, ticket: WindowLaunch, id: u64) -> Result<SearchResponse, Error> {
    let unavailable = || Error { code: "pluginQueryFailed", message: "此 Mac 版本暂不能打开插件窗口" };
    let owner = app.try_state::<Arc<WindowTransfers>>().ok_or_else(unavailable)?.inner().clone();
    if crate::macos_host::visible_invocation(app) != Some(id) { return Err(Error::stale()); }
    let runtime = app.state::<Arc<MacApplications>>().runtime.clone();
    let root = app.path().app_data_dir().map_err(|_| Error::unavailable())?;
    let worker = owner.clone();
    let response = tauri::async_runtime::spawn_blocking(move || worker.prepare(&runtime, &root, id, ticket))
        .await.map_err(|_| unavailable())?.ok_or_else(unavailable)?;
    let token = response.window_transfer_token.clone().ok_or_else(unavailable)?;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(TRANSFER_LIFETIME).await;
        owner.discard(&token);
    });
    Ok(response)
}

#[tauri::command]
pub(crate) async fn commit_plugin_window_transfer(window: WebviewWindow, transfer_token: String) -> Result<(), Error> {
    require_main(&window).map_err(|_| Error::caller())?;
    let app = window.app_handle();
    let id = crate::macos_host::visible_invocation(app).ok_or_else(Error::stale)?;
    let owner = app.try_state::<Arc<WindowTransfers>>().ok_or_else(Error::stale)?.inner().clone();
    tauri::async_runtime::spawn_blocking(move || owner.commit(id, &transfer_token))
        .await.map_err(|_| Error::unavailable())?.then_some(()).ok_or_else(Error::stale)
}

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
    image_id: Option<String>,
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    #[serde(default)]
    selection_gesture: bool,
    #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
    stable_command_target: Option<crate::macos_host::command_hotkeys::Entry>,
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
pub(crate) async fn open_plugin_panel_actions(window: WebviewWindow, session_epoch: String, source: String, ticket: String) -> Result<(), Error> {
    #[cfg(feature="macos-plugin-local-qa")]
    if crate::local_launcher_smoke::active() { println!("{{\"menuStage\":\"ipcReceived\"}}"); }
    require_main(&window).map_err(|_| Error::caller())?;
    let epoch = number(&session_epoch)?;
    let app = window.app_handle();
    let invocation = crate::macos_host::visible_invocation(app).ok_or_else(Error::stale)?;
    let uuid = ticket.len() == 36 && ticket.bytes().enumerate().all(|(i, b)| {
        if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_digit() || (b'a'..=b'f').contains(&b) }
    });
    if !uuid || !matches!(source.as_str(), "hostInput" | "content") { return Err(Error::stale()); }
    let owner = app.try_state::<Presenter>().ok_or_else(not_ready)?.inner().clone();
    let host = app.clone();
    let (send, receive) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let admitted = crate::macos_host::visible_invocation(&host) == Some(invocation) && owner.ready()
            && owner.open_actions(epoch, &source, &ticket);
        let _ = send.send(admitted);
    }).map_err(|_| Error::unavailable())?;
    receive.await.unwrap_or(false).then_some(()).ok_or_else(Error::stale)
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
    if !runtime.available() || !panel_ready(app) {
        return Err(not_ready());
    }
    let root = app
        .path()
        .app_data_dir()
        .map_err(|_| Error::unavailable())?;
    let owner = app.try_state::<Presenter>().map(|p| p.inner().clone());
    let app = app.clone();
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
        #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
        let ticket = {
            let mut ticket=ticket;
            if let Some(entry)=input.stable_command_target {
                let host=app.clone();
                let original=entry.clone();
                if input.image_id.is_some() || input.selection_gesture ||
                    !ticket.bind_hotkey(&entry,move ||crate::macos_host::command_hotkeys::entry_for(&host,id).as_ref()==Some(&original)) {
                    return Err(Error::stale());
                }
            }
            ticket
        };
        let owner = owner.ok_or_else(not_ready)?;
        if input.image_id.as_ref().is_some_and(|image| !ticket.accepts_images() || app.state::<crate::macos_launcher_image_session::Images>()
            .confirmed(&input.invocation_id,image).is_none()) { return Err(Error::stale()); }
        #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
        let selection_delivery = if input.selection_gesture {
            if input.image_id.is_some() || !input.argument.is_empty() {return Err(Error::stale());}
            let revision=ticket.translation_revision().ok_or_else(Error::stale)?;
            Some(crate::macos_host::selection_hotkey::claim(&app,id,revision).ok_or_else(Error::stale)?)
        } else {None};
        let identity = owner.open(ticket).ok_or_else(not_ready)?;
        #[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
        let identity = {
            let mut identity = identity;
            if let Some(deliver)=selection_delivery {
                let session=number(&identity.session_epoch)?;
                identity.selection_text=deliver(&app);
                if identity.selection_text.is_none() || !owner.current(session) {owner.close(session); return Err(Error::stale());}
            }
            identity
        };
        if let Some(image_id) = input.image_id {
            let session = number(&identity.session_epoch)?;
            let image = app.state::<crate::macos_launcher_image_session::Images>().confirmed(&input.invocation_id, &image_id);
            let attached = image.and_then(|snapshot| owner.image_target(session)?.replace(Some(snapshot)));
            if attached.is_none() { owner.close(session); return Err(Error::stale()); }
        }
        Ok(identity)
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
        if !owner.ready() || !owner.current(session) {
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


use crate::public_plugins::panel_keys::{HostKeyEnqueueInput, PluginPanelHostKey};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Bounds {
    pub x: f64, pub y: f64, pub width: f64, pub height: f64,
}

impl Bounds {
    fn clamped(self, width: u32, height: u32) -> Option<Self> {
        if width == 0 || height == 0 || ![self.x, self.y, self.width, self.height].iter().all(|n| n.is_finite())
            || self.width <= 0.0 || self.height <= 0.0 { return None; }
        let x = self.x.clamp(0.0, f64::from(width - 1));
        let y = self.y.clamp(0.0, f64::from(height - 1));
        Some(Self { x, y, width: self.width.clamp(1.0, f64::from(width) - x),
            height: self.height.clamp(1.0, f64::from(height) - y) })
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
pub(crate) struct SetBounds { session_epoch: String, bounds: Bounds }

#[tauri::command]
pub(crate) fn set_plugin_panel_bounds(window: WebviewWindow, input: SetBounds) -> Result<(), Error> {
    require_main(&window).map_err(|_| Error::caller())?;
    let session = number(&input.session_epoch)?;
    let owner = window.try_state::<Presenter>().ok_or_else(not_ready)?;
    let size = window.inner_size().map_err(|_| not_ready())?;
    let bounds = input.bounds.clamped(size.width, size.height).ok_or_else(Error::stale)?;
    let scale = window.scale_factor().map_err(|_|not_ready())?;
    if !scale.is_finite() || scale<=0.0 {return Err(Error::stale());}
    let bounds=Bounds{x:bounds.x/scale, y:bounds.y/scale, width:bounds.width/scale, height:bounds.height/scale};
    owner.bounds(session, bounds).then_some(()).ok_or_else(Error::stale)
}

#[derive(serde::Deserialize)]
#[serde(rename_all="camelCase", deny_unknown_fields)]
pub(crate) struct Key {
    session_epoch: String, client_sequence: String,
    declaration: crate::manifest::PanelHostKeyDeclaration, key: PluginPanelHostKey,
    ctrl_key: bool, meta_key: bool, shift_key: bool, alt_key: bool,
}

#[derive(serde::Serialize)]
#[serde(tag="outcome", rename_all="camelCase", rename_all_fields="camelCase")]
pub(crate) enum KeyOutcome {
    Enqueued { route_sequence: String }, DroppedQueueFull, Noop, ProtocolViolation,
}

#[tauri::command]
pub(crate) fn plugin_panel_host_key_enqueue(window: WebviewWindow, input: Key) -> Result<KeyOutcome, Error> {
    require_main(&window).map_err(|_| Error::caller())?;
    let session = number(&input.session_epoch)?;
    let key = HostKeyEnqueueInput {
        client_sequence: number(&input.client_sequence)?, declaration: input.declaration, key: input.key,
        ctrl_key: input.ctrl_key, meta_key: input.meta_key, shift_key: input.shift_key, alt_key: input.alt_key,
    };
    if !key.valid_chord() { return Ok(KeyOutcome::ProtocolViolation); }
    Ok(window.try_state::<Presenter>().filter(|owner| owner.ready()).map_or(KeyOutcome::Noop, |owner| owner.key(session, key)))
}

#[tauri::command]
pub(crate) fn plugin_panel_focus_host_input_ack(window: WebviewWindow, session_epoch: String,
    focus_request_id: String, focused: bool) -> Result<(), Error> {
    require_main(&window).map_err(|_| Error::caller())?;
    if let (Some(owner), Ok(session), Ok(request)) = (window.try_state::<Presenter>(), number(&session_epoch), number(&focus_request_id)) {
        owner.focus_ack(session, request, focused);
    }
    Ok(())
}
