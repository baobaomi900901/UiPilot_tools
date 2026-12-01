//! Host-owned plugin message history. The disk format and read/unread semantics
//! are shared with Windows. Only the trusted launcher can inspect or clear it.
#[path = "message_center/store.rs"]
mod store;

use serde_json::{json, Value};
use std::{collections::BTreeMap,path::Path,sync::Arc};
use tauri::{Emitter,Manager,WebviewWindow};
use store::{MessageStore,MessageStoreError,PublishInput,MessageSnapshot};

pub(crate) fn present(name:&str,content:&str) {
    extern "C" {fn uipilot_present_plugin_message(name:*const u8,name_len:usize,text:*const u8,text_len:usize);}
    unsafe {uipilot_present_plugin_message(name.as_ptr(),name.len(),content.as_ptr(),content.len());}
}
pub(crate) struct Messages(Option<MessageStore>);
type Result<T> = std::result::Result<T,MessageStoreError>;
impl Messages {
    pub(crate) fn load(root:&Path) -> Self { Self(MessageStore::open_mac(root).ok()) }
    fn store(&self) -> Result<&MessageStore> { self.0.as_ref().ok_or(MessageStoreError::Unavailable) }
    pub(crate) fn available(&self) -> bool { self.store().and_then(MessageStore::summary).is_ok() }
    pub(crate) fn publish(&self, plugin:&str,name:&str,text:&str) -> std::result::Result<Value,()> {
        let out=self.store().and_then(|s|s.publish(PublishInput {plugin_id:plugin.into(),plugin_name_snapshot:name.into(),content:text.into()})).map_err(|_|())?;
        Ok(event(&out.summary.revision,out.summary.unread_count))
    }

    #[cfg(feature = "macos-plugin-local-qa")]
    pub(crate) fn smoke_has_pomodoro_message(&self) -> bool {
        crate::local_launcher_smoke::pomodoro::selected() && self.store()
            .and_then(MessageStore::read_snapshot)
            .is_ok_and(|s| s.messages.iter().filter(|r| r.plugin_id == "com.uipilot.pomodoro" && r.content == "QaPomodoro").count() == 1)
    }
    #[cfg(feature = "macos-plugin-local-qa")]
    pub(crate) fn smoke_has_window_message(&self, argument: &str) -> bool {
        crate::local_launcher_smoke::active() && self.store()
            .and_then(MessageStore::read_snapshot)
            .is_ok_and(|snapshot| snapshot.messages.iter().any(|row| {
                row.plugin_id == "com.uipilot.demo-win"
                    && row.content.strip_prefix(argument).is_some_and(|suffix| suffix.starts_with(' '))
            }))
    }
}
fn event(revision:&str,unread:usize) -> Value { json!({"status":"ready","revision":revision,"unreadCount":unread}) }
fn snapshot(snapshot:MessageSnapshot, icons: &BTreeMap<String,String>) -> Value {
    let records=snapshot.messages.into_iter().map(|record| {
        let icon = icons.get(&record.plugin_id);
        let mut value=serde_json::to_value(record).expect("message fields serialize");
        value["pluginIconUrl"]=json!(icon);
        value
    }).collect::<Vec<_>>();
    json!({"revision":snapshot.revision,"unreadCount":snapshot.unread_count,"messages":records})
}
fn error(e:MessageStoreError) -> Value {
    match e { MessageStoreError::OperationFailed => json!({"code":"MessageOperationFailed","storeStatus":"ready"}),
        _ => json!({"code":"MessageStoreUnavailable","storeStatus":"unavailable"}) }
}
enum Operation { Summary, Read, Open, Clear }
async fn work(window:WebviewWindow, op:Operation) -> std::result::Result<Value,Value> {
    crate::host_capabilities::require_main(&window).map_err(|_|json!("InvalidCaller"))?;
    let app=window.app_handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let messages=app.state::<Arc<Messages>>();
        let store=messages.store().map_err(error)?;
        if matches!(op,Operation::Summary) {
            let summary=store.summary().map_err(error)?;
            return Ok(json!({"revision":summary.revision,"unreadCount":summary.unread_count}));
        }
        let update=match op {
            Operation::Open=>store.open_and_mark_read(), Operation::Clear=>store.clear(), _=>store.read_snapshot()
        };
        match update {
            Ok(data)=>{
                if data.changed { let _=app.emit_to("main","message-center://state-changed",event(&data.revision,data.unread_count)); }
                let icons = (!data.messages.is_empty()).then(|| {
                    let root = app.path().app_data_dir().ok()?;
                    if !root.join("plugin-management-v1").is_dir() {return None;}
                    app.try_state::<Arc<crate::public_plugins::management_macos::ManagementState>>()?
                        .with(&root, |manager| Ok(manager.list()?.plugins.into_iter()
                            .filter_map(|p|p.icon_url.map(|url|(p.plugin_id,url))).collect())).ok()
                }).flatten().unwrap_or_default();
                Ok(snapshot(data,&icons))
            },
            Err(e)=>{
                if matches!(e,MessageStoreError::BecameUnavailable) {
                    let _=app.emit_to("main","message-center://state-changed",json!({"status":"unavailable","error":"MessageStoreUnavailable"}));
                }
                Err(error(e))
            }
        }
    }).await.map_err(|_|error(MessageStoreError::Unavailable))?
}
#[tauri::command]
pub(crate) async fn get_message_summary(window:WebviewWindow)->std::result::Result<Value,Value> { work(window,Operation::Summary).await }
#[tauri::command]
pub(crate) async fn read_message_center(window:WebviewWindow)->std::result::Result<Value,Value> { work(window,Operation::Read).await }
#[tauri::command]
pub(crate) async fn open_message_center(window:WebviewWindow)->std::result::Result<Value,Value> { work(window,Operation::Open).await }
#[tauri::command]
pub(crate) async fn clear_messages(window:WebviewWindow)->std::result::Result<Value,Value> { work(window,Operation::Clear).await }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persistent_messages_open_mark_read_and_clear_exactly_once() {
        let temp=crate::public_plugins::PluginTestDirectory::new();
        let store=Messages::load(temp.root());
        assert!(store.available());
        assert_eq!(store.publish("com.example.synthetic","示例","计时完成🙂"),Ok(event("1",1)));
        assert_eq!(store.store().unwrap().read_snapshot().unwrap().unread_count,1);
        let reopened=Messages::load(temp.root());
        let view=snapshot(reopened.store().unwrap().open_and_mark_read().unwrap(),&BTreeMap::new());
        assert_eq!(view["messages"][0]["content"],"计时完成🙂");
        assert_eq!(view["messages"][0]["pluginIconUrl"],Value::Null);
        let url="uipilot-public-plugin://localhost/__uipilot_icon/installed/com.example.synthetic/4/icon.png";
        let icons=BTreeMap::from([("com.example.synthetic".into(),url.into())]);
        let view=snapshot(reopened.store().unwrap().read_snapshot().unwrap(),&icons);
        assert_eq!(view["messages"][0]["pluginIconUrl"],url);
        assert_eq!(view["revision"],"2");
        assert!(!reopened.store().unwrap().open_and_mark_read().unwrap().changed);
        assert!(reopened.store().unwrap().clear().unwrap().changed);
        assert!(Messages::load(temp.root()).store().unwrap().read_snapshot().unwrap().messages.is_empty());
    }
}
