//! Read the installed plugin's private text history on a worker. This reader
//! never observes a pasteboard, starts collection, or grants copy access.
use super::{
    macos_store::{MacTextStore, StoreError},
    ClipboardHistoryBridgeError as Error, ClipboardHistorySnapshot,
};
use std::path::{Path, PathBuf};

pub(crate) struct PanelHistory {
    root: PathBuf,
    plugin: String,
    read: std::sync::Mutex<()>,
}
impl PanelHistory {
    pub(crate) fn new(root: &Path, plugin: &str) -> Self {
        Self {
            root: root.to_owned(),
            plugin: plugin.to_owned(),
            read: Default::default(),
        }
    }
    pub(crate) fn list(&self, query: &str) -> Result<ClipboardHistorySnapshot, Error> {
        if query.chars().count() > 512 {
            return Err(Error::InvalidQuery);
        }
        let _reader = self.read.lock().map_err(|_| Error::Unavailable)?;
        let store = MacTextStore::open(&self.root, &self.plugin).map_err(|_| Error::Unavailable)?;
        store.snapshot(Some(query)).map_err(|e| match e {
            StoreError::InvalidQuery => Error::InvalidQuery,
            _ => Error::Unavailable,
        })
    }
}

#[cfg(test)]
pub(crate) fn with_sample_panel_history<T>(plugin: &str, run: impl FnOnce(&Path) -> T) -> T {
    let temp = super::macos_store::tests::Temp::new();
    for (id, text) in [
        (
            plugin,
            format!("{} distinguishable match", "sample ".repeat(100)),
        ),
        ("com.test.unrelated", "private other history".into()),
    ] {
        let mut store = MacTextStore::open(&temp.0, id).unwrap();
        store.capture(text, "2026-11-24T00:00:00Z".into()).unwrap();
    }
    run(&temp.0)
}
