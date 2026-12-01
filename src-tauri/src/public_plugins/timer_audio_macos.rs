//! One host alarm output. UI events publish desired ownership without waiting
//! for decoding or playback. Only the worker touches the native player.
use super::timers::{AudioTicket, PluginTimerService, TimerAudioCompletion, TimerPostLockEffect};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

pub(super) trait Output: Send + 'static {
    fn start(&mut self, bytes: &[u8]) -> bool;
    fn stop(&mut self);
}
pub(super) struct NativeOutput;
impl Output for NativeOutput {
    fn start(&mut self, bytes: &[u8]) -> bool {
        extern "C" {
            fn uipilot_timer_audio_start(bytes: *const u8, len: usize) -> bool;
        }
        let started = unsafe { uipilot_timer_audio_start(bytes.as_ptr(), bytes.len()) };
        #[cfg(feature="macos-plugin-local-qa")]
        if started { crate::local_launcher_smoke::pomodoro::observe_audio(true); }
        else { crate::local_launcher_smoke::pomodoro::audio_event("nativePlaybackUnavailable"); }
        started
    }
    fn stop(&mut self) {
        extern "C" {
            fn uipilot_timer_audio_stop();
        }
        unsafe { uipilot_timer_audio_stop() }
        #[cfg(feature="macos-plugin-local-qa")]
        crate::local_launcher_smoke::pomodoro::observe_audio(false);
    }
}
#[derive(Default)]
struct State {
    focused: bool,
    terminal: bool,
    desired: Option<TimerAudioCompletion>,
}
pub(super) struct Alarm {
    state: Mutex<State>,
    changed: Condvar,
    worker: Mutex<Option<JoinHandle<()>>>,
    timers: Arc<PluginTimerService>,
}
impl Alarm {
    pub(super) fn new(timers: Arc<PluginTimerService>, out: Box<dyn Output>) -> Option<Arc<Self>> {
        let alarm = Arc::new(Self {
            state: Default::default(),
            changed: Condvar::new(),
            worker: Default::default(),
            timers,
        });
        let own = alarm.clone();
        let worker = std::thread::Builder::new()
            .name("uipilot-mac-alarm".into())
            .spawn(move || own.run(out))
            .ok()?;
        *alarm.worker.lock().ok()? = Some(worker);
        Some(alarm)
    }
    pub(super) fn admit(&self, audio: TimerAudioCompletion) {
        let mut s = self.state.lock().unwrap();
        if s.terminal || s.focused || s.desired.is_some() {
            #[cfg(feature="macos-plugin-local-qa")]
            crate::local_launcher_smoke::pomodoro::audio_event(if s.focused { "suppressedByFocus" } else { "alarmAlreadyOwnedOrClosed" });
            let _ = self.timers.confirm_audio_without_start(&audio.ticket);
        } else {
            s.desired = Some(audio);
            self.changed.notify_one();
        }
    }
    pub(super) fn cancel(&self, effects: Vec<TimerPostLockEffect>) {
        let mut s = self.state.lock().unwrap();
        for TimerPostLockEffect::AudioCancelled(ticket) in effects {
            if s.desired.as_ref().is_some_and(|a| a.ticket == ticket) {
                s.desired = None;
                self.changed.notify_one();
            }
        }
    }
    pub(super) fn focus(&self, focused: bool) {
        let mut s = self.state.lock().unwrap();
        s.focused = focused;
        if focused {
            let _ = self
                .timers
                .with_audio_focus_authority(|a| a.confirm_all_current());
            s.desired = None;
            self.changed.notify_one();
        }
    }
    pub(super) fn shutdown(&self) {
        {
            let mut s = self.state.lock().unwrap();
            s.terminal = true;
            s.desired = None;
            self.changed.notify_one();
        }
        if let Some(worker) = self.worker.lock().unwrap().take() {
            let _ = worker.join();
        }
    }
    fn run(&self, mut out: Box<dyn Output>) {
        let mut playing: Option<AudioTicket> = None;
        loop {
            let mut s = self.state.lock().unwrap();
            while !s.terminal && s.desired.as_ref().map(|a| &a.ticket) == playing.as_ref() {
                s = self.changed.wait(s).unwrap();
            }
            if playing.take().is_some() {
                drop(s);
                out.stop();
                continue;
            }
            if s.terminal {
                return;
            }
            let Some(audio) = s.desired.clone() else {
                continue;
            };
            if !self
                .timers
                .admit_audio_start(&audio.ticket)
                .unwrap_or(false)
            {
                #[cfg(feature="macos-plugin-local-qa")]
                crate::local_launcher_smoke::pomodoro::audio_event("roundNoLongerCurrent");
                s.desired = None;
                continue;
            }
            drop(s);
            if out.start(&audio.alarm.bytes) {
                playing = Some(audio.ticket);
            } else {
                let mut s = self.state.lock().unwrap();
                if s.desired.as_ref().is_some_and(|a| a.ticket == audio.ticket) {
                    s.desired = None;
                }
                let _ = self.timers.confirm_audio_after_play_failure(&audio.ticket);
            }
        }
    }
}
