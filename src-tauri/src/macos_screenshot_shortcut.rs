use super::{
    CONFLICT, FAILED, HotkeyError, INVALID, LauncherHotkey, chord, chord_id, with_free_command,
};
use crate::{
    host_capabilities::require_main,
    macos_screenshot_hotkeys::ScreenshotHotkeys,
    settings::{ManagedBuiltinFeature, Settings, SettingsStore},
};
use tauri::{AppHandle, Manager, WebviewWindow, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcut, Shortcut, ShortcutState};

fn conflicts(
    settings: &Settings,
    active_launcher: Option<super::Gesture>,
    shortcut: Shortcut,
) -> bool {
    let id = shortcut.id();
    active_launcher == Some(super::Gesture::Chord(shortcut))
        || std::iter::once(&settings.hotkey)
            .chain(settings.translation_selection_hotkey.iter())
            .chain(settings.builtin_hotkeys.values())
            .any(|saved| chord_id(saved) == Some(id))
}

fn apply(
    app: &AppHandle,
    shortcut: Option<Shortcut>,
    persist: impl FnOnce() -> Result<(), ()>,
) -> Result<(), HotkeyError> {
    let settings = app.state::<SettingsStore>().snapshot();
    let launcher = app.state::<LauncherHotkey>();
    if launcher.stopping.load(std::sync::atomic::Ordering::Acquire) {
        return Err(FAILED);
    }
    let active_launcher = launcher.bindings.lock().map_err(|_| FAILED)?.active;
    if shortcut.is_some_and(|key| conflicts(&settings, active_launcher, key)) {
        return Err(CONFLICT);
    }
    let desired =
        shortcut.filter(|_| settings.builtin_feature_enabled(ManagedBuiltinFeature::Screenshot));
    let native = app.try_state::<GlobalShortcut<Wry>>().ok_or(FAILED)?;
    app.state::<ScreenshotHotkeys>()
        .edit(
            desired,
            &mut |key| native.register(key).map_err(|_| ()),
            &mut |key| native.unregister(key).map_err(|_| ()),
            persist,
        )
        .map_err(|_| FAILED)
}

pub(crate) fn initialize(app: &AppHandle) {
    let saved = app.state::<SettingsStore>().snapshot().screenshot_hotkey;
    let _ = with_free_command(app, saved.as_deref(), || {
        apply(app, saved.as_deref().and_then(chord), || Ok(()))
    });
}

pub(crate) fn status(app: &AppHandle, saved: Option<&str>) -> &'static str {
    let Some(saved) = saved else {
        return "unset";
    };
    let active = app
        .try_state::<ScreenshotHotkeys>()
        .and_then(|keys| chord_id(saved).and_then(|id| keys.candidate(id)));
    if active.is_some() {
        "active"
    } else {
        "unavailable"
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Input {
    hotkey: Option<String>,
}

#[tauri::command]
pub(crate) async fn set_screenshot_hotkey(
    window: WebviewWindow,
    input: Input,
) -> Result<(), HotkeyError> {
    require_main(&window).map_err(|code| HotkeyError { code })?;
    let shortcut = input
        .hotkey
        .as_deref()
        .map(|text| chord(text).ok_or(INVALID))
        .transpose()?;
    let app = window.app_handle().clone();
    let (send, receive) = tokio::sync::oneshot::channel();
    window
        .run_on_main_thread(move || {
            let result = with_free_command(&app, input.hotkey.as_deref(), || {
                apply(&app, shortcut, || {
                    app.state::<SettingsStore>()
                        .set_screenshot_hotkey(input.hotkey.clone())
                        .map_err(|_| ())
                })
            });
            let _ = send.send(result);
        })
        .map_err(|_| FAILED)?;
    receive.await.map_err(|_| FAILED)?
}

pub(crate) fn pressed(app: &AppHandle, shortcut: &Shortcut, event: ShortcutState) -> bool {
    let keys = app.state::<ScreenshotHotkeys>();
    let Some(binding) = keys.candidate(shortcut.id()) else {
        return false;
    };
    if event == ShortcutState::Released {
        keys.release(*shortcut);
    } else if keys.accepts_press(*shortcut)
        && super::recording(app).is_none()
        && app
            .state::<SettingsStore>()
            .snapshot()
            .builtin_feature_enabled(ManagedBuiltinFeature::Screenshot)
    {
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            crate::macos_screenshot::start_from_shortcut(&app, binding).await;
        });
    }
    true
}
