//! Optional real-time test of the released Pomodoro UI in a disposable launcher inventory.
use super::{enter, evaluate, input, stage, wait};
use crate::public_plugins::panel_native_macos::cef_launcher::smoke_pomodoro_button;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, WebviewWindow};

static PHASE: Mutex<String> = Mutex::new(String::new());
static AUDIO: AtomicU8 = AtomicU8::new(0);

pub(crate) fn selected() -> bool {
    super::active() && matches!(std::env::var("UIPILOT_POMODORO_SMOKE").as_deref(), Ok("1" | "quick"))
}
pub(crate) fn observe_timer(reply: Option<&str>) {
    let value = reply.and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
    if let Some(phase) = value.as_ref().and_then(|v| v.pointer("/data/phase")?.as_str()) {
        *PHASE.lock().unwrap() = phase.to_owned();
    }
}
pub(crate) fn audio_event(event: &'static str) {
    if selected() {
        println!("{}", serde_json::json!({"pomodoroAudio":event}));
    }
}
pub(crate) fn observe_audio(started: bool) {
    if selected() {
        if started { AUDIO.store(1, Ordering::Release); }
        else { let _ = AUDIO.compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire); }
    }
}
pub(super) fn drive(app: &AppHandle, main: &WebviewWindow, show: impl Fn() -> bool) -> Result<(), &'static str> {
    let quick = std::env::var("UIPILOT_POMODORO_SMOKE").as_deref() == Ok("quick");
    let locked_at_start = super::session_locked();
    println!("{}", serde_json::json!({"pomodoroStart":{"locked":locked_at_start,"quick":quick}}));
    if !show() || !input(main, "launcher-query-", "/pomodoro QaPomodoro")
        || !wait(|| evaluate(main,"return document.querySelector('[role=option][aria-selected=true]')?.textContent.toLowerCase().includes('pomodoro')===true"))
        || !enter(main, "launcher-query-") { return Err("pomodoroLauncher"); }
    let phase = |expected: &str| PHASE.lock().unwrap().as_str() == expected;
    if !wait(|| phase("idle") && crate::public_plugins::panel_native_macos::cef_launcher::smoke_painted(app,true)) { return Err("pomodoroWindow"); }
    for (button, expected) in [("start","running"), ("pause","paused"), ("reset","idle"), (if quick { "shortStart" } else { "start" },"running")] {
        // The host has answered the prior click before the plugin's render microtask re-enables buttons.
        // Retry disabled controls, but never send a second click after the requested phase arrives.
        if !wait(|| {
            if phase(expected) { return true; }
            smoke_pomodoro_button(button);
            false
        }) { return Err("pomodoroControl"); }
        stage(expected);
    }
    stage(if quick { "pomodoroWaitingThreeSeconds" } else { "pomodoroWaitingTenMinutes" });
    let messages = app.state::<Arc<crate::macos_messages::Messages>>();
    let deadline = Instant::now() + Duration::from_secs(if quick { 18 } else { 630 });
    while !(phase("fired") && messages.smoke_has_pomodoro_message() && AUDIO.load(Ordering::Acquire) == 1) {
        if Instant::now() >= deadline {
            println!("{}", serde_json::json!({"pomodoroTimeout":{"phase":PHASE.lock().unwrap().as_str(),"message":messages.smoke_has_pomodoro_message(),"nativeAudio":AUDIO.load(Ordering::Acquire),"lockedAtStart":locked_at_start,"lockedAtTimeout":super::session_locked(),"mainFocused":main.is_focused().unwrap_or(false)}}));
            return Err("pomodoroDueMessageAndPlayback");
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    stage("pomodoroMessageAndNativePlayback");
    if super::session_locked() {
        // A locked console cannot grant AppKit key-window focus. Reset through the
        // plugin's own control and verify the independent playback cancellation.
        if !smoke_pomodoro_button("reset") || !wait(|| phase("idle") && AUDIO.load(Ordering::Acquire) == 2) {
            return Err("pomodoroLockedResetStop");
        }
        println!("{}", serde_json::json!({"pomodoroStop":{"locked":true,"trigger":"reset","nativeStopped":true,"focusTested":false}}));
    } else {
        let shown = show();
        let focused = main.is_focused().unwrap_or(false);
        let stopped = wait(|| AUDIO.load(Ordering::Acquire) == 2);
        println!("{}", serde_json::json!({"pomodoroStop":{"locked":super::session_locked(),"trigger":"focus","shown":shown,
            "visible":main.is_visible().unwrap_or(false),"focused":focused,"nativeStopped":stopped}}));
        if !(shown && focused && stopped) { return Err("pomodoroFocusStop"); }
    }
    stage("pomodoroNativePlaybackStopped");
    Ok(())
}
