//! The installed, unmodified Notes package in the launcher's isolated smoke inventory.
use super::{enter, evaluate, input, stage, wait};
use crate::public_plugins::panel_native_macos::cef_launcher::{
    smoke_business_panel_painted, smoke_notes_storage, smoke_painted,
};
use std::{
    io::{Cursor, Read, Write},
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};
use tauri::{AppHandle, WebviewWindow};
use zip::{write::SimpleFileOptions, ZipWriter};

pub(crate) fn selected() -> bool {
    super::active() && std::env::var("UIPILOT_STORAGE_SMOKE").as_deref() == Ok("1")
}

pub(super) fn custom_entry_archive(bytes: &[u8], role: &str) -> Option<Vec<u8>> {
    if std::env::var("UIPILOT_CUSTOM_ENTRY_SMOKE").as_deref() != Ok("1") {
        return Some(bytes.to_vec());
    }
    let mut source = zip::ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let old = format!("dist/{role}.html");
    let folder = "screens/验收 #1%";
    let entry = format!("{folder}/{role}-custom.html");
    for index in 0..source.len() {
        let mut file = source.by_index(index).ok()?;
        if file.is_dir() { continue; }
        let name = file.name().to_owned();
        let mut body = Vec::new();
        file.read_to_end(&mut body).ok()?;
        if name == "plugin.json" {
            let mut manifest: serde_json::Value = serde_json::from_slice(&body).ok()?;
            if manifest[role]["entry"].as_str()? != old { return None; }
            manifest[role]["entry"] = entry.clone().into();
            body = serde_json::to_vec(&manifest).ok()?;
        }
        let dest = if name == old { &entry } else { &name };
        out.start_file(dest, options).ok()?;
        out.write_all(&body).ok()?;
        if let Some(relative) = name.strip_prefix("dist/") {
            if name != old && relative != "runtime.js" {
                out.start_file(format!("{folder}/{relative}"), options).ok()?;
                out.write_all(&body).ok()?;
            }
        }
    }
    stage(if role == "panel" { "customPanelEntryArchive" } else { "customWindowEntryArchive" });
    Some(out.finish().ok()?.into_inner())
}

pub(super) fn notes_archive() -> Option<Vec<u8>> {
    macro_rules! asset {
        ($file:literal) => {
            (
                $file,
                include_bytes!(concat!(
                    "../../examples/public-plugins/com.uipilot.notes/package/",
                    $file
                ))
                .as_slice(),
            )
        };
    }
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        asset!("plugin.json"),
        asset!("dist/runtime.js"),
        asset!("dist/notes-logic.js"),
        asset!("dist/panel.js"),
        asset!("dist/panel.css"),
        asset!("dist/panel.html"),
        asset!("icon.png"),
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

static RECEIPTS: AtomicU8 = AtomicU8::new(0);

pub(crate) fn observe(window: bool, body: &str, reply: Option<&str>) {
    if window {
        if let Some(call) = body.strip_prefix("storage\n") {
            let Ok(call) = serde_json::from_str::<serde_json::Value>(call) else {
                return;
            };
            if call.pointer("/op/key").and_then(|v| v.as_str()) == Some("qa.receipt")
                && reply == Some(r#"{"data":null}"#)
            {
                let passed = call.pointer("/op/value").and_then(|v| v.as_str()) == Some("passed");
                if passed {
                    stage("QaWindowStorageRequestBound");
                }
                RECEIPTS.fetch_or(if passed { 32 } else { 16 }, Ordering::Release);
            }
        }
        return;
    }

    if reply.is_none() {
        return;
    }
    let Some(input) = body.strip_prefix("status\n") else {
        return;
    };
    let Ok(status) = serde_json::from_str::<serde_json::Value>(input) else {
        return;
    };
    let Some(message) = status.pointer("/status/message").and_then(|s| s.as_str()) else {
        return;
    };
    let bit = match message {
        "QaNotesLargeEdit" => 1,
        "QaStoreNearQuota" => 2,
        "QaStoreQuotaRecovery" => 4,
        "QaNotesReopened" => 8,
        "QaStoreFailed" => 16,
        _ => return,
    };
    stage(message);
    RECEIPTS.fetch_or(bit, Ordering::Release);
}

pub(super) fn drive(
    app: &AppHandle,
    main: &WebviewWindow,
    show: impl Fn() -> bool,
) -> Result<(), &'static str> {
    for target in [7, 15, 47] {
        let window = target == 47;
        let (query, name) = if window {
            ("/demo-win StorageQA", "demo-win")
        } else {
            ("/notes", "notes")
        };
        if !show()
            || !input(main, "launcher-query-", query)
            || !wait(|| {
                evaluate(main,&format!("return document.querySelector('[role=option][aria-selected=true]')?.textContent?.toLowerCase().includes('{name}')===true"))
            })
            || !enter(main, "launcher-query-")
            || !wait(|| {
                if window {
                    smoke_painted(app, true)
                } else {
                    smoke_business_panel_painted(app)
                }
            })
            || !smoke_notes_storage(window)
        {
            return Err("storageNotesLauncher");
        }
        let deadline = Instant::now() + Duration::from_secs(90);
        while RECEIPTS.load(Ordering::Acquire) != target {
            if RECEIPTS.load(Ordering::Acquire) & 16 != 0 || Instant::now() >= deadline {
                return Err("notesStorageReceipt");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if !window {
            let invocation = crate::macos_host::visible_invocation(app).ok_or("notesOwner")?;
            crate::macos_host::hide_if_current(app, invocation).map_err(|_| "notesHide")?;
        }
    }
    Ok(())
}
