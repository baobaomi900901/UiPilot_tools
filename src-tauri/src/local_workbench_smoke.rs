//! Offline reference Window on a temporary inventory. The user-selection path
//! opens and cancels the actual NSOpenPanel; no test injects a selected path.
use super::{enter, evaluate, input, stage, wait};
use crate::manifest::PublicPermission;
use crate::public_plugins::{
    management_macos::ManagementState,
    panel_native_macos::cef_launcher::{smoke_visible_window, smoke_workbench},
};
use std::{
    io::{Cursor, Write},
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, WebviewWindow};
use zip::{write::SimpleFileOptions, ZipWriter};

pub(super) const PLUGIN: &str = "com.uipilot.json-workbench";
pub(crate) fn selected() -> bool {
    super::active() && std::env::var("UIPILOT_WORKBENCH_SMOKE").as_deref() == Ok("1")
}
pub(super) fn archive() -> Option<Vec<u8>> {
    macro_rules! asset {
        ($name:literal) => {
            include_bytes!(concat!(
                "../../examples/public-plugins/com.uipilot.demo-json-workbench/package/",
                $name
            ))
            .as_slice()
        };
    }
    let mut manifest: serde_json::Value = serde_json::from_slice(asset!("plugin.json")).ok()?;
    manifest["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
    let manifest = serde_json::to_vec(&manifest).ok()?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("plugin.json", manifest.as_slice()),
        ("dist/window.html", asset!("dist/window.html")),
        ("dist/window.js", asset!("dist/window.js")),
        ("dist/window.css", asset!("dist/window.css")),
        ("dist/runtime.js", asset!("dist/runtime.js")),
    ] {
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )
        .ok()?;
        zip.write_all(bytes).ok()?;
    }
    Some(zip.finish().ok()?.into_inner())
}
pub(super) fn grant_file(app: &AppHandle, granted: bool) -> Option<()> {
    let root = super::ROOT.get()?;
    if app.path().app_data_dir().ok()?.canonicalize().ok()? != root.canonicalize().ok()? {
        return None;
    }
    app.state::<Arc<ManagementState>>()
        .with(root, |m| {
            let revision = m.list()?.revision;
            m.permission(PLUGIN, PublicPermission::FilesOpenText, granted, &revision)
                .map(|_| ())
        })
        .ok()
}
static RECEIPT: AtomicU8 = AtomicU8::new(0);
pub(crate) fn observe(body: &str, reply: Option<&str>) {
    let Some(call) = body.strip_prefix("storage\n") else {
        return;
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(call) else {
        return;
    };
    if value.pointer("/op/key").and_then(|v| v.as_str()) != Some("qa.workbench")
        || reply != Some(r#"{"data":null}"#)
    {
        return;
    }
    let (receipt, name) = match value.pointer("/op/value").and_then(|v| v.as_str()) {
        Some("actionsAndDenial") => (1, "workbenchOriginalFormatSaveLoadPlusFileDenial"),
        Some("sheetCancelled") => (2, "workbenchReopenedDraftAndCancelledSystemSheet"),
        _ => (3, "workbenchFailed"),
    };
    stage(name);
    RECEIPT.store(receipt, Ordering::Release);
}
pub(super) fn drive(
    app: &AppHandle,
    main: &WebviewWindow,
    show: impl Fn() -> bool,
) -> Result<(), &'static str> {
    let mut previous = 0;
    for (index, case) in ["actions", "import"].into_iter().enumerate() {
        if !show()
            || !input(main, "launcher-query-", "/json-workbench")
            || !wait(|| {
                evaluate(main,"return document.querySelector('[role=option][aria-selected=true]')?.textContent?.includes('json-workbench')===true")
            })
            || !enter(main, "launcher-query-")
            || !wait(|| {
                smoke_visible_window(app, previous, false).is_some_and(|(_, _, painted)| painted)
            })
            || !smoke_workbench(app, case)
        {
            return Err("workbenchWindow");
        }
        if case == "import" {
            if !wait(|| smoke_workbench(app, "cancel")) {
                return Err("workbenchSystemOpenPanel");
            }
            stage("workbenchSystemOpenPanelCancelled");
        }
        let end = Instant::now() + Duration::from_secs(40);
        while RECEIPT.load(Ordering::Acquire) != index as u8 + 1 {
            if Instant::now() >= end || RECEIPT.load(Ordering::Acquire) == 3 {
                return Err("workbenchPageReceipt");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if case == "actions" {
            previous = smoke_visible_window(app, previous, true)
                .ok_or("workbenchClose")?
                .0;
            grant_file(app, true).ok_or("workbenchTemporaryGrant")?;
        }
    }
    Ok(())
}
