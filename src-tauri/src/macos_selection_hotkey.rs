//! Capture one foreground selection for the host-owned translation page.
use super::{hotkey, Presentation};
use crate::public_plugins::launcher_runtime_macos::selection;
use crate::settings::{BuiltinFeature, SettingsStore};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcut, Shortcut, ShortcutState};


struct Pending {
    invocation: u64,
    generation: u64,
    gesture: u64,
    expires: Instant,
    text: String,
}
impl Pending {
    fn matches(&self, invocation: u64, generation: u64, now: Instant) -> bool {
        self.invocation == invocation
            && self.generation == generation
            && now < self.expires
    }
}
#[derive(Default)]
struct State {
    chord: Option<Shortcut>,
    unavailable: bool,
    held: bool,
    pending: Option<Pending>,
}
#[derive(Default)]
pub(super) struct Binding {
    generation: AtomicU64,
    reconcile_sequence: AtomicU64,
    gesture: AtomicU64,
    state: Mutex<State>,
}

pub(super) fn status(app: &AppHandle, hotkey: Option<String>) -> hotkey::SelectionSettings {
    let binding = app.state::<Binding>();
    let s = binding.state.lock().unwrap();
    let status = match hotkey.as_deref().and_then(hotkey::chord) {
        None => "unset",
        Some(k) if s.chord == Some(k) && selection::ax_trusted() => {
            "active"
        }
        Some(_) if s.unavailable => "unavailable",
        _ => "suspended",
    };
    hotkey::SelectionSettings { hotkey, status }
}

pub(super) fn refresh(app: &AppHandle) {
    if let Some(binding) = app.try_state::<Binding>() {
        binding.generation.fetch_add(1, Ordering::AcqRel);
    }
    drop(reconcile(app));
}

pub(super) fn reconcile(app: &AppHandle) -> Option<tokio::sync::oneshot::Receiver<()>> {
    let binding = app.try_state::<Binding>()?;
    #[cfg(feature="macos-plugin-local-qa")]
    if crate::local_launcher_smoke::active() {
        return None;
    }
    let (done, wait) = tokio::sync::oneshot::channel();
    let sequence = binding.reconcile_sequence.fetch_add(1, Ordering::AcqRel) + 1;
    let host = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let settings = host.state::<SettingsStore>().snapshot();
        let wanted = settings.translation_selection_hotkey.as_deref().and_then(hotkey::chord)
            .filter(|_| settings.builtin_feature_enabled(BuiltinFeature::Translate) && selection::ax_trusted());
        let app = host.clone();
        let _ = host.run_on_main_thread(move || {
            let binding = app.state::<Binding>();
            if binding.reconcile_sequence.load(Ordering::Acquire) != sequence {
                return;
            }
            let mut s = binding.state.lock().unwrap();
            let old = s.chord;
            // Reading settings is not a new gesture. Preserve the outstanding
            // handoff when the effective binding are unchanged.
            if old != wanted {
                binding.generation.fetch_add(1, Ordering::AcqRel);
                s.pending = None;
            }
            s.unavailable = false;
            if old != wanted {
                s.chord = None;
                s.held = false;
                drop(s);
                let Some(native) = app.try_state::<GlobalShortcut<Wry>>() else {
                    return;
                };
                if let Some(key) = old {
                    let _ = native.unregister(key);
                }
                let installed = wanted.filter(|key| native.register(*key).is_ok());
                s = binding.state.lock().unwrap();
                s.chord = installed;
                s.unavailable = wanted != installed;
            }
            let _ = done.send(());
        });
    });
    Some(wait)
}

pub(super) fn pressed(app: &AppHandle, key: &Shortcut, event: ShortcutState) -> bool {
    let Some(binding) = app.try_state::<Binding>() else {
        return false;
    };
    let generation = binding.generation.load(Ordering::Acquire);
    {
        let mut s = binding.state.lock().unwrap();
        if s.chord.as_ref() != Some(key) {
            return false;
        }
        if event == ShortcutState::Released {
            s.held = false;
            return true;
        }
        if s.held {
            return true;
        }
        s.held = true;
    }
    let presentation = app.state::<Mutex<Presentation>>();
    let p = presentation.lock().unwrap();
    if !p.ready || p.quitting || p.recording_owner().is_some() {
        return true;
    }
    let start = (p.invocation, p.recording_epoch);
    let gesture = binding.gesture.fetch_add(1, Ordering::AcqRel) + 1;
    let expires = Instant::now() + Duration::from_secs(10);
    drop(p);
    // Bind the application, window and element at the gesture, before any
    // asynchronous handoff or change of frontmost application.
    let Some(target) = selection::bind_foreground() else {
        return true;
    };
    let app = app.clone();
    let key = *key;
    tauri::async_runtime::spawn_blocking(move || {
        let valid = || binding_current(&app, key, generation);
        if !valid() { return; }
        let Some(text) = target.read() else { return };
        if !valid() || Instant::now() >= expires || !target.current() { return; }
        let binding = app.state::<Binding>();
        let presentation = app.state::<Mutex<Presentation>>();
        let mut p = presentation.lock().unwrap();
        if binding.gesture.load(Ordering::Acquire) != gesture
            || binding.generation.load(Ordering::Acquire) != generation
            || (p.invocation, p.recording_epoch) != start
            || p.recording_owner().is_some()
        {
            return;
        }
        let Some(invocation) = p.request_show() else {
            return;
        };
        binding.state.lock().unwrap().pending = Some(Pending {
            invocation,
            generation,
            gesture,
            text,
            expires,
        });
        drop(p);
        super::schedule_show(&app, invocation);
        let cleanup = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            discard(&cleanup, invocation);
        });
    });
    true
}

fn binding_current(app: &AppHandle, key: Shortcut, generation: u64) -> bool {
    let settings = app.state::<SettingsStore>().snapshot();
    let binding = app.state::<Binding>();
    settings.builtin_feature_enabled(BuiltinFeature::Translate) && selection::ax_trusted()
        && settings.translation_selection_hotkey.as_deref().and_then(hotkey::chord) == Some(key)
        && binding.generation.load(Ordering::Acquire) == generation
        && binding.state.lock().is_ok_and(|s| s.chord == Some(key))
}

pub(super) fn pending_for(app: &AppHandle, invocation: u64) -> bool {
    app.try_state::<Binding>().is_some_and(|binding| binding.state.lock().is_ok_and(|state| {
        state.pending.as_ref().is_some_and(|pending| pending.matches(invocation,
            binding.generation.load(Ordering::Acquire), Instant::now()))
    }))
}

// Tauri events can have global listeners. Only the trusted main document may consume the text.
#[tauri::command]
pub(crate) fn mac_builtin_take_selection(window: tauri::WebviewWindow, invocation_id: String) -> Result<String, &'static str> {
    crate::host_capabilities::require_main(&window)?;
    let app = window.app_handle();
    let id = invocation_id.parse::<u64>().map_err(|_| "expiredRequest")?;
    if super::visible_invocation(app) != Some(id) { return Err("expiredRequest"); }
    take_for(app, id).ok_or("expiredRequest")
}

fn take_for(app: &AppHandle, invocation: u64) -> Option<String> {
    let binding = app.try_state::<Binding>()?;
    let key = binding.state.lock().ok()?.chord?;
    let generation = binding.generation.load(Ordering::Acquire);
    if !binding_current(app, key, generation) { return None; }
    let mut state = binding.state.lock().ok()?;
    let pending = state.pending.as_ref()?;
    if pending.gesture != binding.gesture.load(Ordering::Acquire) { return None; }
    state.consume(invocation, binding.generation.load(Ordering::Acquire), Instant::now())
}

pub(super) fn discard(app: &AppHandle, id: u64) {
    if let Some(binding) = app.try_state::<Binding>() {
        let mut s = binding.state.lock().unwrap();
        if s.pending.as_ref().is_some_and(|p| p.invocation == id) {
            s.pending = None;
        }
    }
}

impl State {
    fn consume(&mut self, invocation: u64, generation: u64, now: Instant) -> Option<String> {
        if !self.pending.as_ref()?.matches(invocation, generation, now) { return None; }
        Some(self.pending.take()?.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_handoff_is_one_use_scoped_and_expires() {
        let expires = Instant::now() + Duration::from_secs(1);
        let mut state = State {
            pending: Some(Pending {
                invocation: 7,
                generation: 4,
                gesture: 1,
                expires,
                text: "选择 🙂".into(),
            }),
            ..Default::default()
        };
        let now = Instant::now();
        assert_eq!(state.consume(8, 4, now), None);
        assert_eq!(state.consume(7, 5, now), None);
        assert_eq!(state.consume(7, 4, expires), None);
        assert_eq!(
            state.consume(7, 4, now).as_deref(),
            Some("选择 🙂")
        );
        assert_eq!(state.consume(7, 4, now), None);
    }
}
