//! Main-launcher image ownership. Only the derived preview crosses the WebView boundary.
use super::macos_launcher_image::{ImportError, Snapshot};
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{Manager, WebviewWindow};

#[derive(Default)]
pub(crate) struct Images(Mutex<State>);
#[derive(Default)]
struct State {
    owner: Option<String>,
    sequence: u64,
    displayed: Option<(String, Snapshot)>,
    staged: Option<(String, Snapshot)>,
}

impl Images {
    pub(crate) fn reset(&self, owner: Option<u64>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = State {
            owner: owner.map(|id| id.to_string()),
            ..Default::default()
        };
    }

    fn reserve(
        &self,
        owner: &str,
        sequence: u64,
        displayed: Option<&str>,
    ) -> Result<(), &'static str> {
        let mut state = self.0.lock().map_err(|_| "imageUnavailable")?;
        if state.owner.as_deref() != Some(owner) || sequence <= state.sequence {
            return Err("expiredImage");
        }
        if let Some(id) = displayed {
            if state.staged.as_ref().is_some_and(|x| x.0 == id) {
                state.displayed = state.staged.take();
            } else if !state.displayed.as_ref().is_some_and(|x| x.0 == id) {
                return Err("expiredImage");
            }
        } else {
            state.displayed = None;
        }
        state.staged = None;
        state.sequence = sequence;
        Ok(())
    }

    fn confirm(&self, owner: &str, sequence: u64) -> Result<(), &'static str> {
        let mut state = self.0.lock().map_err(|_| "imageUnavailable")?;
        if state.owner.as_deref() != Some(owner) || sequence != state.sequence {
            return Err("expiredImage");
        }
        let id = format!("launcher-image-{owner}-{sequence}");
        if state.staged.as_ref().is_some_and(|x| x.0 == id) {
            state.displayed = state.staged.take();
        }
        if state.displayed.as_ref().is_some_and(|x| x.0 == id) {
            Ok(())
        } else {
            Err("expiredImage")
        }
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
        state.staged = Some((preview.id.clone(), image));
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

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum ImageSource {
    Bytes { mime_type: String, bytes: Vec<u8> },
}

#[tauri::command]
pub(crate) async fn import_macos_launcher_image(
    window: WebviewWindow,
    invocation_id: String,
    sequence: u64,
    source: ImageSource,
    displayed_image_id: Option<String>,
) -> Result<Preview, &'static str> {
    crate::host_capabilities::require_main(&window)?;
    window
        .state::<Images>()
        .reserve(&invocation_id, sequence, displayed_image_id.as_deref())?;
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
    let current = || window.state::<Images>().confirm(&invocation_id, sequence);
    current()?;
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
    current()?;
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
        .reserve(&invocation_id, sequence, None)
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
        images.reserve("1", 1, None).unwrap();
        let a = images.finish("1", 1, snapshot(1)).unwrap();
        images.confirm("1", 1).unwrap();
        images.reserve("1", 2, Some(&a.id)).unwrap();
        let b = images.finish("1", 2, snapshot(2)).unwrap();
        // A later paste failed in WebKit. B's stale preview was never confirmed.
        assert_eq!(
            images
                .0
                .lock()
                .unwrap()
                .displayed
                .as_ref()
                .unwrap()
                .1
                .original,
            [1]
        );
        images.reserve("1", 4, Some(&a.id)).unwrap();
        assert!(images.confirm("1", 2).is_err());
        assert!(images.reserve("1", 5, Some(&b.id)).is_err());
        let d = images.finish("1", 4, snapshot(4)).unwrap();
        // A new import can precede the confirmation IPC for a visible preview.
        images.reserve("1", 5, Some(&d.id)).unwrap();
        assert_eq!(
            images
                .0
                .lock()
                .unwrap()
                .displayed
                .as_ref()
                .unwrap()
                .1
                .original,
            [4]
        );
        images.reserve("1", 6, None).unwrap();
        assert!(images.0.lock().unwrap().displayed.is_none());
        assert!(images.finish("1", 5, snapshot(5)).is_err());
        images.reset(None);
        images.reset(Some(2));
        assert!(images.confirm("1", 6).is_err());
        assert!(images.0.lock().unwrap().staged.is_none());
    }
}
