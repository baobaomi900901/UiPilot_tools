//! Carbon registers only commands admitted by the signed main-result transport.
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcut, Shortcut, ShortcutState};

use crate::public_plugins::management_macos::{Error, ManagementEpoch, ManagementState, RuntimeCommand, Snapshot};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Entry {
    pub(crate) plugin_id: String,
    pub(crate) command_id: String,
    pub(crate) hotkey: String,
    pub(crate) binding_revision: String,
}

#[derive(Default)]
pub(crate) struct Registry {
    // Worker-only operation gate. Neither the UI thread nor shortcut callbacks acquire it.
    operation: Mutex<()>,
    refresh: AtomicU64,
    edit_generation: Mutex<BTreeMap<u32, u64>>,
    editing: Mutex<BTreeSet<u32>>,
    unconfirmed: Mutex<BTreeMap<u32, Shortcut>>,
    active: Mutex<BTreeMap<u32, (Shortcut, Entry)>>,
    held: Mutex<BTreeSet<u32>>,
    failed: Mutex<BTreeMap<u32, Entry>>,
    presented: Mutex<Option<(u64, u64, Entry)>>,
}

use crate::public_plugins::manifest::PublicOutputMode;
fn ready(app:&AppHandle, mode:PublicOutputMode)->bool {
    match mode {
        PublicOutputMode::MainResult=>crate::macos_apps::command_runtime_available(app),
        PublicOutputMode::Panel=>crate::macos_apps::panel_presentation_available(app),
        PublicOutputMode::Window=>crate::macos_apps::window_presentation_available(app),
    }
}
fn candidates(app: &AppHandle) -> Vec<(Entry, RuntimeCommand)> {
    if !crate::macos_apps::command_runtime_available(app) { return Vec::new(); }
    let Some(state) = app.try_state::<Arc<ManagementState>>() else { return Vec::new(); };
    let Ok(root) = app.path().app_data_dir() else { return Vec::new(); };
    state.with(&root, |manager| manager.hotkey_candidates()).unwrap_or_default().into_iter().filter(|(_,c)|ready(app,c.output_mode)).collect()
}

// A host binding has no plugin ID and can never resolve through plugin IPC.
fn language_entries(app: &AppHandle) -> Vec<Entry> {
    use crate::settings::{ManagedBuiltinFeature as Feature, SettingsStore};
    let settings = app.state::<SettingsStore>().snapshot();
    [Feature::Ocr, Feature::Translate].into_iter().filter_map(|feature| {
        if !settings.builtin_feature_enabled(feature.favorite_feature()) { return None; }
        Some(Entry { plugin_id: String::new(), command_id: feature.default_name().into(),
            hotkey: settings.builtin_hotkey(feature)?.into(), binding_revision: String::new() })
    }).collect()
}

pub(crate) fn refresh(app: AppHandle) {
    super::selection_hotkey::refresh(&app);
    let sequence = app
        .state::<Registry>()
        .refresh
        .fetch_add(1, Ordering::AcqRel)
        + 1;
    tauri::async_runtime::spawn_blocking(move || {
        let registry = app.state::<Registry>();
        let _operation = registry.operation.lock().unwrap();
        if registry.refresh.load(Ordering::Acquire) != sequence {
            return;
        }
        let desired = candidates(&app)
            .into_iter()
            .map(|(entry, _)| entry).chain(language_entries(&app))
            .filter_map(|entry| {
                let chord = super::hotkey::chord(&entry.hotkey)?;
                Some((chord.id(), (chord, entry)))
            })
            .collect::<BTreeMap<_, _>>();
        let _ = on_main(&app, move |handle| {
            let registry = handle.state::<Registry>();
            if registry.refresh.load(Ordering::Acquire) != sequence {
                return;
            }
            registry.failed.lock().unwrap().clear();
            let Some(native) = handle.try_state::<GlobalShortcut<Wry>>() else {
                registry
                    .failed
                    .lock()
                    .unwrap()
                    .extend(desired.into_iter().map(|(id, (_, entry))| (id, entry)));
                return;
            };
            // Global-shortcut may dispatch while manipulating its internal state.
            // Never hold our registry lock across a native operation.
            let uncertain = registry.unconfirmed.lock().unwrap().clone();
            // A failed Carbon unregister may already have forgotten its handle.
            // A second unregister alone cannot confirm an effective binding.
            let mut cleanup_failed = BTreeSet::new();
            for (id, chord) in uncertain {
                if native.unregister(chord).is_err() {
                    cleanup_failed.insert(id);
                }
                registry.held.lock().unwrap().remove(&id);
            }
            let previous = registry.active.lock().unwrap().clone();
            for (id, (chord, _)) in previous.iter().filter(|(id, _)| !desired.contains_key(id)) {
                if native.unregister(*chord).is_err() {
                    registry.unconfirmed.lock().unwrap().insert(*id, *chord);
                }
                registry.active.lock().unwrap().remove(id);
                registry.held.lock().unwrap().remove(id);
            }
            for (id, (chord, entry)) in desired {
                let uncertain = registry.unconfirmed.lock().unwrap().contains_key(&id);
                if !cleanup_failed.contains(&id)
                    && ((!uncertain && previous.contains_key(&id))
                        || native.register(chord).is_ok())
                {
                    registry.unconfirmed.lock().unwrap().remove(&id);
                    registry.active.lock().unwrap().insert(id, (chord, entry));
                } else {
                    registry.failed.lock().unwrap().insert(id, entry);
                }
            }
        });
    });
}

fn on_main<T: Send + 'static>(
    app: &AppHandle,
    op: impl FnOnce(&AppHandle) -> T + Send + 'static,
) -> Result<T, Error> {
    let (send, receive) = std::sync::mpsc::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.send(op(&handle));
    })
    .map_err(|_| Error::ShortcutUnavailable)?;
    receive.recv().map_err(|_| Error::ShortcutUncertain)
}

pub(crate) struct Edit<'a> {
    pub(crate) plugin: &'a str,
    pub(crate) command: &'a str,
    pub(crate) key: Option<&'a str>,
    pub(crate) revision: &'a str,
}

pub(crate) fn save(
    app: &AppHandle,
    state: &ManagementState,
    root: &Path,
    epoch: ManagementEpoch,
    edit: Edit<'_>,
) -> Result<Snapshot, Error> {
    app.state::<Registry>().save(
        state,
        root,
        epoch,
        edit,
        |mode| ready(app,mode),
        |key| super::hotkey::command_key_available(app, key),
        |chord, add| {
            on_main(app, move |app| {
                let native = app
                    .try_state::<GlobalShortcut<Wry>>()
                    .ok_or(Error::ShortcutUnavailable)?;
                if add {
                    native.register(chord)
                } else {
                    native.unregister(chord)
                }
                .map_err(|_| Error::ShortcutUnavailable)
            })?
        },
    )
}

impl Registry {
    fn generation(&self, id: u32) -> u64 {
        self.edit_generation
            .lock()
            .unwrap()
            .get(&id)
            .copied()
            .unwrap_or_default()
    }
    pub(crate) fn status(
        &self,
        plugin: &str,
        command: &str,
        key: &str,
        revision: &str,
    ) -> Option<bool> {
        let id = super::hotkey::chord_id(key)?;
        let matches = |e: &Entry| {
            e.plugin_id == plugin && e.command_id == command && e.binding_revision == revision
        };
        if self
            .active
            .lock()
            .ok()?
            .get(&id)
            .is_some_and(|(_, e)| matches(e))
        {
            return Some(true);
        }
        if self.failed.lock().ok()?.get(&id).is_some_and(matches) {
            return Some(false);
        }
        None
    }
    pub(crate) fn save(
        &self,
        state: &ManagementState,
        root: &Path,
        epoch: ManagementEpoch,
        edit: Edit<'_>,
        surface_ready: impl Fn(PublicOutputMode) -> bool,
        free: impl Fn(&str) -> bool,
        mut native: impl FnMut(Shortcut, bool) -> Result<(), Error>,
    ) -> Result<Snapshot, Error> {
        let _operation = self.operation.lock().map_err(|_| Error::Storage)?;
        let Edit {
            plugin,
            command,
            key,
            revision,
        } = edit;
        let validate = || {
            if key.is_some_and(|k| !free(k)) {
                Err(Error::Conflict)
            } else {
                Ok(())
            }
        };
        let (previous, runnable) = state.with_epoch(root, epoch.clone(), |m| {
            validate()?;
            m.shortcut_target(plugin, command, key, revision)
        })?;
        let runtime_live=|| runnable.is_some_and(&surface_ready);
        let persist = |needs_live: bool| {
            state.with_epoch(root, epoch.clone(), |m| {
                validate()?;
                m.commit_shortcut(plugin, command, key.map(str::to_owned), revision, || {
                    state.runtime_epoch_current(&epoch) && (!needs_live || runtime_live())
                })
            })
        };
        if !runtime_live() {
            return persist(false);
        }

        let old_key = previous.hotkey.as_deref().and_then(super::hotkey::chord);
        let new = key.and_then(super::hotkey::chord);
        let old = old_key.filter(|k| {
            self.active
                .lock()
                .unwrap()
                .get(&k.id())
                .is_some_and(|(_, e)| e.plugin_id == plugin && e.command_id == command)
        });
        let touched: BTreeSet<_> = old_key.iter().chain(new.iter()).map(Shortcut::id).collect();
        *self.editing.lock().unwrap() = touched.clone();
        {
            let mut generations = self.edit_generation.lock().unwrap();
            for id in &touched {
                *generations.entry(*id).or_default() += 1;
            }
        }
        let mut added = false;
        let mut removed = false;
        let result = (|| {
            for id in &touched {
                let uncertain = self.unconfirmed.lock().unwrap().get(id).copied();
                if let Some(chord) = uncertain {
                    native(chord, false).map_err(|_| Error::ShortcutUncertain)?;
                    self.held.lock().unwrap().remove(id);
                    removed |= Some(chord) == old_key;
                }
            }
            if let Some(chord) = new.filter(|c| Some(*c) != old) {
                if self.active.lock().unwrap().contains_key(&chord.id()) {
                    return Err(Error::Conflict);
                }
                if let Err(error) = native(chord, true) {
                    if error == Error::ShortcutUncertain {
                        self.unconfirmed.lock().unwrap().insert(chord.id(), chord);
                    }
                    return Err(error);
                }
                self.unconfirmed.lock().unwrap().remove(&chord.id());
                added = true;
            }
            if let Some(chord) = old.filter(|c| Some(*c) != new) {
                self.held.lock().unwrap().remove(&chord.id());
                if native(chord, false).is_err() {
                    if let Some((_, entry)) = self.active.lock().unwrap().remove(&chord.id()) {
                        self.failed.lock().unwrap().insert(chord.id(), entry);
                    }
                    self.unconfirmed.lock().unwrap().insert(chord.id(), chord);
                    return Err(Error::ShortcutUncertain);
                }
                self.active.lock().unwrap().remove(&chord.id());
                removed = true;
            }
            let mut snapshot = persist(true)?;
            if let (Some(chord), Some(key)) = (new, key) {
                let entry = Entry {
                    plugin_id: plugin.into(),
                    command_id: command.into(),
                    hotkey: key.into(),
                    binding_revision: snapshot.authority_revision.clone(),
                };
                self.active
                    .lock()
                    .unwrap()
                    .insert(chord.id(), (chord, entry));
                self.failed.lock().unwrap().remove(&chord.id());
                if let Some(row) = snapshot
                    .plugins
                    .iter_mut()
                    .find(|p| p.plugin_id == plugin)
                    .and_then(|p| p.commands.iter_mut().find(|c| c.id == command))
                {
                    row.hotkey_active = Some(true);
                }
            }
            Ok(snapshot)
        })();
        let mut rollback_failed = false;
        if result.is_err() {
            if let Some(chord) = new.filter(|_| added) {
                self.held.lock().unwrap().remove(&chord.id());
                if native(chord, false).is_err() {
                    self.unconfirmed.lock().unwrap().insert(chord.id(), chord);
                    rollback_failed = true;
                }
            }
            if let Some(chord) = old_key.filter(|_| removed && runtime_live()) {
                // A disable, replacement or another persisted edit may have won while native work ran.
                let inventory = state.with(root, |m| m.hotkey_candidates());
                rollback_failed |= inventory.is_err();
                let desired = inventory.ok().and_then(|items| {
                    items.into_iter().map(|(e, _)| e).find(|e| {
                        e.plugin_id == plugin
                            && e.command_id == command
                            && super::hotkey::chord_id(&e.hotkey) == Some(chord.id())
                    })
                });
                if let Some(entry) = desired {
                    let registration = native(chord, true);
                    if registration.is_ok() {
                        self.unconfirmed.lock().unwrap().remove(&chord.id());
                        self.active
                            .lock()
                            .unwrap()
                            .insert(chord.id(), (chord, entry));
                    } else {
                        if registration == Err(Error::ShortcutUncertain) {
                            self.unconfirmed.lock().unwrap().insert(chord.id(), chord);
                        }
                        self.failed.lock().unwrap().insert(chord.id(), entry);
                        rollback_failed = true;
                    }
                }
            }
        }
        self.editing.lock().unwrap().clear();
        if rollback_failed && !matches!(result, Err(Error::CommitUncertain)) {
            return Err(Error::ShortcutUncertain);
        }
        result
    }
}

pub(super) fn setup(app: &AppHandle) {
    let handle = app.clone();
    let management = app.state::<Arc<ManagementState>>();
    let lookup = app.clone();
    let _ = management.registered_shortcut.set(Arc::new(move |plugin, command, key, revision| {
        lookup.state::<Registry>().status(plugin, command, key, revision)
    }));
    let _ = management.hotkeys_changed.set(Arc::new(move || refresh(handle.clone())));
    refresh(app.clone());
}

pub(super) fn handle(app: &AppHandle, shortcut: &Shortcut, event: ShortcutState) -> bool {
    let registry = app.state::<Registry>();
    let id = shortcut.id();
    let delivery = registry.generation(id);
    let inventory = registry.refresh.load(Ordering::Acquire);
    if registry.editing.lock().unwrap().contains(&id) || registry.unconfirmed.lock().unwrap().contains_key(&id) {
        if event == ShortcutState::Released { registry.held.lock().unwrap().remove(&id); } else { registry.held.lock().unwrap().insert(id); }
        return true;
    }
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
        let current = if entry.plugin_id.is_empty() { language_entries(&app).contains(&entry) }
            else { candidates(&app).iter().any(|(candidate, _)| candidate == &entry) };
        if !current { return; }
        let presentation = app.state::<Mutex<super::Presentation>>();
        let mut presentation = presentation.lock().unwrap();
        if app.state::<Registry>().generation(id) != delivery || app.state::<Registry>().refresh.load(Ordering::Acquire) != inventory || !can_deliver(&presentation, recording_epoch) { return; }
        if let Some(id) = presentation.request_show() {
            app.state::<Registry>().remember_entry(id, delivery, entry);
            drop(presentation);
            super::schedule_show(&app, id);
        }
    });
    true
}

pub(crate) fn entry_for(app: &AppHandle, id: u64) -> Option<Entry> {
    app.try_state::<Registry>()?.presented_entry(id).filter(|entry| !entry.plugin_id.is_empty())
}

pub(super) fn language_entry_for(app: &AppHandle, id: u64) -> Option<String> {
    let entry = app.try_state::<Registry>()?.presented_entry(id)?;
    (entry.plugin_id.is_empty() && language_entries(app).contains(&entry)).then_some(entry.command_id)
}

impl Registry {
    fn remember_entry(&self, invocation: u64, generation: u64, entry: Entry) {
        *self.presented.lock().unwrap() = Some((invocation, generation, entry));
    }

    #[cfg(test)]
    pub(crate) fn present_confirmed_for_test(&self, invocation: u64, key: &str) {
        let id = super::hotkey::chord_id(key).unwrap();
        let entry = self.active.lock().unwrap().get(&id).unwrap().1.clone();
        self.remember_entry(invocation, self.generation(id), entry);
    }

    pub(crate) fn presented_entry(&self, invocation: u64) -> Option<Entry> {
        let (owner, generation, entry) = self.presented.lock().ok()?.clone()?;
        let id = super::hotkey::chord_id(&entry.hotkey)?;
        if owner != invocation || self.editing.lock().ok()?.contains(&id)
            || self.unconfirmed.lock().ok()?.contains_key(&id)
            || !self.active.lock().ok()?.get(&id).is_some_and(|(_, active)| active == &entry)
            || self.generation(id) != generation {
            return None;
        }
        Some(entry)
    }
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
        if app.state::<Mutex<super::Presentation>>().lock().unwrap().visible != Some(invocation)
            || entry_for(&app, invocation).as_ref() != Some(&entry) { return Err("commandUnavailable"); }
        Ok(serde_json::json!({"pluginId":entry.plugin_id, "commandId":entry.command_id,
            "commandLabel": command.name, "inputPlaceholder": command.input_placeholder,
            "inputRequired": command.input_required, "outputMode": command.output_mode, "activationMode":command.mode}))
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
        assert!(presentation.begin_present(id, false));
        let epoch = presentation.recording_epoch;
        assert!(super::can_deliver(&presentation, epoch));
        assert!(presentation.set_recording(id, true));
        assert!(!super::can_deliver(&presentation, presentation.recording_epoch));
        assert!(presentation.set_recording(id, false));
        assert!(!super::can_deliver(&presentation, epoch));
        assert!(super::can_deliver(&presentation, presentation.recording_epoch));
    }
}
