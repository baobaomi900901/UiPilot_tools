//! Windows uses one public plugin manager per process. Register the replacement
//! before inspecting controllers. Activity checks run under each controller's
//! own lock, so a concurrent open either wins and is observed, or is refused.
use std::{collections::BTreeSet, sync::Mutex};

static REPLACING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

pub(crate) fn replacement_pending(id: &str) -> bool {
    REPLACING.lock().map_or(true, |ids| ids.contains(id))
}

pub(crate) struct Replacement(String);

impl Replacement {
    pub(super) fn claim(id: &str) -> Option<Self> {
        REPLACING
            .lock()
            .ok()?
            .insert(id.into())
            .then(|| Self(id.into()))
    }
}

impl Drop for Replacement {
    fn drop(&mut self) {
        if let Ok(mut ids) = REPLACING.lock() {
            ids.remove(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_replace_blocks_only_its_owner_until_release() {
        let id = "com.example.exclusive";
        let guard = Replacement::claim(id).unwrap();
        assert!(replacement_pending(id));
        assert!(Replacement::claim(id).is_none());
        assert!(!replacement_pending("com.example.other"));
        drop(guard);
        assert!(!replacement_pending(id));
    }
}
