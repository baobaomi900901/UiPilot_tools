//! Main-launcher image ownership. Only the derived preview crosses the WebView boundary.
use super::macos_launcher_image::{read_paste, ImportError, Snapshot};
use base64::Engine;
use objc2_app_kit::NSPasteboard;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{Manager, WebviewWindow};

#[derive(Default)]
pub(crate) struct Images(Mutex<State>);
#[derive(Default)]
struct State {
    owner: Option<String>,
    sequence: u64,
    image: Option<Snapshot>,
}

impl Images {
    pub(crate) fn reset(&self, owner: Option<u64>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = State {
            owner: owner.map(|id| id.to_string()),
            ..Default::default()
        };
    }

    fn reserve(&self, owner: &str, sequence: u64, clear: bool) -> Result<(), &'static str> {
        let mut state = self.0.lock().map_err(|_| "imageUnavailable")?;
        if state.owner.as_deref() != Some(owner) || sequence <= state.sequence {
            return Err("expiredImage");
        }
        state.sequence = sequence;
        if clear {
            state.image = None;
        }
        Ok(())
    }

    fn finish(&self, owner: &str, sequence: u64, image: Snapshot) -> Result<Preview, &'static str> {
        let mut state = self.0.lock().map_err(|_| "imageUnavailable")?;
        if state.owner.as_deref() != Some(owner) || sequence != state.sequence {
            return Err("expiredImage");
        }
        let preview = Preview {
            id: format!("launcher-image-{owner}-{sequence}"),
            mime_type: "image/png",
            width: image.width,
            height: image.height,
            byte_length: image.original.len(),
            preview_data_url: format!(
                "data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(&image.preview)
            ),
        };
        state.image = Some(image);
        Ok(preview)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    id: String,
    mime_type: &'static str,
    width: u32,
    height: u32,
    byte_length: usize,
    preview_data_url: String,
}

#[tauri::command]
pub(crate) fn get_macos_launcher_clipboard_sequence(
    window: WebviewWindow,
    invocation_id: String,
) -> Result<isize, &'static str> {
    crate::host_capabilities::require_main(&window)?;
    let images = window.state::<Images>();
    let state = images.0.lock().map_err(|_| "imageUnavailable")?;
    if state.owner.as_ref() != Some(&invocation_id) {
        return Err("expiredImage");
    }
    drop(state);
    Ok(NSPasteboard::generalPasteboard().changeCount())
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ImageSource {
    Clipboard { clipboard_sequence: isize },
    Bytes { mime_type: String, bytes: Vec<u8> },
}

#[tauri::command]
pub(crate) async fn import_macos_launcher_image(
    window: WebviewWindow,
    invocation_id: String,
    sequence: u64,
    source: ImageSource,
) -> Result<Preview, &'static str> {
    crate::host_capabilities::require_main(&window)?;
    window
        .state::<Images>()
        .reserve(&invocation_id, sequence, false)?;
    static DECODE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _permit = DECODE.lock().await;
    crate::host_capabilities::require_main(&window)?;
    {
        let images = window.state::<Images>();
        let state = images.0.lock().map_err(|_| "imageUnavailable")?;
        if state.owner.as_ref() != Some(&invocation_id) || state.sequence != sequence {
            return Err("expiredImage");
        }
    }
    let image = tauri::async_runtime::spawn_blocking(move || match source {
        ImageSource::Clipboard { clipboard_sequence } => objc2::rc::autoreleasepool(|_| {
            read_paste(&NSPasteboard::generalPasteboard(), clipboard_sequence)
        }),
        ImageSource::Bytes { mime_type, bytes } => {
            let format = match mime_type.as_str() {
                "image/png" => image::ImageFormat::Png,
                "image/jpeg" => image::ImageFormat::Jpeg,
                "image/bmp" | "image/x-ms-bmp" => image::ImageFormat::Bmp,
                _ => return Err(ImportError::Unsupported),
            };
            super::macos_launcher_image::normalize(&bytes, format)
        }
    })
    .await
    .map_err(|_| "imageUnavailable")?
    .map_err(|err| match err {
        ImportError::Changed => "expiredImage",
        ImportError::TooLarge => "imageTooLarge",
        ImportError::Unsupported => "unsupportedImage",
        ImportError::Invalid => "invalidImage",
    })?;
    crate::host_capabilities::require_main(&window)?;
    window
        .state::<Images>()
        .finish(&invocation_id, sequence, image)
}

#[tauri::command]
pub(crate) async fn list_macos_launcher_image_commands(
    window: WebviewWindow,
    invocation_id: String,
    sequence: u64,
) -> Result<Vec<crate::public_plugins::management_macos::ImageCommand>, &'static str> {
    crate::host_capabilities::require_main(&window)?;
    let current = || {
        let images = window.state::<Images>();
        images.0.lock().is_ok_and(|s| {
            s.owner.as_ref() == Some(&invocation_id) && s.sequence == sequence && s.image.is_some()
        })
    };
    if !current() {
        return Err("expiredImage");
    }
    let manager = window
        .state::<std::sync::Arc<crate::macos_plugin_management::ManagementState>>()
        .inner()
        .clone();
    let root = window
        .path()
        .app_data_dir()
        .map_err(|_| "imageUnavailable")?;
    let rows =
        tauri::async_runtime::spawn_blocking(move || manager.installed_image_commands(&root))
            .await
            .map_err(|_| "imageUnavailable")?
            .map_err(|e| e.code())?;
    if !current() {
        return Err("expiredImage");
    }
    Ok(rows)
}

#[tauri::command]
pub(crate) fn clear_macos_launcher_image(
    window: WebviewWindow,
    invocation_id: String,
    sequence: u64,
) -> Result<(), &'static str> {
    crate::host_capabilities::require_main(&window)?;
    window
        .state::<Images>()
        .reserve(&invocation_id, sequence, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot(pixel: u8) -> Snapshot {
        Snapshot {
            width: 1,
            height: 1,
            original: vec![pixel],
            preview: vec![pixel],
        }
    }

    #[test]
    fn replacement_clear_and_hidden_reject_old_work_and_release_the_original() {
        let images = Images::default();
        images.reset(Some(1));
        images.reserve("1", 1, false).unwrap();
        images.finish("1", 1, snapshot(1)).unwrap();
        images.reserve("1", 2, false).unwrap();
        images.reserve("1", 3, false).unwrap();
        assert!(images.finish("1", 2, snapshot(2)).is_err());
        assert_eq!(
            images.0.lock().unwrap().image.as_ref().unwrap().original,
            [1]
        );
        let display = images.finish("1", 3, snapshot(3)).unwrap();
        assert!(serde_json::to_string(&display).unwrap().len() < 65536);
        images.reserve("1", 4, true).unwrap();
        assert!(images.0.lock().unwrap().image.is_none());
        assert!(images.finish("1", 3, snapshot(3)).is_err());
        images.reserve("1", 5, false).unwrap();
        images.reset(None);
        images.reset(Some(2));
        images.reserve("2", 1, false).unwrap();
        assert!(images.finish("1", 5, snapshot(1)).is_err());
        assert!(images.0.lock().unwrap().image.is_none());
    }
}
