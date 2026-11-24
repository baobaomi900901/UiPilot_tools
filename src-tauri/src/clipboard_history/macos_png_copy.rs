#[cfg(test)]
use super::macos_png_store::PngStore;
// The signed host and the private QA board share final authorization and publication.
use super::{
    macos_copy::CopyError,
    macos_history::{CopyToken, MacHistory},
};
use crate::panel_effects::EffectLease;
use objc2::{rc::autoreleasepool, runtime::ProtocolObject};
use objc2_app_kit::{NSBitmapImageRep, NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString};
use std::{panic::AssertUnwindSafe, sync::Mutex};

pub(super) enum CopyBody {
    Text(String),
    Png(Vec<u8>),
    #[cfg(test)]
    Files(super::macos_file_list::FileCopy),
}
pub(super) trait CopyRecords {
    fn body(&self, id: &str) -> Result<(String, CopyBody), CopyError>;
    fn lease(&self, id: &str, fingerprint: &str) -> Result<EffectLease, CopyError>;
}
#[cfg(test)]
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
    #[cfg(test)]
    name: String,
    #[cfg(test)]
    publication: std::sync::Arc<Mutex<()>>,
    #[cfg(test)]
    hook: std::sync::Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>,
    lifetime: EffectLease,
}
impl Destination {
    #[cfg(not(test))]
    pub(super) fn signed_host() -> Self {
        Self {
            lifetime: EffectLease::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn from_owner(owner: &super::PrivatePngBoard) -> Self {
        let (name, lifetime) = owner.destination_parts();
        Self {
            name,
            lifetime,
            publication: owner.publication.clone(),
            hook: owner.before_copy_commit.clone(),
        }
    }

    #[cfg(test)]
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

    #[cfg(test)]
    fn copy_after_prepare(
        &self,
        history: &MacHistory,
        token: &CopyToken,
        store: &dyn CopyRecords,
        id: &str,
        document: &EffectLease,
        after_prepare: impl FnOnce(),
    ) -> Result<(), CopyError> {
        self.publish_record(history, token, Some(store), id, document, after_prepare)
    }

    pub(super) fn publish_record(
        &self,
        history: &MacHistory,
        token: &CopyToken,
        fixture: Option<&dyn CopyRecords>,
        id: &str,
        document: &EffectLease,
        after_prepare: impl FnOnce(),
    ) -> Result<(), CopyError> {
        fn records<'a>(
            fixture: Option<&'a dyn CopyRecords>,
            admitted: &'a Mutex<super::macos_store::MacTextStore>,
        ) -> Result<&'a dyn CopyRecords, CopyError> {
            if let Some(fixture) = fixture {
                return Ok(fixture);
            }
            #[cfg(feature = "macos-plugin-runtime-acceptance")]
            {
                Ok(admitted)
            }
            #[cfg(not(feature = "macos-plugin-runtime-acceptance"))]
            {
                let _ = admitted;
                Err(CopyError::PermissionDenied)
            }
        }
        if !document.valid() || !self.lifetime.valid() {
            return Err(CopyError::PermissionDenied);
        }
        let (fingerprint, body) =
            history.with_copy_access(token, |store| records(fixture, &store)?.body(id))?;
        autoreleasepool(|_| {
            objc2::exception::catch(AssertUnwindSafe(|| {
                let board = self
                    .lifetime
                    .with_current(|| {
                        #[cfg(not(test))]
                        {
                            NSPasteboard::generalPasteboard()
                        }
                        #[cfg(test)]
                        NSPasteboard::pasteboardWithName(&NSString::from_str(&self.name))
                    })
                    .ok_or(CopyError::PermissionDenied)?;
                let baseline = board.changeCount();
                let put = |item: &NSPasteboardItem, name: &str, data: &NSData| {
                    if item.setData_forType(data, &NSString::from_str(name)) {
                        Ok(())
                    } else {
                        Err(CopyError::Unavailable)
                    }
                };
                let mut items = Vec::new();
                match &body {
                    #[cfg(test)]
                    CopyBody::Files(files) => {
                        for url in files.urls().map_err(|_| CopyError::RecordUnavailable)? {
                            let item = NSPasteboardItem::new();
                            put(
                                &item,
                                "public.file-url",
                                &NSData::with_bytes(url.as_bytes()),
                            )?;
                            items.push(item);
                        }
                    }
                    CopyBody::Text(text) => {
                        let item = NSPasteboardItem::new();
                        put(
                            &item,
                            "public.utf8-plain-text",
                            &NSData::with_bytes(text.as_bytes()),
                        )?;
                        items.push(item);
                    }
                    CopyBody::Png(png) => {
                        let item = NSPasteboardItem::new();
                        let data = NSData::with_bytes(png);
                        let tiff = NSBitmapImageRep::imageRepWithData(&data)
                            .and_then(|rep| rep.TIFFRepresentation())
                            .filter(|data| data.len() <= 65 * 1024 * 1024)
                            .ok_or(CopyError::RecordUnavailable)?;
                        put(&item, "public.png", &data)?;
                        put(&item, "public.tiff", &tiff)?;
                        items.push(item);
                    }
                }
                for item in &items {
                    put(item, "com.uipilot.history-copy", &NSData::with_bytes(b"1"))?;
                }
                let writers: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = items
                    .iter()
                    .map(|item| ProtocolObject::from_ref(&**item))
                    .collect();
                let objects = NSArray::from_slice(&writers);
                after_prepare();
                #[cfg(test)]
                {
                    let hook = self.hook.lock().unwrap().take();
                    if let Some(hook) = hook {
                        hook();
                    }
                }
                history.with_copy_access(token, |store| {
                    let entry = records(fixture, &store)?.lease(id, &fingerprint)?;
                    let publish = || {
                        #[cfg(test)]
                        let _publication = self.publication.lock().unwrap();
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
                    let validate_files = || {
                        #[cfg(test)]
                        if let CopyBody::Files(files) = &body {
                            return files
                                .binding
                                .with_current(|| {
                                    if !files.scope.available(&files.paths, &files.proof) {
                                        return Err(CopyError::RecordUnavailable);
                                    }
                                    publish()
                                })
                                .ok_or(CopyError::RecordUnavailable)?;
                        }
                        publish()
                    };
                    let live_board = || {
                        self.lifetime
                            .with_current(validate_files)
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
    #[ignore = "scoped temporary file identities and one unique named pasteboard"]
    fn scoped_file_history_copy_rechecks_identity_binding_record_and_destination() {
        use crate::clipboard_history::{FileScope, MixedHistory};
        use std::fs;
        let plugin = "com.example.qa";
        with_sample_panel_history(plugin, |root, history| {
            let read = history.existing_panel_access(root, plugin).unwrap();
            let copy = history.authorize_copy(&read).unwrap();
            let mixed = MixedHistory::open_qa_owner(history, root, plugin).unwrap();
            let files = FileScope::new();
            let folder = files.root().join("folder");
            let file = folder.join("spaced %23.txt");
            fs::create_dir(&folder).unwrap();
            fs::write(&file, []).unwrap();
            let board = PrivatePngBoard::new();
            let destination = board.destination();
            let doc = EffectLease::new();
            assert!(board.replace_fixture_files(&[&folder, &file, &folder]));
            assert!(mixed.bind_files_qa(&files));
            assert!(mixed.capture_files_qa(&board, board.count(), "t"));
            let id = mixed
                .with(|s| Ok(s.snapshot("")?.entries[0].id().to_owned()))
                .unwrap();
            destination
                .copy(history, &copy, &*mixed, &id, &doc)
                .unwrap();
            assert!(board.copied_files_match(&[(&folder, true), (&file, false), (&folder, true)]));
            assert!(board.replace_fixture_png(b"original"));
            let baseline = board.count();
            let moved = files.root().join("moved");
            let attempt = |hook: &mut dyn FnMut()| {
                destination.copy_after_prepare(history, &copy, &*mixed, &id, &doc, hook)
            };
            assert_eq!(
                attempt(&mut || {
                    fs::rename(&folder, &moved).unwrap();
                    fs::create_dir(&folder).unwrap();
                    fs::hard_link(moved.join("spaced %23.txt"), &file).unwrap();
                }),
                Err(CopyError::RecordUnavailable)
            );
            fs::remove_dir_all(&folder).unwrap();
            fs::rename(&moved, &folder).unwrap();
            assert_eq!(
                attempt(&mut || {
                    let displaced = folder.join("displaced");
                    fs::rename(&file, &displaced).unwrap();
                    fs::write(&file, []).unwrap();
                }),
                Err(CopyError::RecordUnavailable)
            );
            fs::remove_file(&file).unwrap();
            fs::rename(folder.join("displaced"), &file).unwrap();
            assert_eq!(
                attempt(&mut || {
                    assert!(mixed.bind_files_qa(&FileScope::new()));
                    assert!(mixed.bind_files_qa(&files));
                }),
                Err(CopyError::RecordUnavailable)
            );
            assert_eq!(
                attempt(&mut || {
                    history.revoke_copy(&copy).unwrap();
                }),
                Err(CopyError::PermissionDenied)
            );
            let copy = history.authorize_copy(&read).unwrap();
            assert_eq!(
                destination.copy_after_prepare(history, &copy, &*mixed, &id, &doc, || doc.revoke()),
                Err(CopyError::PermissionDenied)
            );
            let doc = EffectLease::new();
            assert_eq!(board.count(), baseline);
            assert_eq!(board.copied_png().unwrap(), b"original");
            assert_eq!(
                destination.copy_after_prepare(history, &copy, &*mixed, &id, &doc, || {
                    assert!(board.replace_fixture_png(b"external"));
                }),
                Err(CopyError::ClipboardChanged)
            );
            let external = board.count();
            assert_eq!(
                destination.copy_after_prepare(history, &copy, &*mixed, &id, &doc, || {
                    mixed.with(|s| s.clear()).unwrap();
                }),
                Err(CopyError::RecordNotFound)
            );
            assert_eq!(board.count(), external);
            assert_eq!(board.copied_png().unwrap(), b"external");
            assert!(board.replace_fixture_files(&[&file]));
            assert!(mixed.capture_files_qa(&board, board.count(), "again"));
            let id = mixed
                .with(|s| Ok(s.snapshot("")?.entries[0].id().to_owned()))
                .unwrap();
            assert!(board.replace_fixture_png(b"before read revocation"));
            let baseline = board.count();
            assert_eq!(
                destination.copy_after_prepare(history, &copy, &*mixed, &id, &doc, || {
                    history.revoke(plugin).unwrap();
                }),
                Err(CopyError::PermissionDenied)
            );
            assert_eq!(board.count(), baseline);
            assert_eq!(board.copied_png().unwrap(), b"before read revocation");
        });
    }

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
