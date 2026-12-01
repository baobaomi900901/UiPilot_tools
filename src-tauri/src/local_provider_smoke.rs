//! Original released OCR/Translate documents, isolated inventory and intentionally ungranted services.
use super::{enter,evaluate,input,stage,wait};
use crate::public_plugins::panel_native_macos::cef_launcher::{share_state,smoke_business_panel_painted,smoke_provider_dom,smoke_share_action};
use serde_json::Value;
use std::sync::atomic::{AtomicBool,Ordering};
use tauri::{AppHandle,WebviewWindow};

static OCR_DENIED: AtomicBool = AtomicBool::new(false);
static TRANSLATE_DENIED: AtomicBool = AtomicBool::new(false);
static OCR_DOM: AtomicBool = AtomicBool::new(false);
static TRANSLATE_DOM: AtomicBool = AtomicBool::new(false);
pub(crate) fn selected() -> bool {
    super::active() && std::env::var("UIPILOT_PROVIDER_SMOKE").as_deref() == Ok("1")
}
pub(super) const PACKAGES: &[(&str,&[u8])] = &[
    ("com.uipilot.ocr", include_bytes!("../tests/fixtures/launcher-local-qa/com.uipilot.ocr-1.1.0-mac-qa.uipilot-plugin")),
    ("com.uipilot.translate", include_bytes!("../tests/fixtures/launcher-local-qa/com.uipilot.translate-1.5.0-mac-qa.uipilot-plugin")),
];

pub(crate) fn observe(body: &str, reply: Option<&str>) {
    if let Some((op,args)) = body.split_once('\n') {
        if matches!(op,"share.claim"|"share.received"|"share.failed"|"action"|"speech") {
            let result = reply.and_then(|v|serde_json::from_str::<Value>(v).ok());
            let accepted = serde_json::from_str::<Value>(args).ok().and_then(|v|v.get("accepted")?.as_bool());
            println!("{}",serde_json::json!({"providerOperation":op,"hasReply":reply.is_some(),"payloadMatched":result.as_ref().and_then(|v|v.pointer("/payload/text")).is_some_and(|v|v=="QaShareEdited"),"receiverAccepted":accepted}));
        }
    }
    if let Some(action) = body.strip_prefix("action\n") {
        let Some(request) = serde_json::from_str::<Value>(action).ok() else {return};
        let response = reply.and_then(|r| serde_json::from_str::<Value>(r).ok());
        let denial = response.as_ref().and_then(|r|r.pointer("/data/code")).and_then(Value::as_str);
        if request["action"] == "recognize" && denial == Some("ServicePermissionDeniedError") {
            OCR_DENIED.store(true,Ordering::Release);
        }
        if request["action"] == "translate" && request.pointer("/payload/text").and_then(Value::as_str) == Some("QaShareEdited")
            && denial == Some("SERVICE_PERMISSION_DENIED") { TRANSLATE_DENIED.store(true,Ordering::Release); }
    } else if let Some(status) = body.strip_prefix("status\n") {
        let parsed = serde_json::from_str::<Value>(status).ok();
        match parsed.as_ref().and_then(|s|s.pointer("/status/message")).and_then(Value::as_str) {
            Some("QaOcrOriginalErrorVisible") => OCR_DOM.store(true,Ordering::Release),
            Some("QaTranslateOriginalPrefillVisible") => TRANSLATE_DOM.store(true,Ordering::Release),
            _ => (),
        }
    }
}

pub(super) fn drive(app:&AppHandle, main:&WebviewWindow, show:impl Fn()->bool) -> Result<(), &'static str> {
    if !show() || !input(main,"launcher-query-","/ocr")
        || !wait(||evaluate(main,"return document.querySelector('[role=option][aria-selected=true]')?.textContent?.includes('ocr')===true"))
        || !enter(main,"launcher-query-") || !wait(|| smoke_business_panel_painted(app)) { return Err("ocrLauncher"); }
    let invocation = crate::macos_host::visible_invocation(app).ok_or("ocrOwner")?;
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(2,2).write_to(&mut png,image::ImageFormat::Png).map_err(|_|"ocrFixture")?;
    let bytes = serde_json::to_string(&png.into_inner()).map_err(|_|"ocrFixture")?;
    let import = format!("const e=document.querySelector('input[data-panel-epoch]');if(!e)return false;window.__TAURI_INTERNALS__.invoke('import_macos_launcher_image',{{invocationId:'{invocation}',sequence:1,panelEpoch:e.dataset.panelEpoch,source:{{kind:'bytes',mimeType:'image/png',bytes:{bytes}}}}}).catch(()=>{{}});return true");
    if !evaluate(main,&import) || !wait(||OCR_DENIED.load(Ordering::Acquire)) {return Err("ocrActionDenial");}
    if !wait(|| {smoke_provider_dom(false); OCR_DOM.load(Ordering::Acquire)}) { return Err("ocrReadonlyError"); }
    stage("ocrOriginalImageDeniedReadonly");
    crate::macos_host::hide_if_current(app,invocation).map_err(|_|"ocrClose")?;
    if !show() || !input(main,"launcher-query-","/share-source QaShareEdited")
        || !wait(||evaluate(main,"return document.querySelector('[role=option][aria-selected=true]')?.textContent?.includes('share-source')===true"))
        || !enter(main,"launcher-query-") || !wait(||smoke_business_panel_painted(app)) { return Err("providerShareSource"); }
    if !smoke_share_action(app) || !wait(||evaluate(main,"const r=document.querySelector('.plugin-share-receivers [role=option]');return !!r&&!r.disabled&&r.textContent.includes('翻译')"))
        || !evaluate(main,"const r=document.querySelector('.plugin-share-receivers [role=option]');if(!r||r.disabled)return false;r.click();return true") { return Err("providerShareReceiver"); }
    if !wait(||share_state(app).is_some_and(|s|s["phase"]=="accepted" && s["target"]["pluginId"]=="com.uipilot.translate")) { return Err("translateShareReceipt"); }
    if !wait(||TRANSLATE_DENIED.load(Ordering::Acquire)) {return Err("translateActionDenial");}
    if !wait(||smoke_business_panel_painted(app)) {return Err("translatePaint");}
    if !wait(|| {smoke_provider_dom(true); TRANSLATE_DOM.load(Ordering::Acquire)}) { return Err("translatePrefill"); }
    stage("translateOriginalSharePrefillAndDenial");
    Ok(())
}
