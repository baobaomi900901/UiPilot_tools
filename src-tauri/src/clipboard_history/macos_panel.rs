//! A panel borrows the collector's already-authorized plugin epoch. Reading a
//! snapshot cannot create a grant or open a second store for the same plugin.
use super::{
    macos_history::{AccessToken, CopyToken, HistoryError, MacHistory},
    ClipboardHistoryBridgeError as Error, ClipboardHistorySnapshot,
};
use std::{path::Path, sync::Arc};

#[cfg(test)]
enum QaHistory {
    Png(std::sync::Mutex<super::macos_png_store::PngStore>),
    Mixed(Arc<super::macos_mixed_store::MixedHistory>),
}

pub(crate) struct PanelHistory {
    history: Arc<MacHistory>,
    token: AccessToken,
    copy: Option<CopyToken>,
    #[cfg(test)] qa_destination: Option<super::macos_png_copy::Destination>,
    #[cfg(test)] qa: Option<QaHistory>,
}
impl PanelHistory {
    pub(crate) fn bind(
        history: &Arc<MacHistory>,
        root: &Path,
        plugin: &str,
        copy_granted: bool,
    ) -> Option<Self> {
        let token = history.existing_panel_access(root, plugin)?;
        Some(Self {
            history: history.clone(),
            copy: if copy_granted {
                history.existing_panel_copy(&token)
            } else {
                None
            },
            token,
            #[cfg(test)] qa_destination: None,
            #[cfg(test)] qa: None,
        })
    }
    #[cfg(test)]
    pub(crate) fn bind_png_qa(history: &Arc<MacHistory>, root: &Path, plugin: &str) -> Option<Self> {
        let mut scope = Self::bind(history, root, plugin, false)?;
        scope.qa = Some(QaHistory::Png(std::sync::Mutex::new(super::macos_png_store::PngStore::open(root, plugin).ok()?)));
        Some(scope)
    }
    #[cfg(test)]
    pub(crate) fn bind_png_copy_qa(history: &Arc<MacHistory>, root: &Path, plugin: &str,
        board: &super::PrivatePngBoard) -> Option<Self> {
        let mut scope = Self::bind_png_qa(history, root, plugin)?;
        scope.copy = history.existing_panel_copy(&scope.token);
        scope.qa_destination = Some(board.destination());
        Some(scope)
    }
    #[cfg(test)]
    pub(crate) fn bind_mixed_qa(history: &Arc<MacHistory>, root: &Path, plugin: &str,
        owner: &Arc<super::macos_mixed_store::MixedHistory>, board: &super::PrivatePngBoard) -> Option<Self> {
        let mut scope=Self::bind(history,root,plugin,true)?;
        if !owner.belongs_to(&scope.token) {return None}
        scope.qa=Some(QaHistory::Mixed(owner.clone()));
        scope.qa_destination=Some(board.destination());
        Some(scope)
    }
    pub(crate) fn needs_bound_copy(&self) -> bool {
        #[cfg(test)]
        if self.qa.is_some() {
            return true;
        }
        #[cfg(feature = "macos-plugin-runtime-acceptance")]
        if self.history.candidate_copy() {
            return true;
        }
        false
    }
    pub(crate) fn copy_bound(
        &self,
        id: &str,
        doc: &crate::panel_effects::EffectLease,
    ) -> Result<(), super::ClipboardHistoryPasteError> {
        use super::{macos_copy::CopyError, ClipboardHistoryPasteError as E};
        if !doc.valid() {
            return Err(E::ExpiredPanelSession);
        }
        let token = self.copy.as_ref().ok_or(E::PermissionDenied)?;
        let map_error = |error| match error {
            _ if !doc.valid() => E::ExpiredPanelSession,
            CopyError::PermissionDenied => E::PermissionDenied,
            CopyError::RecordNotFound => E::RecordNotFound,
            CopyError::RecordUnavailable => E::RecordUnavailable,
            _ => E::ClipboardWriteFailed,
        };
        #[cfg(test)]
        if let Some(fixture) = &self.qa {
            let records: &dyn super::macos_png_copy::CopyRecords = match fixture {
                QaHistory::Png(store) => store,
                QaHistory::Mixed(store) => store.as_ref(),
            };
            let destination = self.qa_destination.as_ref().ok_or(E::PermissionDenied)?;
            return destination
                .copy(&self.history, token, records, id, doc)
                .map_err(map_error);
        }
        #[cfg(feature = "macos-plugin-runtime-acceptance")]
        {
            self.history.copy_mixed(token, id, doc).map_err(map_error)
        }
        #[cfg(not(feature = "macos-plugin-runtime-acceptance"))]
        {
            let _ = (token, id, map_error);
            Err(E::PermissionDenied)
        }
    }
    pub(crate) fn prepare_paste(
        &self,
        id: &str,
        authority: Option<crate::panel_effects::EffectLease>,
    ) -> Result<
        crate::public_plugins::panel_document_macos::PastePayload,
        super::ClipboardHistoryPasteError,
    > {
        use crate::public_plugins::panel_document_macos::PastePayload;
        #[cfg(feature = "macos-plugin-runtime-acceptance")]
        if self.history.candidate_copy() {
            let authority = authority.ok_or(super::ClipboardHistoryPasteError::PermissionDenied)?;
            return super::PreparedPaste::new(self.history.clone(), self.token.clone(), authority, id)
                .map(PastePayload::Mixed);
        }
        let _ = authority;
        self.paste_record(id).map(PastePayload::Text)
    }
    pub(crate) fn paste_sent(&self, id: &str) {
        #[cfg(test)] if self.qa.is_some() {return}
        let _ = self.history.complete_paste(&self.token,id);
    }
    pub(crate) fn paste_record(&self, id: &str) -> Result<String, super::ClipboardHistoryPasteError> {
        #[cfg(test)] if self.qa.is_some() {return Err(super::ClipboardHistoryPasteError::PermissionDenied)}
        self.history.paste_record(&self.token, id)
    }
    pub(crate) fn copy(
        &self,
        id: &str,
        current: &dyn Fn() -> bool,
    ) -> Result<(), super::ClipboardHistoryPasteError> {
        use super::{
            macos_copy::{copy_panel_record, prepare_request, CopyError, CopyPurpose},
            ClipboardHistoryPasteError as E,
        };
        #[cfg(test)] if self.qa.is_some() {return Err(E::PermissionDenied)}
        if !current() {
            return Err(E::ExpiredPanelSession);
        }
        let token = self.copy.as_ref().ok_or(E::PermissionDenied)?;
        prepare_request(&self.history, token, id, CopyPurpose::ExplicitCopy)
            .and_then(|request| copy_panel_record(&self.history, request, current))
            .map(|_| ())
            .map_err(|error| match error {
                _ if !current() => E::ExpiredPanelSession,
                CopyError::PermissionDenied => E::PermissionDenied,
                CopyError::RecordNotFound => E::RecordNotFound,
                CopyError::RecordUnavailable => E::RecordUnavailable,
                _ => E::ClipboardWriteFailed,
            })
    }
    pub(crate) fn watch(&self, handler: &Arc<dyn Fn() + Send + Sync>) {
        self.token.watch_panel(handler);
    }
    pub(crate) fn current(&self) -> bool {
        self.token.current()
    }
    pub(crate) fn mutate(&self, doc: &crate::panel_effects::EffectLease, remove: Option<&str>) -> Result<(), Error> {
        #[cfg(test)]
        match &self.qa {
            Some(QaHistory::Png(_))=>return Err(Error::PermissionDenied),
            Some(QaHistory::Mixed(store))=>return store.with(|s|doc.with_current(|| match remove {
                Some(id)=>s.remove(id).map(|_|()),None=>s.clear(),
            }).transpose()).map_err(qa_error)?.ok_or(Error::ExpiredPanelSession),
            None=>{}
        }
        self.history.mutate_panel(&self.token, doc, remove)
            .map_err(|error| match error {
                HistoryError::PermissionDenied | HistoryError::Stopped => Error::PermissionDenied,
                _ => Error::Unavailable,
            })?.ok_or(Error::ExpiredPanelSession)
    }
    pub(crate) fn list(&self, query: &str) -> Result<ClipboardHistorySnapshot, Error> {
        #[cfg(test)]
        if let Some(qa) = &self.qa {
            if !self.current() {return Err(Error::PermissionDenied)}
            if query.chars().count() > 512 {return Err(Error::InvalidQuery)}
            let snapshot = match qa {
                QaHistory::Png(png)=>png.lock().map_err(|_|Error::Unavailable)?.snapshot_query(query).map_err(|_|Error::Unavailable)?,
                QaHistory::Mixed(store)=>store.with(|s|s.snapshot(query)).map_err(qa_error)?,
            };
            if !self.current() {return Err(Error::PermissionDenied)}
            return Ok(snapshot);
        }
        self.history
            .snapshot(&self.token, Some(query))
            .map_err(|e| match e {
                HistoryError::InvalidQuery => Error::InvalidQuery,
                HistoryError::PermissionDenied | HistoryError::Stopped => Error::PermissionDenied,
                HistoryError::Storage => Error::Unavailable,
            })
    }
}

#[cfg(test)]
fn qa_error(error:HistoryError)->Error {
    match error {HistoryError::PermissionDenied|HistoryError::Stopped=>Error::PermissionDenied,
        HistoryError::InvalidQuery=>Error::InvalidQuery,HistoryError::Storage=>Error::Unavailable}
}
#[cfg(test)]
pub(crate) fn with_sample_panel_history<T>(
    plugin: &str,
    run: impl FnOnce(&Path, &Arc<MacHistory>) -> T,
) -> T {
    use super::macos_observer::ClipboardEvent;
    let temp = super::macos_store::tests::Temp::new();
    let history = Arc::new(MacHistory::open(&temp.0).unwrap());
    history.authorize("com.test.unrelated").unwrap();
    history
        .ingest_unbound_for_test(
            &ClipboardEvent::synthetic_text("private other history"),
            history.bind_capture().unwrap(),
        )
        .unwrap();
    history.authorize(plugin).unwrap();
    let event =
        ClipboardEvent::synthetic_text(&format!("{} distinguishable match", "sample ".repeat(100)));
    history
        .ingest_unbound_for_test(&event, history.bind_capture().unwrap())
        .unwrap();
    run(&temp.0, &history)
}

#[cfg(test)]
pub(crate) fn revoke_qa_history_read(history: &MacHistory, id: &str) { history.revoke(id).unwrap(); }

#[cfg(test)]
pub(crate) fn grant_qa_history_copy(history: &Arc<MacHistory>, root: &Path, id: &str) -> impl FnOnce() {
    let read = history.existing_panel_access(root,id).unwrap();
    let token = history.authorize_copy(&read).unwrap();
    let history = history.clone();
    move || history.revoke_copy(&token).unwrap()
}

#[cfg(test)]
mod tests {
    use super::super::macos_observer::ClipboardEvent;
    use super::*;
    #[test]
    fn deleting_and_clearing_only_change_the_authorized_store_and_publish_new_revisions() {
        let id = "com.test.owner";
        with_sample_panel_history(id, |root, history| {
            let own = PanelHistory::bind(history, root, id, false).unwrap();
            let other = PanelHistory::bind(history, root, "com.test.unrelated", false).unwrap();
            let doc = crate::panel_effects::EffectLease::new();
            let before = own.list("").unwrap();
            let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let count = seen.clone();
            let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || { count.fetch_add(1, std::sync::atomic::Ordering::SeqCst); });
            own.watch(&wake);
            own.mutate(&doc, Some(&before.entries[0].id())).unwrap();
            let removed = own.list("").unwrap();
            assert!(removed.entries.is_empty());
            assert_ne!(removed.revision, before.revision);
            own.mutate(&doc, Some(&before.entries[0].id())).unwrap();
            assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 1);
            history.ingest_unbound_for_test(&ClipboardEvent::synthetic_text("temporary"), history.bind_capture().unwrap()).unwrap();
            let other_before = other.list("").unwrap();
            own.mutate(&doc, None).unwrap();
            assert!(own.list("").unwrap().entries.is_empty());
            assert_eq!(other_before, other.list("").unwrap());
            assert_eq!(seen.load(std::sync::atomic::Ordering::SeqCst), 3);
            history.revoke(id).unwrap();
            assert_eq!(own.mutate(&doc, None), Err(Error::PermissionDenied));
        });
    }

    #[test]
    fn reopening_a_grant_does_not_revive_an_old_png_list_scope() {
        let id = "com.test.owner";
        with_sample_panel_history(id, |root, history| {
            super::super::macos_png_store::seed_panel_png_qa(root, id, 1);
            let scope = PanelHistory::bind_png_qa(history, root, id).unwrap();
            assert_eq!(scope.list("").unwrap().entries.len(), 1);
            history.revoke(id).unwrap();
            history.authorize(id).unwrap();
            assert_eq!(scope.list(""), Err(Error::PermissionDenied));
            drop(scope);
            assert_eq!(PanelHistory::bind_png_qa(history, root, id).unwrap().list("").unwrap().entries.len(), 1);
        });
    }

    #[test]
    fn live_collection_and_panel_share_the_store_and_never_upgrade_a_revoked_read() {
        let id = "com.test.owner";
        with_sample_panel_history(id, |root, history| {
            let old = PanelHistory::bind(history, root, id, false).unwrap();
            assert!(PanelHistory::bind(history, root, "com.test.missing", false).is_none());
            assert!(PanelHistory::bind(history, &root.join("different"), id, false).is_none());
            let changed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let seen = changed.clone();
            let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            });
            old.watch(&wake);
            let batch = history.bind_capture().unwrap();
            std::thread::scope(|scope| {
                scope.spawn(|| assert_eq!(old.list("match").unwrap().entries.len(), 1));
                history
                    .ingest_unbound_for_test(&ClipboardEvent::synthetic_text("additional"), batch)
                    .unwrap();
            });
            assert_eq!(old.list("").unwrap().entries.len(), 2);
            assert_eq!(changed.load(std::sync::atomic::Ordering::SeqCst), 1);
            history.revoke(id).unwrap();
            assert_eq!(old.list(""), Err(Error::PermissionDenied));
            history.authorize(id).unwrap();
            assert_eq!(old.list(""), Err(Error::PermissionDenied));
            assert_eq!(
                PanelHistory::bind(history, root, id, false)
                    .unwrap()
                    .list("")
                    .unwrap()
                    .entries
                    .len(),
                2
            );
        });
    }
}

#[cfg(test)]
mod copy_tests {
    use super::*;
    use crate::clipboard_history::ClipboardHistoryPasteError as E;

    #[test]
    fn panel_copy_requires_both_existing_grants_and_does_not_revive_an_old_epoch() {
        let id = "com.test.owner";
        with_sample_panel_history(id, |root, history| {
            let read = history.authorize(id).unwrap();
            let also_read_only = PanelHistory::bind(history, root, id, true).unwrap();
            assert_eq!(also_read_only.copy("1", &|| true), Err(E::PermissionDenied));
            let copy = history.authorize_copy(&read).unwrap();
            let denied = PanelHistory::bind(history, root, id, false).unwrap();
            assert_eq!(denied.copy("1", &|| true), Err(E::PermissionDenied));
            let allowed = PanelHistory::bind(history, root, id, true).unwrap();
            assert_eq!(allowed.copy("1", &|| false), Err(E::ExpiredPanelSession));
            assert_eq!(allowed.copy("missing", &|| true), Err(E::RecordNotFound));
            history.revoke_copy(&copy).unwrap();
            assert_eq!(allowed.copy("1", &|| true), Err(E::PermissionDenied));
            assert!(allowed.list("").is_ok());
        });
    }
}
