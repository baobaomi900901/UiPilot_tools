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
pub(super) type Formats = Vec<Vec<(&'static str, Vec<u8>)>>;
pub(super) fn encode(
    body: CopyBody,
) -> Result<(Formats, Option<super::macos_file_list::FileCopy>), CopyError> {
    match body {
        CopyBody::Files(files) => Ok((
            files
                .urls()
                .map_err(|_| CopyError::RecordUnavailable)?
                .into_iter()
                .map(|url| vec![("public.file-url", url.into_bytes())])
                .collect(),
            Some(files),
        )),
        CopyBody::Text(text) => Ok((
            vec![vec![("public.utf8-plain-text", text.into_bytes())]],
            None,
        )),
        CopyBody::Png(png) => {
            let data = NSData::with_bytes(&png);
            let tiff = NSBitmapImageRep::imageRepWithData(&data)
                .and_then(|rep| rep.TIFFRepresentation())
                .filter(|d| d.len() <= 65 * 1024 * 1024)
                .ok_or(CopyError::RecordUnavailable)?;
            Ok((
                vec![vec![("public.png", png), ("public.tiff", tiff.to_vec())]],
                None,
            ))
        }
    }
}
fn owned_bytes(bytes: Vec<u8>) -> objc2::rc::Retained<NSData> {
    use objc2::AnyThread;
    use std::{ffi::c_void, ptr::NonNull};
    if bytes.is_empty() {
        return NSData::with_bytes(&[]);
    }
    let address =
        NonNull::new(bytes.as_ptr().cast_mut().cast::<c_void>()).expect("nonempty byte buffer");
    let len = bytes.len();
    // Foundation copies this deallocator block. Its captured Vec owns the immutable buffer
    // until NSData has finished with it. Rust performs the only deallocation on block drop.
    let owner = block2::RcBlock::new(move |_: NonNull<c_void>, _: usize| {
        let _keep = &bytes;
    });
    unsafe {
        NSData::initWithBytesNoCopy_length_deallocator(NSData::alloc(), address, len, Some(&owner))
    }
}
pub(super) fn native_items(
    formats: Formats,
    receipt: Option<&NSData>,
) -> Result<Vec<objc2::rc::Retained<NSPasteboardItem>>, CopyError> {
    let marker = NSData::with_bytes(b"1");
    formats
        .into_iter()
        .map(|item| {
            let native = NSPasteboardItem::new();
            let put = |kind: &str, data: &NSData| {
                native
                    .setData_forType(data, &NSString::from_str(kind))
                    .then_some(())
                    .ok_or(CopyError::Unavailable)
            };
            for (name, data) in item {
                put(name, &owned_bytes(data))?;
            }
            put("com.uipilot.history-copy", &marker)?;
            if let Some(nonce) = receipt {
                put("org.uipilot.explicit-paste-receipt", nonce)?;
            }
            Ok(native)
        })
        .collect()
}
#[derive(Clone)]
pub(crate) struct Destination {
    #[cfg(all(feature="macos-plugin-local-qa",not(test)))]
    smoke_name: Option<String>,
    #[cfg(test)]
    name: String,
    #[cfg(test)]
    pub(super) publication: std::sync::Arc<Mutex<()>>,
    #[cfg(test)]
    hook: std::sync::Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>,
    pub(super) lifetime: EffectLease,
}
impl Destination {
    pub(super) fn board(&self)->objc2::rc::Retained<NSPasteboard>{
        #[cfg(all(feature="macos-plugin-local-qa",not(test)))]
        if let Some(name) = &self.smoke_name {
            return NSPasteboard::pasteboardWithName(&NSString::from_str(name));
        }
        #[cfg(not(test))] {NSPasteboard::generalPasteboard()}
        #[cfg(test)] {NSPasteboard::pasteboardWithName(&NSString::from_str(&self.name))}
    }
    #[cfg(not(test))]
    pub(super) fn signed_host() -> Self {
        Self {
            #[cfg(feature="macos-plugin-local-qa")]
            smoke_name: None,
            lifetime: EffectLease::new(),
        }
    }

    #[cfg(all(feature="macos-plugin-local-qa",not(test)))]
    pub(super) fn from_smoke(name: String) -> Self {
        Self { smoke_name: Some(name), lifetime: EffectLease::new() }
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
                #[cfg(not(test))]
                let board = self.lifetime.with_current(|| self.board()).ok_or(CopyError::PermissionDenied)?;
                #[cfg(not(test))]
                let baseline = {
                    #[cfg(feature="macos-plugin-local-qa")]
                    let _board_access = self.smoke_name.as_ref().map(|_| crate::local_launcher_smoke::history::access());
                    board.changeCount()
                };
                #[cfg(test)]
                let (board, baseline) = self.lifetime.with_current(|| {
                    let board = self.board();
                    let count = board.changeCount();
                    (board, count)
                }).ok_or(CopyError::PermissionDenied)?;
                let (formats,files)=encode(body)?;
                let items=native_items(formats,None)?;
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
                        #[cfg(all(feature="macos-plugin-local-qa",not(test)))]
                        let _board_access = self.smoke_name.as_ref().map(|_| crate::local_launcher_smoke::history::access());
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
                        if let Some(files)=&files {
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
