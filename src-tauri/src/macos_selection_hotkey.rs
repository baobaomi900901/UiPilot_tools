//! Native selection gestures. Text stays in the host until the installed
//! translation document has mounted under the same inventory authority.
use super::{hotkey, Presentation};
use crate::public_plugins::launcher_runtime_macos::selection;
use crate::settings::SettingsStore;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex,
};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, Wry};
use tauri_plugin_global_shortcut::{GlobalShortcut, Shortcut, ShortcutState};

use crate::public_plugins::management_macos::ManagementEpoch;

struct Pending {
    epoch: ManagementEpoch,
    invocation: u64,
    revision: u64,
    generation: u64,
    gesture: u64,
    expires: Instant,
    label: String,
    text: String,
}
impl Pending {
    fn matches(&self, invocation: u64, revision: u64, generation: u64, now: Instant) -> bool {
        self.invocation == invocation
            && self.revision == revision
            && self.generation == generation
            && now < self.expires
    }
}
#[derive(Default)]
struct State {
    chord: Option<Shortcut>,
    revision: Option<u64>,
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
        Some(k) if s.chord == Some(k) && s.revision.is_some() && selection::ax_trusted() => {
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
        let desired = host
            .state::<SettingsStore>()
            .snapshot()
            .translation_selection_hotkey
            .as_deref()
            .and_then(hotkey::chord);
        let authorized = desired.and_then(|key| {
            if !selection::ax_trusted() {
                return None;
            }
            crate::macos_apps::selection_permission(&host).map(|(revision, _, _)| (key, revision))
        });
        let app = host.clone();
        let _ = host.run_on_main_thread(move || {
            let binding = app.state::<Binding>();
            if binding.reconcile_sequence.load(Ordering::Acquire) != sequence {
                return;
            }
            let mut s = binding.state.lock().unwrap();
            let wanted = authorized.map(|(key, _)| key);
            let revision = authorized.map(|(_, rev)| rev);
            let old = s.chord;
            // Reading settings is not a new gesture. Preserve the outstanding
            // handoff when the effective binding and inventory grant are unchanged.
            if old != wanted || s.revision != revision {
                binding.generation.fetch_add(1, Ordering::AcqRel);
                s.pending = None;
            }
            s.revision = None;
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
            if s.chord == wanted {
                s.revision = authorized.map(|(_, rev)| rev);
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
    let revision = {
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
        let Some(rev) = s.revision else { return true };
        rev
    };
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
        let valid = || binding_current(&app, key, generation, revision);
        let Some((epoch, _)) = valid() else { return };
        let Some(text) = target.read() else { return };
        let Some((current, label)) = valid() else {
            return;
        };
        if !epoch.matches(&current) || Instant::now() >= expires || !target.current() {
            return;
        }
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
            epoch,
            invocation,
            revision,
            generation,
            gesture,
            label,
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

fn binding_current(
    app: &AppHandle,
    key: Shortcut,
    generation: u64,
    revision: u64,
) -> Option<(ManagementEpoch, String)> {
    if !selection::ax_trusted()
        || app
            .state::<SettingsStore>()
            .snapshot()
            .translation_selection_hotkey
            .as_deref()
            .and_then(hotkey::chord)
            != Some(key)
    {
        return None;
    }
    let binding = app.state::<Binding>();
    if binding.generation.load(Ordering::Acquire) != generation {
        return None;
    }
    let s = binding.state.lock().ok()?;
    if s.chord != Some(key) || s.revision != Some(revision) {
        return None;
    }
    drop(s);
    let (current, label, epoch) = crate::macos_apps::selection_permission(app)?;
    (revision == current).then_some((epoch, label))
}

pub(crate) fn label_for(app: &AppHandle, invocation: u64) -> Option<String> {
    let binding = app.try_state::<Binding>()?;
    let s = binding.state.lock().ok()?;
    let p = s.pending.as_ref()?;
    if p.gesture != binding.gesture.load(Ordering::Acquire) {
        return None;
    }
    p.matches(
        invocation,
        s.revision?,
        binding.generation.load(Ordering::Acquire),
        Instant::now(),
    )
    .then(|| p.label.clone())
}

pub(crate) fn claim(
    app: &AppHandle,
    invocation: u64,
    revision: u64,
) -> Option<impl FnOnce(&AppHandle) -> Option<String>> {
    let binding = app.try_state::<Binding>()?;
    let key = binding.state.lock().ok()?.chord?;
    let generation = binding.generation.load(Ordering::Acquire);
    let (epoch, _) = binding_current(app, key, generation, revision)?;
    if super::visible_invocation(app) != Some(invocation) {
        return None;
    }
    let mut s = binding.state.lock().ok()?;
    let gesture = binding.gesture.load(Ordering::Acquire);
    let pending = s.pending.as_ref()?;
    if pending.gesture != gesture {
        return None;
    }
    let expires = pending.expires;
    let text = s.consume(
        &epoch,
        invocation,
        revision,
        binding.generation.load(Ordering::Acquire),
        Instant::now(),
    )?;
    Some(move |app: &AppHandle| {
        let (current, _) = binding_current(app, key, generation, revision)?;
        let binding = app.try_state::<Binding>()?;
        (epoch.matches(&current)
            && expires > Instant::now()
            && binding.gesture.load(Ordering::Acquire) == gesture
            && binding.generation.load(Ordering::Acquire) == generation
            && super::visible_invocation(app) == Some(invocation))
        .then_some(text)
    })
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
    fn consume(
        &mut self,
        epoch: &ManagementEpoch,
        invocation: u64,
        revision: u64,
        generation: u64,
        now: Instant,
    ) -> Option<String> {
        let pending = self.pending.as_ref()?;
        if !pending.epoch.matches(epoch) || !pending.matches(invocation, revision, generation, now)
        {
            return None;
        }
        Some(self.pending.take()?.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_plugins::management_macos::ManagementState;
    #[test]
    fn selection_handoff_is_one_use_scoped_and_expires() {
        let epoch = ManagementState::default().epoch().unwrap();
        let other_epoch = ManagementState::default().epoch().unwrap();
        let expires = Instant::now() + Duration::from_secs(1);
        let mut state = State {
            pending: Some(Pending {
                epoch: epoch.clone(),
                invocation: 7,
                revision: 19,
                generation: 4,
                gesture: 1,
                expires,
                label: "tr".into(),
                text: "选择 🙂".into(),
            }),
            ..Default::default()
        };
        let now = Instant::now();
        assert_eq!(state.consume(&other_epoch, 7, 19, 4, now), None);
        assert_eq!(state.consume(&epoch, 8, 19, 4, now), None);
        assert_eq!(state.consume(&epoch, 7, 20, 4, now), None);
        assert_eq!(state.consume(&epoch, 7, 19, 5, now), None);
        assert_eq!(state.consume(&epoch, 7, 19, 4, expires), None);
        assert_eq!(
            state.consume(&epoch, 7, 19, 4, now).as_deref(),
            Some("选择 🙂")
        );
        assert_eq!(state.consume(&epoch, 7, 19, 4, now), None);
    }
}
