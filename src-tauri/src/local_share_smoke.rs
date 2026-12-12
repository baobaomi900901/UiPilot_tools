//! Two offline packages exercise the installed CEF SDK and the visible receiver picker.
use super::{enter, evaluate, input, stage, wait};
use crate::public_plugins::panel_native_macos::cef_launcher::{
    share_state, smoke_painted, smoke_share_action,
};
use serde_json::json;
use std::io::{Cursor, Write};
use tauri::{AppHandle, WebviewWindow};
use zip::{write::SimpleFileOptions, ZipWriter};

const SOURCE: &str = "com.uipilot.qa.share-source";
const RECEIVER: &str = "com.uipilot.qa.share-receiver";
const HTML: &[u8] = br#"<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Share QA</title><link rel="stylesheet" href="./panel.css"></head>
<body><main><h1>Share QA</h1><p id="result"></p></main><script src="./panel.js"></script></body></html>"#;
const CSS: &[u8] = b"html { background: var(--uipilot-color-background); color: var(--uipilot-color-text); font-family: var(--uipilot-font-family); }";
const RUNTIME: &[u8] =
    include_bytes!("../../examples/public-plugins/com.uipilot.demo-panel/package/dist/runtime.js");
const SOURCE_JS: &[u8] = br#"const panel = window.uipilotPluginPanel
const result = document.querySelector('#result')
panel.share.onSource(() => ({ type: 'text/plain', text: result.textContent }))
panel.onUpdate(update => { result.textContent = update.data.echo })"#;
const TARGET_JS: &[u8] = br#"const panel = window.uipilotPluginPanel
const result = document.querySelector('#result')
panel.share.onReceive(event => {
  if (event.receiverId !== 'preview' || event.payload.type !== 'text/plain' ||
      event.payload.text !== 'QaShareEdited') return { accepted: false }
  result.textContent = event.payload.text
  return { accepted: true }
})
panel.onUpdate(() => {})"#;

pub(crate) fn selected() -> bool {
    super::active()
        && std::env::var_os("UIPILOT_SHARE_SMOKE").as_deref() == Some(std::ffi::OsStr::new("1"))
}

pub(crate) fn archives() -> Option<Vec<(&'static str, Vec<u8>)>> {
    let mut archives = Vec::new();
    for (plugin, name, script, share) in [
        (
            SOURCE,
            "share-source",
            SOURCE_JS,
            json!({"version":1,"source":true}),
        ),
        (
            RECEIVER,
            "share-receiver",
            TARGET_JS,
            json!({"version":1,"receivers":[
            {"id":"preview","title":"Receive text","commandId":"default","types":["text/plain"],"maxBytes":8192}]}),
        ),
    ] {
        let manifest = json!({"schemaVersion":1,"pluginId":plugin,"version":"1.0.0","apiVersion":1,
            "minimumHostVersion":"0.22.0","supportedPlatforms":["macos"],"name":name,"description":"Offline share acceptance panel",
            "command":{"defaultName":name,"summary":"Open share acceptance panel","activationMode":"submit","outputMode":"panel","inputRequired":false},
            "runtime":{"entry":"dist/runtime.js"},"panel":{"entry":"dist/panel.html"},"permissions":["ui.panel"],"settings":[],"share":share});
        let bytes = serde_json::to_vec(&manifest).ok()?;
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (path, body) in [
            ("plugin.json", bytes.as_slice()),
            ("dist/runtime.js", RUNTIME),
            ("dist/panel.html", HTML),
            ("dist/panel.css", CSS),
            ("dist/panel.js", script),
        ] {
            zip.start_file(
                path,
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )
            .ok()?;
            zip.write_all(body).ok()?;
        }
        archives.push((plugin, zip.finish().ok()?.into_inner()));
    }
    Some(archives)
}
pub(super) fn drive(
    app: &AppHandle,
    main: &WebviewWindow,
    show: impl Fn() -> bool,
) -> Result<(), &'static str> {
    if !show()
        || !input(main, "launcher-query-", "/share-source QaShareEdited")
        || !wait(|| {
            evaluate(main, "return document.querySelector('[role=option][aria-selected=true]')?.textContent.includes('share-source')===true")
        })
        || !enter(main, "launcher-query-")
        || !wait(|| {
            evaluate(
                main,
                "return !!document.querySelector('input[id^=launcher-panel-suffix-]:enabled')",
            )
        })
        || !wait(|| smoke_painted(app, false))
    {
        return Err("shareSourceLauncher");
    }
    let chooser = || {
        evaluate(main, "const row=[...document.querySelectorAll('.plugin-share-receivers [role=option]')].find(r=>r.textContent.includes('share-receiver'));return row?.textContent.includes('share-receiver') && !row.disabled && !document.querySelector('.plugin-share-surface').textContent.includes('QaShareEdited')")
    };
    if !smoke_share_action(app) || !wait(chooser) {
        return Err("shareSourceMenu");
    }
    stage("shareSourceMenu");
    if !evaluate(main, "const button=document.querySelector('.plugin-share-toolbar button');if(!button)return false;button.click();return true")
        || !wait(|| share_state(app).is_none() && evaluate(main,"return !document.querySelector('.plugin-share-surface')")) {
        return Err("shareCancel");
    }
    stage("shareCancelAndRetry");
    if !smoke_share_action(app) || !wait(chooser) {
        return Err("shareRetry");
    }
    if std::env::var("UIPILOT_SHARE_TO_TRANSLATION_SMOKE").as_deref() == Ok("1") {
        if !evaluate(main, r#"
            const item = [...document.querySelectorAll('.plugin-share-receivers [role=option]')]
                .find(b=>b.querySelector('[data-result-icon-kind=translate]') && b.querySelector('.result-title')?.textContent==='/translate');
            if (!item || item.disabled) return false;
            item.click(); return true;
        "#) || !translation_open(main) || share_state(app).is_some() {
            return Err("sharePluginToTranslation");
        }
        stage("sharePluginToTranslation");
        return Ok(());
    }
    select_plugin_receiver(app, main)
}

pub(super) fn translation_open(main: &WebviewWindow) -> bool {
    wait(|| evaluate(main, r#"
        return !document.querySelector('.plugin-share-surface') && !!document.querySelector('.mac-language-translate')
            && document.querySelector('textarea[aria-label=翻译原文]')?.value==='QaShareEdited'
            && document.querySelector('input[aria-label=翻译命令输入]')?.value==='';
    "#))
}

pub(super) fn select_plugin_receiver(app: &AppHandle, main: &WebviewWindow) -> Result<(), &'static str> {
    if !evaluate(main, r#"
        const receiver = [...document.querySelectorAll('.plugin-share-receivers [role=option]')]
            .find(b=>b.textContent.includes('share-receiver'));
        if (!receiver || receiver.disabled) return false;
        receiver.click(); return true;
    "#) {
        return Err("shareReceiverSelection");
    }
    if !wait(|| {
        share_state(app).is_some_and(|state| state["phase"] == "accepted"
            && state["target"]["pluginId"] == RECEIVER)
        && smoke_painted(app,false)
        && evaluate(main, "return !document.querySelector('.plugin-share-surface') && !!document.querySelector('input[id^=launcher-panel-suffix-]:enabled')")
    }) {
        let phase = share_state(app).and_then(|v| v["phase"].as_str().map(str::to_owned));
        println!("{{\"shareReceiverPhase\":{}}}", json!(phase));
        crate::public_plugins::panel_native_macos::cef_launcher::smoke_paint_state(app, false);
        return Err("shareReceiverReceipt");
    }
    stage("shareExactTextReceived");
    Ok(())
}
