//! Carbon registers only commands admitted by the signed main-result transport.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcut, Shortcut, ShortcutState};

use crate::public_plugins::management_macos::{ManagementState, RuntimeCommand};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Entry {
    pub(crate) plugin_id: String,
    pub(crate) command_id: String,
    pub(crate) hotkey: String,
    pub(crate) binding_revision: String,
}

#[derive(Default)]
pub(super) struct Registry {
    refresh: AtomicU64,
    active: Mutex<BTreeMap<u32, (Shortcut, Entry)>>,
    held: Mutex<BTreeSet<u32>>,
    failed: Mutex<BTreeMap<u32, Entry>>,
    presented: Mutex<Option<(u64, Entry)>>,
}

fn candidates(app: &AppHandle) -> Vec<(Entry, RuntimeCommand)> {
    if !crate::macos_apps::command_runtime_available(app) { return Vec::new(); }
    let Some(state) = app.try_state::<Arc<ManagementState>>() else { return Vec::new(); };
    let Ok(root) = app.path().app_data_dir() else { return Vec::new(); };
    state.with(&root, |manager| manager.hotkey_candidates()).unwrap_or_default()
}

fn refresh(app: AppHandle) {
    let sequence = app.state::<Registry>().refresh.fetch_add(1, Ordering::AcqRel) + 1;
    tauri::async_runtime::spawn_blocking(move || {
        let desired = candidates(&app).into_iter().filter_map(|(entry, _)| {
            let chord = super::hotkey::chord(&entry.hotkey)?;
            Some((chord.id(), (chord, entry)))
        }).collect::<BTreeMap<_, _>>();
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let registry = handle.state::<Registry>();
            if registry.refresh.load(Ordering::Acquire) != sequence { return; }
            registry.failed.lock().unwrap().clear();
            let Some(native) = handle.try_state::<GlobalShortcut<Wry>>() else {
                registry.failed.lock().unwrap().extend(desired.into_iter().map(|(id, (_, entry))| (id, entry)));
                return;
            };
            // Global-shortcut may dispatch while manipulating its internal state.
            // Never hold our registry lock across a native operation.
            let previous = registry.active.lock().unwrap().clone();
            for (id, (chord, _)) in previous.iter().filter(|(id, _)| !desired.contains_key(id)) {
                if native.unregister(*chord).is_ok() {
                    registry.active.lock().unwrap().remove(id);
                    registry.held.lock().unwrap().remove(id);
                }
            }
            for (id, (chord, entry)) in desired {
                if previous.contains_key(&id) || native.register(chord).is_ok() {
                    registry.active.lock().unwrap().insert(id, (chord, entry));
                } else {
                    registry.failed.lock().unwrap().insert(id, entry);
                }
            }
        });
    });
}

pub(super) fn setup(app: &AppHandle) {
    if !crate::macos_apps::command_runtime_available(app) { return; }
    let handle = app.clone();
    let management = app.state::<Arc<ManagementState>>();
    let lookup = app.clone();
    let _ = management.registered_shortcut.set(Arc::new(move |plugin, command, key, revision| {
        let id = super::hotkey::chord_id(key)?;
        let registry = lookup.state::<Registry>();
        let matches = |binding: &Entry| binding.plugin_id == plugin && binding.command_id == command && binding.binding_revision == revision;
        if registry.active.lock().ok()?.get(&id).is_some_and(|(_, e)| matches(e)) { return Some(true); }
        if registry.failed.lock().ok()?.get(&id).is_some_and(matches) { return Some(false); }
        None
    }));
    let _ = management.hotkeys_changed.set(Arc::new(move || refresh(handle.clone())));
    refresh(app.clone());
}

pub(super) fn handle(app: &AppHandle, shortcut: &Shortcut, event: ShortcutState) -> bool {
    let registry = app.state::<Registry>();
    let id = shortcut.id();
    let Some((_, entry)) = registry.active.lock().unwrap().get(&id).cloned() else { return false };
    if event == ShortcutState::Released {
        registry.held.lock().unwrap().remove(&id);
        return true;
    }
    if !registry.held.lock().unwrap().insert(id) { return true; }
    let recording_epoch = {
        let presentation = app.state::<Mutex<super::Presentation>>();
        let presentation = presentation.lock().unwrap();
        if let Some(owner) = presentation.recording_owner() {
            let _ = app.emit_to("main", "hotkey-recording://current", serde_json::json!({"invocationId":owner.to_string(), "hotkey":entry.hotkey}));
            return true;
        }
        presentation.recording_epoch
    };
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if !candidates(&app).iter().any(|(candidate, _)| candidate == &entry) { return; }
        let presentation = app.state::<Mutex<super::Presentation>>();
        let mut presentation = presentation.lock().unwrap();
        if !can_deliver(&presentation, recording_epoch) { return; }
        if let Some(id) = presentation.request_show() {
            *app.state::<Registry>().presented.lock().unwrap() = Some((id, entry));
            drop(presentation);
            super::schedule_show(&app, id);
        }
    });
    true
}

pub(crate) fn entry_for(app: &AppHandle, id: u64) -> Option<Entry> {
    let state = app.try_state::<Registry>()?;
    let presented = state.presented.lock().ok()?;
    presented.as_ref().filter(|(invocation, _)| *invocation == id).map(|(_, e)| e.clone())
}

#[tauri::command]
pub(crate) async fn resolve_public_plugin_command_entry(window: WebviewWindow, entry: Entry) -> Result<serde_json::Value, &'static str> {
    crate::host_capabilities::require_main(&window).map_err(|_| "untrustedCaller")?;
    let app = window.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let invocation = app.state::<Mutex<super::Presentation>>().lock().unwrap().visible.ok_or("commandUnavailable")?;
        if entry_for(&app, invocation).as_ref() != Some(&entry) { return Err("commandUnavailable"); }
        let command = candidates(&app).into_iter().find(|(candidate, _)| candidate == &entry)
            .map(|(_, command)| command).ok_or("commandUnavailable")?;
        Ok(serde_json::json!({"pluginId":entry.plugin_id, "commandId":entry.command_id,
            "commandLabel": command.name, "inputPlaceholder": command.input_placeholder,
            "inputRequired": command.input_required, "outputMode": "mainResult", "activationMode":command.mode}))
    }).await.map_err(|_| "commandUnavailable")?
}


fn can_deliver(presentation: &super::Presentation, observed_recording_epoch: u64) -> bool {
    presentation.ready && presentation.recording_owner().is_none() &&
        presentation.recording_epoch == observed_recording_epoch
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_recording_interval_invalidates_an_earlier_delayed_lookup() {
        let mut presentation = super::super::Presentation::default();
        presentation.ready = true;
        let id = presentation.request_show().unwrap();
        assert!(presentation.begin_present(id));
        let epoch = presentation.recording_epoch;
        assert!(super::can_deliver(&presentation, epoch));
        assert!(presentation.set_recording(id, true));
        assert!(!super::can_deliver(&presentation, presentation.recording_epoch));
        assert!(presentation.set_recording(id, false));
        assert!(!super::can_deliver(&presentation, epoch));
        assert!(super::can_deliver(&presentation, presentation.recording_epoch));
    }
}
