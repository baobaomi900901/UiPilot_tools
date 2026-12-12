//! Main-origin-only management IPC. Never executes installed plugin code.
#[cfg(feature = "macos-plugin-runtime-acceptance")]
pub(crate) mod folder;
use crate::manifest::PublicPermission;
pub(crate) use crate::public_plugins::management_macos::ManagementState;
use crate::{
    host_capabilities::require_main,
    public_plugins::management_macos::{
        ArchiveBatch, Error, Management, ManagementEpoch, Preview, Selection, Snapshot, SourceKind, MAX_ARCHIVE_SELECTION,
    },
};
use block2::RcBlock;
use objc2::{rc::Retained, MainThreadMarker};
use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSWindow};
use objc2_foundation::{NSString, NSURL};
use serde::Deserialize;
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
};
use tauri::{AppHandle, Manager, WebviewWindow};
use tokio::sync::oneshot;
use crate::public_plugins::diagnostics::{copy_report, DiagnosticReport};
#[tauri::command]
pub(crate) async fn get_macos_plugin_diagnostics(window: WebviewWindow, input: String) -> Result<DiagnosticReport, &'static str> {
    work(&window, move |management| management.diagnostic(&input)).await
}
#[tauri::command]
pub(crate) async fn copy_macos_plugin_diagnostics(window: WebviewWindow, input: DiagnosticReport) -> Result<(), &'static str> {
    require_main(&window)?;
    if input.platform != crate::manifest::PublicPlatform::Macos { return Err(FAILED); }
    tauri::async_runtime::spawn_blocking(move || copy_report(&input, |text| {
        crate::clipboard_history::copy_host_text(&text, || true).map(|_| ()).map_err(|_| ())
    })).await.map_err(|_| FAILED)?.map_err(|_| FAILED)
}
const FAILED: &str = "pluginManagementUnavailable";
static DIALOG_ACTIVE: AtomicBool = AtomicBool::new(false);
static DIALOG_GENERATION: AtomicU64 = AtomicU64::new(0);
thread_local! {static PANEL:RefCell<Option<(u64,Arc<()>,Retained<NSOpenPanel>)>>=const {RefCell::new(None)};}
pub(crate) fn dialog_active() -> bool {
    DIALOG_ACTIVE.load(Ordering::Acquire)
}

async fn work<T: Send + 'static>(
    window: &WebviewWindow,
    operation: impl FnOnce(&mut Management) -> Result<T, Error> + Send + 'static,
) -> Result<T, &'static str> {
    state_work(window, move |state, root, epoch| state.with_epoch(root, epoch, operation)).await
}
async fn state_work<T: Send + 'static>(
    window: &WebviewWindow,
    operation: impl FnOnce(&ManagementState, &std::path::Path, ManagementEpoch) -> Result<T, Error> + Send + 'static,
) -> Result<T, &'static str> {
    require_main(window)?;
    let app = window.app_handle();
    let state = app
        .try_state::<Arc<ManagementState>>()
        .ok_or(FAILED)?
        .inner()
        .clone();
    let epoch = state.epoch().map_err(Error::code)?;
    let root = app.path().app_data_dir().map_err(|_| FAILED)?;
    tauri::async_runtime::spawn_blocking(move || {
        operation(&state, &root, epoch).map_err(Error::code)
    })
    .await
    .map_err(|_| FAILED)?
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PrepareInput {
    refresh_target: Option<String>,
    kind: SourceKind,
    expected_revision: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CommitInput {
    token: String,
    expected_revision: String,
    approved_permissions: Vec<PublicPermission>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct TokenInput {
    token: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EnabledInput {
    plugin_id: String,
    enabled: bool,
    expected_revision: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PermissionInput {
    plugin_id: String,
    permission: PublicPermission,
    granted: bool,
    expected_revision: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SettingsInput {
    plugin_id: String,
    updates: BTreeMap<String, Value>,
    expected_revision: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ShortcutChange {
    #[serde(deserialize_with="Option::<String>::deserialize")]
    hotkey: Option<String>
}
#[test]
fn only_an_explicit_null_clears_a_plugin_shortcut() {
    assert!(serde_json::from_str::<ShortcutChange>("{}").is_err());
    assert!(serde_json::from_str::<ShortcutChange>(r#"{"hotkey":null}"#).unwrap().hotkey.is_none());
    assert!(serde_json::from_str::<CommandInput>(r#"{"pluginId":"com.test.notes","commandId":"default","nameOverride":null,"favorite":true,"expectedRevision":"1"}"#).unwrap().shortcut.is_none());
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CommandInput {
    shortcut: Option<ShortcutChange>,
    plugin_id: String,
    command_id: String,
    name_override: Option<String>,
    favorite: bool,
    expected_revision: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SecretStatusInput {
    plugin_id: String,
    key: String,
    expected_revision: String,
}
#[tauri::command]
pub(crate) async fn purge_macos_plugin(window: WebviewWindow, input: RemoveInput) -> Result<Snapshot, &'static str> {
    require_main(&window)?;
    let updates = window.try_state::<Arc<crate::updates::UpdateService>>().map(|s| s.inner().clone());
    state_work(&window, move |state, root, epoch| {
        let result = state.purge(root, epoch, &input.plugin_id, &input.expected_revision);
        if let Some(service) = updates { service.refresh_installed(); }
        result
    }).await
}
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum SecretChange {
    Set { value: String },
    Clear {},
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct SecretChangeInput {
    plugin_id: String,
    key: String,
    expected_revision: String,
    change: SecretChange,
}
#[tauri::command]
pub(crate) async fn change_macos_plugin_secret(window: WebviewWindow, input: SecretChangeInput) -> Result<Snapshot, &'static str> {
    require_main(&window)?;
    let value = match input.change {
        SecretChange::Set { value } => Some(crate::macos_keychain::SecretBytes::new(value.into_bytes())),
        SecretChange::Clear {} => None,
    };
    state_work(&window, move |state, root, epoch| {
        state.change_secret(root, epoch, &input.plugin_id, &input.key, &input.expected_revision, value.as_ref())
    }).await
}
#[tauri::command]
pub(crate) async fn get_macos_plugin_secret_status(
    window: WebviewWindow, input: SecretStatusInput,
) -> Result<bool, &'static str> {
    require_main(&window)?;
    state_work(&window, move |state, root, epoch| {
        state.secret_status(root, epoch, &input.plugin_id, &input.key, &input.expected_revision)
    }).await
}
#[tauri::command]
pub(crate) async fn save_macos_plugin_command(
    window: WebviewWindow,
    input: CommandInput,
) -> Result<Snapshot, &'static str> {
    require_main(&window)?;
    let app=window.app_handle().clone();
    if let Some(change) = input.shortcut {
        return state_work(&window, move |state, root, epoch| {
            use crate::macos_host::command_hotkeys::{save, Edit};
            save(&app, state, root, epoch, Edit { plugin:&input.plugin_id, command:&input.command_id,
                key:change.hotkey.as_deref(), revision:&input.expected_revision })
        }).await;
    }
    work(&window, move |m| {
        m.command_preference(
            &input.plugin_id,
            &input.command_id,
            crate::public_plugins::management_macos::CommandPreference {
                hotkey: None,
                name_override: input.name_override,
                favorite: input.favorite,
            },
            &input.expected_revision,
        )
    })
    .await
}
#[tauri::command]
pub(crate) async fn set_plugin_favorite(
    window: WebviewWindow,
    plugin_id: String,
    command_id: String,
    favorite: bool,
) -> Result<(), &'static str> {
    require_main(&window)?;
    work(&window, move |m| {
        m.favorite(&plugin_id, &command_id, favorite)
    })
    .await
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RemoveInput {
    plugin_id: String,
    expected_revision: String,
}

#[tauri::command]
pub(crate) async fn list_macos_plugins(window: WebviewWindow) -> Result<Snapshot, &'static str> {
    require_main(&window)?;
    work(&window, |m| m.list()).await
}
#[derive(serde::Serialize)]
#[serde(untagged)]
pub(crate) enum InstallSelection { Single(Preview), Batch(ArchiveBatch) }
#[tauri::command]
pub(crate) async fn prepare_macos_plugin_install(
    window: WebviewWindow,
    input: PrepareInput,
) -> Result<Option<InstallSelection>, &'static str> {
    require_main(&window)?;
    let selection = work(&window, move |m| {
        m.reserve_target(input.kind, &input.expected_revision, input.refresh_target)
    })
    .await?;
    let picked = choose(&window, input.kind, selection.clone()).await;
    match picked {
        Ok(sources) => {
            work(&window, move |m| {
                let paths = sources.iter().map(|s| s.path().map_err(|_| Error::InvalidPackage))
                    .collect::<Result<Vec<_>, _>>();
                let result = match paths {
                    Ok(paths) if paths.len() > 1 => m.selected_archives(selection, &paths)
                        .map(|batch| Some(InstallSelection::Batch(batch))),
                    Ok(paths) => m.selected(selection, paths.first().map(|p| p.as_path()))
                        .map(|preview| preview.map(InstallSelection::Single)),
                    Err(error) => { m.selected(selection, None)?; Err(error) }
                };
                drop(sources);
                result
            }).await
        }
        Err(error) => {
            let _ = work(&window, move |m| m.selected(selection, None)).await;
            Err(error)
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct OfficialInput {
    plugin_id: String,
    candidate_id: String,
    switch_source: bool,
    expected_inventory_revision: String,
}

#[tauri::command]
pub(crate) async fn prepare_official_plugin_update(
    window: WebviewWindow,
    input: OfficialInput,
) -> Result<Preview, &'static str> {
    require_main(&window)?;
    let updates = window.try_state::<Arc<crate::updates::UpdateService>>()
        .filter(|service| service.enabled())
        .ok_or(FAILED)?.inner().clone();
    state_work(&window, move |state, root, epoch| {
        // Resolving the cached archive also reads the inventory. Do that before
        // entering the inventory lock, then re-check the captured target inside.
        let archive = updates.official_archive(&input.plugin_id, &input.candidate_id, input.switch_source)
            .map_err(|_| Error::Stale)?;
        if archive.target.id != input.plugin_id || archive.target.bound == input.switch_source {
            return Err(Error::Stale);
        }
        state.with_epoch(root, epoch, |m| m.prepare_official(archive, &input.expected_inventory_revision))
    }).await
}

// Closing the page can retire the caller after the atomic write. Keep the
// original IPC result, but reconcile offers against the durable inventory.
pub(crate) fn reconcile_offers(
    result: Result<Snapshot, Error>,
    refresh: impl FnOnce(),
) -> Result<Snapshot, Error> {
    if matches!(result, Ok(_) | Err(Error::Stale | Error::CommitUncertain)) {
        refresh();
    }
    result
}

#[tauri::command]
pub(crate) async fn commit_macos_plugin_install(
    window: WebviewWindow,
    input: CommitInput,
) -> Result<Snapshot, &'static str> {
    require_main(&window)?;
    let updates = window.try_state::<Arc<crate::updates::UpdateService>>().map(|s| s.inner().clone());
    state_work(&window, move |state, root, epoch| {
        let _commit = crate::updates::commit_guard().map_err(|_| Error::PluginInUse)?;
        let result = state.commit_install(root, epoch, &input.token, &input.expected_revision, input.approved_permissions);
        reconcile_offers(result, || {
            if let Some(service) = updates { service.refresh_installed(); }
        })
    }).await
}
#[tauri::command]
pub(crate) async fn cancel_macos_plugin_install(
    window: WebviewWindow,
    input: TokenInput,
) -> Result<(), &'static str> {
    require_main(&window)?;
    work(&window, move |m| m.cancel(&input.token)).await
}
#[tauri::command]
pub(crate) async fn set_macos_plugin_enabled(
    window: WebviewWindow,
    input: EnabledInput,
) -> Result<Snapshot, &'static str> {
    require_main(&window)?;
    state_work(&window, move |state, root, epoch| {
        state.set_enabled(root, epoch, &input.plugin_id, input.enabled, &input.expected_revision)
    })
    .await
}
#[tauri::command]
pub(crate) async fn set_macos_plugin_permission(
    window: WebviewWindow,
    input: PermissionInput,
) -> Result<Snapshot, &'static str> {
    require_main(&window)?;
    work(&window, move |m| {
        m.permission(
            &input.plugin_id,
            input.permission,
            input.granted,
            &input.expected_revision,
        )
    })
    .await
}
#[tauri::command]
pub(crate) async fn save_macos_plugin_settings(
    window: WebviewWindow,
    input: SettingsInput,
) -> Result<Snapshot, &'static str> {
    require_main(&window)?;
    work(&window, move |m| {
        m.settings(&input.plugin_id, &input.updates, &input.expected_revision)
    })
    .await
}
#[tauri::command]
pub(crate) async fn remove_macos_plugin(
    window: WebviewWindow,
    input: RemoveInput,
) -> Result<Snapshot, &'static str> {
    require_main(&window)?;
    let updates = window.try_state::<Arc<crate::updates::UpdateService>>().map(|s| s.inner().clone());
    state_work(&window, move |state, root, epoch| {
        let result = state.with_epoch(root, epoch, |m| m.remove(&input.plugin_id, &input.expected_revision));
        reconcile_offers(result, || {
            if let Some(service) = updates { service.refresh_installed(); }
        })
    }).await
}

pub(crate) struct PickedSource {
    #[cfg(feature="macos-plugin-runtime-acceptance")]
    pub(crate) picker_identity: Option<crate::clipboard_history::PickerIdentity>,
    url: Retained<NSURL>,
    accessed: bool,
}
impl PickedSource {
    pub(crate) fn path(&self) -> Result<std::path::PathBuf, ()> { self.url.to_file_path().ok_or(()) }
    fn new(url: Retained<NSURL>) -> Self {
        // Public Foundation lifetime pairing. A non-scoped URL may return false;
        // ordinary reads still run and report their real success/failure.
        let accessed = unsafe { url.startAccessingSecurityScopedResource() };
        Self { url, accessed, #[cfg(feature="macos-plugin-runtime-acceptance")] picker_identity:None }
    }
}
impl Drop for PickedSource {
    fn drop(&mut self) {
        if self.accessed {
            unsafe { self.url.stopAccessingSecurityScopedResource() };
        }
    }
}

async fn choose(
    window: &WebviewWindow,
    kind: SourceKind,
    selection: Selection,
) -> Result<Vec<PickedSource>, &'static str> {
    require_main(window)?;
    let state = window.app_handle().state::<Arc<ManagementState>>().inner().clone();
    choose_sources(window, Picker::Plugin(kind), move || state.selection_current(&selection)).await
}
pub(crate) async fn choose_quicklink_icon_file(window: &WebviewWindow, epoch: crate::public_plugins::management_macos::ManagementEpoch) -> Result<Option<PickedSource>, &'static str> {
    require_main(window)?;
    let state = window.app_handle().state::<Arc<ManagementState>>().inner().clone();
    choose_panel(window, Picker::Icon, move || state.runtime_epoch_current(&epoch)).await
}
#[derive(Clone, Copy)]
enum Picker {
    Plugin(SourceKind),
    Icon,
    #[cfg(feature = "macos-plugin-runtime-acceptance")]
    HistoryFolder,
}
impl Picker {
    fn config(self) -> (bool, &'static str, &'static str, &'static str) {
        match self {
            Self::Plugin(SourceKind::Directory) => (true,"选择开发目录","检查插件","请选择包含 plugin.json 的目录。"),
            Self::Plugin(SourceKind::Archive) => (false,"选择插件包","检查插件","可多选 .uipilot-plugin 文件。"),
            Self::Icon => (false,"选择 128×128 PNG 图标","选择图标","选择 128×128 PNG 图片，最大 256 KiB。"),
            #[cfg(feature="macos-plugin-runtime-acceptance")]
            Self::HistoryFolder => (true,"选择文件历史目录","授权此目录","仅在本次 UiPilot 会话中，允许当前插件收集和复制所选目录内的文件引用。复制仍需单独授权。"),
        }
    }
}
async fn choose_panel(window: &WebviewWindow, picker: Picker, current: impl Fn() -> bool + Send + 'static) -> Result<Option<PickedSource>, &'static str> {
    choose_sources(window, picker, current).await.map(|mut sources| sources.pop())
}

async fn choose_sources(window: &WebviewWindow, picker: Picker, current: impl Fn() -> bool + Send + 'static) -> Result<Vec<PickedSource>, &'static str> {
    require_main(window)?;
    let (send, receive) = oneshot::channel();
    let window_copy = window.clone();
    let generation = DIALOG_GENERATION.load(Ordering::Acquire);
    window
        .run_on_main_thread(move || {
            // Recheck the real origin/window immediately before any AppKit effect.
            if require_main(&window_copy).is_err()
                || DIALOG_GENERATION.load(Ordering::Acquire) != generation
                || !current()
            {
                let _ = send.send(Err(FAILED));
                return;
            }
            let Some(mtm) = MainThreadMarker::new() else {
                let _ = send.send(Err(FAILED));
                return;
            };
            if DIALOG_ACTIVE.swap(true, Ordering::AcqRel) {
                let _ = send.send(Err("pluginManagementBusy"));
                return;
            }
            let parent = window_copy
                .ns_window()
                .ok()
                .and_then(|p| unsafe { p.cast::<NSWindow>().as_ref() });
            let Some(parent) = parent else {
                DIALOG_ACTIVE.store(false, Ordering::Release);
                let _ = send.send(Err(FAILED));
                return;
            };
            let panel = NSOpenPanel::openPanel(mtm);
            let (directories,title,prompt,message) = picker.config();
            panel.setCanChooseDirectories(directories);
            panel.setCanChooseFiles(!directories);
            panel.setAllowsMultipleSelection(matches!(picker, Picker::Plugin(SourceKind::Archive)));
            panel.setCanCreateDirectories(false);
            panel.setResolvesAliases(false);
            panel.setTitle(Some(&NSString::from_str(title)));
            panel.setPrompt(Some(&NSString::from_str(prompt)));
            panel.setMessage(Some(&NSString::from_str(message)));
            let owner = Arc::new(());
            PANEL.with_borrow_mut(|p| *p = Some((generation, owner.clone(), panel.clone())));
            let send = RefCell::new(Some(send));
            let completion_app = window_copy.app_handle().clone();
            let done = RcBlock::new(move |response| {
                let current = PANEL.with_borrow_mut(|p| take_owner(p, &owner));
                let result = if let Some((_, _, panel)) = current {
                    DIALOG_ACTIVE.store(false, Ordering::Release);
                    crate::macos_host::after_management_dialog(&completion_app);
                    if response == NSModalResponseCancel {
                        Ok(Vec::new())
                    } else if response == NSModalResponseOK && matches!(picker, Picker::Plugin(SourceKind::Archive)) {
                        let urls = panel.URLs();
                        if urls.count() > MAX_ARCHIVE_SELECTION { Err("tooManyPluginArchives") }
                        else { Ok(urls.iter().map(PickedSource::new).collect()) }
                    } else if response == NSModalResponseOK {
                        panel.URL().map(|url| match picker {
                            // AppKit has already started access for a user-selected directory.
                            #[cfg(feature="macos-plugin-runtime-acceptance")]
                            Picker::HistoryFolder => {
                                let local = url.isFileURL() && url.host().is_none_or(|host| {
                                    let name = host.to_string();
                                    name.is_empty() || name.eq_ignore_ascii_case("localhost")
                                });
                                let picker_identity = local.then(|| url.to_file_path()).flatten()
                                    .and_then(|path|crate::clipboard_history::PickerIdentity::sample(&path));
                                PickedSource {url,accessed:true,picker_identity}
                            },
                            _ => PickedSource::new(url),
                        }).map(|source| vec![source]).ok_or(FAILED)
                    } else {
                        Err(FAILED)
                    }
                } else {
                    Err("pluginManagementStale")
                };
                if let Some(send) = send.borrow_mut().take() {
                    let _ = send.send(result);
                }
            });
            panel.beginSheetModalForWindow_completionHandler(parent, &done);
        })
        .map_err(|_| FAILED)?;
    receive.await.map_err(|_| FAILED)?
}
/// Trusted host close/quit hook: clear pending consent/selection, without loading
/// data. Cancellation belongs to the original panel; late callbacks cannot take
/// a subsequent panel. No installation or filesystem cleanup is performed here.
pub(crate) fn reset(app: &AppHandle) { retire_page(app,true); }
pub(crate) fn hide_page(app: &AppHandle) { retire_page(app,false); }
fn retire_page(app: &AppHandle, shutdown:bool) {
    let generation = DIALOG_GENERATION.fetch_add(1, Ordering::AcqRel);
    if let Some(state) = app.try_state::<Arc<ManagementState>>() {
        if shutdown {state.reset();} else {state.reset_page();}
    }
    let _ = app.run_on_main_thread(move || {
        let panel = PANEL.with_borrow_mut(|p| take_generation(p, generation));
        if let Some((_, _, panel)) = panel {
            DIALOG_ACTIVE.store(false, Ordering::Release);
            unsafe { panel.cancel(None) };
        }
    });
}

fn take_owner<T>(
    slot: &mut Option<(u64, Arc<()>, T)>,
    owner: &Arc<()>,
) -> Option<(u64, Arc<()>, T)> {
    if slot
        .as_ref()
        .is_some_and(|(_, id, _)| Arc::ptr_eq(id, owner))
    {
        slot.take()
    } else {
        None
    }
}
fn take_generation<T>(
    slot: &mut Option<(u64, Arc<()>, T)>,
    generation: u64,
) -> Option<(u64, Arc<()>, T)> {
    if slot.as_ref().is_some_and(|(g, _, _)| *g == generation) {
        slot.take()
    } else {
        None
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ipc_typed_inputs_never_accept_javascript_source_paths_or_extra_fields() {
        assert!(serde_json::from_value::<PrepareInput>(
            serde_json::json!({"kind":"directory","expectedRevision":"0"})
        )
        .is_ok());
        for input in [
            serde_json::json!({"kind":"directory","expectedRevision":"0","path":"/private/user"}),
            serde_json::json!({"kind":"other","expectedRevision":"0"}),
            serde_json::json!({"kind":"archive","expectedRevision":0}),
        ] {
            assert!(serde_json::from_value::<PrepareInput>(input).is_err());
        }
        assert!(serde_json::from_value::<RemoveInput>(
            serde_json::json!({"pluginId":"a.b","expectedRevision":"0","deleteData":true})
        )
        .is_err());
    }
    #[test]
    fn secret_changes_have_distinct_set_and_clear_shapes() {
        use serde_json::json;
        for valid in [json!({"operation":"set","value":"synthetic"}),json!({"operation":"clear"})] {
            assert!(serde_json::from_value::<SecretChange>(valid).is_ok());
        }
        for invalid in [json!({"operation":"clear","value":"synthetic"}),json!({"operation":"set"}),json!({"operation":"set","value":null})] {
            assert!(serde_json::from_value::<SecretChange>(invalid).is_err());
        }
    }
    #[test]
    fn old_completion_and_delayed_reset_never_take_a_new_native_panel() {
        let old = Arc::new(());
        let new = Arc::new(());
        let mut slot = Some((1, new.clone(), "new panel"));
        assert!(take_owner(&mut slot, &old).is_none());
        assert!(take_generation(&mut slot, 0).is_none());
        assert_eq!(slot.as_ref().unwrap().2, "new panel");
        assert_eq!(take_owner(&mut slot, &new).unwrap().2, "new panel");
        assert!(take_owner(&mut slot, &new).is_none());
    }
}

#[test]
fn official_macos_preview_rejects_injected_paths_versions_and_grants() {
    let input = serde_json::json!({
        "pluginId":"com.uipilot.notes", "candidateId":"candidate",
        "switchSource":true,"expectedInventoryRevision":"9007199254740993"
    });
    assert!(serde_json::from_value::<OfficialInput>(input.clone()).is_ok());
    for field in ["url", "path", "signature", "version", "publicKey", "approvedPermissions"] {
        let mut forged = input.clone();
        forged[field] = serde_json::json!("untrusted");
        assert!(serde_json::from_value::<OfficialInput>(forged).is_err());
    }
}
