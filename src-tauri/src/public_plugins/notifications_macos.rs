//! One process-local delayed queue. Delivery rechecks the generation under the
//! same lock used for revoke, including tickets already claimed by the worker.
use super::{delayed_messages::{DelayedMessageRegistration,DelayedMessageScheduleError,DelayedMessageScheduler,ScheduledPluginMessage},request_contract::PluginRequestContext};
use crate::macos_messages::Messages;
use serde_json::Value;
use std::{collections::BTreeMap,sync::{Arc,Mutex},time::Instant};
#[derive(Default)]
struct NotificationState {
    allowed: BTreeMap<String,(u64,String)>,
    // Keep claimed tickets until delivery too. A worker may have already popped
    // the last queued item without persisting its notification yet.
    scheduled: BTreeMap<u64, String>,
    update: Option<UpdateScope>,
}
enum UpdateScope { Application, Plugin(String) }
impl UpdateScope {
    fn covers(&self, id: &str) -> bool {
        match self { Self::Application => true, Self::Plugin(plugin) => plugin == id }
    }
}

pub(super) struct UpdateHold(Arc<Notifications>);
impl Drop for UpdateHold {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.state.lock() { state.update = None; }
    }
}

pub(crate) struct Notifications {
    pub(super) timer_retire:std::sync::OnceLock<Box<dyn Fn(&str,u64) + Send + Sync>>,
    state:Mutex<NotificationState>,
    scheduler:Arc<DelayedMessageScheduler>,
    messages:Arc<Messages>,
    changed:Box<dyn Fn(Value,&str,&str) + Send + Sync>,
}
impl Notifications {
    pub(crate) fn new(messages:Arc<Messages>, changed:impl Fn(Value,&str,&str) + Send + Sync + 'static)->Arc<Self>{
        Arc::new(Self {timer_retire:Default::default(),state:Default::default(),scheduler:Default::default(),messages,changed:Box::new(changed)})
    }
    pub(crate) fn start(self:&Arc<Self>)->bool {
        let weak=Arc::downgrade(self);
        self.scheduler.start(move |message| {if let Some(host)=weak.upgrade(){host.deliver(message);}}).is_ok()
    }
    pub(crate) fn shutdown(&self){self.scheduler.shutdown();}
    pub(super) fn available(&self)->bool{self.messages.available()}
    pub(super) fn hold_for_update(
        self: &Arc<Self>, plugin: Option<&str>, timers: Option<&super::timer_macos::Timers>,
    ) -> Option<UpdateHold> {
        let scope = plugin.map_or(UpdateScope::Application, |id| UpdateScope::Plugin(id.into()));
        let mut state = self.state.lock().ok()?;
        if state.update.is_some() || state.scheduled.values().any(|id| scope.covers(id))
            || timers.is_some_and(|t| t.blocks_update(self, plugin)) {
            return None;
        }
        state.update = Some(scope);
        Some(UpdateHold(self.clone()))
    }
    pub(super) fn with_generation<T>(&self,id:&str,generation:u64,f:impl FnOnce(&str)->T)->Option<T>{
        let state=self.state.lock().ok()?;
        if state.update.as_ref().is_some_and(|s|s.covers(id)) { return None; }
        let (_,name)=state.allowed.get(id).filter(|(g,_)|*g==generation)?;
        Some(f(name))
    }
    pub(super) fn persist(&self,id:&str,name:&str,text:&str)->Option<Value>{self.messages.publish(id,name,text).ok()}
    pub(super) fn dispatch(&self,event:Value,name:&str,text:&str){(self.changed)(event,name,text);}
    pub(super) fn authorize(&self,id:&str,generation:u64,name:&str) {
        if let Ok(mut state)=self.state.lock() {
            state.allowed.insert(id.into(),(generation,name.into()));
        }
    }
    pub(super) fn revoke(&self,id:&str) {
        if let Ok(mut state)=self.state.lock(){
            if let Some((generation,_))=state.allowed.remove(id){
                if let Some(retire)=self.timer_retire.get(){ retire(id,generation); }
            }
            state.scheduled.retain(|_,plugin| plugin!=id);
            let _=self.scheduler.cancel_plugin(id);
        }
    }
    pub(super) fn submit(&self,context:&PluginRequestContext,delay:bool,input:&Value,used:&mut bool)->Result<(),&'static str>{
        let mut state=self.state.lock().map_err(|_|"messageStoreUnavailable")?;
        if state.update.as_ref().is_some_and(|s|s.covers(&context.plugin_id)) { return Err("permissionDenied"); }
        let (_, name)=state.allowed.get(&context.plugin_id).filter(|(g,_)|*g==context.plugin_generation).ok_or("permissionDenied")?;
        let input=input.as_object().filter(|v|v.keys().all(|k|k=="content" || delay && k=="delayMs")).ok_or("invalidNotification")?;
        let content=input.get("content").and_then(Value::as_str).filter(|s|!s.trim().is_empty() && s.chars().count()<=500 && !s.chars().any(char::is_control)).ok_or("invalidNotification")?;
        if delay {
            let ms=input.get("delayMs").and_then(Value::as_u64).ok_or("invalidDelay")?;
            if *used {return Err("alreadyPublished");}
            if !self.messages.available(){return Err("messageStoreUnavailable");}
            let start = Instant::now();
            #[cfg(feature="macos-plugin-local-qa")]
            let stamp = crate::local_window_timing::now();
            let ticket = self.scheduler.schedule(DelayedMessageRegistration{plugin_id:context.plugin_id.clone(),plugin_generation:context.plugin_generation,
                activation_id:context.plugin_generation,plugin_name_snapshot:name.clone(),request_id:context.request_id.clone(),content:content.into(),delay_ms:ms},start)
                .map_err(|e|match e {DelayedMessageScheduleError::InvalidDelay=>"invalidDelay",DelayedMessageScheduleError::LimitExceeded=>"scheduleLimitExceeded",_=>"messageStoreUnavailable"})?;
            state.scheduled.insert(ticket, context.plugin_id.clone());
            #[cfg(feature="macos-plugin-local-qa")]
            if crate::local_window_timing::scheduling(&context.request_id) {
                crate::local_window_timing::at(stamp,"notificationScheduled",serde_json::json!({
                    "request":crate::local_window_timing::number(&context.request_id),"delayMs":ms
                }));
            }
        } else {
            if *used {return Err("alreadyPublished");}
            let event=self.messages.publish(&context.plugin_id,name,content).map_err(|_|"messageStoreUnavailable")?;
            let name=name.clone();
            drop(state);
            (self.changed)(event,&name,content);
        }
        *used=true;
        Ok(())
    }
    fn deliver(&self,message:ScheduledPluginMessage) {
        let Ok(mut state)=self.state.lock() else{return};
        state.scheduled.remove(&message.schedule_id);
        if !self.scheduler.is_current(&message) || !state.allowed.get(&message.plugin_id).is_some_and(|(g,_)| *g==message.plugin_generation){return;}
        let event=self.messages.publish(&message.plugin_id,&message.plugin_name_snapshot,&message.content);
        drop(state);
        if let Ok(event)=event {
            #[cfg(feature="macos-plugin-local-qa")]
            if let Some(start)=message.timing_start {
                crate::local_window_timing::event("notificationDelivered",serde_json::json!({
                    "request":crate::local_window_timing::number(&message.request_id),
                    "delayMs":message.due_at.duration_since(start).as_millis() as u64,
                    "actualMs":start.elapsed().as_millis() as u64
                }));
            }
            (self.changed)(event,&message.plugin_name_snapshot,&message.content);
            #[cfg(feature="macos-plugin-local-qa")]
            if message.timing_start.is_some() {
                crate::local_window_timing::event("notificationDispatched",serde_json::json!({"request":crate::local_window_timing::number(&message.request_id)}));
            }
        }
    }
    #[cfg(test)]
    pub(super) fn deliver_due(&self,now:Instant) {
        while let Ok(Some(message))=self.scheduler.claim_due(now) {self.deliver(message);}
    }
}

#[cfg(all(test,feature="macos-plugin-runtime-acceptance"))]
mod tests {
    use super::*;
    use crate::public_plugins::{
        launcher_runtime_macos::LauncherRuntime,management_macos::ManagementState,manifest::{PublicPlatform,PublicPluginHost},
        package_macos::PanelContent,request_contract::PluginInvocationTheme,PluginTestDirectory,
    };
    use std::time::Duration;
    #[test]
    fn released_demo_window_schedules_once_and_delivers_after_the_command_finishes(){
        let temp=PluginTestDirectory::new();
        let root=temp.root();
        let messages=Arc::new(Messages::load(root));
        let delivered=Arc::new(Mutex::new(Vec::new()));
        let result=delivered.clone();
        let notices=Notifications::new(messages,move |event,name,content|result.lock().unwrap().push((event,name.to_owned(),content.to_owned())));
        let host=Arc::new(ManagementState::default());
        assert!(host.notifications.set(notices.clone()).is_ok());
        let runtime=LauncherRuntime::local_service(host.clone());
        let package=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("examples/public-plugins/com.uipilot.demo-win/package");
        let release=PanelContent::released_fixture(&package,false,&PublicPluginHost{platform:PublicPlatform::Windows,version:[0,22,0],api_version:1}).unwrap();
        host.with(root,|m|{m.seed_candidate_panel(release);Ok(())}).unwrap();
        let run=||runtime.initialize_window(root,&host.epoch().unwrap(),"com.uipilot.demo-win","default",1,"离线示例",PluginInvocationTheme::Light,1);
        assert!(run().is_some());
        assert!(delivered.lock().unwrap().is_empty());
        notices.deliver_due(Instant::now()+Duration::from_secs(11));
        assert_eq!(delivered.lock().unwrap().len(),1);
        assert!(delivered.lock().unwrap()[0].2.starts_with("离线示例 "));
        assert!(run().is_some());
        notices.revoke("com.uipilot.demo-win");
        notices.deliver_due(Instant::now()+Duration::from_secs(11));
        assert_eq!(delivered.lock().unwrap().len(),1);
    }
}

#[cfg(test)]
#[test]
fn message_validation_limits_one_success_per_request_and_revocation_retires_claims(){
    use serde_json::json;
    use std::time::Duration;
    let temp=crate::public_plugins::PluginTestDirectory::new();
    let notices=Notifications::new(Arc::new(Messages::load(temp.root())),|_,_,_|{});
    let ctx=PluginRequestContext{plugin_id:"com.example.test".into(),plugin_generation:1,request_id:"public-request-0000000000000001".into()};
    let mut used=false;
    assert_eq!(notices.submit(&ctx,false,&json!({"content":"ok"}),&mut used),Err("permissionDenied"));
    notices.authorize(&ctx.plugin_id,1,"Example");
    assert_eq!(notices.submit(&ctx,true,&json!({"content":"ok","delayMs":99}),&mut used),Err("invalidDelay"));
    assert_eq!(notices.submit(&ctx,false,&json!({"content":"bad\ntext"}),&mut used),Err("invalidNotification"));
    assert_eq!(notices.submit(&ctx,false,&json!({"content":"已完成"}),&mut used),Ok(()));
    assert_eq!(notices.submit(&ctx,true,&json!({"content":"ok","delayMs":1000}),&mut used),Err("alreadyPublished"));
    let mut second=false;
    notices.submit(&ctx,true,&json!({"content":"later","delayMs":1000}),&mut second).unwrap();
    let claimed=notices.scheduler.claim_due(Instant::now()+Duration::from_secs(10)).unwrap().unwrap();
    notices.revoke(&ctx.plugin_id);
    notices.authorize(&ctx.plugin_id,2,"Example");
    notices.deliver(claimed);
    assert_eq!(notices.messages.publish("com.example.test","示例","next").unwrap()["revision"],"2");
}

#[test]
fn official_macos_scheduled_message_blocks_updates_until_persisted_even_when_claimed() {
    use std::time::Duration;
    let temp = crate::public_plugins::PluginTestDirectory::new();
    let host = Notifications::new(Arc::new(Messages::load(temp.root())), |_, _, _| {});
    let ctx = PluginRequestContext {
        plugin_id: "com.uipilot.pomodoro".into(),
        plugin_generation: 1,
        request_id: "public-request-0000000000000001".into(),
    };
    host.authorize(&ctx.plugin_id, 1, "Timer");
    let schedule = || host.submit(&ctx, true, &serde_json::json!({"content":"Done","delayMs":1000}), &mut false);
    schedule().unwrap();
    assert!(host.hold_for_update(None, None).is_none());
    let ticket = host.scheduler.claim_due(Instant::now()+Duration::from_secs(10)).unwrap().unwrap();
    assert!(host.hold_for_update(Some(&ctx.plugin_id),None).is_none());
    drop(host.hold_for_update(Some("com.uipilot.notes"), None).unwrap());
    host.deliver(ticket);
    let hold = host.hold_for_update(None,None).unwrap();
    assert!(schedule().is_err());
    drop(hold);
    schedule().unwrap();
    host.revoke(&ctx.plugin_id);
    assert!(host.hold_for_update(None,None).is_some());
}
