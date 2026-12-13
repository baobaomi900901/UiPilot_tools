use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
};

use serde::{Deserialize, Serialize};

#[cfg(windows)]
use crate::atomic_file::{quarantine_invalid, read_optional};
use crate::apps::{AppCache, Application};
use crate::atomic_file::{commit_with_backup, AtomicFileError, AtomicPaths};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WindowPosition {
    pub(crate) x: i32,
    pub(crate) y: i32,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ThemePreference {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WebSearchEngine {
    #[default]
    Bing,
    Baidu,
    Google,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum BuiltinFeature {
    #[cfg(any(windows, target_os = "macos"))]
    Ocr,
    #[cfg(any(windows, target_os = "macos"))]
    Translate,
    Find,
    Kill,
    Quicklinks,
    Screenshot,
    WebSearch,
}

impl BuiltinFeature {
    // These entries share their original command identities and persisted preferences.
    #[cfg(windows)]
    const RUNTIME_COMMANDS: [(Self, &'static str, &'static str); 2] = [
        (Self::Ocr, "ocr", "com.uipilot.ocr"),
        (Self::Translate, "translate", "com.uipilot.translate"),
    ];

    #[cfg(windows)]
    pub(crate) fn runtime_from_name(name: &str) -> Option<Self> {
        Self::RUNTIME_COMMANDS.iter().find(|(_, wire, _)| *wire == name).map(|entry| entry.0)
    }

    #[cfg(windows)]
    pub(crate) fn runtime_from_command(plugin_id: &str, command_id: &str) -> Option<Self> {
        if command_id != "default" {
            return None;
        }
        Self::RUNTIME_COMMANDS.iter().find(|(_, _, id)| *id == plugin_id).map(|entry| entry.0)
    }

    #[cfg(windows)]
    pub(crate) fn runtime_plugin_id(self) -> Option<&'static str> {
        Self::RUNTIME_COMMANDS.iter().find(|(feature, _, _)| *feature == self).map(|entry| entry.2)
    }

    #[cfg(windows)]
    pub(crate) fn managed(self) -> Option<ManagedBuiltinFeature> {
        match self {
            Self::Quicklinks => Some(ManagedBuiltinFeature::Quicklinks),
            Self::Screenshot => Some(ManagedBuiltinFeature::Screenshot),
            Self::WebSearch => Some(ManagedBuiltinFeature::WebSearch),
            Self::Ocr | Self::Translate | Self::Find | Self::Kill => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ManagedBuiltinFeature {
    #[cfg(target_os = "macos")]
    Ocr,
    #[cfg(target_os = "macos")]
    Translate,
    Screenshot,
    Quicklinks,
    WebSearch,
}

impl ManagedBuiltinFeature {
    #[cfg(target_os = "macos")]
    pub(crate) fn from_legacy_language_plugin(plugin_id: &str) -> Option<Self> {
        match plugin_id {
            "com.uipilot.ocr" => Some(Self::Ocr),
            "com.uipilot.translate" => Some(Self::Translate),
            _ => None,
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) const ALL: [Self; 5] = [Self::Screenshot, Self::Quicklinks, Self::WebSearch, Self::Ocr, Self::Translate];
    #[cfg(not(target_os = "macos"))]
    pub(crate) const ALL: [Self; 3] = [Self::Screenshot, Self::Quicklinks, Self::WebSearch];
    pub(crate) fn default_name(self) -> &'static str {
        match self {
            #[cfg(target_os = "macos")]
            Self::Ocr => "ocr",
            #[cfg(target_os = "macos")]
            Self::Translate => "translate",
            Self::Screenshot => "screenshot",
            Self::Quicklinks => "quicklinks",
            Self::WebSearch => "web-search",
        }
    }

    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            #[cfg(target_os = "macos")]
            "ocr" => Some(Self::Ocr),
            #[cfg(target_os = "macos")]
            "translate" => Some(Self::Translate),
            "screenshot" => Some(Self::Screenshot),
            "quicklinks" => Some(Self::Quicklinks),
            "webSearch" => Some(Self::WebSearch),
            _ => None,
        }
    }

    pub(crate) fn favorite_feature(self) -> BuiltinFeature {
        match self {
            #[cfg(target_os = "macos")]
            Self::Ocr => BuiltinFeature::Ocr,
            #[cfg(target_os = "macos")]
            Self::Translate => BuiltinFeature::Translate,
            Self::Screenshot => BuiltinFeature::Screenshot,
            Self::Quicklinks => BuiltinFeature::Quicklinks,
            Self::WebSearch => BuiltinFeature::WebSearch,
        }
    }
}

impl From<ManagedBuiltinFeature> for BuiltinFeature {
    fn from(feature: ManagedBuiltinFeature) -> Self {
        feature.favorite_feature()
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Settings {
    #[cfg(target_os = "macos")]
    #[serde(flatten)]
    additional: BTreeMap<String, serde_json::Value>,
    #[cfg(target_os = "macos")]
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) language_builtins_migrated: bool,
    pub(crate) hotkey: String,
    #[serde(default)]
    pub(crate) screenshot_hotkey: Option<String>,
    #[serde(default = "default_translation_selection_hotkey")]
    pub(crate) translation_selection_hotkey: Option<String>,
    #[serde(default)]
    pub(crate) builtin_hotkeys: BTreeMap<ManagedBuiltinFeature, String>,
    #[serde(default)]
    pub(crate) builtin_names: BTreeMap<ManagedBuiltinFeature, String>,
    #[serde(default)]
    pub(crate) screenshot_save_directory: Option<PathBuf>,
    pub(crate) autostart: bool,
    #[serde(default)]
    pub(crate) theme: ThemePreference,
    #[serde(default)]
    pub(crate) web_search_engine: WebSearchEngine,
    #[serde(default = "default_file_preview_enabled")]
    pub(crate) file_preview_enabled: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) favorite_builtin_features: BTreeSet<BuiltinFeature>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(crate) disabled_builtin_features: BTreeSet<BuiltinFeature>,
    #[serde(default)]
    pub(crate) use_counts: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) window_position: Option<WindowPosition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) find_window_position: Option<WindowPosition>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) plugin_window_positions: BTreeMap<String, WindowPosition>,
    #[serde(default)]
    pub(crate) public_plugin_command_hotkeys: BTreeMap<String, BTreeMap<String, String>>,
}

pub(crate) struct SettingsUpdate {
    pub(crate) hotkey: String,
    pub(crate) autostart: bool,
    pub(crate) theme: ThemePreference,
    pub(crate) web_search_engine: WebSearchEngine,
}

struct SettingsState {
    value: Settings,
    current_is_valid: bool,
    theme_revision: u64,
    file_preview_revision: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct FindPreferenceSnapshot {
    pub(crate) theme_revision: u64,
    pub(crate) theme: ThemePreference,
    pub(crate) file_preview_revision: u64,
    pub(crate) file_preview_enabled: bool,
}

#[derive(Clone)]
pub(crate) struct SettingsStore {
    paths: Arc<AtomicPaths>,
    state: Arc<Mutex<SettingsState>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SettingsError {
    InvalidDirectory,
    Storage,
    Serialize,
    UnknownApplication,
    CountOverflow,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            #[cfg(target_os = "macos")]
            additional: BTreeMap::new(),
            #[cfg(target_os = "macos")]
            language_builtins_migrated: false,
            hotkey: if cfg!(target_os = "macos") { "Alt+Space" } else { "Shift+Space" }.into(),
            screenshot_hotkey: None,
            translation_selection_hotkey: default_translation_selection_hotkey(),
            builtin_hotkeys: BTreeMap::new(),
            builtin_names: BTreeMap::new(),
            screenshot_save_directory: None,
            autostart: false,
            theme: ThemePreference::System,
            web_search_engine: WebSearchEngine::Bing,
            file_preview_enabled: default_file_preview_enabled(),
            favorite_builtin_features: BTreeSet::new(),
            disabled_builtin_features: BTreeSet::new(),
            use_counts: BTreeMap::new(),
            window_position: None,
            find_window_position: None,
            plugin_window_positions: BTreeMap::new(),
            public_plugin_command_hotkeys: BTreeMap::new(),
        }
    }
}

impl Settings {
    pub(crate) fn builtin_hotkey(&self, feature: ManagedBuiltinFeature) -> Option<&str> {
        if feature == ManagedBuiltinFeature::Screenshot {
            self.screenshot_hotkey.as_deref()
        } else {
            self.builtin_hotkeys.get(&feature).map(String::as_str)
        }
    }
    pub(crate) fn builtin_command(&self, feature: ManagedBuiltinFeature) -> String {
        format!(
            "/{}",
            self.builtin_names
                .get(&feature)
                .map(String::as_str)
                .unwrap_or(feature.default_name())
        )
    }
    pub(crate) fn builtin_feature_enabled(&self, feature: impl Into<BuiltinFeature>) -> bool {
        !self.disabled_builtin_features.contains(&feature.into())
    }
}

fn default_translation_selection_hotkey() -> Option<String> {
    Some("Alt+A".into())
}

fn default_file_preview_enabled() -> bool {
    true
}

impl fmt::Display for SettingsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidDirectory => {
                "screenshot save directory must be an existing absolute directory"
            }
            Self::Storage => "settings storage failed",
            Self::Serialize => "settings serialization failed",
            Self::UnknownApplication => "settings application is unknown",
            Self::CountOverflow => "settings count overflow",
        })
    }
}

impl std::error::Error for SettingsError {}

impl From<AtomicFileError> for SettingsError {
    fn from(_: AtomicFileError) -> Self {
        Self::Storage
    }
}

impl SettingsStore {
    pub(crate) fn load(app_data_dir: &Path) -> Result<Self, SettingsError> {
        #[cfg(windows)]
        let paths = {
            fs::create_dir_all(app_data_dir).map_err(|_| SettingsError::Storage)?;
            Arc::new(AtomicPaths::new(app_data_dir, "settings.json"))
        };
        #[cfg(target_os = "macos")]
        let paths = Arc::new(AtomicPaths::open(app_data_dir, "settings.json")?);

        if let Some(value) = load_candidate(&paths, paths.current())? {
            return Ok(Self {
                paths,
                state: Arc::new(Mutex::new(SettingsState {
                    value,
                    current_is_valid: true,
                    theme_revision: 0,
                    file_preview_revision: 0,
                })),
            });
        }
        if let Some(value) = load_candidate(&paths, paths.backup())? {
            return Ok(Self {
                paths,
                state: Arc::new(Mutex::new(SettingsState {
                    value,
                    current_is_valid: false,
                    theme_revision: 0,
                    file_preview_revision: 0,
                })),
            });
        }

        Ok(Self {
            paths,
            state: Arc::new(Mutex::new(SettingsState {
                value: Settings::default(),
                current_is_valid: false,
                theme_revision: 0,
                file_preview_revision: 0,
            })),
        })
    }

    pub(crate) fn decorate_applications(&self, applications: &mut [Application]) {
        let state = self.state.lock().expect("settings lock poisoned");
        for application in applications {
            application.use_count = state
                .value
                .use_counts
                .get(&application.app_id)
                .copied()
                .unwrap_or_default();
        }
    }

    pub(crate) fn update_user_settings(&self, update: SettingsUpdate) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");

        let mut candidate = state.value.clone();
        candidate.hotkey = update.hotkey;
        candidate.autostart = update.autostart;
        candidate.theme = update.theme;
        candidate.web_search_engine = update.web_search_engine;
        self.persist(&mut state, candidate)
    }

    pub(crate) fn update_hotkey(&self, hotkey: String) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate.hotkey = hotkey;
        self.persist(&mut state, candidate)
    }

    // Execute only the admission/side effect here; do not reenter SettingsStore.
    pub(crate) fn with_enabled_builtin<T>(
        &self,
        feature: impl Into<BuiltinFeature>,
        action: impl FnOnce() -> T,
    ) -> Result<T, ()> {
        let state = self.state.lock().map_err(|_| ())?;
        if !state.value.builtin_feature_enabled(feature) {
            return Err(());
        }
        Ok(action())
    }

    pub(crate) fn with_enabled_builtin_settings<T>(
        &self,
        feature: ManagedBuiltinFeature,
        action: impl FnOnce(&Settings) -> T,
    ) -> Result<T, ()> {
        let state = self.state.lock().map_err(|_| ())?;
        if !state.value.builtin_feature_enabled(feature) {
            return Err(());
        }
        Ok(action(&state.value))
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn migrate_language_builtins(
        &self,
        preferences: Vec<(ManagedBuiltinFeature, bool, crate::public_plugins::management_macos::CommandPreference)>,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        if state.value.language_builtins_migrated { return Ok(()); }
        let mut candidate = state.value.clone();
        for (feature, enabled, preference) in preferences {
            if !enabled { candidate.disabled_builtin_features.insert(feature.into()); }
            if preference.favorite { candidate.favorite_builtin_features.insert(feature.into()); }
            if let Some(name) = preference.name_override { candidate.builtin_names.entry(feature).or_insert(name); }
            if let Some(chord) = preference.hotkey { candidate.builtin_hotkeys.entry(feature).or_insert(chord); }
        }
        candidate.language_builtins_migrated = true;
        self.persist(&mut state, candidate)
    }

    pub(crate) fn set_builtin_feature_enabled(
        &self,
        feature: impl Into<BuiltinFeature>,
        enabled: bool,
    ) -> Result<(), SettingsError> {
        self.set_builtin_feature_enabled_then(feature.into(), enabled, || {})
    }

    // Keep service cancellation ordered with settings commits and new request admission.
    pub(crate) fn set_builtin_feature_enabled_then(
        &self,
        feature: BuiltinFeature,
        enabled: bool,
        after_change: impl FnOnce(),
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        if enabled {
            candidate.disabled_builtin_features.remove(&feature);
        } else {
            candidate.disabled_builtin_features.insert(feature);
        }
        if candidate == state.value {
            return Ok(());
        }
        self.persist(&mut state, candidate)?;
        after_change();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn set_builtin_feature_name(
        &self,
        feature: ManagedBuiltinFeature,
        name: Option<String>,
    ) -> Result<(), SettingsError> {
        self.set_builtin_feature_name_checked(feature, name, |_| true)
    }

    pub(crate) fn set_builtin_feature_name_checked(
        &self,
        feature: ManagedBuiltinFeature,
        name: Option<String>,
        allowed: impl FnOnce(&str) -> bool,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        if name.as_deref().is_some_and(|value| !allowed(value)) {
            return Err(SettingsError::Storage);
        }
        let mut candidate = state.value.clone();
        match name {
            Some(name) => {
                candidate.builtin_names.insert(feature, name);
            }
            None => {
                candidate.builtin_names.remove(&feature);
            }
        }
        if candidate == state.value {
            return Ok(());
        }
        self.persist(&mut state, candidate)
    }

    pub(crate) fn set_builtin_hotkey(
        &self,
        feature: ManagedBuiltinFeature,
        hotkey: Option<String>,
    ) -> Result<(), SettingsError> {
        if feature == ManagedBuiltinFeature::Screenshot {
            return self.set_screenshot_hotkey(hotkey);
        }
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        match hotkey {
            Some(hotkey) => {
                candidate.builtin_hotkeys.insert(feature, hotkey);
            }
            None => {
                candidate.builtin_hotkeys.remove(&feature);
            }
        }
        if candidate == state.value {
            return Ok(());
        }
        self.persist(&mut state, candidate)
    }
    pub(crate) fn set_screenshot_hotkey(
        &self,
        hotkey: Option<String>,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate.screenshot_hotkey = hotkey;
        self.persist(&mut state, candidate)
    }

    pub(crate) fn set_translation_selection_hotkey(
        &self,
        hotkey: Option<String>,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate.translation_selection_hotkey = hotkey;
        self.persist(&mut state, candidate)
    }

    pub(crate) fn set_screenshot_save_directory(
        &self,
        directory: Option<PathBuf>,
    ) -> Result<(), SettingsError> {
        if directory.as_ref().is_some_and(|path| {
            !path.is_absolute() || !fs::metadata(path).is_ok_and(|metadata| metadata.is_dir())
        }) {
            return Err(SettingsError::InvalidDirectory);
        }
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate.screenshot_save_directory = directory;
        self.persist(&mut state, candidate)
    }

    /// Resolve once at session admission. Never fall back after a custom path fails.
    pub(crate) fn screenshot_save_directory_with(
        &self,
        desktop: impl FnOnce() -> Option<PathBuf>,
    ) -> Option<PathBuf> {
        self.snapshot().screenshot_save_directory.or_else(desktop)
    }

    pub(crate) fn set_command_hotkey(
        &self,
        plugin_id: &str,
        command_id: &str,
        hotkey: Option<String>,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        if let Some(hotkey) = hotkey {
            candidate
                .public_plugin_command_hotkeys
                .entry(plugin_id.into())
                .or_default()
                .insert(command_id.into(), hotkey);
        } else if let Some(commands) = candidate.public_plugin_command_hotkeys.get_mut(plugin_id) {
            commands.remove(command_id);
            if commands.is_empty() {
                candidate.public_plugin_command_hotkeys.remove(plugin_id);
            }
        }
        self.persist(&mut state, candidate)
    }

    pub(crate) fn prune_command_hotkeys(
        &self,
        installed: &BTreeMap<String, BTreeSet<String>>,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate
            .public_plugin_command_hotkeys
            .retain(|plugin, commands| {
                commands.retain(|command, _| {
                    installed
                        .get(plugin)
                        .is_some_and(|ids| ids.contains(command))
                });
                !commands.is_empty()
            });
        if candidate == state.value {
            return Ok(());
        }
        self.persist(&mut state, candidate)
    }

    pub(crate) fn remove_command_hotkeys(&self, plugin_id: &str) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate.public_plugin_command_hotkeys.remove(plugin_id);
        if candidate == state.value {
            return Ok(());
        }
        self.persist(&mut state, candidate)
    }

    pub(crate) fn increment_use_count(
        &self,
        app_id: &str,
        cache: &AppCache,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        if !cache.contains(app_id) {
            return Err(SettingsError::UnknownApplication);
        }

        let mut candidate = state.value.clone();
        let count = candidate.use_counts.entry(app_id.into()).or_default();
        *count = count.checked_add(1).ok_or(SettingsError::CountOverflow)?;
        self.persist(&mut state, candidate)
    }

    pub(crate) fn set_web_search_engine(
        &self,
        engine: WebSearchEngine,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate.web_search_engine = engine;
        self.persist(&mut state, candidate)
    }

    pub(crate) fn set_builtin_feature_favorite(
        &self,
        feature: BuiltinFeature,
        favorite: bool,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        if favorite {
            candidate.favorite_builtin_features.insert(feature);
        } else {
            candidate.favorite_builtin_features.remove(&feature);
        }
        self.persist(&mut state, candidate)
    }

    pub(crate) fn set_file_preview_enabled(&self, enabled: bool) -> Result<(), SettingsError> {
        self.set_file_preview_enabled_with_revision(enabled)
            .map(|_| ())
    }

    pub(crate) fn set_file_preview_enabled_with_revision(
        &self,
        enabled: bool,
    ) -> Result<u64, SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let revision = state
            .file_preview_revision
            .checked_add(1)
            .ok_or(SettingsError::CountOverflow)?;
        let mut candidate = state.value.clone();
        candidate.file_preview_enabled = enabled;
        self.persist(&mut state, candidate)?;
        state.file_preview_revision = revision;
        Ok(revision)
    }

    pub(crate) fn set_theme_preference_with_revision(
        &self,
        theme: ThemePreference,
    ) -> Result<u64, SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let revision = state
            .theme_revision
            .checked_add(1)
            .ok_or(SettingsError::CountOverflow)?;
        let mut candidate = state.value.clone();
        candidate.theme = theme;
        self.persist(&mut state, candidate)?;
        state.theme_revision = revision;
        Ok(revision)
    }

    pub(crate) fn find_preference_snapshot(&self) -> FindPreferenceSnapshot {
        let state = self.state.lock().expect("settings lock poisoned");
        FindPreferenceSnapshot {
            theme_revision: state.theme_revision,
            theme: state.value.theme,
            file_preview_revision: state.file_preview_revision,
            file_preview_enabled: state.value.file_preview_enabled,
        }
    }

    pub(crate) fn set_window_position(
        &self,
        position: WindowPosition,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate.window_position = Some(position);
        self.persist(&mut state, candidate)
    }

    pub(crate) fn window_position(&self) -> Option<WindowPosition> {
        self.state
            .lock()
            .expect("settings lock poisoned")
            .value
            .window_position
    }

    pub(crate) fn set_find_window_position(
        &self,
        position: WindowPosition,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate.find_window_position = Some(position);
        self.persist(&mut state, candidate)
    }

    pub(crate) fn find_window_position(&self) -> Option<WindowPosition> {
        self.state
            .lock()
            .expect("settings lock poisoned")
            .value
            .find_window_position
    }
    pub(crate) fn set_plugin_window_position(
        &self,
        plugin_id: &str,
        position: WindowPosition,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate
            .plugin_window_positions
            .insert(plugin_id.to_owned(), position);
        self.persist(&mut state, candidate)
    }

    pub(crate) fn plugin_window_position(&self, plugin_id: &str) -> Option<WindowPosition> {
        self.state
            .lock()
            .expect("settings lock poisoned")
            .value
            .plugin_window_positions
            .get(plugin_id)
            .copied()
    }

    pub(crate) fn remove_plugin_window_position(
        &self,
        plugin_id: &str,
    ) -> Result<(), SettingsError> {
        let mut state = self.state.lock().expect("settings lock poisoned");
        let mut candidate = state.value.clone();
        candidate.plugin_window_positions.remove(plugin_id);
        self.persist(&mut state, candidate)
    }
    pub(crate) fn snapshot(&self) -> Settings {
        self.state
            .lock()
            .expect("settings lock poisoned")
            .value
            .clone()
    }

    fn persist(
        &self,
        state: &mut MutexGuard<'_, SettingsState>,
        candidate: Settings,
    ) -> Result<(), SettingsError> {
        let previous_bytes =
            serde_json::to_vec(&state.value).map_err(|_| SettingsError::Serialize)?;
        let candidate_bytes =
            serde_json::to_vec(&candidate).map_err(|_| SettingsError::Serialize)?;
        let previous = state.current_is_valid.then_some(previous_bytes.as_slice());
        commit_with_backup(&self.paths, previous, &candidate_bytes)?;
        let theme_revision = state.theme_revision;
        let file_preview_revision = state.file_preview_revision;
        **state = SettingsState {
            value: candidate,
            current_is_valid: true,
            theme_revision,
            file_preview_revision,
        };
        Ok(())
    }
}

fn load_candidate(_paths: &AtomicPaths, path: &Path) -> Result<Option<Settings>, SettingsError> {
    #[cfg(target_os = "macos")]
    let source = _paths.read_optional(path)?;
    #[cfg(windows)]
    let source = read_optional(path)?;
    let Some(bytes) = source else {
        return Ok(None);
    };
    match serde_json::from_slice::<Settings>(&bytes) {
        Ok(settings) if valid_settings(&settings) => {
            #[cfg(target_os = "macos")]
            let settings = {
                let mut settings = settings;
                settings.additional.remove("researchId");
                settings.additional.remove("aliases");
                settings
            };
            Ok(Some(settings))
        },
        _ => {
            #[cfg(target_os = "macos")]
            _paths.quarantine_invalid(path)?;
            #[cfg(windows)]
            quarantine_invalid(path)?;
            Ok(None)
        }
    }
}

fn valid_settings(settings: &Settings) -> bool {
    settings
        .use_counts
        .keys()
        .all(|app_id| valid_app_id(app_id))
}

fn valid_app_id(value: &str) -> bool {
    value.len() == 68
        && value.starts_with("app-")
        && value[4..]
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

#[cfg(test)]
mod tests {
    #[test]
    fn builtin_names_default_persist_and_reset_independently() {
        let dir = TestDir::new("builtin-aliases");
        let store = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(
            store
                .snapshot()
                .builtin_command(ManagedBuiltinFeature::Screenshot),
            "/screenshot"
        );
        store
            .set_builtin_feature_name(ManagedBuiltinFeature::Screenshot, Some("shared".into()))
            .unwrap();
        store
            .set_builtin_feature_name(ManagedBuiltinFeature::Quicklinks, Some("shared".into()))
            .unwrap();
        drop(store);
        let restored = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(
            restored
                .snapshot()
                .builtin_command(ManagedBuiltinFeature::Screenshot),
            "/shared"
        );
        assert_eq!(
            restored
                .snapshot()
                .builtin_command(ManagedBuiltinFeature::Quicklinks),
            "/shared"
        );
        restored
            .set_builtin_feature_name(ManagedBuiltinFeature::Screenshot, None)
            .unwrap();
        assert_eq!(
            restored
                .snapshot()
                .builtin_command(ManagedBuiltinFeature::Screenshot),
            "/screenshot"
        );
        assert_eq!(
            restored
                .snapshot()
                .builtin_command(ManagedBuiltinFeature::Quicklinks),
            "/shared"
        );
    }
    #[test]
    #[cfg(windows)]
    fn screenshot_admission_and_disable_have_one_order_and_keep_existing_session() {
        use crate::screenshot::{
            model::ScreenshotMode,
            service::{Begin, Origin, ScreenshotService},
        };
        use std::sync::{Arc, Barrier};
        let dir = TestDir::new("builtin-admission-order");
        let store = SettingsStore::load(dir.path()).unwrap();
        let service = Arc::new(ScreenshotService::default());
        let entered = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let worker_store = store.clone();
        let worker_service = service.clone();
        let worker_entered = entered.clone();
        let worker_release = release.clone();
        let start = std::thread::spawn(move || {
            worker_store
                .with_enabled_builtin(ManagedBuiltinFeature::Screenshot, || {
                    worker_entered.wait();
                    worker_release.wait();
                    worker_service
                        .begin(ScreenshotMode::Region, Origin::Launcher)
                        .unwrap()
                })
                .unwrap()
        });
        entered.wait();
        let disable_store = store.clone();
        let disable = std::thread::spawn(move || {
            disable_store
                .set_builtin_feature_enabled(ManagedBuiltinFeature::Screenshot, false)
                .unwrap()
        });
        release.wait();
        let Begin::Capture(ticket) = start.join().unwrap() else {
            panic!("capture must be admitted first")
        };
        disable.join().unwrap();
        assert_eq!(service.current_ticket(), Some(ticket));
        for origin in [Origin::Launcher, Origin::Hotkey] {
            assert!(store
                .with_enabled_builtin(ManagedBuiltinFeature::Screenshot, || service
                    .begin(ScreenshotMode::Region, origin))
                .is_err());
        }
        assert_eq!(service.current_ticket(), Some(ticket));
    }

    #[test]
    fn disabled_builtin_rejects_stale_actions() {
        let dir = TestDir::new("builtin-action-gate");
        let store = SettingsStore::load(dir.path()).unwrap();
        let admitted = std::cell::Cell::new(0);
        for feature in ManagedBuiltinFeature::ALL {
            store
                .with_enabled_builtin(feature, || admitted.set(admitted.get() + 1))
                .unwrap();
            store.set_builtin_feature_enabled(feature, false).unwrap();
            assert!(store
                .with_enabled_builtin(feature, || admitted.set(admitted.get() + 100))
                .is_err());
        }
        assert_eq!(admitted.get(), ManagedBuiltinFeature::ALL.len());
    }

    #[test]
    fn screenshot_directory_missing_field_migrates_and_custom_and_default_survive_restart() {
        let dir = TestDir::new("screenshot-directory");
        fs::write(
            dir.path().join("settings.json"),
            br#"{"hotkey":"Alt+Space","autostart":false}"#,
        )
        .unwrap();
        let store = SettingsStore::load(dir.path()).unwrap();
        assert!(store.snapshot().screenshot_save_directory.is_none());
        assert_eq!(
            serde_json::to_value(store.snapshot())
                .unwrap()
                .get("screenshotSaveDirectory"),
            Some(&serde_json::Value::Null)
        );
        store
            .set_screenshot_save_directory(Some(dir.path().to_path_buf()))
            .unwrap();
        let session =
            store.screenshot_save_directory_with(|| panic!("custom path must not resolve desktop"));
        store
            .update_user_settings(SettingsUpdate {
                hotkey: "Shift+Space".into(),
                autostart: true,
                theme: ThemePreference::Dark,
                web_search_engine: WebSearchEngine::Google,
            })
            .unwrap();
        let restarted = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(
            restarted.snapshot().screenshot_save_directory.as_deref(),
            Some(dir.path())
        );
        restarted.set_screenshot_save_directory(None).unwrap();
        let restored = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(
            restored.screenshot_save_directory_with(|| Some(dir.path().join("redirected-desktop"))),
            Some(dir.path().join("redirected-desktop"))
        );
        assert_eq!(
            session.as_deref(),
            Some(dir.path()),
            "a running session retains its committed snapshot"
        );
    }

    #[test]
    fn screenshot_directory_rejects_relative_missing_and_file_paths_without_changing_preference() {
        let dir = TestDir::new("screenshot-directory-invalid");
        let store = SettingsStore::load(dir.path()).unwrap();
        let file = dir.path().join("file");
        fs::write(&file, b"x").unwrap();
        for path in [
            PathBuf::from("relative"),
            PathBuf::new(),
            dir.path().join("missing"),
            file,
        ] {
            assert!(store.set_screenshot_save_directory(Some(path)).is_err());
            assert!(store.snapshot().screenshot_save_directory.is_none());
        }
    }

    #[test]
    fn screenshot_directory_deleted_after_commit_remains_session_target_after_restart() {
        let dir = TestDir::new("screenshot-directory-deleted");
        let target = dir.path().join("shots");
        fs::create_dir(&target).unwrap();
        let store = SettingsStore::load(dir.path()).unwrap();
        store
            .set_screenshot_save_directory(Some(target.clone()))
            .unwrap();
        let session = store.screenshot_save_directory_with(|| panic!("custom path"));
        fs::remove_dir(&target).unwrap();
        let restarted = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(
            restarted.screenshot_save_directory_with(|| panic!(
                "deleted custom path must not fall back"
            )),
            Some(target.clone())
        );
        assert_eq!(session, Some(target));
    }

    #[test]
    fn screenshot_directory_persistence_failure_retains_committed_value() {
        let dir = TestDir::new("screenshot-directory-write-failed");
        let store = SettingsStore::load(dir.path()).unwrap();
        store
            .set_screenshot_save_directory(Some(dir.path().to_path_buf()))
            .unwrap();
        fs::remove_file(dir.path().join("settings.json")).unwrap();
        fs::create_dir(dir.path().join("settings.json")).unwrap();
        assert!(store.set_screenshot_save_directory(None).is_err());
        assert_eq!(
            store.snapshot().screenshot_save_directory.as_deref(),
            Some(dir.path())
        );
    }
    #[test]
    fn screenshot_preference_defaults_to_null_and_survives_unrelated_saves_and_restart() {
        let dir = TestDir::new("screenshot-hotkey");
        let store = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(
            serde_json::to_value(store.snapshot()).unwrap()["screenshotHotkey"],
            serde_json::Value::Null
        );
        store
            .set_command_hotkey("com.example.saved", "default", Some("Ctrl+N".into()))
            .unwrap();
        store.set_screenshot_hotkey(Some("Ctrl+P".into())).unwrap();
        store
            .update_user_settings(SettingsUpdate {
                hotkey: "Alt+Space".into(),
                autostart: false,
                theme: ThemePreference::Dark,
                web_search_engine: WebSearchEngine::Bing,
            })
            .unwrap();
        let restored = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(
            restored.snapshot().screenshot_hotkey.as_deref(),
            Some("Ctrl+P")
        );
        restored.set_screenshot_hotkey(None).unwrap();
        assert!(restored
            .snapshot()
            .public_plugin_command_hotkeys
            .contains_key("com.example.saved"));
    }
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::*;
    use std::{sync::{Arc, Barrier}, thread};
    use crate::apps::{AppCache, Application, ApplicationLaunchTarget};

    const APP_A: &str = "app-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const APP_B: &str = "app-bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const APP_ABSENT: &str = "app-cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(label: &str) -> Self {
            let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "uipilot-settings-{label}-{}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }

        fn path(&self) -> &Path {
            &self.0
        }

        fn current(&self) -> PathBuf {
            self.0.join("settings.json")
        }

        fn backup(&self) -> PathBuf {
            self.0.join("settings.json.backup")
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            if self.0.exists() {
                fs::remove_dir_all(&self.0).unwrap();
            }
        }
    }

    fn application(app_id: &str, display_name: &str) -> Application {
        Application {
            app_id: app_id.into(),
            #[cfg(target_os = "macos")]
            search_aliases: Vec::new(),
            display_name: display_name.into(),
            target: ApplicationLaunchTarget::Shortcut {
                shortcut: PathBuf::from(r"C:\Menu\App.lnk"),
                executable: None,
            },
            icon: None,
            use_count: 0,
        }
    }

    fn cache(apps: &[(&str, &str)]) -> AppCache {
        AppCache::from_apps(
            apps.iter()
                .map(|(app_id, name)| application(app_id, name))
                .collect(),
        )
    }

    fn write_settings(path: &Path, settings: &Settings) {
        fs::write(path, serde_json::to_vec(settings).unwrap()).unwrap();
    }

    fn update() -> SettingsUpdate {
        SettingsUpdate {
            hotkey: "Alt+Space".into(),
            autostart: false,
            theme: ThemePreference::System,
            web_search_engine: WebSearchEngine::Bing,
        }
    }

    fn read_current(dir: &TestDir) -> Settings {
        serde_json::from_slice(&fs::read(dir.current()).unwrap()).unwrap()
    }

    fn read_backup(dir: &TestDir) -> Settings {
        serde_json::from_slice(&fs::read(dir.backup()).unwrap()).unwrap()
    }

    #[test]
    fn managed_builtin_settings_default_roundtrip_and_failed_save() {
        let dir = TestDir::new("managed-builtins");
        fs::write(
            dir.current(),
            br#"{"hotkey":"Shift+Space","autostart":false}"#,
        )
        .unwrap();
        let store = SettingsStore::load(dir.path()).unwrap();
        for feature in ManagedBuiltinFeature::ALL {
            assert!(store.snapshot().builtin_feature_enabled(feature));
        }
        assert!(serde_json::from_str::<ManagedBuiltinFeature>("\"find\"").is_err());
        store
            .set_builtin_feature_enabled(ManagedBuiltinFeature::Screenshot, false)
            .unwrap();
        let reloaded = SettingsStore::load(dir.path()).unwrap();
        assert!(!reloaded
            .snapshot()
            .builtin_feature_enabled(ManagedBuiltinFeature::Screenshot));
        assert!(reloaded
            .snapshot()
            .builtin_feature_enabled(ManagedBuiltinFeature::Quicklinks));
        reloaded
            .set_builtin_feature_enabled(ManagedBuiltinFeature::Screenshot, true)
            .unwrap();
        assert!(SettingsStore::load(dir.path())
            .unwrap()
            .snapshot()
            .builtin_feature_enabled(ManagedBuiltinFeature::Screenshot));
        reloaded
            .set_builtin_feature_enabled(ManagedBuiltinFeature::Screenshot, false)
            .unwrap();
        assert_eq!(
            ManagedBuiltinFeature::Screenshot.favorite_feature(),
            BuiltinFeature::Screenshot
        );
        assert_eq!(
            ManagedBuiltinFeature::Quicklinks.favorite_feature(),
            BuiltinFeature::Quicklinks
        );
        assert_eq!(
            ManagedBuiltinFeature::WebSearch.favorite_feature(),
            BuiltinFeature::WebSearch
        );
        fs::remove_file(dir.current()).unwrap();
        fs::create_dir(dir.current()).unwrap();
        assert!(reloaded
            .set_builtin_feature_enabled(ManagedBuiltinFeature::Screenshot, true)
            .is_err());
        assert!(!reloaded
            .snapshot()
            .builtin_feature_enabled(ManagedBuiltinFeature::Screenshot));
    }

    #[test]
    fn command_hotkey_settings_default_roundtrip_preserve_and_prune() {
        let dir = TestDir::new("command-hotkeys");
        let store = SettingsStore::load(dir.path()).unwrap();
        assert!(store.snapshot().public_plugin_command_hotkeys.is_empty());
        store
            .set_command_hotkey("com.example.notes", "default", Some("Ctrl+N".into()))
            .unwrap();
        store.update_hotkey("Alt+Space".into()).unwrap();
        assert_eq!(
            store.snapshot().public_plugin_command_hotkeys["com.example.notes"]["default"],
            "Ctrl+N"
        );
        let reloaded = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(reloaded.snapshot(), store.snapshot());
        store.prune_command_hotkeys(&BTreeMap::new()).unwrap();
        assert!(store.snapshot().public_plugin_command_hotkeys.is_empty());
    }

    #[test]
    #[cfg(windows)]
    fn default_hotkey_is_shift_space() {
        assert_eq!(Settings::default().hotkey, "Shift+Space");
    }

    #[test]
    fn web_search_engine_defaults_and_round_trips_strict_values() {
        let legacy: Settings = serde_json::from_value(serde_json::json!({
            "hotkey": "Shift+Space",
            "autostart": false
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(legacy).unwrap()["webSearchEngine"],
            "bing"
        );

        for engine in ["bing", "baidu", "google"] {
            let value: Settings = serde_json::from_value(serde_json::json!({
                "hotkey": "Shift+Space",
                "autostart": false,
                "webSearchEngine": engine
            }))
            .unwrap();
            assert_eq!(
                serde_json::to_value(value).unwrap()["webSearchEngine"],
                engine
            );
        }
        assert!(serde_json::from_value::<Settings>(serde_json::json!({
            "hotkey": "Shift+Space",
            "autostart": false,
            "webSearchEngine": "unknown"
        }))
        .is_err());
    }

    #[test]
    fn builtin_feature_favorites_default_persist_and_do_not_overwrite_other_settings() {
        let dir = TestDir::new("builtin-feature-favorites");
        let initial = Settings {
            hotkey: "Alt+Space".into(),
            autostart: true,
            theme: ThemePreference::Dark,
            web_search_engine: WebSearchEngine::Google,
            ..Settings::default()
        };
        write_settings(&dir.current(), &initial);

        let store = SettingsStore::load(dir.path()).unwrap();
        assert!(store.snapshot().favorite_builtin_features.is_empty());
        store
            .set_builtin_feature_favorite(BuiltinFeature::Find, true)
            .unwrap();
        store
            .set_builtin_feature_favorite(BuiltinFeature::Quicklinks, true)
            .unwrap();
        store
            .set_builtin_feature_favorite(BuiltinFeature::WebSearch, true)
            .unwrap();
        store
            .set_builtin_feature_favorite(BuiltinFeature::Screenshot, true)
            .unwrap();
        drop(store);

        let reloaded = SettingsStore::load(dir.path()).unwrap();
        let favorited = reloaded.snapshot();
        assert_eq!(favorited.hotkey, "Alt+Space");
        assert!(favorited.autostart);
        assert_eq!(favorited.theme, ThemePreference::Dark);
        assert_eq!(favorited.web_search_engine, WebSearchEngine::Google);
        assert_eq!(
            favorited.favorite_builtin_features,
            BTreeSet::from([
                BuiltinFeature::Find,
                BuiltinFeature::Quicklinks,
                BuiltinFeature::Screenshot,
                BuiltinFeature::WebSearch
            ])
        );

        reloaded
            .set_builtin_feature_favorite(BuiltinFeature::Find, false)
            .unwrap();
        drop(reloaded);

        assert_eq!(
            SettingsStore::load(dir.path())
                .unwrap()
                .snapshot()
                .favorite_builtin_features,
            BTreeSet::from([
                BuiltinFeature::Quicklinks,
                BuiltinFeature::Screenshot,
                BuiltinFeature::WebSearch
            ])
        );
    }

    #[test]
    fn invalid_web_search_engine_uses_existing_backup_recovery() {
        let dir = TestDir::new("invalid-web-search-engine");
        fs::write(
            dir.current(),
            br#"{"hotkey":"Ctrl+Space","autostart":false,"webSearchEngine":"unknown"}"#,
        )
        .unwrap();
        fs::write(
            dir.backup(),
            br#"{"hotkey":"Alt+Space","autostart":false,"webSearchEngine":"bing"}"#,
        )
        .unwrap();

        let store = SettingsStore::load(dir.path()).unwrap();

        assert_eq!(store.snapshot().hotkey, "Alt+Space");
        assert!(!dir.current().exists());
    }
    #[test]
    fn theme_defaults_system_and_round_trips_all_values() {
        let dir = TestDir::new("theme-legacy");
        let legacy = serde_json::json!({
            "hotkey": "Alt+Space",
            "autostart": false,
            "filePreviewEnabled": true,
            "useCounts": {},
            "windowPosition": null
        });
        fs::write(dir.current(), serde_json::to_vec(&legacy).unwrap()).unwrap();
        let store = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(store.snapshot().theme, ThemePreference::System);

        for theme in [
            ThemePreference::System,
            ThemePreference::Dark,
            ThemePreference::Light,
        ] {
            store.set_theme_preference_with_revision(theme).unwrap();
            assert_eq!(store.snapshot().theme, theme);
            assert_eq!(
                SettingsStore::load(dir.path()).unwrap().snapshot().theme,
                theme
            );
        }
    }

    #[test]
    fn theme_preference_updates_only_theme() {
        let dir = TestDir::new("theme-isolated");
        let initial = Settings {
            hotkey: "DoubleCtrl".into(),
            autostart: true,
            file_preview_enabled: false,
            window_position: Some(WindowPosition { x: 12, y: 34 }),
            ..Settings::default()
        };
        write_settings(&dir.current(), &initial);
        let store = SettingsStore::load(dir.path()).unwrap();
        let before = store.snapshot();
        store
            .set_theme_preference_with_revision(ThemePreference::Dark)
            .unwrap();

        assert_eq!(
            store.snapshot(),
            Settings {
                theme: ThemePreference::Dark,
                ..before
            }
        );
    }

    #[test]
    fn invalid_theme_rejects_the_candidate() {
        let dir = TestDir::new("theme-invalid");
        fs::write(
            dir.current(),
            br#"{"hotkey":"Alt+Space","autostart":false,"theme":"sepia"}"#,
        )
        .unwrap();

        let store = SettingsStore::load(dir.path()).unwrap();

        assert_eq!(store.snapshot(), Settings::default());
    }

    #[test]
    fn missing_files_load_defaults() {
        let dir = TestDir::new("defaults");

        let store = SettingsStore::load(dir.path()).unwrap();

        assert_eq!(store.snapshot(), Settings::default());
    }

    #[test]
    fn valid_current_has_priority_over_backup() {
        let dir = TestDir::new("current-priority");
        let current = Settings {
            hotkey: "Ctrl+Space".into(),
            ..Settings::default()
        };
        let backup = Settings {
            hotkey: "DoubleCtrl".into(),
            ..Settings::default()
        };
        write_settings(&dir.current(), &current);
        write_settings(&dir.backup(), &backup);

        let store = SettingsStore::load(dir.path()).unwrap();

        assert_eq!(store.snapshot(), current);
    }

    #[test]
    fn invalid_current_is_quarantined_and_valid_backup_is_loaded() {
        let dir = TestDir::new("backup-recovery");
        fs::write(dir.current(), b"not-json").unwrap();
        let backup = Settings {
            hotkey: "DoubleCtrl".into(),
            ..Settings::default()
        };
        write_settings(&dir.backup(), &backup);

        let store = SettingsStore::load(dir.path()).unwrap();

        assert_eq!(store.snapshot(), backup);
        assert!(!dir.current().exists());
        assert!(fs::read_dir(dir.path()).unwrap().any(|entry| entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with("settings.json.invalid-")));
    }

    #[test]
    fn invalid_current_and_backup_are_quarantined_before_defaults() {
        let dir = TestDir::new("invalid-both");
        fs::write(dir.current(), b"not-json").unwrap();
        fs::write(dir.backup(), b"also-not-json").unwrap();

        let store = SettingsStore::load(dir.path()).unwrap();

        assert_eq!(store.snapshot(), Settings::default());
        assert!(!dir.current().exists());
        assert!(!dir.backup().exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn malformed_app_id_invalidates_the_whole_file() {
        let dir = TestDir::new("bad-app-id");
        fs::write(
            dir.current(),
            br#"{"hotkey":"Alt+Space","autostart":false,"researchId":null,"useCounts":{"app-BAD":1}}"#,
        )
        .unwrap();

        let store = SettingsStore::load(dir.path()).unwrap();

        assert_eq!(store.snapshot(), Settings::default());
        assert!(!dir.current().exists());
    }

    #[test]
    fn valid_temporarily_absent_app_ids_are_preserved_on_load() {
        let dir = TestDir::new("absent-id");
        let persisted = Settings {
            use_counts: BTreeMap::from([(APP_ABSENT.into(), 4)]),
            ..Settings::default()
        };
        write_settings(&dir.current(), &persisted);

        let store = SettingsStore::load(dir.path()).unwrap();

        assert_eq!(store.snapshot(), persisted);
    }

    #[test]
    fn missing_use_counts_loads_as_an_empty_map() {
        let dir = TestDir::new("missing-use-counts");
        fs::write(
            dir.current(),
            br#"{"hotkey":"Alt+Space","autostart":false,"researchId":"legacy"}"#,
        )
        .unwrap();

        let store = SettingsStore::load(dir.path()).unwrap();

        assert_eq!(store.snapshot().hotkey, "Alt+Space");
        assert!(store.snapshot().use_counts.is_empty());
    }

    #[test]
    fn legacy_aliases_are_dropped_on_next_write() {
        let dir = TestDir::new("drop-legacy-aliases");
        fs::write(
            dir.current(),
            format!(
                r#"{{"hotkey":"Alt+Space","autostart":false,"filePreviewEnabled":true,"researchId":"study_01","aliases":{{"{APP_A}":["legacy"]}},"useCounts":{{}}}}"#
            ),
        )
        .unwrap();

        let store = SettingsStore::load(dir.path()).unwrap();
        store.set_file_preview_enabled(false).unwrap();

        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.current()).unwrap()).unwrap();
        assert!(persisted.get("researchId").is_none());
        assert_eq!(persisted["filePreviewEnabled"], false);
        assert!(persisted.get("aliases").is_none());
    }

    #[test]
    fn user_update_preserves_use_counts() {
        let dir = TestDir::new("preserve-fields");
        let persisted = Settings {
            use_counts: BTreeMap::from([(APP_A.into(), 7)]),
            ..Settings::default()
        };
        write_settings(&dir.current(), &persisted);
        let store = SettingsStore::load(dir.path()).unwrap();

        store
            .update_user_settings(SettingsUpdate {
                hotkey: "Ctrl+Space".into(),
                autostart: true,
                theme: ThemePreference::Dark,
                web_search_engine: WebSearchEngine::Google,
            })
            .unwrap();

        let value = store.snapshot();
        assert_eq!(value.use_counts[APP_A], 7);
        assert_eq!(value.hotkey, "Ctrl+Space");
        assert!(value.autostart);
        assert_eq!(value.theme, ThemePreference::Dark);
        assert_eq!(value.web_search_engine, WebSearchEngine::Google);
    }

    #[test]
    fn update_hotkey_only_preserves_other_settings() {
        let dir = TestDir::new("hotkey-only");
        let store = SettingsStore::load(dir.path()).unwrap();
        store.update_user_settings(update()).unwrap();

        store.update_hotkey("DoubleCtrl".into()).unwrap();

        let snapshot = store.snapshot();
        assert_eq!(snapshot.hotkey, "DoubleCtrl");
        assert_eq!(read_current(&dir), snapshot);
    }

    #[test]
    fn window_position_defaults_and_updates_only_that_field() {
        let dir = TestDir::new("window-position");
        fs::write(
            dir.current(),
            br#"{"hotkey":"Ctrl+Space","autostart":true,"filePreviewEnabled":false,"researchId":"study_01","useCounts":{}}"#,
        )
        .unwrap();
        let store = SettingsStore::load(dir.path()).unwrap();
        let before = store.snapshot();

        assert_eq!(store.window_position(), None);
        let position = WindowPosition { x: -1280, y: 48 };
        store.set_window_position(position).unwrap();

        assert_eq!(store.window_position(), Some(position));
        assert_eq!(
            store.snapshot(),
            Settings {
                window_position: Some(position),
                ..before
            }
        );
        assert_eq!(read_current(&dir), store.snapshot());
    }

    #[test]
    fn find_window_position_defaults_and_updates_only_that_field() {
        let dir = TestDir::new("find-window-position");
        fs::write(
            dir.current(),
            br#"{"hotkey":"Ctrl+Space","autostart":true,"filePreviewEnabled":false,"useCounts":{},"windowPosition":{"x":12,"y":34}}"#,
        )
        .unwrap();
        let store = SettingsStore::load(dir.path()).unwrap();
        let before = store.snapshot();

        assert_eq!(store.find_window_position(), None);
        let position = WindowPosition { x: 640, y: -240 };
        store.set_find_window_position(position).unwrap();

        assert_eq!(store.find_window_position(), Some(position));
        assert_eq!(store.window_position(), before.window_position);
        assert_eq!(
            store.snapshot(),
            Settings {
                find_window_position: Some(position),
                ..before
            }
        );
        assert_eq!(read_current(&dir), store.snapshot());
    }

    #[test]
    fn plugin_window_positions_are_plugin_scoped_and_delete_independently() {
        let dir = TestDir::new("plugin-window-positions");
        let store = SettingsStore::load(dir.path()).unwrap();
        let first = WindowPosition { x: 120, y: 240 };
        let second = WindowPosition { x: -20, y: 80 };
        store
            .set_plugin_window_position("com.example.first", first)
            .unwrap();
        store
            .set_plugin_window_position("com.example.second", second)
            .unwrap();
        assert_eq!(
            store.plugin_window_position("com.example.first"),
            Some(first)
        );
        assert_eq!(
            store.plugin_window_position("com.example.second"),
            Some(second)
        );
        store
            .remove_plugin_window_position("com.example.first")
            .unwrap();
        assert_eq!(store.plugin_window_position("com.example.first"), None);
        assert_eq!(
            store.plugin_window_position("com.example.second"),
            Some(second)
        );
        assert_eq!(read_current(&dir), store.snapshot());
    }
    #[test]
    fn find_preference_revisions_advance_independently_after_durable_writes() {
        let dir = TestDir::new("find-preference-revisions");
        let store = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(
            store.find_preference_snapshot(),
            FindPreferenceSnapshot {
                theme_revision: 0,
                theme: ThemePreference::System,
                file_preview_revision: 0,
                file_preview_enabled: true,
            }
        );

        assert_eq!(
            store.set_theme_preference_with_revision(ThemePreference::Dark),
            Ok(1)
        );
        assert_eq!(store.set_file_preview_enabled_with_revision(false), Ok(1));
        assert_eq!(
            store.set_theme_preference_with_revision(ThemePreference::Light),
            Ok(2)
        );
        let snapshot = store.find_preference_snapshot();
        assert_eq!(snapshot.theme_revision, 2);
        assert_eq!(snapshot.file_preview_revision, 1);
        assert_eq!(snapshot.theme, ThemePreference::Light);
        assert!(!snapshot.file_preview_enabled);
    }

    #[test]
    fn unknown_increment_and_overflow_leave_memory_and_disk_unchanged() {
        let dir = TestDir::new("bad-increment");
        let persisted = Settings {
            use_counts: BTreeMap::from([(APP_A.into(), u64::MAX)]),
            ..Settings::default()
        };
        write_settings(&dir.current(), &persisted);
        let before = fs::read(dir.current()).unwrap();
        let store = SettingsStore::load(dir.path()).unwrap();
        let cache = cache(&[(APP_A, "App")]);

        assert_eq!(
            store.increment_use_count(APP_B, &cache),
            Err(SettingsError::UnknownApplication)
        );
        assert_eq!(
            store.increment_use_count(APP_A, &cache),
            Err(SettingsError::CountOverflow)
        );
        assert_eq!(store.snapshot(), persisted);
        assert_eq!(fs::read(dir.current()).unwrap(), before);
    }

    #[test]
    fn decoration_uses_stable_id_when_display_names_are_duplicates() {
        let dir = TestDir::new("decorate");
        let persisted = Settings {
            use_counts: BTreeMap::from([(APP_A.into(), 3), (APP_B.into(), 8)]),
            ..Settings::default()
        };
        write_settings(&dir.current(), &persisted);
        let store = SettingsStore::load(dir.path()).unwrap();
        let mut applications = cache(&[(APP_A, "Same"), (APP_B, "Same")]).snapshot();

        store.decorate_applications(&mut applications);

        assert_eq!(applications[0].use_count, 3);
        assert_eq!(applications[1].use_count, 8);
    }

    #[test]
    fn legacy_research_id_is_ignored_and_dropped_on_next_write() {
        let dir = TestDir::new("legacy-research-id");
        fs::write(
            dir.current(),
            br#"{"hotkey":"Alt+Space","autostart":false,"researchId":{"retired":true},"useCounts":{}}"#,
        )
        .unwrap();

        let store = SettingsStore::load(dir.path()).unwrap();
        assert_eq!(
            store.snapshot(),
            Settings {
                hotkey: "Alt+Space".into(),
                ..Settings::default()
            }
        );
        store.update_user_settings(update()).unwrap();

        let persisted: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.current()).unwrap()).unwrap();
        assert!(persisted.get("researchId").is_none());
    }

    #[test]
    fn concurrent_increments_are_serialized_in_memory_and_on_disk() {
        let dir = TestDir::new("concurrent-increments");
        let store = Arc::new(SettingsStore::load(dir.path()).unwrap());
        let cache = Arc::new(cache(&[(APP_A, "App")]));
        let barrier = Arc::new(Barrier::new(3));
        let mut handles = Vec::new();

        for _ in 0..2 {
            let store = Arc::clone(&store);
            let cache = Arc::clone(&cache);
            let barrier = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                barrier.wait();
                store.increment_use_count(APP_A, &cache).unwrap();
            }));
        }
        barrier.wait();
        for handle in handles {
            handle.join().unwrap();
        }

        assert_eq!(store.snapshot().use_counts[APP_A], 2);
        assert_eq!(read_current(&dir).use_counts[APP_A], 2);
    }

    #[test]
    fn second_save_after_defaults_creates_backup_from_first_save() {
        let dir = TestDir::new("defaults-then-two-saves");
        let store = SettingsStore::load(dir.path()).unwrap();
        let cache = cache(&[(APP_A, "App")]);

        store.increment_use_count(APP_A, &cache).unwrap();
        assert!(!dir.backup().exists());
        store.increment_use_count(APP_A, &cache).unwrap();

        assert_eq!(read_current(&dir).use_counts[APP_A], 2);
        assert_eq!(read_backup(&dir).use_counts[APP_A], 1);
    }

    #[test]
    fn second_save_after_backup_recovery_backs_up_first_new_current() {
        let dir = TestDir::new("backup-then-two-saves");
        let recovered = Settings {
            use_counts: BTreeMap::from([(APP_A.into(), 7)]),
            ..Settings::default()
        };
        write_settings(&dir.backup(), &recovered);
        let store = SettingsStore::load(dir.path()).unwrap();
        let cache = cache(&[(APP_A, "App")]);

        store.increment_use_count(APP_A, &cache).unwrap();
        assert_eq!(read_backup(&dir).use_counts[APP_A], 7);
        store.increment_use_count(APP_A, &cache).unwrap();

        assert_eq!(read_current(&dir).use_counts[APP_A], 9);
        assert_eq!(read_backup(&dir).use_counts[APP_A], 8);
    }

    #[test]
    fn file_preview_defaults_true_and_round_trips_legacy_settings() {
        let dir = TestDir::new("file-preview-legacy");
        fs::write(
            dir.current(),
            br#"{"hotkey":"Alt+Space","autostart":false,"researchId":null,"useCounts":{}}"#,
        )
        .unwrap();

        let store = SettingsStore::load(dir.path()).unwrap();

        assert!(store.snapshot().file_preview_enabled);
        store.set_file_preview_enabled(false).unwrap();
        assert!(!read_current(&dir).file_preview_enabled);
        assert!(
            !SettingsStore::load(dir.path())
                .unwrap()
                .snapshot()
                .file_preview_enabled
        );
    }

    #[test]
    fn user_settings_update_preserves_file_preview_preference() {
        let dir = TestDir::new("file-preview-user-update");
        let persisted = Settings {
            file_preview_enabled: false,
            ..Settings::default()
        };
        write_settings(&dir.current(), &persisted);
        let store = SettingsStore::load(dir.path()).unwrap();

        store.update_user_settings(update()).unwrap();

        assert!(!store.snapshot().file_preview_enabled);
        assert!(!read_current(&dir).file_preview_enabled);
    }

    #[test]
    fn file_preview_preference_updates_only_that_field() {
        let dir = TestDir::new("file-preview-only-field");
        let persisted = Settings {
            #[cfg(target_os = "macos")]
            additional: BTreeMap::new(),
            #[cfg(target_os = "macos")]
            language_builtins_migrated: false,
            screenshot_hotkey: None,
            translation_selection_hotkey: default_translation_selection_hotkey(),
            builtin_hotkeys: BTreeMap::new(),
            builtin_names: BTreeMap::new(),
            screenshot_save_directory: None,
            hotkey: "Ctrl+Space".into(),
            autostart: true,
            theme: ThemePreference::System,
            web_search_engine: WebSearchEngine::Bing,
            use_counts: BTreeMap::from([(APP_A.into(), 9)]),
            file_preview_enabled: true,
            favorite_builtin_features: BTreeSet::new(),
            disabled_builtin_features: BTreeSet::new(),
            window_position: None,
            find_window_position: None,
            plugin_window_positions: BTreeMap::new(),
            public_plugin_command_hotkeys: BTreeMap::new(),
        };
        write_settings(&dir.current(), &persisted);
        let store = SettingsStore::load(dir.path()).unwrap();

        store.set_file_preview_enabled(false).unwrap();

        assert_eq!(
            store.snapshot(),
            Settings {
                file_preview_enabled: false,
                ..persisted
            }
        );
        assert_eq!(read_current(&dir), store.snapshot());
    }

    #[test]
    fn errors_have_fixed_path_free_messages() {
        fn assert_std_error<T: std::error::Error>() {}
        assert_std_error::<SettingsError>();

        let cases = [
            (SettingsError::Storage, "settings storage failed"),
            (SettingsError::Serialize, "settings serialization failed"),
            (
                SettingsError::UnknownApplication,
                "settings application is unknown",
            ),
            (SettingsError::CountOverflow, "settings count overflow"),
        ];
        for (error, expected) in cases {
            assert_eq!(error.to_string(), expected);
            assert!(!error.to_string().contains(':'));
        }
    }
}
