//! A worker may open only the private board minted by its owning QA fixture.
use super::{
    macos_copy::CopyError,
    macos_history::{CopyToken, MacHistory},
    macos_png_store::PngStore,
};
use crate::panel_effects::EffectLease;
use objc2::{rc::autoreleasepool, runtime::ProtocolObject};
use objc2_app_kit::{NSBitmapImageRep, NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString};
use std::{panic::AssertUnwindSafe, sync::Mutex};

pub(super) enum CopyBody {
    Text(String),
    Png(Vec<u8>),
}
pub(super) trait CopyRecords {
    fn body(&self, id: &str) -> Result<(String, CopyBody), CopyError>;
    fn lease(&self, id: &str, fingerprint: &str) -> Result<EffectLease, CopyError>;
}
impl CopyRecords for Mutex<PngStore> {
    fn body(&self, id: &str) -> Result<(String, CopyBody), CopyError> {
        let (fingerprint, png) = self
            .lock()
            .map_err(|_| CopyError::RecordUnavailable)?
            .copy_record(id)?;
        Ok((fingerprint, CopyBody::Png(png)))
    }
    fn lease(&self, id: &str, fingerprint: &str) -> Result<EffectLease, CopyError> {
        self.lock()
            .map_err(|_| CopyError::RecordUnavailable)?
            .copy_lease(id, fingerprint)
    }
}
#[derive(Clone)]
pub(crate) struct Destination {
    name: String,
    lifetime: EffectLease,
}
impl Destination {
    pub(super) fn from_owner(owner: &super::PrivatePngBoard) -> Self {
        let (name, lifetime) = owner.destination_parts();
        Self { name, lifetime }
    }

    pub(super) fn copy(
        &self,
        history: &MacHistory,
        token: &CopyToken,
        store: &dyn CopyRecords,
        id: &str,
        document: &EffectLease,
    ) -> Result<(), CopyError> {
        self.copy_after_prepare(history, token, store, id, document, || {})
    }

    fn copy_after_prepare(
        &self,
        history: &MacHistory,
        token: &CopyToken,
        store: &dyn CopyRecords,
        id: &str,
        document: &EffectLease,
        after_prepare: impl FnOnce(),
    ) -> Result<(), CopyError> {
        if !document.valid() || !self.lifetime.valid() {
            return Err(CopyError::PermissionDenied);
        }
        let (fingerprint, body) = history.with_copy_access(token, |_| store.body(id))?;
        autoreleasepool(|_| {
            objc2::exception::catch(AssertUnwindSafe(|| {
                let board = self
                    .lifetime
                    .with_current(|| {
                        NSPasteboard::pasteboardWithName(&NSString::from_str(&self.name))
                    })
                    .ok_or(CopyError::PermissionDenied)?;
                let baseline = board.changeCount();
                let item = NSPasteboardItem::new();
                let put = |name: &str, data: &NSData| {
                    if item.setData_forType(data, &NSString::from_str(name)) {
                        Ok(())
                    } else {
                        Err(CopyError::Unavailable)
                    }
                };
                match body {
                    CopyBody::Text(text) => put(
                        "public.utf8-plain-text",
                        &NSData::with_bytes(text.as_bytes()),
                    )?,
                    CopyBody::Png(png) => {
                        let data = NSData::with_bytes(&png);
                        let tiff = NSBitmapImageRep::imageRepWithData(&data)
                            .and_then(|rep| rep.TIFFRepresentation())
                            .filter(|data| data.len() <= 65 * 1024 * 1024)
                            .ok_or(CopyError::RecordUnavailable)?;
                        put("public.png", &data)?;
                        put("public.tiff", &tiff)?;
                    }
                }
                put("com.uipilot.history-copy", &NSData::with_bytes(b"1"))?;
                let writer: &ProtocolObject<dyn NSPasteboardWriting> =
                    ProtocolObject::from_ref(&*item);
                let objects = NSArray::from_slice(&[writer]);
                after_prepare();
                history.with_copy_access(token, |_| {
                    let entry = store.lease(id, &fingerprint)?;
                    let publish = || {
                        if board.changeCount() != baseline {
                            return Err(CopyError::ClipboardChanged);
                        }
                        // AppKit has no cross-process CAS. Never retry after clearing the board.
                        objc2::exception::catch(AssertUnwindSafe(|| {
                            board.clearContents();
                            if board.writeObjects(&objects) {
                                Ok(())
                            } else {
                                Err(CopyError::WriteUnconfirmed)
                            }
                        }))
                        .map_err(|_| CopyError::WriteUnconfirmed)?
                    };
                    let live_board = || {
                        self.lifetime
                            .with_current(publish)
                            .ok_or(CopyError::PermissionDenied)?
                    };
                    let live_doc = || {
                        document
                            .with_current(live_board)
                            .ok_or(CopyError::PermissionDenied)?
                    };
                    entry
                        .with_current(live_doc)
                        .ok_or(CopyError::RecordNotFound)?
                })
            }))
            .map_err(|_| CopyError::Unavailable)?
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard_history::{seed_panel_png_qa, with_sample_panel_history, PrivatePngBoard};

    #[test]
    #[ignore = "isolated unique named board; changes only synthetic history"]
    fn revoke_remove_or_change_board_during_preparation_never_overwrites() {
        let owner = "com.example.qa";
        with_sample_panel_history(owner, |root, history| {
            seed_panel_png_qa(root, owner, 2);
            let store = Mutex::new(PngStore::open(root, owner).unwrap());
            let board = PrivatePngBoard::new();
            let destination = board.destination();
            let doc = EffectLease::new();
            let read = history.existing_panel_access(root, owner).unwrap();
            let copy = history.authorize_copy(&read).unwrap();
            assert!(board.replace_fixture_png(b"old"));
            let before = board.count();
            assert_eq!(
                destination.copy_after_prepare(history, &copy, &store, "1", &doc, || {
                    store.lock().unwrap().remove("1").unwrap();
                }),
                Err(CopyError::RecordNotFound)
            );
            assert_eq!(
                destination.copy_after_prepare(history, &copy, &store, "2", &doc, || {
                    history.revoke_copy(&copy).unwrap();
                }),
                Err(CopyError::PermissionDenied)
            );
            let copy = history.authorize_copy(&read).unwrap();
            assert_eq!(
                destination.copy_after_prepare(history, &copy, &store, "2", &doc, || doc.revoke()),
                Err(CopyError::PermissionDenied)
            );
            assert_eq!(board.count(), before);
            assert_eq!(board.copied_png().unwrap(), b"old");
            assert_eq!(
                destination.copy_after_prepare(
                    history,
                    &copy,
                    &store,
                    "2",
                    &EffectLease::new(),
                    || {
                        assert!(board.replace_fixture_png(b"replacement"));
                    }
                ),
                Err(CopyError::ClipboardChanged)
            );
            assert_eq!(board.copied_png().unwrap(), b"replacement");
        });
    }
}
