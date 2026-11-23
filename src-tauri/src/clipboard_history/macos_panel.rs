//! A panel borrows the collector's already-authorized plugin epoch. Reading a
//! snapshot cannot create a grant or open a second store for the same plugin.
use super::{
    macos_history::{AccessToken, HistoryError, MacHistory},
    ClipboardHistoryBridgeError as Error, ClipboardHistorySnapshot,
};
use std::{path::Path, sync::Arc};

pub(crate) struct PanelHistory {
    history: Arc<MacHistory>,
    token: AccessToken,
}
impl PanelHistory {
    pub(crate) fn bind(history: &Arc<MacHistory>, root: &Path, plugin: &str) -> Option<Self> {
        let token = history.existing_panel_access(root, plugin)?;
        Some(Self {
            history: history.clone(),
            token,
        })
    }
    pub(crate) fn watch(&self, handler: &Arc<dyn Fn() + Send + Sync>) {
        self.token.watch_panel(handler);
    }
    pub(crate) fn current(&self) -> bool {
        self.token.current()
    }
    pub(crate) fn list(&self, query: &str) -> Result<ClipboardHistorySnapshot, Error> {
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
mod tests {
    use super::super::macos_observer::ClipboardEvent;
    use super::*;
    #[test]
    fn live_collection_and_panel_share_the_store_and_never_upgrade_a_revoked_read() {
        let id = "com.test.owner";
        with_sample_panel_history(id, |root, history| {
            let old = PanelHistory::bind(history, root, id).unwrap();
            assert!(PanelHistory::bind(history, root, "com.test.missing").is_none());
            assert!(PanelHistory::bind(history, &root.join("different"), id).is_none());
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
                PanelHistory::bind(history, root, id)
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
