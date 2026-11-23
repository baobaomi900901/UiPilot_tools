//! Document operations use the active package generation. The underlying timer
//! belongs to the host and survives replacement or closing of a content window.
use super::{alarm_asset::ValidatedAlarmAsset,notifications_macos::Notifications,timers::*};
use serde::Deserialize;
use std::sync::{Arc,OnceLock};

#[derive(Deserialize)]
#[serde(tag="operation",rename_all="camelCase",deny_unknown_fields)]
pub(super) enum TimerCall { GetState,Start {input:Option<PluginTimerStartInput>},Stop,Reset }
impl TimerCall { pub(super) fn mutates(&self)->bool{!matches!(self,Self::GetState)} }

pub(crate) struct Timers {
    engine:Arc<PluginTimerService>,
    messages:Arc<Notifications>,
    pub(super) changed:OnceLock<Box<dyn Fn(&str) + Send + Sync>>,
}
impl Timers {
    pub(crate) fn new(clock:Arc<dyn Clock>,messages:Arc<Notifications>)->Arc<Self>{
        let host=Arc::new(Self{engine:Arc::new(PluginTimerService::new(clock)),messages:messages.clone(),changed:Default::default()});
        let weak=Arc::downgrade(&host);
        let _=messages.timer_retire.set(Box::new(move |plugin,generation|{
            if let (Some(host),Some(key))=(weak.upgrade(),TimerKey::new(plugin,generation,generation)){
                let _=host.engine.cancel_generation(&key);
            }
        }));
        host
    }
    pub(crate) fn native(messages:Arc<Notifications>)->Option<Arc<Self>> {
        let host=Self::new(Arc::new(SystemClock::open()?),messages);
        let weak=Arc::downgrade(&host);
        host.engine.start_worker(Arc::new(move |ticket|{if let Some(h)=weak.upgrade(){h.fire(ticket);}})).ok()?;
        Some(host)
    }
    pub(crate) fn shutdown(&self){let _=self.engine.shutdown();}
    pub(super) fn call(&self,alarm:&ValidatedAlarmAsset,call:TimerCall)->Result<PluginTimerState,&'static str>{
        let id=&alarm.identity;
        let key=TimerKey::new(&id.plugin_id,id.plugin_generation,id.activation_id).ok_or("PermissionDenied")?;
        self.messages.with_generation(&key.plugin_id,key.plugin_generation,|name| {
            match call {
                TimerCall::GetState=>self.engine.get_state(&key),
                TimerCall::Start{input}=>self.engine.start(&key,name,input,self.messages.available(),alarm).result.map(|m|m.state),
                TimerCall::Stop=>self.engine.stop(&key).result.map(|m|m.state),
                TimerCall::Reset=>self.engine.reset(&key).result.map(|m|m.state),
            }.map_err(|e|e.code())
        }).unwrap_or(Err("PermissionDenied"))
    }
    fn fire(&self,ticket:ClaimTicket){
        let key=ticket.key();
        let published=self.messages.with_generation(&key.plugin_id,key.plugin_generation,|name|{
            if !self.engine.admit_claim(&ticket).unwrap_or(false){return None;}
            let event=self.messages.persist(&key.plugin_id,name,&ticket.frozen_completion.completion_message);
            let completion=self.engine.complete_claim(&ticket,event.is_some()).ok().flatten()?;
            if let Some(audio)=completion.audio { let _=self.engine.confirm_audio_without_start(&audio.ticket); }
            Some(event)
        }).flatten();
        if let Some(event)=published {
            if let Some(callback)=self.changed.get(){callback(&key.plugin_id);}
            if let Some(event)=event{self.messages.dispatch(event,&ticket.frozen_completion.plugin_name_snapshot,&ticket.frozen_completion.completion_message);}
        }
    }
    #[cfg(test)]
    pub(super) fn wake_test(&self){while let Ok(Some(ticket))=self.engine.claim_next_due(){self.fire(ticket);}}
}
