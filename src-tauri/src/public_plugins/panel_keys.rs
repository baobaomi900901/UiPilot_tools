use super::manifest::PanelHostKeyDeclaration;
use serde::{Deserialize, Serialize};

/// Maximum acknowledgement interval measured from delivery to the plugin, excluding queue time.
pub(crate) const HOST_KEY_ACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) enum PluginPanelHostKey {
    ArrowDown,
    ArrowUp,
    #[serde(rename = "n")]
    N,
    Tab,
    Enter,
    Delete,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HostKeyEnqueueInput {
    pub(crate) client_sequence: u64,
    pub(crate) declaration: PanelHostKeyDeclaration,
    pub(crate) key: PluginPanelHostKey,
    pub(crate) ctrl_key: bool,
    pub(crate) meta_key: bool,
    pub(crate) shift_key: bool,
    pub(crate) alt_key: bool,
}

impl HostKeyEnqueueInput {
    pub(crate) fn valid_chord(self) -> bool {
        match self.declaration {
            PanelHostKeyDeclaration::ArrowDown => {
                self.key == PluginPanelHostKey::ArrowDown
                    && !self.ctrl_key
                    && !self.meta_key
                    && !self.shift_key
                    && !self.alt_key
            }
            PanelHostKeyDeclaration::ArrowUp => {
                self.key == PluginPanelHostKey::ArrowUp
                    && !self.ctrl_key
                    && !self.meta_key
                    && !self.shift_key
                    && !self.alt_key
            }
            PanelHostKeyDeclaration::PrimaryN => {
                self.key == PluginPanelHostKey::N
                    && !self.shift_key
                    && !self.alt_key
                    && if cfg!(target_os = "macos") {
                        self.meta_key && !self.ctrl_key
                    } else {
                        self.ctrl_key && !self.meta_key
                    }
            }
            PanelHostKeyDeclaration::Tab => {
                self.key == PluginPanelHostKey::Tab
                    && !self.ctrl_key
                    && !self.meta_key
                    && !self.shift_key
                    && !self.alt_key
            }
            PanelHostKeyDeclaration::ShiftTab => {
                self.key == PluginPanelHostKey::Tab
                    && !self.ctrl_key
                    && !self.meta_key
                    && self.shift_key
                    && !self.alt_key
            }
            PanelHostKeyDeclaration::Delete => {
                self.key == PluginPanelHostKey::Delete
                    && !self.ctrl_key
                    && !self.meta_key
                    && !self.shift_key
                    && !self.alt_key
            }
            PanelHostKeyDeclaration::Enter => {
                self.key == PluginPanelHostKey::Enter
                    && !self.ctrl_key
                    && !self.meta_key
                    && !self.shift_key
                    && !self.alt_key
            }
        }
    }
}
