//! A native directory selection stays in the host. The original settings detail acknowledges
//! its opaque receipt before the directory becomes a plugin-specific session grant.
use super::{choose_panel, require_main, Error, ManagementEpoch, ManagementState, Picker, FAILED};
use crate::clipboard_history::{macos_owner::FolderRequest, FileScope};
use crate::manifest::PublicPermission;
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};
use tauri::{Manager, WebviewWindow};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Input {
    plugin_id: String,
    expected_revision: String,
    effect: Effect,
}
#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
enum Effect {
    Status {},
    Choose {},
    Confirm { receipt: String },
    Discard { receipt: String },
    Revoke {},
}
#[derive(Serialize, PartialEq, Debug)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Reply {
    Active,
    Inactive,
    Unavailable,
    Selected { receipt: String },
    Cancelled,
}

#[derive(Clone)]
struct Owner {
    plugin: String,
    revision: String,
    epoch: ManagementEpoch,
}
struct Pending {
    owner: Owner,
    receipt: String,
    request: FolderRequest,
    selected: Option<Arc<FileScope>>,
}
#[derive(Default)]
pub(crate) struct Receipts(Mutex<Option<Pending>>);
impl Receipts {
    pub(crate) fn retire(&self, epoch: &ManagementEpoch) {
        if let Ok(mut p) = self.0.lock() {
            if p.as_ref().is_some_and(|p| p.owner.epoch.matches(epoch)) {
                p.take();
            }
        }
    }
    fn abandon(&self, receipt: &str) {
        if let Ok(mut p) = self.0.lock() {
            if p.as_ref().is_some_and(|p| p.receipt == receipt) {
                p.take();
            }
        }
    }
    fn reserve(&self, owner: &Owner, request: FolderRequest) -> Result<String, Error> {
        let mut bytes = [0u8; 16];
        if unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
            return Err(Error::Storage);
        }
        let receipt = bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        *self.0.lock().map_err(|_| Error::Storage)? = Some(Pending {
            owner: owner.clone(),
            request,
            receipt: receipt.clone(),
            selected: None,
        });
        Ok(receipt)
    }
    fn matches(p: &Pending, owner: &Owner, receipt: &str) -> bool {
        p.receipt == receipt
            && p.owner.plugin == owner.plugin
            && p.owner.revision == owner.revision
            && p.owner.epoch.matches(&owner.epoch)
    }
    fn discard(&self, owner: &Owner, receipt: &str) -> Result<Reply, Error> {
        let mut slot = self.0.lock().map_err(|_| Error::Storage)?;
        if !slot
            .as_ref()
            .is_some_and(|p| Self::matches(p, owner, receipt))
        {
            return Err(Error::Stale);
        }
        slot.take();
        Ok(Reply::Cancelled)
    }
    fn prepare(&self, owner: &Owner, receipt: &str, scope: Arc<FileScope>) -> Result<Reply, Error> {
        let mut pending = self.0.lock().map_err(|_| Error::Storage)?;
        let p = pending
            .as_mut()
            .filter(|p| Self::matches(p, owner, receipt) && p.selected.is_none())
            .ok_or(Error::Stale)?;
        p.selected = Some(scope);
        Ok(Reply::Selected {
            receipt: receipt.into(),
        })
    }
    fn confirm(
        &self,
        owner: &Owner,
        receipt: &str,
        admit: impl FnOnce(&mut dyn FnMut()) -> bool,
    ) -> Result<Reply, Error> {
        let mut slot = self.0.lock().map_err(|_| Error::Storage)?;
        if !slot
            .as_ref()
            .is_some_and(|p| Self::matches(p, owner, receipt) && p.selected.is_some())
        {
            return Err(Error::Stale);
        }
        let pending = slot.take().ok_or(Error::Stale)?;
        drop(slot);
        pending
            .request
            .complete_if(pending.selected, admit)
            .then_some(Reply::Active)
            .ok_or(Error::Stale)
    }
}
fn available(state: &ManagementState) -> bool {
    state
        .panel_runtime
        .get()
        .and_then(std::sync::Weak::upgrade)
        .is_some_and(|r| r.available())
}
fn admitted<T>(
    state: &ManagementState,
    root: &Path,
    owner: &Owner,
    ready: impl FnOnce() -> bool,
    action: impl FnOnce(&crate::clipboard_history::macos_owner::HistoryOwner) -> Result<T, Error>,
) -> Result<T, Error> {
    state.with_epoch(root, owner.epoch.clone(), |m| {
        if !ready() {
            return Err(Error::RuntimeNotReady);
        }
        let inventory = m.list()?;
        if inventory.revision != owner.revision {
            return Err(Error::Stale);
        }
        let row = inventory
            .plugins
            .iter()
            .find(|p| p.plugin_id == owner.plugin && p.enabled && !p.cleanup_pending)
            .ok_or(Error::Stale)?;
        if ![
            PublicPermission::UiPanel,
            PublicPermission::ClipboardHistoryRead,
        ]
        .iter()
        .all(|required| {
            row.permissions
                .iter()
                .any(|p| p.permission == *required && p.granted)
        }) {
            return Err(Error::ConsentRequired);
        }
        let history = state.history_owner.get().ok_or(Error::RuntimeNotReady)?;
        action(history)
    })
}
#[tauri::command]
pub(crate) async fn manage_macos_history_folder(
    window: WebviewWindow,
    input: Input,
) -> Result<Reply, &'static str> {
    require_main(&window)?;
    let app = window.app_handle();
    let state = app.state::<Arc<ManagementState>>().inner().clone();
    let root = app.path().app_data_dir().map_err(|_| FAILED)?;
    let owner = Owner {
        plugin: input.plugin_id,
        revision: input.expected_revision,
        epoch: state.epoch().map_err(Error::code)?,
    };
    if let Effect::Choose {} = input.effect {
        let receipt = {
            let (state, root, owner) = (state.clone(), root.clone(), owner.clone());
            tauri::async_runtime::spawn_blocking(move || {
                admitted(
                    &state,
                    &root,
                    &owner,
                    || available(&state),
                    |history| {
                        let request = history
                            .folder_request(&root, &owner.plugin)
                            .ok_or(Error::Stale)?;
                        state.folder_receipt.reserve(&owner, request)
                    },
                )
            })
            .await
            .map_err(|_| FAILED)?
            .map_err(Error::code)?
        };
        let page = owner.epoch.clone();
        let live = state.clone();
        let result = choose_panel(&window, Picker::HistoryFolder, move || {
            live.runtime_epoch_current(&page) && available(&live)
        })
        .await;
        let picked = match result {
            Ok(Some(v)) => v,
            Ok(None) => {
                state.folder_receipt.abandon(&receipt);
                return Ok(Reply::Cancelled);
            }
            Err(e) => {
                state.folder_receipt.abandon(&receipt);
                return Err(e);
            }
        };
        require_main(&window)?;
        let timeout = receipt.clone();
        let weak = Arc::downgrade(&state);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_secs(30)).await;
            if let Some(state) = weak.upgrade() {
                state.folder_receipt.abandon(&timeout);
            }
        });
        return tauri::async_runtime::spawn_blocking(move || {
            let result = admitted(
                &state,
                &root,
                &owner,
                || available(&state),
                |_| {
                    let scope = FileScope::from_picker(picked).ok_or(Error::Stale)?;
                    state
                        .folder_receipt
                        .prepare(&owner, &receipt, Arc::new(scope))
                },
            );
            if result.is_err() {
                state.folder_receipt.abandon(&receipt);
            }
            result
        })
        .await
        .map_err(|_| FAILED)?
        .map_err(Error::code);
    }
    tauri::async_runtime::spawn_blocking(move || {
        admitted(
            &state,
            &root,
            &owner,
            || available(&state),
            |history| match input.effect {
                Effect::Status {} => match history.selected_folder(&root, &owner.plugin) {
                    Some(Some(scope)) if scope.available_root() => Ok(Reply::Active),
                    Some(Some(_)) => Ok(Reply::Unavailable),
                    Some(None) => Ok(Reply::Inactive),
                    None => Err(Error::Stale),
                },
                Effect::Revoke {} => history
                    .folder_request(&root, &owner.plugin)
                    .is_some_and(|r| {
                        r.complete_if(None, |publish| {
                            state.publish_folder_if_current(
                                &owner.epoch,
                                || available(&state),
                                publish,
                            )
                        })
                    })
                    .then_some(Reply::Inactive)
                    .ok_or(Error::Stale),
                Effect::Confirm { receipt } => {
                    state.folder_receipt.confirm(&owner, &receipt, |publish| {
                        state.publish_folder_if_current(&owner.epoch, || available(&state), publish)
                    })
                }
                Effect::Discard { receipt } => state.folder_receipt.discard(&owner, &receipt),
                Effect::Choose {} => unreachable!(),
            },
        )
    })
    .await
    .map_err(|_| FAILED)?
    .map_err(Error::code)
}

#[cfg(test)]
pub(crate) fn exercise_picker_receipt(
    state: &ManagementState,
    root: &Path,
    plugin: &str,
    revision: &str,
    scope: Arc<FileScope>,
) {
    let owner = Owner {
        epoch: state.epoch().unwrap(),
        plugin: plugin.into(),
        revision: revision.into(),
    };
    let receipts = &state.folder_receipt;
    let admit =
        |publish: &mut dyn FnMut()| state.publish_folder_if_current(&owner.epoch, || true, publish);
    let reserve = || {
        admitted(
            state,
            root,
            &owner,
            || true,
            |history| receipts.reserve(&owner, history.folder_request(root, plugin).unwrap()),
        )
        .unwrap()
    };
    assert!(admitted(state, root, &owner, || false, |_| Ok(())).is_err());
    let cancelled = reserve();
    receipts.abandon(&cancelled);
    assert!(receipts.prepare(&owner, &cancelled, scope.clone()).is_err());
    let receipt = reserve();
    assert_eq!(
        receipts.prepare(&owner, &receipt, scope.clone()).unwrap(),
        Reply::Selected {
            receipt: receipt.clone()
        }
    );
    let other = Owner {
        plugin: "com.test.another".into(),
        ..owner.clone()
    };
    assert!(receipts.confirm(&other, &receipt, admit).is_err());
    assert!(receipts.discard(&other, &receipt).is_err());
    assert_eq!(
        admitted(
            state,
            root,
            &owner,
            || true,
            |_| receipts.confirm(&owner, &receipt, admit)
        )
        .unwrap(),
        Reply::Active
    );
    assert!(receipts.confirm(&owner, &receipt, admit).is_err());
    let invalid = Owner {
        revision: "0".into(),
        ..owner.clone()
    };
    assert!(admitted(state, root, &invalid, || true, |_| Ok(())).is_err());
    let receipt = reserve();
    receipts.prepare(&owner, &receipt, scope).unwrap();
    receipts.retire(&owner.epoch);
    assert!(receipts.confirm(&owner, &receipt, admit).is_err());
}

#[cfg(test)]
#[test]
fn signed_history_folder_wire_rejects_filesystem_authority() {
    for effect in [
        serde_json::json!({"action":"choose","path":"fixture"}),
        serde_json::json!({"action":"confirm","receipt":"test","url":"file:///fixture"}),
    ] {
        assert!(serde_json::from_value::<Input>(
            serde_json::json!({"pluginId":"com.test.plugin","expectedRevision":"1","effect":effect})
        )
        .is_err());
    }
    assert!(Picker::HistoryFolder.config().0);
    let fixture = FileScope::new();
    let path = fixture.root().join("selected");
    std::fs::create_dir(&path).unwrap();
    let picked = super::PickedSource {
        url: objc2_foundation::NSURL::from_directory_path(&path).unwrap(),
        accessed: false,
        picker_identity: crate::clipboard_history::PickerIdentity::sample(&path),
    };
    std::fs::rename(&path, fixture.root().join("moved")).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(FileScope::from_picker(picked).is_none());
}

#[cfg(test)]
pub(crate) fn exercise_close_after_receipt_taken(
    state: &ManagementState,
    root: &Path,
    plugin: &str,
    revision: &str,
    original: Arc<FileScope>,
) {
    let history = state.history_owner.get().unwrap();
    assert!(history
        .folder_request(root, plugin)
        .unwrap()
        .complete(Some(original.clone())));
    let owner = Owner {
        plugin: plugin.into(),
        revision: revision.into(),
        epoch: state.epoch().unwrap(),
    };
    let alternate = FileScope::new();
    let reserve = || {
        state
            .folder_receipt
            .reserve(&owner, history.folder_request(root, plugin).unwrap())
            .unwrap()
    };
    let moved = alternate.root().join("changed");
    std::fs::create_dir(&moved).unwrap();
    let stale = Arc::new(FileScope::from_host_selection(&moved).unwrap());
    let r = reserve();
    state.folder_receipt.prepare(&owner, &r, stale).unwrap();
    std::fs::rename(&moved, alternate.root().join("previous")).unwrap();
    std::fs::create_dir(&moved).unwrap();
    assert!(state
        .folder_receipt
        .confirm(&owner, &r, |publish| state.publish_folder_if_current(
            &owner.epoch,
            || true,
            publish
        ))
        .is_err());
    assert!(Arc::ptr_eq(
        &original,
        &history.selected_folder(root, plugin).unwrap().unwrap()
    ));
    let r = reserve();
    state.folder_receipt.prepare(&owner, &r, alternate).unwrap();
    let close_at_publication = |publish: &mut dyn FnMut()| {
        state.reset_page();
        state.publish_folder_if_current(&owner.epoch, || true, publish)
    };
    assert!(state
        .folder_receipt
        .confirm(&owner, &r, close_at_publication)
        .is_err());
    assert!(Arc::ptr_eq(
        &original,
        &history.selected_folder(root, plugin).unwrap().unwrap()
    ));
}
