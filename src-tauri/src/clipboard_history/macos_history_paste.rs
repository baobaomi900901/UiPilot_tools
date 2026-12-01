//! Prepared on the Panel worker. A routed Enter can publish once, then transfer only
//! the clipboard receipt and the authorizations needed to finish at the original target.
use super::macos_png_copy::{encode, native_items, CopyRecords, Destination, Formats};
use super::{
    macos_copy::CopyError, macos_file_list::FileCopy, macos_history::AccessToken,
    ClipboardHistoryPasteError as E, MacHistory,
};
use crate::panel_effects::EffectLease;
use objc2::{rc::autoreleasepool, runtime::ProtocolObject};
use objc2_app_kit::{NSPasteboard, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString};
use std::{panic::AssertUnwindSafe, sync::Arc};

struct Authority {
    service: Arc<MacHistory>,
    read: AccessToken,
    inventory: EffectLease,
    record: EffectLease,
    files: Option<FileCopy>,
    destination: Destination,
}
impl Authority {
    fn admitted<T>(&self, effect: impl FnOnce() -> Result<T, CopyError>) -> Result<T, CopyError> {
        self.service.with_read_access(&self.read, |store| {
            store
                .lock()
                .map_err(|_| CopyError::RecordUnavailable)?
                .check_paste_index()
                .map_err(|_| CopyError::RecordUnavailable)?;
            let check_files = || match &self.files {
                Some(files) => files
                    .binding
                    .with_current(|| {
                        if !files.scope.available(&files.paths, &files.proof) {
                            return Err(CopyError::RecordUnavailable);
                        }
                        effect()
                    })
                    .ok_or(CopyError::RecordUnavailable)?,
                None => effect(),
            };
            self.inventory
                .with_current(|| {
                    self.record
                        .with_current(|| {
                            self.destination
                                .lifetime
                                .with_current(check_files)
                                .ok_or(CopyError::PermissionDenied)?
                        })
                        .ok_or(CopyError::RecordNotFound)?
                })
                .ok_or(CopyError::PermissionDenied)?
        })
    }
}
fn mapped(e: CopyError) -> E {
    match e {
        CopyError::PermissionDenied => E::PermissionDenied,
        CopyError::RecordNotFound => E::RecordNotFound,
        CopyError::RecordUnavailable => E::RecordUnavailable,
        _ => E::ClipboardWriteFailed,
    }
}
pub(crate) struct PreparedPaste {
    authority: Authority,
    formats: Formats,
    baseline: isize,
    nonce: [u8; 16],
}
pub(crate) struct PublishedPaste {
    authority: Authority,
    sequence: isize,
    items: usize,
    nonce: [u8; 16],
}
impl PreparedPaste {
    pub(super) fn new(
        service: Arc<MacHistory>,
        read: AccessToken,
        inventory: EffectLease,
        id: &str,
    ) -> Result<Self, E> {
        if !inventory.valid() {
            return Err(E::PermissionDenied);
        }
        let destination = service.destination().cloned().ok_or(E::PermissionDenied)?;
        let (record, body) = service
            .with_read_access(&read, |store| {
                let (fingerprint, body) = store.body(id)?;
                Ok((store.lease(id, &fingerprint)?, body))
            })
            .map_err(mapped)?;
        let ((formats, files), baseline) = autoreleasepool(|_| {
            objc2::exception::catch(AssertUnwindSafe(|| {
                #[cfg(test)]
                let count = destination.lifetime.with_current(|| destination.board().changeCount())
                    .ok_or(E::PermissionDenied)?;
                #[cfg(not(test))]
                let count = destination.board().changeCount();
                Ok::<_, E>((encode(body).map_err(mapped)?, count))
            }))
        })
        .map_err(|_| E::ClipboardWriteFailed)??;
        let mut nonce = [0; 16];
        if unsafe { libc::getentropy(nonce.as_mut_ptr().cast(), nonce.len()) } != 0 {
            return Err(E::ClipboardWriteFailed);
        }
        let authority = Authority {
            service,
            read,
            inventory,
            record,
            files,
            destination,
        };
        Ok(Self {
            authority,
            formats,
            baseline,
            nonce,
        })
    }
    pub(crate) fn publish(
        self,
        doc: &EffectLease,
        ready: impl FnOnce() -> bool,
    ) -> Result<PublishedPaste, E> {
        let count = self.formats.len();
        let seq = autoreleasepool(|_| {
            objc2::exception::catch(AssertUnwindSafe(|| {
                let data = NSData::with_bytes(&self.nonce);
                let items = native_items(self.formats, Some(&data)).map_err(mapped)?;
                let writers: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = items
                    .iter()
                    .map(|i| ProtocolObject::from_ref(&**i))
                    .collect();
                let objects = NSArray::from_slice(&writers);
                let dest = &self.authority.destination;
                #[cfg(not(test))]
                let board = dest.board();
                self.authority
                    .admitted(|| {
                        doc.with_current(|| {
                            if !ready() {
                                return Err(CopyError::PermissionDenied);
                            }
                            #[cfg(test)]
                            let _publication = dest.publication.lock().unwrap();
                            #[cfg(test)]
                            let board = dest.board();
                            if board.changeCount() != self.baseline {
                                return Err(CopyError::ClipboardChanged);
                            }
                            let cleared = board.clearContents();
                            if board.changeCount() != cleared || !board.writeObjects(&objects) {
                                return Err(CopyError::WriteUnconfirmed);
                            }
                            let seq = board.changeCount();
                            if !matches_write(&board, seq, items.len(), &self.nonce) {
                                return Err(CopyError::WriteUnconfirmed);
                            }
                            Ok(seq)
                        })
                        .ok_or(CopyError::PermissionDenied)?
                    })
                    .map_err(mapped)
            }))
        })
        .map_err(|_| E::ClipboardWriteFailed)??;
        Ok(PublishedPaste {
            authority: self.authority,
            sequence: seq,
            items: count,
            nonce: self.nonce,
        })
    }
}
fn matches_write(board: &NSPasteboard, seq: isize, count: usize, nonce: &[u8; 16]) -> bool {
    if seq <= 0 || board.changeCount() != seq {
        return false;
    }
    let kind = NSString::from_str("org.uipilot.explicit-paste-receipt");
    board.pasteboardItems().is_some_and(|items| {
        items.len() == count
            && items.iter().all(|item| {
                item.dataForType(&kind)
                    .is_some_and(|d| d.len() == 16 && d.to_vec() == nonce)
            })
    }) && board.changeCount() == seq
}
impl PublishedPaste {
    pub(crate) fn sequence(&self) -> isize {
        self.sequence
    }
    /// Document retirement disarms hide. Intentional hide then retires the document
    /// before the independent publication authority guards the eventual paste chord.
    pub(crate) fn with_current_panel(&self, document: &crate::panel_effects::EffectLease, effect: impl FnOnce() -> bool) -> bool {
        self.with_current(|| document.with_current(effect).unwrap_or(false))
    }

    /// This authorization survives intentional Panel hide. It expires with the read grant,
    /// inventory, record, selected directory, or an intervening pasteboard write.
    pub(crate) fn with_current(&self, effect: impl FnOnce() -> bool) -> bool {
        autoreleasepool(|_| {
            objc2::exception::catch(AssertUnwindSafe(|| {
                self.authority
                    .admitted(|| {
                        let board = self.authority.destination.board();
                        Ok(
                            matches_write(&board, self.sequence, self.items, &self.nonce)
                                && effect(),
                        )
                    })
                    .unwrap_or(false)
            }))
            .unwrap_or(false)
        })
    }
}
