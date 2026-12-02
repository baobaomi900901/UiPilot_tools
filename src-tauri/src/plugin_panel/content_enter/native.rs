use super::{PanelSessionIdentity, PluginPanelController, Receipt};
use std::{
    sync::{mpsc, Arc},
    time::Duration,
};
use tauri::Manager;
use webview2_com::{
    take_pwstr, CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR,
    DevToolsProtocolEventReceivedEventHandler,
};
use windows::core::PWSTR;

const WORLD: &str = "UiPilot installed panel content enter";
const BINDING: &str = "__uiPilotContentEnter";
const TIMEOUT: Duration = Duration::from_secs(2);

fn method(view: &tauri::Webview, name: &'static str, args: serde_json::Value) -> Result<(), ()> {
    let (tx, rx) = mpsc::sync_channel(1);
    view.with_webview(move |platform| {
        let completion = tx.clone();
        let done =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |status, _| {
                let _ = completion.send(status.map_err(|_| ()));
                Ok(())
            }));
        let name = CoTaskMemPWSTR::from(name);
        let args = CoTaskMemPWSTR::from(args.to_string().as_str());
        let result = unsafe {
            platform.controller().CoreWebView2().and_then(|web| {
                web.CallDevToolsProtocolMethod(
                    *name.as_ref().as_pcwstr(),
                    *args.as_ref().as_pcwstr(),
                    &done,
                )
            })
        };
        if result.is_err() {
            let _ = tx.send(Err(()));
        }
    })
    .map_err(|_| ())?;
    rx.recv_timeout(TIMEOUT).map_err(|_| ())?
}

pub(in crate::plugin_panel) fn install(
    view: &tauri::Webview,
    controller: Arc<PluginPanelController>,
    identity: &PanelSessionIdentity,
    url: &tauri::Url,
) -> Result<(), ()> {
    let identity = identity.clone();
    let app = view.app_handle().clone();
    let (tx, rx) = mpsc::sync_channel(1);
    view.with_webview(move |platform| {
        let handler=DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_,args|{
            let Some(args)=args else {return Ok(())};
            let mut text=PWSTR::null();
            unsafe {args.ParameterObjectAsJson(&mut text)?};
            let json=take_pwstr(text);
            let Ok(event)=serde_json::from_str::<serde_json::Value>(&json) else {return Ok(())};
            if event["name"].as_str()!=Some(BINDING){return Ok(())}
            let Some(payload)=event["payload"].as_str().filter(|p|p.len()<=1024) else {return Ok(())};
            let Ok(receipt)=serde_json::from_str::<Receipt>(payload) else {return Ok(())};
            if controller.record_content_enter(&identity,&receipt) {
                let data=serde_json::json!([identity.session_epoch.to_string(),receipt.call,receipt.token]);
                if let Some(reply)=app.get_webview(&identity.content_label) {let _=reply.eval(format!("window.dispatchEvent(new CustomEvent('uipilot-history-content-paste-granted',{{detail:{data}}}))"));}
            }
            Ok(())
        }));
        let name=CoTaskMemPWSTR::from("Runtime.bindingCalled");
        let result=unsafe{platform.controller().CoreWebView2().and_then(|web|
            web.GetDevToolsProtocolEventReceiver(*name.as_ref().as_pcwstr())).and_then(|receiver|{
                let mut token=0;
                receiver.add_DevToolsProtocolEventReceived(&handler,&mut token)
            })};
        let _=tx.send(result.map_err(|_|()));
    }).map_err(|_|())?;
    rx.recv_timeout(TIMEOUT).map_err(|_| ())??;
    method(view, "Runtime.enable", serde_json::json!({}))?;
    method(view, "Page.enable", serde_json::json!({}))?;
    method(
        view,
        "Runtime.addBinding",
        serde_json::json!({"name":BINDING,"executionContextName":WORLD}),
    )?;
    let allowed = serde_json::json!([
        url.as_str(),
        format!("http://uipilot-public-plugin.localhost{}", url.path())
    ]);
    let script = include_str!("../content_enter_isolated.js")
        .replace("__ALLOWED_URLS__", &allowed.to_string());
    method(
        view,
        "Page.addScriptToEvaluateOnNewDocument",
        serde_json::json!({"worldName":WORLD,"source":script}),
    )
}
