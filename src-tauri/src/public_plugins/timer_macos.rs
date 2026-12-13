//! Document operations use the active package generation. The underlying timer
//! belongs to the host and survives replacement or closing of a content window.
use super::{alarm_asset::ValidatedAlarmAsset, notifications_macos::Notifications, timers::*};
use serde::Deserialize;
use std::sync::{Arc, OnceLock};

#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "camelCase", deny_unknown_fields)]
pub(super) enum TimerCall {
    GetState,
    Start {
        input: Option<PluginTimerStartInput>,
    },
    Stop,
    Reset,
}
impl TimerCall {
    pub(super) fn mutates(&self) -> bool {
        !matches!(self, Self::GetState)
    }
}

pub(crate) struct Timers {
    engine: Arc<PluginTimerService>,
    audio: OnceLock<Arc<super::timer_audio_macos::Alarm>>,
    messages: Arc<Notifications>,
    pub(super) changed: OnceLock<Box<dyn Fn(&str) + Send + Sync>>,
}
impl Timers {
    pub(crate) fn new(clock: Arc<dyn Clock>, messages: Arc<Notifications>) -> Arc<Self> {
        let host = Arc::new(Self {
            audio: Default::default(),
            engine: Arc::new(PluginTimerService::new(clock)),
            messages: messages.clone(),
            changed: Default::default(),
        });
        let weak = Arc::downgrade(&host);
        let _ = messages
            .timer_retire
            .set(Box::new(move |plugin, generation| {
                if let (Some(host), Some(key)) = (
                    weak.upgrade(),
                    TimerKey::new(plugin, generation, generation),
                ) {
                    let _ = host.effects(host.engine.cancel_generation(&key));
                }
            }));
        host
    }
    pub(crate) fn native(messages: Arc<Notifications>) -> Option<Arc<Self>> {
        let host = Self::new(Arc::new(SystemClock::open()?), messages);
        host.audio
            .set(super::timer_audio_macos::Alarm::new(
                host.engine.clone(),
                Box::new(super::timer_audio_macos::NativeOutput),
            )?)
            .ok()?;
        let weak = Arc::downgrade(&host);
        if host
            .engine
            .start_worker(Arc::new(move |ticket| {
                if let Some(h) = weak.upgrade() {
                    h.fire(ticket);
                }
            }))
            .is_err()
        {
            host.shutdown();
            return None;
        }
        Some(host)
    }
    fn effects<T>(&self, op: TimerOperation<T>) -> Result<T, TimerError> {
        if let Some(audio) = self.audio.get() {
            audio.cancel(op.post_lock_effects);
        }
        op.result
    }
    // Called while the matching notification authority serializes new timer calls.
    pub(super) fn blocks_update(&self, notices: &Arc<Notifications>, id: Option<&str>) -> bool {
        !Arc::ptr_eq(&self.messages, notices) || self.engine.blocks_update(id)
    }
    pub(crate) fn focus(&self, focused: bool) {
        if let Some(audio) = self.audio.get() {
            audio.focus(focused);
        }
    }
    #[cfg(test)]
    pub(super) fn attach_output(&self, out: Box<dyn super::timer_audio_macos::Output>) {
        assert!(self
            .audio
            .set(super::timer_audio_macos::Alarm::new(self.engine.clone(), out).unwrap())
            .is_ok());
    }
    pub(crate) fn shutdown(&self) {
        if let Some(audio) = self.audio.get() {
            audio.shutdown();
        }
        let _ = self.engine.shutdown();
    }
    pub(super) fn call(
        &self,
        alarm: &ValidatedAlarmAsset,
        call: TimerCall,
    ) -> Result<PluginTimerState, &'static str> {
        let id = &alarm.identity;
        let key = TimerKey::new(&id.plugin_id, id.plugin_generation, id.activation_id)
            .ok_or("PermissionDenied")?;
        self.messages
            .with_generation(&key.plugin_id, key.plugin_generation, |name| {
                match call {
                    TimerCall::GetState => self.engine.get_state(&key),
                    TimerCall::Start { input } => self
                        .effects(self.engine.start(
                            &key,
                            name,
                            input,
                            self.messages.available(),
                            alarm,
                        ))
                        .map(|m| m.state),
                    TimerCall::Stop => self.effects(self.engine.stop(&key)).map(|m| m.state),
                    TimerCall::Reset => self.effects(self.engine.reset(&key)).map(|m| m.state),
                }
                .map_err(|e| e.code())
            })
            .unwrap_or(Err("PermissionDenied"))
    }
    fn fire(&self, ticket: ClaimTicket) {
        let key = ticket.key();
        let published = self
            .messages
            .with_generation(&key.plugin_id, key.plugin_generation, |name| {
                if !self.engine.admit_claim(&ticket).unwrap_or(false) {
                    return None;
                }
                let event = self.messages.persist(
                    &key.plugin_id,
                    name,
                    &ticket.frozen_completion.completion_message,
                );
                let completion = self
                    .engine
                    .complete_claim(&ticket, event.is_some())
                    .ok()
                    .flatten()?;
                if let Some(audio) = completion.audio {
                    if let Some(driver) = self.audio.get() {
                        driver.admit(audio);
                    } else {
                        let _ = self.engine.confirm_audio_without_start(&audio.ticket);
                    }
                }
                Some(event)
            })
            .flatten();
        if let Some(event) = published {
            if let Some(callback) = self.changed.get() {
                callback(&key.plugin_id);
            }
            if let Some(event) = event {
                self.messages.dispatch(
                    event,
                    &ticket.frozen_completion.plugin_name_snapshot,
                    &ticket.frozen_completion.completion_message,
                );
            }
        }
    }
    #[cfg(test)]
    pub(super) fn wake_test(&self) {
        while let Ok(Some(ticket)) = self.engine.claim_next_due() {
            self.fire(ticket);
        }
    }
}
