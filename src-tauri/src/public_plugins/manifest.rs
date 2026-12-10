#[path = "identity.rs"]
mod identity;
pub(crate) use identity::valid_plugin_id;

use std::collections::HashSet;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Number, Value};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PublicPluginHost {
    pub(crate) platform: PublicPlatform,
    pub(crate) version: [u32; 3],
    pub(crate) api_version: u32,
}

impl PublicPluginHost {
    pub(crate) fn current(platform: PublicPlatform) -> Self {
        // Installation compatibility must use the same release as the running
        // application, rather than a second manually maintained version.
        let version = parse_canonical_version(env!("UIPILOT_HOST_RELEASE"))
            .expect("host release must be a numeric version triple");
        Self {
            platform,
            version,
            api_version: 1,
        }
    }
}

#[path = "package_error.rs"]
mod package_error;
pub(crate) use package_error::PublicPackageError;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PublicPlatform {
    Windows,
    Macos,
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
pub(crate) enum PublicPermission {
    #[serde(rename = "ui.window")]
    UiWindow,
    #[serde(rename = "ui.panel")]
    UiPanel,
    #[serde(rename = "clipboard.write")]
    ClipboardWrite,
    #[serde(rename = "speech.speak")]
    SpeechSpeak,
    #[serde(rename = "clipboard.paste")]
    ClipboardPaste,
    #[serde(rename = "process.list")]
    ProcessList,
    #[serde(rename = "process.terminate")]
    ProcessTerminate,
    #[serde(rename = "files.openText")]
    FilesOpenText,
    #[serde(rename = "url.open")]
    UrlOpen,
    #[serde(rename = "clipboard.read")]
    ClipboardRead,
    #[serde(rename = "selection.read")]
    SelectionRead,
    #[serde(rename = "clipboard.history.read")]
    ClipboardHistoryRead,
    #[serde(rename = "clipboard.history.paste")]
    ClipboardHistoryPaste,
    #[serde(rename = "clipboard.history.copy")]
    ClipboardHistoryCopy,
    #[serde(rename = "network.https")]
    NetworkHttps,
    #[serde(rename = "credentials.youdaoTranslation")]
    CredentialsYoudaoTranslation,
    #[serde(rename = "credentials.baiduOcr")]
    CredentialsBaiduOcr,
    #[serde(rename = "credentials.deepseek")]
    CredentialsDeepseek,
    #[serde(rename = "files.userSelected")]
    FilesUserSelected,
    #[serde(rename = "files.index.readAll")]
    FilesIndexReadAll,
    #[serde(rename = "notifications.publish")]
    NotificationsPublish,
    #[serde(rename = "timer.control")]
    TimerControl,
    #[serde(rename = "background.schedule")]
    BackgroundSchedule,
}

impl PublicPermission {
    pub(crate) fn is_host_service(self) -> bool {
        matches!(
            self,
            Self::CredentialsYoudaoTranslation
                | Self::CredentialsBaiduOcr
                | Self::CredentialsDeepseek
        )
    }
    pub(super) fn is_available(self, platform: PublicPlatform) -> bool {
        matches!(self, Self::UiWindow | Self::UiPanel | Self::ClipboardWrite)
            || (matches!(
                self,
                Self::ProcessList | Self::ProcessTerminate | Self::SpeechSpeak
                    | Self::SelectionRead
                    | Self::UrlOpen
                    | Self::ClipboardPaste
                    | Self::FilesOpenText
                    | Self::ClipboardHistoryRead
                    | Self::ClipboardHistoryPaste
                    | Self::ClipboardHistoryCopy
                    | Self::NetworkHttps
                    | Self::CredentialsYoudaoTranslation
                    | Self::CredentialsBaiduOcr
                    | Self::CredentialsDeepseek
                    | Self::NotificationsPublish
                    | Self::TimerControl
            ) && platform == PublicPlatform::Windows)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PublicActivationMode {
    Live,
    Submit,
}

impl PublicActivationMode {
    pub(super) const fn request_timeout(self) -> std::time::Duration {
        std::time::Duration::from_secs(match self {
            Self::Live => 5,
            Self::Submit => 30,
        })
    }
}


#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PublicOutputMode {
    MainResult,
    Window,
    Panel,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, PartialEq, Serialize)]
pub(crate) enum PublicInputCapability {
    #[serde(rename = "image.ocr")]
    ImageOcr,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PublicCommandV1 {
    pub(crate) default_name: String,
    #[serde(default)]
    pub(crate) summary: Option<String>,
    pub(crate) activation_mode: PublicActivationMode,
    pub(crate) output_mode: PublicOutputMode,
    pub(crate) input_required: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) input_capabilities: Vec<PublicInputCapability>,
    #[serde(default)]
    pub(crate) input_placeholder: Option<String>,
}

pub(crate) const MULTI_COMMAND_MIN_HOST: [u32; 3] = [0, 5, 0];
pub(crate) const MAX_PUBLIC_COMMANDS: usize = 16;

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PublicNamedCommandV1 {
    #[schemars(regex(pattern = "^[a-z][a-z0-9-]{0,31}$"))]
    pub(crate) id: String,
    #[serde(flatten)]
    pub(crate) command: PublicCommandV1,
}

fn deserialize_present_command<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<PublicCommandV1>, D::Error> {
    PublicCommandV1::deserialize(deserializer).map(Some)
}
fn present_command_schema(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<PublicCommandV1>()
}
fn deserialize_present_commands<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<PublicNamedCommandV1>>, D::Error> {
    Vec::<PublicNamedCommandV1>::deserialize(deserializer).map(Some)
}
fn present_commands_schema(generator: &mut SchemaGenerator) -> Schema {
    let mut schema = generator.subschema_for::<Vec<PublicNamedCommandV1>>();
    schema.insert("minItems".into(), 1.into());
    schema.insert("maxItems".into(), MAX_PUBLIC_COMMANDS.into());
    schema
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PublicRuntimeV1 {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) result_actions: bool,
    pub(crate) entry: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PublicWindowV1 {
    #[serde(default)]
    pub(crate) runtime_actions: bool,
    pub(crate) entry: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PanelHostKeyFocus {
    Content,
    Host,
}

fn deserialize_present_panel_host_key_focus<'de, D>(
    deserializer: D,
) -> Result<Option<PanelHostKeyFocus>, D::Error>
where
    D: Deserializer<'de>,
{
    PanelHostKeyFocus::deserialize(deserializer).map(Some)
}

fn present_panel_host_key_focus_schema(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<PanelHostKeyFocus>()
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PublicPanelV1 {
    #[serde(default)]
    pub(crate) runtime_actions: bool,
    pub(crate) entry: String,
    #[serde(default)]
    #[schemars(schema_with = "panel_host_keys_schema")]
    pub(crate) host_keys: Vec<PanelHostKeyDeclaration>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_panel_host_key_focus",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "present_panel_host_key_focus_schema")]
    pub(crate) host_key_focus: Option<PanelHostKeyFocus>,
}

pub(crate) const SHARE_MIN_HOST: [u32; 3] = [0, 22, 0];

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PublicShareReceiverV1 {
    #[schemars(regex(pattern = "^[a-z][a-z0-9.-]{0,63}$"))]
    pub(crate) id: String,
    #[schemars(length(min = 1, max = 80))]
    #[schemars(regex(pattern = r"^[^\u0000-\u001f\u007f-\u009f\ud800-\udfff]*$"))]
    pub(crate) title: String,
    pub(crate) command_id: String,
    pub(crate) types: Vec<String>,
    #[schemars(range(min = 1, max = 16384))]
    pub(crate) max_bytes: u32,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PublicShareV1 {
    #[schemars(range(min = 1, max = 1))]
    pub(crate) version: u32,
    #[serde(
        default,
        deserialize_with = "deserialize_present_share_source",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "present_share_source_schema")]
    pub(crate) source: Option<bool>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_share_receivers",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "present_share_receivers_schema")]
    pub(crate) receivers: Option<Vec<PublicShareReceiverV1>>,
}

fn deserialize_present_share_source<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<bool>, D::Error> {
    bool::deserialize(deserializer).map(Some)
}

fn present_share_source_schema(_: &mut SchemaGenerator) -> Schema {
    serde_json::json!({"const": true}).try_into().unwrap()
}

fn deserialize_present_share_receivers<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<PublicShareReceiverV1>>, D::Error> {
    Vec::<PublicShareReceiverV1>::deserialize(deserializer).map(Some)
}

fn present_share_receivers_schema(generator: &mut SchemaGenerator) -> Schema {
    let mut schema = Vec::<PublicShareReceiverV1>::json_schema(generator);
    schema.insert("minItems".into(), 1.into());
    schema.insert("maxItems".into(), 8.into());
    schema
}

fn deserialize_present_share<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<PublicShareV1>, D::Error> {
    PublicShareV1::deserialize(deserializer).map(Some)
}

fn present_share_schema(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<PublicShareV1>()
}

impl PublicShareV1 {
    fn valid(&self) -> bool {
        self.version == 1
            && self.source.is_none_or(|source| source)
            && (self.source == Some(true)
                || self
                    .receivers
                    .as_ref()
                    .is_some_and(|receivers| !receivers.is_empty()))
            && self.receivers.as_ref().is_none_or(|receivers| {
                !receivers.is_empty()
                    && receivers.len() <= 8
                    && !has_duplicates(receivers.iter().map(|receiver| receiver.id.as_str()))
                    && receivers.iter().all(|receiver| {
                        valid_setting_key(&receiver.id)
                            && !matches!(
                                receiver.id.as_str(),
                                "__proto__" | "prototype" | "constructor"
                            )
                            && (1..=80).contains(&receiver.title.chars().count())
                            && !receiver.title.chars().any(char::is_control)
                            && receiver.command_id == "default"
                            && receiver.types == ["text/plain"]
                            && (1..=16384).contains(&receiver.max_bytes)
                    })
            })
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PublicNetworkV1 {
    #[schemars(schema_with = "network_https_hosts_schema")]
    pub(crate) https_hosts: Vec<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_credentials",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "credentials_schema")]
    pub(crate) credentials: Option<Vec<PluginNetworkCredential>>,
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "lowercase")]
pub(crate) enum PluginNetworkCredentialType {
    Bearer,
}

#[derive(Clone, Debug, Deserialize, Eq, JsonSchema, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PluginNetworkCredential {
    #[schemars(regex(pattern = "^[a-z][a-z0-9.-]{0,63}$"))]
    pub(crate) id: String,
    #[schemars(regex(pattern = "^[a-z][a-z0-9.-]{0,63}$"))]
    pub(crate) setting_key: String,
    #[schemars(regex(pattern = "^[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?$"))]
    pub(crate) host: String,
    pub(crate) r#type: PluginNetworkCredentialType,
}

fn deserialize_present_credentials<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<PluginNetworkCredential>>, D::Error> {
    Vec::<PluginNetworkCredential>::deserialize(deserializer).map(Some)
}

fn credentials_schema(generator: &mut SchemaGenerator) -> Schema {
    let mut schema = Vec::<PluginNetworkCredential>::json_schema(generator);
    schema.insert("minItems".into(), 1.into());
    schema.insert("maxItems".into(), 8.into());
    schema
}

fn deserialize_present_network<'de, D>(deserializer: D) -> Result<Option<PublicNetworkV1>, D::Error>
where
    D: Deserializer<'de>,
{
    PublicNetworkV1::deserialize(deserializer).map(Some)
}

fn present_network_schema(generator: &mut SchemaGenerator) -> Schema {
    generator.subschema_for::<PublicNetworkV1>()
}

fn network_https_hosts_schema(generator: &mut SchemaGenerator) -> Schema {
    let mut schema = Vec::<String>::json_schema(generator);
    schema.insert("minItems".into(), 1.into());
    schema.insert("maxItems".into(), 8.into());
    schema.insert("uniqueItems".into(), true.into());
    schema.insert(
        "items".into(),
        serde_json::json!({
            "type": "string",
            "pattern": "^[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?$"
        }),
    );
    schema
}

#[derive(
    Clone, Copy, Debug, Deserialize, Eq, Hash, JsonSchema, Ord, PartialEq, PartialOrd, Serialize,
)]
pub(crate) enum PanelHostKeyDeclaration {
    ArrowDown,
    ArrowUp,
    #[serde(rename = "Primary+N")]
    PrimaryN,
    Tab,
    #[serde(rename = "Shift+Tab")]
    ShiftTab,
    Enter,
    Delete,
}

fn panel_host_keys_schema(generator: &mut SchemaGenerator) -> Schema {
    let mut schema = Vec::<PanelHostKeyDeclaration>::json_schema(generator);
    schema.insert("maxItems".into(), 8.into());
    schema.insert("uniqueItems".into(), true.into());
    schema
}

impl PublicPanelV1 {
    pub(crate) fn canonical_host_keys(&self) -> Vec<PanelHostKeyDeclaration> {
        let mut keys = self.host_keys.clone();
        keys.sort_unstable();
        keys
    }

    pub(crate) fn host_key_focus(&self) -> PanelHostKeyFocus {
        self.host_key_focus.unwrap_or(PanelHostKeyFocus::Content)
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(tag = "type", deny_unknown_fields)]
pub(crate) enum PublicSettingV1 {
    #[serde(rename = "text")]
    Text {
        key: String,
        label: String,
        #[serde(default)]
        default: Option<String>,
    },
    #[serde(rename = "secret")]
    Secret { key: String, label: String },
    #[serde(rename = "number")]
    Number {
        key: String,
        label: String,
        #[serde(default)]
        default: Option<f64>,
        #[serde(default)]
        min: Option<f64>,
        #[serde(default)]
        max: Option<f64>,
        #[serde(default)]
        step: Option<f64>,
    },
    #[serde(rename = "boolean")]
    Boolean {
        key: String,
        label: String,
        #[serde(default)]
        default: Option<bool>,
    },
    #[serde(rename = "select")]
    Select {
        key: String,
        label: String,
        options: Vec<PublicSelectOptionV1>,
        #[serde(default)]
        default: Option<String>,
    },
}

impl PublicSettingV1 {
    pub(super) fn key(&self) -> &str {
        match self {
            Self::Text { key, .. }
            | Self::Secret { key, .. }
            | Self::Number { key, .. }
            | Self::Boolean { key, .. }
            | Self::Select { key, .. } => key,
        }
    }

    pub(super) fn is_secret(&self) -> bool {
        matches!(self, Self::Secret { .. })
    }

    pub(super) fn default_value(&self) -> Option<Value> {
        match self {
            Self::Text { default, .. } | Self::Select { default, .. } => {
                default.clone().map(Value::String)
            }
            Self::Number { default, .. } => default.and_then(Number::from_f64).map(Value::Number),
            Self::Boolean { default, .. } => default.map(Value::Bool),
            Self::Secret { .. } => None,
        }
    }

    pub(super) fn accepts_value(&self, value: &Value) -> bool {
        match self {
            Self::Text { .. } => value.as_str().is_some_and(plain_text),
            Self::Secret { .. } => false,
            Self::Number { min, max, .. } => value.as_f64().is_some_and(|value| {
                value.is_finite()
                    && min.is_none_or(|min| value >= min)
                    && max.is_none_or(|max| value <= max)
            }),
            Self::Boolean { .. } => value.is_boolean(),
            Self::Select { options, .. } => value
                .as_str()
                .is_some_and(|value| options.iter().any(|option| option.value == value)),
        }
    }

    pub(super) fn validate(&self) -> bool {
        let valid_label = match self {
            Self::Text { label, .. }
            | Self::Secret { label, .. }
            | Self::Number { label, .. }
            | Self::Boolean { label, .. }
            | Self::Select { label, .. } => nonempty_plain_text(label),
        };
        if !valid_setting_key(self.key()) || !valid_label {
            return false;
        }
        match self {
            Self::Text { default, .. } => default.as_deref().is_none_or(plain_text),
            Self::Secret { .. } | Self::Boolean { .. } => true,
            Self::Number {
                default,
                min,
                max,
                step,
                ..
            } => {
                let finite = [*default, *min, *max, *step]
                    .into_iter()
                    .flatten()
                    .all(f64::is_finite);
                let ordered = min.zip(*max).is_none_or(|(min, max)| min <= max);
                let positive_step = step.is_none_or(|step| step > 0.0);
                let default_in_range = default.is_none_or(|default| {
                    min.is_none_or(|min| default >= min) && max.is_none_or(|max| default <= max)
                });
                finite && ordered && positive_step && default_in_range
            }
            Self::Select {
                options, default, ..
            } => {
                let mut values = HashSet::new();
                !options.is_empty()
                    && options.iter().all(|option| {
                        plain_text(&option.value)
                            && nonempty_plain_text(&option.label)
                            && values.insert(option.value.as_str())
                    })
                    && default
                        .as_deref()
                        .is_none_or(|default| values.contains(default))
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PublicSelectOptionV1 {
    pub(crate) value: String,
    pub(crate) label: String,
}

#[derive(Clone, Debug, Deserialize, JsonSchema, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PublicManifestV1 {
    pub(crate) schema_version: u32,
    pub(crate) plugin_id: String,
    pub(crate) version: String,
    pub(crate) api_version: u32,
    pub(crate) minimum_host_version: String,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) description: Option<String>,
    pub(crate) supported_platforms: Vec<PublicPlatform>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_command",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "present_command_schema")]
    command: Option<PublicCommandV1>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_commands",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "present_commands_schema")]
    commands: Option<Vec<PublicNamedCommandV1>>,
    pub(crate) runtime: PublicRuntimeV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) window: Option<PublicWindowV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) panel: Option<PublicPanelV1>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_network",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "present_network_schema")]
    pub(crate) network: Option<PublicNetworkV1>,
    #[serde(
        default,
        deserialize_with = "deserialize_present_share",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(schema_with = "present_share_schema")]
    pub(crate) share: Option<PublicShareV1>,
    pub(crate) permissions: Vec<PublicPermission>,
    #[serde(default)]
    pub(crate) settings: Vec<PublicSettingV1>,
}

impl PublicManifestV1 {
    #[cfg(target_os = "macos")]
    pub(crate) fn signed_main_result_package(&self) -> bool {
        let host = PublicPluginHost::current(PublicPlatform::Macos);
        if validate_manifest(self, &host, true).is_err() {
            return false;
        }
        if is_desktop_image_main_result(self) {
            return true;
        }
        let supported_permissions = self.permissions.iter().all(|permission| {
            matches!(permission, PublicPermission::ClipboardWrite | PublicPermission::ClipboardPaste
                | PublicPermission::UrlOpen | PublicPermission::NetworkHttps)
        }) || is_desktop_youdao_main_result(self) || is_notification_main_result(self) || process_main_result(self);
        self.panel.is_none() && self.window.is_none() && self.share.is_none()
            && supported_permissions
            && (self.network.is_none() || !self.runtime.result_actions || is_network_result_action(self))
            && self.normalized_commands().all(|(_, cmd)| {
                cmd.output_mode == PublicOutputMode::MainResult && cmd.input_capabilities.is_empty()
            })
    }

    // Only return a role implemented by the installed-document presenter.
    #[cfg(target_os="macos")]
    pub(crate) fn signed_surface(&self) -> Option<PublicOutputMode> {
        if let Some(surface) = runtime_https_surface(self) { return Some(surface); }
        if is_signed_provider_panel(self) || is_offline_sdk_panel(self) { return Some(PublicOutputMode::Panel); }
        if is_mac_offline_action_window(self) { return Some(PublicOutputMode::Window); }
        let command=self.legacy_command()?;
        if !self.supported_platforms.contains(&PublicPlatform::Macos)
            || command.activation_mode!=PublicActivationMode::Submit || !command.input_capabilities.is_empty()
            || self.network.is_some() || self.share.is_some() || self.runtime.result_actions {return None;}
        match command.output_mode {
            PublicOutputMode::Panel if self.window.is_none()
                && (self.permissions == [PublicPermission::UiPanel] ||
                    is_signed_history_panel(self)) &&
                self.panel.as_ref().is_some_and(|p| valid_entry(&p.entry, "html") && !p.runtime_actions) => Some(PublicOutputMode::Panel),
            PublicOutputMode::Window if is_mac_file_window(self) && self.window.as_ref().is_some_and(|w| w.entry == "dist/window.html") => Some(PublicOutputMode::Window),
            PublicOutputMode::Window if self.panel.is_none() && self.permissions.contains(&PublicPermission::UiWindow) &&
                self.permissions.iter().all(|p| matches!(p, PublicPermission::UiWindow | PublicPermission::NotificationsPublish) ||
                    (*p == PublicPermission::TimerControl && self.permissions.contains(&PublicPermission::NotificationsPublish))) &&
                self.window.as_ref().is_some_and(|w|valid_entry(&w.entry, "html") && !w.runtime_actions) => Some(PublicOutputMode::Window),
            _=>None,
        }
    }

    /// A legacy boundary: never projects a new commands package to one scalar command.
    pub(crate) fn legacy_command(&self) -> Option<&PublicCommandV1> {
        if self.commands.is_none() {
            self.command_by_id("default")
        } else {
            None
        }
    }

    /// Translation service/selection extension shares one narrow Panel contract.
    pub(crate) fn translation_panel_compatible(&self) -> bool {
        parse_canonical_version(&self.minimum_host_version).is_some_and(|v| v >= [0, 18, 0])
            && !self.runtime.result_actions
            && self.legacy_command().is_some_and(|command| {
                command.output_mode == PublicOutputMode::Panel
                    && command.activation_mode == PublicActivationMode::Submit
            })
            && self
                .panel
                .as_ref()
                .is_some_and(|panel| panel.runtime_actions)
            && self.permissions.contains(&PublicPermission::UiPanel)
    }

    pub(crate) fn is_multi_command(&self) -> bool {
        self.commands.is_some()
    }

    /// Validated commands in declaration order; identity never depends on array position.
    pub(crate) fn normalized_commands(&self) -> impl Iterator<Item = (&str, &PublicCommandV1)> {
        self.command
            .iter()
            .map(|command| ("default", command))
            .chain(
                self.commands
                    .iter()
                    .flatten()
                    .map(|command| (command.id.as_str(), &command.command)),
            )
    }

    pub(crate) fn command_by_id(&self, id: &str) -> Option<&PublicCommandV1> {
        self.normalized_commands()
            .find_map(|(candidate, command)| (candidate == id).then_some(command))
    }
}

pub(crate) fn public_manifest_v1_schema() -> schemars::Schema {
    let mut schema = schemars::schema_for!(PublicManifestV1);
    schema.insert("oneOf".into(), serde_json::json!([
        {"required": ["command"], "properties": {"command": true}, "not": {"required": ["commands"], "properties": {"commands": true}}},
        {"required": ["commands"], "not": {"anyOf": [
            {"required": ["command"], "properties": {"command": true}}, {"required": ["window"], "properties": {"window": true}}, {"required": ["panel"], "properties": {"panel": true}}
        ]}, "properties": {"commands": true, "permissions": {"type": "array", "not": {"contains": {"enum": [
            "ui.window", "ui.panel", "speech.speak", "timer.control", "clipboard.history.read", "clipboard.history.paste", "clipboard.history.copy"
        ]}}}}}
    ]));
    schema.as_object_mut().unwrap().get_mut("$defs").unwrap()["PublicNamedCommandV1"]
        ["properties"]["outputMode"] = serde_json::json!({"const": "mainResult"});
    let defs = schema.as_object_mut().unwrap().get_mut("$defs").unwrap();
    defs["PublicShareV1"]["anyOf"] = serde_json::json!([
        {"required": ["source"], "properties": {"source": true}},
        {"required": ["receivers"], "properties": {"receivers": true}}
    ]);
    defs["PublicShareReceiverV1"]["properties"]["id"]["not"] =
        serde_json::json!({"enum": ["__proto__", "prototype", "constructor"]});
    defs["PublicShareReceiverV1"]["properties"]["commandId"] =
        serde_json::json!({"const": "default"});
    defs["PublicShareReceiverV1"]["properties"]["types"] =
        serde_json::json!({"const": ["text/plain"]});
    schema
}

pub(super) fn parse_manifest(
    bytes: &[u8],
    host: &PublicPluginHost,
) -> Result<PublicManifestV1, PublicPackageError> {
    parse_manifest_profile(bytes, host, false)
}

/// Internal macOS signed acceptance profile. The ordinary public validator
/// always supplies false and retains the release's declared platform matrix.
pub(crate) fn parse_manifest_profile(bytes: &[u8], host: &PublicPluginHost, mac_https_candidate: bool) -> Result<PublicManifestV1, PublicPackageError> {
    let wire: Value =
        serde_json::from_slice(bytes).map_err(|_| PublicPackageError::InvalidPackage)?;
    if wire.get("commands").is_some()
        && (wire.get("window").is_some() || wire.get("panel").is_some())
    {
        return Err(PublicPackageError::InvalidPackage);
    }
    let mut manifest: PublicManifestV1 =
        serde_json::from_slice(bytes).map_err(|_| PublicPackageError::InvalidPackage)?;
    validate_manifest(&manifest, host, mac_https_candidate)?;
    if let Some(network) = &mut manifest.network {
        network.https_hosts.sort_unstable();
        if let Some(credentials) = &mut network.credentials {
            credentials.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        }
    }
    if let Some(panel) = &mut manifest.panel {
        panel.host_keys.sort_unstable();
    }
    Ok(manifest)
}

fn valid_command(command: &PublicCommandV1) -> bool {
    valid_command_name(&command.default_name)
        && command.summary.as_deref().is_none_or(valid_command_summary)
        && (!command.input_required
            || command
                .input_placeholder
                .as_deref()
                .is_some_and(nonempty_plain_text))
        && command.input_placeholder.as_deref().is_none_or(plain_text)
        && !has_duplicates(command.input_capabilities.iter().copied())
        && (command.input_capabilities.is_empty()
            || (command.activation_mode == PublicActivationMode::Submit
                && matches!(
                    command.output_mode,
                    PublicOutputMode::MainResult | PublicOutputMode::Panel
                )))
}

pub(super) fn is_signed_translation_panel(manifest: &PublicManifestV1) -> bool {
    use PublicPermission::*;
    let permissions = [UiPanel, SelectionRead, ClipboardWrite, SpeechSpeak, NetworkHttps,
        CredentialsYoudaoTranslation, CredentialsBaiduOcr, CredentialsDeepseek];
    manifest.plugin_id == "com.uipilot.translate"
        && manifest.supported_platforms.contains(&PublicPlatform::Macos)
        && parse_canonical_version(&manifest.minimum_host_version).is_some_and(|v| v >= SHARE_MIN_HOST)
        && manifest.window.is_none() && !manifest.runtime.result_actions
        && manifest.panel.as_ref().is_some_and(|panel| panel.runtime_actions && panel.entry == "dist/panel.html" && panel.host_keys.is_empty())
        && manifest.legacy_command().is_some_and(|command| command.activation_mode == PublicActivationMode::Submit &&
            command.output_mode == PublicOutputMode::Panel && command.input_capabilities.is_empty())
        && manifest.permissions.len() == permissions.len() && permissions.iter().all(|p| manifest.permissions.contains(p))
        && manifest.network.as_ref().is_some_and(|net| net.credentials.is_none() && net.https_hosts == ["openapi.youdao.com"])
        && manifest.share.as_ref().is_some_and(|share| share.version == 1 && share.source == Some(true)
            && matches!(share.receivers.as_deref(), Some([r]) if r.id == "translate" && r.command_id == "default" && r.types == ["text/plain"] && r.max_bytes == 8192))
}

// Image discovery belongs to the command. Pixel access stays in the host's
// bounded Baidu service, independently of receipt of an image descriptor.
pub(super) fn is_desktop_image_main_result(manifest: &PublicManifestV1) -> bool {
    use PublicPermission::{ClipboardWrite, CredentialsBaiduOcr, NetworkHttps};
    let uses_images = manifest.normalized_commands().any(|(_, command)| !command.input_capabilities.is_empty());
    if !uses_images || !manifest.supported_platforms.contains(&PublicPlatform::Macos)
        || manifest.panel.is_some() || manifest.window.is_some() || manifest.share.is_some()
        || manifest.runtime.result_actions
        || !manifest.normalized_commands().all(|(_, command)| {
            command.output_mode == PublicOutputMode::MainResult
                && (command.input_capabilities.is_empty() ||
                    (command.input_capabilities == [PublicInputCapability::ImageOcr]
                        && command.activation_mode == PublicActivationMode::Submit))
        }) {
        return false;
    }
    match &manifest.network {
        None => manifest.permissions.iter().all(|p| *p == ClipboardWrite),
        Some(network) => {
            network.credentials.is_none() && network.https_hosts == ["aip.baidubce.com"]
                && manifest.permissions.contains(&CredentialsBaiduOcr)
                && manifest.permissions.contains(&NetworkHttps)
                && manifest.permissions.iter().all(|p| matches!(p, ClipboardWrite | CredentialsBaiduOcr | NetworkHttps))
        }
    }
}

// A legacy submit command can use the host's registered translation service without
// a renderer, plugin-owned credentials, or any additional network destination.
fn is_desktop_youdao_main_result(manifest: &PublicManifestV1) -> bool {
    use PublicPermission::{ClipboardWrite, CredentialsYoudaoTranslation, NetworkHttps};
    manifest.supported_platforms.contains(&PublicPlatform::Macos)
        && manifest.panel.is_none()
        && manifest.window.is_none()
        && manifest.share.is_none()
        && !manifest.runtime.result_actions
        && manifest.legacy_command().is_some_and(|command| {
            command.activation_mode == PublicActivationMode::Submit
                && command.output_mode == PublicOutputMode::MainResult
                && command.input_capabilities.is_empty()
        })
        && manifest.network.as_ref().is_some_and(|network| {
            network.https_hosts == ["openapi.youdao.com"] && network.credentials.is_none()
        })
        && manifest.permissions.contains(&NetworkHttps)
        && manifest.permissions.contains(&CredentialsYoudaoTranslation)
        && manifest.permissions.iter().all(|p| matches!(p, NetworkHttps | CredentialsYoudaoTranslation | ClipboardWrite))
}

pub(super) fn is_signed_ocr_panel(manifest: &PublicManifestV1) -> bool {
    use PanelHostKeyDeclaration::{Enter, ShiftTab, Tab};
    use PublicPermission::{ClipboardWrite, CredentialsBaiduOcr, NetworkHttps, UiPanel};
    let permissions = [UiPanel, ClipboardWrite, NetworkHttps, CredentialsBaiduOcr];
    manifest.plugin_id == "com.uipilot.ocr"
        && manifest.supported_platforms.contains(&PublicPlatform::Macos)
        && parse_canonical_version(&manifest.minimum_host_version).is_some_and(|v| v >= SHARE_MIN_HOST)
        && manifest.window.is_none() && !manifest.runtime.result_actions
        && manifest.legacy_command().is_some_and(|command| {
            command.activation_mode == PublicActivationMode::Submit
                && command.output_mode == PublicOutputMode::Panel
                && command.input_capabilities == [PublicInputCapability::ImageOcr]
        })
        && manifest.panel.as_ref().is_some_and(|panel| {
            panel.entry == "dist/panel.html" && panel.runtime_actions
                && panel.host_key_focus() == PanelHostKeyFocus::Content
                && panel.host_keys.len() == 3 && [Enter, Tab, ShiftTab].iter().all(|key| panel.host_keys.contains(key))
        })
        && manifest.permissions.len() == permissions.len()
        && permissions.iter().all(|permission| manifest.permissions.contains(permission))
        && manifest.network.as_ref().is_some_and(|network| {
            network.credentials.is_none() && network.https_hosts == ["aip.baidubce.com"]
        })
        && manifest.share.as_ref().is_some_and(|share| {
            share.version == 1 && share.source == Some(true) && share.receivers.is_none()
        })
}

pub(super) fn is_signed_provider_panel(manifest: &PublicManifestV1) -> bool {
    is_signed_ocr_panel(manifest) || is_signed_translation_panel(manifest)
}

pub(super) fn mac_provider_panel(manifest: &PublicManifestV1) -> bool {
    use PublicPermission::*;
    if cfg!(feature="macos-plugin-signed-presentation") && is_signed_provider_panel(manifest) {return true;}
    if !cfg!(feature = "macos-plugin-local-qa")
        || !manifest.supported_platforms.contains(&PublicPlatform::Macos)
        || manifest.runtime.result_actions || manifest.window.is_some()
        || !manifest.panel.as_ref().is_some_and(|panel| panel.runtime_actions)
    {
        return false;
    }
    let Some(command) = manifest.legacy_command() else { return false };
    if command.activation_mode != PublicActivationMode::Submit || command.output_mode != PublicOutputMode::Panel {
        return false;
    }
    let (host, permissions): (&str, &[PublicPermission]) = match manifest.plugin_id.as_str() {
        "com.uipilot.translate" if command.input_capabilities.is_empty() =>
            ("openapi.youdao.com", &[UiPanel, ClipboardWrite, SelectionRead, SpeechSpeak, NetworkHttps,
                CredentialsYoudaoTranslation, CredentialsBaiduOcr, CredentialsDeepseek]),
        "com.uipilot.ocr" if command.input_capabilities == [PublicInputCapability::ImageOcr] =>
            ("aip.baidubce.com", &[UiPanel, ClipboardWrite, NetworkHttps, CredentialsBaiduOcr]),
        _ => return false,
    };
    manifest.network.as_ref().is_some_and(|net| net.credentials.is_none() && net.https_hosts == [host])
        && manifest.permissions.len() == permissions.len()
        && permissions.iter().all(|permission| manifest.permissions.contains(permission))
}

pub(super) fn process_main_result(m: &PublicManifestV1) -> bool {
    use PublicPermission::{ClipboardWrite, ProcessList, ProcessTerminate};
    m.permissions.contains(&ProcessList)
        && m.permissions.iter().all(|p| matches!(p, ClipboardWrite | ProcessList | ProcessTerminate))
        && (!m.permissions.contains(&ProcessTerminate) || m.runtime.result_actions)
        && m.normalized_commands().all(|(_, c)| c.output_mode == PublicOutputMode::MainResult
            && c.activation_mode == PublicActivationMode::Submit && c.input_capabilities.is_empty())
        && m.network.is_none() && m.share.is_none() && m.panel.is_none() && m.window.is_none()
}

pub(super) fn is_notification_main_result(manifest: &PublicManifestV1) -> bool {
    manifest.supported_platforms.contains(&PublicPlatform::Macos)
        && manifest.legacy_command().is_some_and(|command| {
            command.output_mode == PublicOutputMode::MainResult
                && command.activation_mode == PublicActivationMode::Submit
                && command.input_capabilities.is_empty()
        })
        && manifest.permissions == [PublicPermission::NotificationsPublish]
        && !manifest.runtime.result_actions
        && manifest.network.is_none()
        && manifest.share.is_none()
        && manifest.panel.is_none()
        && manifest.window.is_none()
}

// HTTPS belongs to the Runtime request. No renderer flag, share capability,
// provider credential, or file access follows from this declaration.
fn runtime_https_surface(manifest: &PublicManifestV1) -> Option<PublicOutputMode> {
    use PublicPermission::{NetworkHttps, UiPanel, UiWindow};
    let command = manifest.legacy_command()?;
    if !manifest
        .supported_platforms
        .contains(&PublicPlatform::Macos)
        || command.activation_mode != PublicActivationMode::Submit
        || !command.input_capabilities.is_empty()
        || manifest.runtime.result_actions
        || manifest.network.is_none()
        || manifest.share.is_some()
        || manifest.permissions.len() != 2
        || !manifest.permissions.contains(&NetworkHttps)
    {
        return None;
    }
    match command.output_mode {
        PublicOutputMode::Panel
            if manifest.permissions.contains(&UiPanel)
                && manifest.window.is_none()
                && manifest
                    .panel
                    .as_ref()
                    .is_some_and(|p| valid_entry(&p.entry, "html")) =>
        {
            Some(PublicOutputMode::Panel)
        }
        PublicOutputMode::Window
            if manifest.permissions.contains(&UiWindow)
                && manifest.panel.is_none()
                && manifest
                    .window
                    .as_ref()
                    .is_some_and(|w| valid_entry(&w.entry, "html")) =>
        {
            Some(PublicOutputMode::Window)
        }
        _ => None,
    }
}

fn is_network_result_action(manifest: &PublicManifestV1) -> bool {
    use PublicPermission::{ClipboardWrite, NetworkHttps, UrlOpen};
    manifest.network.is_some()
        && manifest.share.is_none()
        && manifest.runtime.result_actions
        && manifest.panel.is_none()
        && manifest.window.is_none()
        && manifest.permissions.contains(&NetworkHttps)
        && manifest
            .permissions
            .iter()
            .all(|p| matches!(p, NetworkHttps | ClipboardWrite | UrlOpen))
        && manifest.normalized_commands().all(|(_, c)| {
            c.output_mode == PublicOutputMode::MainResult && c.input_capabilities.is_empty()
        })
}

/// An offline Panel can request independent text effects without acquiring network or provider access.
pub(super) fn is_offline_sdk_panel(manifest: &PublicManifestV1) -> bool {
    manifest.supported_platforms.contains(&PublicPlatform::Macos)
        && manifest.permissions.contains(&PublicPermission::UiPanel)
        && manifest.permissions.iter().all(|p| matches!(p, PublicPermission::UiPanel | PublicPermission::ClipboardWrite | PublicPermission::SpeechSpeak))
        && !manifest.runtime.result_actions
        && manifest.network.is_none()
        && manifest.window.is_none()
        && manifest.panel.as_ref().is_some_and(|p| valid_entry(&p.entry, "html"))
        && manifest.legacy_command().is_some_and(|c| {
            c.output_mode == PublicOutputMode::Panel
                && c.activation_mode == PublicActivationMode::Submit
                && c.input_capabilities.is_empty()
        })
}

pub(super) fn basic_mac_surface(manifest: &PublicManifestV1) -> Option<PublicOutputMode> {
    let command = manifest.legacy_command()?;
    if cfg!(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation")) {
        if let Some(surface) = runtime_https_surface(manifest) { return Some(surface); }
    }
    if mac_provider_panel(manifest) || (cfg!(feature = "macos-plugin-signed-presentation") && is_offline_sdk_panel(manifest)) {
        return Some(PublicOutputMode::Panel);
    }
    if cfg!(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation")) && (is_mac_file_window(manifest) || is_mac_offline_action_window(manifest)) { return Some(PublicOutputMode::Window); }
    if !manifest.supported_platforms.contains(&PublicPlatform::Macos)
        || command.activation_mode != PublicActivationMode::Submit
        || !command.input_capabilities.is_empty()
        || manifest.runtime.result_actions || manifest.network.is_some()
        || (manifest.share.is_some() && (!cfg!(feature = "macos-plugin-local-qa") || command.output_mode != PublicOutputMode::Panel))
    {
        return None;
    }
    match command.output_mode {
        PublicOutputMode::Panel if manifest.window.is_none()
            && manifest.panel.as_ref().is_some_and(|panel| {
                !panel.runtime_actions || cfg!(feature = "macos-plugin-local-qa")
            })
            && manifest.permissions.contains(&PublicPermission::UiPanel)
            && manifest.permissions.iter().all(|p| *p == PublicPermission::UiPanel
                || (cfg!(feature = "macos-plugin-local-qa")
                    && matches!(p, PublicPermission::ClipboardWrite | PublicPermission::SpeechSpeak))) => Some(PublicOutputMode::Panel),
        PublicOutputMode::Window if manifest.panel.is_none()
            && manifest.window.as_ref().is_some_and(|window| !window.runtime_actions || cfg!(feature="macos-plugin-local-qa"))
            && manifest.permissions.contains(&PublicPermission::UiWindow)
            && manifest.permissions.iter().all(|p| {
                matches!(p, PublicPermission::UiWindow | PublicPermission::NotificationsPublish)
                    || (cfg!(any(feature = "macos-plugin-local-qa", feature = "macos-plugin-signed-presentation"))
                        && *p == PublicPermission::TimerControl
                        && manifest.permissions.contains(&PublicPermission::NotificationsPublish))
            })
            => Some(PublicOutputMode::Window),
        _ => None,
    }
}

fn is_mac_offline_action_window(manifest: &PublicManifestV1) -> bool {
    mac_window_actions(manifest) && manifest.permissions == [PublicPermission::UiWindow]
}

pub(super) fn is_mac_file_window(manifest: &PublicManifestV1) -> bool {
    mac_window_actions(manifest)
        && manifest.permissions.len() == 2
        && [PublicPermission::UiWindow, PublicPermission::FilesOpenText].iter()
            .all(|p| manifest.permissions.contains(p))
}

fn mac_window_actions(manifest: &PublicManifestV1) -> bool {
    manifest.supported_platforms.contains(&PublicPlatform::Macos)
        && manifest.legacy_command().is_some_and(|c| {
            c.activation_mode == PublicActivationMode::Submit
                && c.output_mode == PublicOutputMode::Window && c.input_capabilities.is_empty()
        })
        && manifest.window.as_ref().is_some_and(|window| window.runtime_actions && valid_entry(&window.entry, "html"))
        && manifest.panel.is_none() && manifest.share.is_none() && manifest.network.is_none()
        && !manifest.runtime.result_actions
}

fn is_shared_result_action_package(manifest: &PublicManifestV1) -> bool {
    use PublicPermission::{ClipboardPaste, ClipboardWrite, UrlOpen};
    manifest.runtime.result_actions && manifest.network.is_none() && manifest.share.is_none()
        && manifest.panel.is_none() && manifest.window.is_none()
        && manifest.permissions.iter().all(|p| matches!(p, ClipboardWrite | ClipboardPaste | UrlOpen))
        && manifest.normalized_commands().all(|(_, command)| {
            command.output_mode == PublicOutputMode::MainResult && command.input_capabilities.is_empty()
                && (!manifest.permissions.contains(&ClipboardPaste) || command.activation_mode == PublicActivationMode::Submit)
        })
}

pub(super) fn is_signed_history_panel(manifest: &PublicManifestV1) -> bool {
    let paste_supported = if !manifest.permissions.contains(&PublicPermission::ClipboardHistoryPaste) {
        true
    } else if manifest.permissions.contains(&PublicPermission::ClipboardHistoryCopy) {
        parse_canonical_version(&manifest.minimum_host_version).is_some_and(|minimum| minimum >= [0, 22, 1])
    } else {
        manifest.panel.as_ref().is_some_and(|p| p.host_keys.contains(&PanelHostKeyDeclaration::Enter))
    };
    is_mac_history_panel(manifest)
        && paste_supported
        && manifest.panel.as_ref().is_some_and(|panel| panel.entry == "dist/panel.html")
        && manifest.legacy_command().is_some_and(|command| command.input_capabilities.is_empty())
}

pub(super) fn is_mac_history_panel(manifest: &PublicManifestV1) -> bool {
    manifest
        .supported_platforms
        .contains(&PublicPlatform::Macos)
        && manifest.legacy_command().is_some_and(|c| {
            c.activation_mode == PublicActivationMode::Submit
                && c.output_mode == PublicOutputMode::Panel
        })
        && manifest.panel.as_ref().is_some_and(|p| !p.runtime_actions)
        && manifest.window.is_none()
        && manifest.share.is_none()
        && manifest.network.is_none()
        && !manifest.runtime.result_actions
        && manifest.permissions.iter().all(|p| {
            matches!(
                p,
                PublicPermission::UiPanel
                    | PublicPermission::ClipboardHistoryRead
                    | PublicPermission::ClipboardHistoryCopy
                    | PublicPermission::ClipboardHistoryPaste
            )
        })
        && manifest
            .permissions
            .contains(&PublicPermission::ClipboardHistoryRead)
        && manifest.permissions.contains(&PublicPermission::UiPanel)
}

fn validate_manifest(
    manifest: &PublicManifestV1,
    host: &PublicPluginHost,
    mac_https_candidate: bool,
) -> Result<(), PublicPackageError> {
    if manifest.schema_version != 1
        || !valid_plugin_id(&manifest.plugin_id)
        || parse_canonical_version(&manifest.version).is_none()
        || !nonempty_plain_text(&manifest.name)
        || !manifest.description.as_deref().is_none_or(plain_text)
        || manifest.supported_platforms.is_empty()
        || has_duplicates(manifest.supported_platforms.iter().copied())
        || (manifest.command.is_some() == manifest.commands.is_some())
        || manifest
            .normalized_commands()
            .any(|(_, command)| !valid_command(command))
        || manifest.commands.as_ref().is_some_and(|commands| {
            commands.is_empty()
                || commands.len() > MAX_PUBLIC_COMMANDS
                || commands.iter().any(|c| {
                    !valid_command_name(&c.id)
                        || c.command.output_mode != PublicOutputMode::MainResult
                })
                || has_duplicates(commands.iter().map(|c| c.id.as_str()))
                || has_duplicates(commands.iter().map(|c| c.command.default_name.as_str()))
                || manifest.window.is_some()
                || manifest.panel.is_some()
                || manifest.permissions.iter().any(|p| {
                    matches!(
                        p,
                        PublicPermission::UiWindow
                            | PublicPermission::UiPanel
                            | PublicPermission::TimerControl
                            | PublicPermission::ClipboardHistoryRead
                            | PublicPermission::ClipboardHistoryPaste
                            | PublicPermission::ClipboardHistoryCopy
                            | PublicPermission::SpeechSpeak
                    )
                })
        })
        || !valid_entry(&manifest.runtime.entry, "js")
        || manifest
            .window
            .as_ref()
            .is_some_and(|window| !valid_entry(&window.entry, "html"))
        || manifest
            .panel
            .as_ref()
            .is_some_and(|panel| !valid_entry(&panel.entry, "html"))
        || manifest.panel.as_ref().is_some_and(|panel| {
            panel.host_keys.len() > 8 || has_duplicates(panel.host_keys.iter().copied())
        })
        || manifest.network.as_ref().is_some_and(|network| {
            network.https_hosts.is_empty()
                || network.https_hosts.len() > 8
                || has_duplicates(network.https_hosts.iter().map(String::as_str))
                || network
                    .https_hosts
                    .iter()
                    .any(|host| !valid_https_host(host))
        })
        || manifest.share.as_ref().is_some_and(|share| !share.valid())
        || has_duplicates(manifest.permissions.iter().copied())
        || manifest.settings.iter().any(|setting| !setting.validate())
        || has_duplicates(manifest.settings.iter().map(PublicSettingV1::key))
    {
        return Err(PublicPackageError::InvalidPackage);
    }

    if manifest.network.is_some()
        != manifest
            .permissions
            .contains(&PublicPermission::NetworkHttps)
    {
        return Err(PublicPackageError::InvalidPackage);
    }

    if let Some(network) = &manifest.network {
        if let Some(credentials) = &network.credentials {
            if credentials.is_empty()
                || credentials.len() > 8
                || has_duplicates(credentials.iter().map(|c| c.id.as_str()))
                || credentials.iter().any(|c| {
                    !valid_setting_key(&c.id)
                        || !valid_setting_key(&c.setting_key)
                        || !valid_https_host(&c.host)
                        || !network.https_hosts.contains(&c.host)
                        || !manifest
                            .settings
                            .iter()
                            .any(|s| s.key() == c.setting_key && s.is_secret())
                })
            {
                return Err(PublicPackageError::InvalidPackage);
            }
        }
    }

    let has_clipboard_history_read = manifest
        .permissions
        .contains(&PublicPermission::ClipboardHistoryRead);
    let has_clipboard_history_paste = manifest
        .permissions
        .contains(&PublicPermission::ClipboardHistoryPaste);
    let has_clipboard_history_copy = manifest
        .permissions
        .contains(&PublicPermission::ClipboardHistoryCopy);
    if let Some(command) = manifest.legacy_command() {
        match command.output_mode {
            PublicOutputMode::Window
                if command.activation_mode != PublicActivationMode::Submit
                    || manifest.window.is_none()
                    || manifest.panel.is_some()
                    || !manifest.permissions.contains(&PublicPermission::UiWindow)
                    || manifest.permissions.contains(&PublicPermission::UiPanel) =>
            {
                return Err(PublicPackageError::InvalidPackage);
            }
            PublicOutputMode::Panel
                if command.activation_mode != PublicActivationMode::Submit
                    || manifest.panel.is_none()
                    || manifest.window.is_some()
                    || !manifest.permissions.contains(&PublicPermission::UiPanel)
                    || manifest.permissions.contains(&PublicPermission::UiWindow)
                    || manifest
                        .permissions
                        .contains(&PublicPermission::TimerControl) =>
            {
                return Err(PublicPackageError::InvalidPackage);
            }
            PublicOutputMode::MainResult
                if manifest.window.is_some()
                    || manifest.panel.is_some()
                    || manifest.permissions.contains(&PublicPermission::UiWindow)
                    || manifest.permissions.contains(&PublicPermission::UiPanel) =>
            {
                return Err(PublicPackageError::InvalidPackage);
            }
            _ => {}
        }

        if manifest
            .permissions
            .contains(&PublicPermission::TimerControl)
            && (command.activation_mode != PublicActivationMode::Submit
                || command.output_mode != PublicOutputMode::Window
                || manifest.window.is_none()
                || manifest.panel.is_some()
                || !manifest.permissions.contains(&PublicPermission::UiWindow)
                || manifest.permissions.contains(&PublicPermission::UiPanel)
                || !manifest
                    .permissions
                    .contains(&PublicPermission::NotificationsPublish))
        {
            return Err(PublicPackageError::InvalidPackage);
        }
        if (has_clipboard_history_read || has_clipboard_history_paste || has_clipboard_history_copy)
            && (command.activation_mode != PublicActivationMode::Submit
                || command.output_mode != PublicOutputMode::Panel
                || manifest.panel.is_none()
                || manifest.window.is_some()
                || !manifest.permissions.contains(&PublicPermission::UiPanel)
                || manifest.permissions.contains(&PublicPermission::UiWindow)
                || ((has_clipboard_history_paste || has_clipboard_history_copy)
                    && !has_clipboard_history_read))
        {
            return Err(PublicPackageError::InvalidPackage);
        }
    }

    if !manifest.supported_platforms.contains(&host.platform) {
        return Err(PublicPackageError::IncompatiblePlatform);
    }
    let minimum_host = parse_canonical_version(&manifest.minimum_host_version)
        .ok_or(PublicPackageError::InvalidPackage)?;
    let presentation_candidate = cfg!(feature = "macos-plugin-local-qa")
        || (cfg!(feature = "macos-plugin-signed-presentation") && (is_signed_provider_panel(manifest) || is_offline_sdk_panel(manifest) || runtime_https_surface(manifest).is_some()));
    let local_panel = presentation_candidate && mac_https_candidate
        && host.platform == PublicPlatform::Macos
        && basic_mac_surface(manifest) == Some(PublicOutputMode::Panel);
    let local_provider = local_panel && mac_provider_panel(manifest);
    // Windows already implements these bridges. A second declared platform is
    // allowed only for the same shape admitted by the signed Mac host.
    let windows_only = manifest.supported_platforms == [PublicPlatform::Windows];
    let shared_windows_target = host.platform == PublicPlatform::Windows
        && manifest.supported_platforms.contains(&PublicPlatform::Macos);
    let windows_provider = windows_only || (shared_windows_target && is_signed_provider_panel(manifest));
    let https_surface = runtime_https_surface(manifest);
    let windows_panel = windows_provider || (shared_windows_target && (is_offline_sdk_panel(manifest) || https_surface == Some(PublicOutputMode::Panel)));
    let windows_history = windows_only || (shared_windows_target && is_signed_history_panel(manifest));
    if shared_windows_target && has_clipboard_history_paste && !windows_history {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest.share.is_some()
        && (minimum_host < SHARE_MIN_HOST
            || (!windows_panel && !local_panel)
            || !manifest.legacy_command().is_some_and(|command| {
                command.activation_mode == PublicActivationMode::Submit
                    && command.output_mode == PublicOutputMode::Panel
            })
            || manifest.panel.is_none()
            || !manifest.permissions.contains(&PublicPermission::UiPanel))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    let desktop_image = (shared_windows_target || (mac_https_candidate && host.platform == PublicPlatform::Macos))
        && is_desktop_image_main_result(manifest);
    if manifest
        .normalized_commands()
        .any(|(_, command)| !command.input_capabilities.is_empty())
        && (minimum_host < [0, 20, 0] || (!windows_provider && !local_provider && !desktop_image))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest.normalized_commands().any(|(_, command)| {
        !command.input_capabilities.is_empty() && command.output_mode == PublicOutputMode::Panel
    }) && (minimum_host < [0, 21, 0]
        || manifest.legacy_command().is_none()
        || !manifest
            .panel
            .as_ref()
            .is_some_and(|panel| panel.runtime_actions)
        || !manifest.permissions.contains(&PublicPermission::UiPanel))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    let basic_window = mac_https_candidate && host.platform == PublicPlatform::Macos
        && basic_mac_surface(manifest) == Some(PublicOutputMode::Window);
    let desktop_file_window = shared_windows_target && is_mac_file_window(manifest)
        && manifest.window.as_ref().is_some_and(|window| window.entry == "dist/window.html");
    let scoped_file_window = (mac_https_candidate && host.platform == PublicPlatform::Macos && is_mac_file_window(manifest))
        || desktop_file_window;
    let scoped_window_actions = scoped_file_window || ((is_mac_offline_action_window(manifest) || https_surface == Some(PublicOutputMode::Window))
        && (shared_windows_target || (basic_window && cfg!(any(feature="macos-plugin-local-qa", feature="macos-plugin-signed-presentation")))));
    let scoped_history=mac_https_candidate && host.platform==PublicPlatform::Macos && is_mac_history_panel(manifest);
    let has_result_paste = manifest.permissions.contains(&PublicPermission::ClipboardPaste);
    let scoped_actions = mac_https_candidate
        && host.platform == PublicPlatform::Macos
        && manifest.supported_platforms.contains(&PublicPlatform::Macos)
        && manifest.runtime.result_actions
        && manifest.window.is_none()
        && manifest.panel.is_none()
        && manifest.permissions.iter().all(|p| matches!(p,
            PublicPermission::ClipboardWrite | PublicPermission::UrlOpen | PublicPermission::ClipboardPaste))
        && (!has_result_paste || (manifest.network.is_none() && manifest.share.is_none()))
        && manifest.normalized_commands().all(|(_, command)| {
            command.output_mode == PublicOutputMode::MainResult
                && (!has_result_paste || (command.activation_mode == PublicActivationMode::Submit
                    && command.input_capabilities.is_empty()))
        });
    let scoped_network_action = mac_https_candidate && host.platform == PublicPlatform::Macos && is_network_result_action(manifest);
    let process_package = process_main_result(manifest)
        && (host.platform == PublicPlatform::Windows || mac_https_candidate);
    if manifest.permissions.iter().any(|p| matches!(p, PublicPermission::ProcessList | PublicPermission::ProcessTerminate))
        && (!process_package || minimum_host < [0, 22, 1]) {
        return Err(PublicPackageError::IncompatibleApi);
    }
    let scoped_actions = scoped_actions || scoped_network_action || process_package;
    let windows_actions = windows_only || (shared_windows_target && (is_shared_result_action_package(manifest) || is_network_result_action(manifest)));
    let scoped_https = mac_https_candidate && host.platform == PublicPlatform::Macos
        && manifest.supported_platforms.contains(&PublicPlatform::Macos)
        && manifest.legacy_command().is_some_and(|c| c.activation_mode == PublicActivationMode::Submit && c.output_mode == PublicOutputMode::MainResult)
        && manifest.panel.is_none() && manifest.window.is_none() && !manifest.runtime.result_actions
        && manifest.network.is_some();
    let scoped_youdao = scoped_https && manifest.network.as_ref().is_some_and(|n| n.https_hosts.iter().any(|h| h == "openapi.youdao.com"))
        && manifest.permissions.iter().filter(|p| p.is_host_service()).all(|p| *p == PublicPermission::CredentialsYoudaoTranslation);
    let shared_youdao = shared_windows_target && is_desktop_youdao_main_result(manifest);
    let scoped_https = scoped_https || scoped_network_action || (mac_https_candidate && (local_panel || basic_window) && https_surface.is_some());
    if manifest.permissions.iter().any(|p| p.is_host_service())
        && (minimum_host < [0, 15, 0] || (!windows_provider && !scoped_youdao && !shared_youdao && !local_provider && !desktop_image))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest
        .permissions
        .contains(&PublicPermission::SpeechSpeak)
        && (minimum_host < [0, 18, 0]
            || (!windows_panel && !local_panel)
            || !manifest.permissions.contains(&PublicPermission::UiPanel)
            || manifest.panel.is_none()
            || !manifest.legacy_command().is_some_and(|c| {
                c.activation_mode == PublicActivationMode::Submit
                    && c.output_mode == PublicOutputMode::Panel
            }))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if has_clipboard_history_copy
        && (minimum_host < [0, 17, 0] || (!windows_history && !scoped_history))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest.api_version != 1
        || manifest.api_version != host.api_version
        || minimum_host > host.version
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest
        .permissions
        .contains(&PublicPermission::FilesOpenText)
        && (minimum_host < [0, 13, 0]
            || (manifest.supported_platforms != [PublicPlatform::Windows] && !scoped_file_window)
            || !manifest.permissions.contains(&PublicPermission::UiWindow)
            || manifest.window.is_none()
            || !manifest.legacy_command().is_some_and(|c| {
                c.activation_mode == PublicActivationMode::Submit
                    && c.output_mode == PublicOutputMode::Window
            }))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest
        .permissions
        .contains(&PublicPermission::ClipboardPaste)
        && (minimum_host < [0, 14, 0]
            || (!windows_actions && !scoped_actions)
            || !manifest.runtime.result_actions
            || !manifest
                .permissions
                .contains(&PublicPermission::ClipboardWrite))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest.permissions.contains(&PublicPermission::UrlOpen)
        && (minimum_host < [0, 12, 0]
            || (!windows_actions && !scoped_actions)
            || !manifest.runtime.result_actions)
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest.runtime.result_actions
        && (minimum_host < [0, 10, 0]
            || (!windows_actions && !scoped_actions)
            || manifest
                .normalized_commands()
                .any(|(_, c)| c.output_mode != PublicOutputMode::MainResult))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest.window.as_ref().is_some_and(|p| p.runtime_actions)
        && (minimum_host < [0, 9, 0] || (manifest.supported_platforms != [PublicPlatform::Windows] && !scoped_window_actions && !(basic_window && cfg!(feature="macos-plugin-local-qa"))))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest.panel.as_ref().is_some_and(|p| p.runtime_actions)
        && (minimum_host < [0, 6, 0] || (!windows_panel && !local_panel))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest
        .permissions
        .contains(&PublicPermission::SelectionRead)
        && (minimum_host < [0, 16, 0] || (!windows_provider && !local_provider))
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest.is_multi_command() && minimum_host < MULTI_COMMAND_MIN_HOST {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest
        .network
        .as_ref()
        .is_some_and(|n| n.credentials.is_some())
        && minimum_host < [0, 4, 0]
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest.network.is_some() && minimum_host < [0, 3, 2] {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest
        .legacy_command()
        .is_some_and(|command| command.output_mode == PublicOutputMode::Panel)
        && minimum_host < [0, 3, 0]
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest
        .panel
        .as_ref()
        .is_some_and(|panel| panel.host_keys.contains(&PanelHostKeyDeclaration::Delete))
        && minimum_host < [0, 16, 0]
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest.panel.as_ref().is_some_and(|panel| {
        panel.host_keys.iter().any(|key| {
            matches!(
                key,
                PanelHostKeyDeclaration::Tab
                    | PanelHostKeyDeclaration::ShiftTab
                    | PanelHostKeyDeclaration::Enter
            )
        })
    }) && minimum_host < [0, 3, 3]
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest
        .panel
        .as_ref()
        .is_some_and(|panel| panel.host_key_focus.is_some())
        && minimum_host < [0, 3, 4]
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if manifest
        .panel
        .as_ref()
        .is_some_and(|panel| !panel.host_keys.is_empty())
        && minimum_host < [0, 3, 1]
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    if (has_clipboard_history_read || has_clipboard_history_paste || has_clipboard_history_copy)
        && minimum_host < [0, 3, 3]
    {
        return Err(PublicPackageError::IncompatibleApi);
    }
    let notification_command = mac_https_candidate && host.platform == PublicPlatform::Macos && is_notification_main_result(manifest);
    if manifest
        .permissions
        .iter()
        .any(|permission| !(process_package && matches!(permission, PublicPermission::ProcessList | PublicPermission::ProcessTerminate)) && !(notification_command && *permission == PublicPermission::NotificationsPublish) && !permission.is_available(host.platform) && !local_provider && !(desktop_image && matches!(permission, PublicPermission::CredentialsBaiduOcr | PublicPermission::NetworkHttps)) && !(local_panel && *permission == PublicPermission::SpeechSpeak) && !(basic_window && matches!(permission, PublicPermission::NotificationsPublish | PublicPermission::TimerControl)) && !(scoped_file_window && *permission == PublicPermission::FilesOpenText) && !(scoped_history && matches!(permission,PublicPermission::ClipboardHistoryRead|PublicPermission::ClipboardHistoryCopy|PublicPermission::ClipboardHistoryPaste)) && !(scoped_actions && matches!(permission, PublicPermission::UrlOpen | PublicPermission::ClipboardPaste)) && !(scoped_https && *permission == PublicPermission::NetworkHttps) && !(scoped_youdao && *permission == PublicPermission::CredentialsYoudaoTranslation))
    {
        return Err(PublicPackageError::UnsupportedPermission);
    }
    Ok(())
}

pub(super) fn valid_https_host(value: &str) -> bool {
    if value.is_empty()
        || value.len() > 253
        || !value.is_ascii()
        || value.bytes().any(|byte| byte.is_ascii_uppercase())
        || !value.contains('.')
        || value == "localhost"
        || value.ends_with(".localhost")
        || value.ends_with(".local")
        || is_ipv4_literal(value)
    {
        return false;
    }
    value.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && !label.starts_with("xn--")
            && label
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
    })
}

fn is_ipv4_literal(value: &str) -> bool {
    let labels = value.split('.').collect::<Vec<_>>();
    labels.len() == 4
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.bytes().all(|byte| byte.is_ascii_digit())
                && label.parse::<u8>().is_ok()
        })
}

pub(super) fn parse_canonical_version(value: &str) -> Option<[u32; 3]> {
    let mut values = [0; 3];
    let mut parts = value.split('.');
    for value in &mut values {
        let part = parts.next()?;
        if part.is_empty() || (part.len() > 1 && part.starts_with('0')) {
            return None;
        }
        *value = part.parse().ok()?;
    }
    parts.next().is_none().then_some(values)
}

pub(super) fn valid_command_name(value: &str) -> bool {
    (1..=32).contains(&value.len())
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

pub(super) fn valid_storage_key(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'.' || byte == b'-'
        })
        && !matches!(value, "__proto__" | "prototype" | "constructor")
}

pub(super) fn valid_setting_key(value: &str) -> bool {
    (1..=64).contains(&value.len())
        && value.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'.' || byte == b'-'
        })
}

fn valid_entry(value: &str, expected_extension: &str) -> bool {
    if value.is_empty()
        || value.starts_with('/')
        || value.contains('\\')
        || value.len() > 240
        || value.split('/').count() > 8
    {
        return false;
    }
    let mut components = value.split('/');
    let valid_components = components.by_ref().all(|component| {
        !component.is_empty()
            && component != "."
            && component != ".."
            && component.len() <= 100
            && !component.ends_with(['.', ' '])
            && !component.contains(':')
            && component.nfc().eq(component.chars())
    });
    let Some(basename) = value.rsplit('/').next() else {
        return false;
    };
    let mut basename_parts = basename.split('.');
    let stem = basename_parts.next().unwrap_or_default();
    let extension = basename_parts.next();
    valid_components
        && !stem.is_empty()
        && extension == Some(expected_extension)
        && basename_parts.next().is_none()
}

fn has_duplicates<T>(values: impl IntoIterator<Item = T>) -> bool
where
    T: Eq + std::hash::Hash,
{
    let mut seen = HashSet::new();
    values.into_iter().any(|value| !seen.insert(value))
}

fn nonempty_plain_text(value: &str) -> bool {
    !value.trim().is_empty() && plain_text(value)
}

fn valid_command_summary(value: &str) -> bool {
    !value.trim().is_empty() && value.chars().count() <= 512 && !value.chars().any(char::is_control)
}

fn plain_text(value: &str) -> bool {
    !value.chars().any(|character| {
        character == '\0' || (character.is_control() && !"\r\n\t".contains(character))
    })
}
#[cfg(test)]
mod schema_tests {
    use super::*;

    fn manifest(summary: Option<Value>) -> Value {
        let mut manifest = serde_json::json!({
            "schemaVersion": 1,
            "pluginId": "com.uipilot.summary",
            "version": "1.0.0",
            "apiVersion": 1,
            "minimumHostVersion": "0.2.0",
            "name": "Summary Demo",
            "supportedPlatforms": ["windows"],
            "command": {
                "defaultName": "summary",
                "activationMode": "submit",
                "outputMode": "mainResult",
                "inputRequired": false
            },
            "runtime": { "entry": "dist/runtime.js" },
            "permissions": [],
            "settings": []
        });
        if let Some(summary) = summary {
            manifest["command"]["summary"] = summary;
        }
        manifest
    }

    fn parse(value: &Value) -> Result<PublicManifestV1, PublicPackageError> {
        parse_manifest(
            &serde_json::to_vec(value).unwrap(),
            &PublicPluginHost::current(PublicPlatform::Windows),
        )
    }

    #[test]
    fn share_manifest_contract() {
        use serde_json::json;
        let receiver = json!({"id":"translate-text", "title":"翻译文本", "commandId":"default", "types":["text/plain"], "maxBytes":8192});
        let mut value = manifest(None);
        value["minimumHostVersion"] = json!("0.22.0");
        value["command"]["outputMode"] = json!("panel");
        value["panel"] = json!({"entry":"dist/panel.html"});
        value["permissions"] = json!(["ui.panel"]);
        value["share"] = json!({"version":1,"source":true,"receivers":[receiver.clone()]});
        let host = PublicPluginHost {
            version: [0, 22, 0],
            ..PublicPluginHost::current(PublicPlatform::Windows)
        };
        let parse = |v: &Value| parse_manifest(&serde_json::to_vec(v).unwrap(), &host);
        for share in [
            json!({"version":1,"source":true}),
            json!({"version":1,"receivers":[receiver.clone()]}),
            value["share"].clone(),
        ] {
            let mut valid = value.clone();
            valid["share"] = share;
            let parsed = parse(&valid).unwrap();
            assert_eq!(parsed.normalized_commands().next().unwrap().0, "default");
            assert!(parsed.legacy_command().is_some());
            assert_eq!(
                serde_json::to_value(parsed).unwrap()["share"],
                valid["share"]
            );
        }
        let mut boundary = value.clone();
        boundary["share"]["receivers"] = json!((0..8)
            .map(|i| {
                let mut r = receiver.clone();
                r["id"] = json!(format!("r{i}"));
                r["title"] = json!("😀".repeat(80));
                r["maxBytes"] = json!(if i == 0 { 1 } else { 16384 });
                r
            })
            .collect::<Vec<_>>());
        assert!(parse(&boundary).is_ok());
        for (pointer, invalid) in [
            ("/share", Value::Null),
            ("/share", json!({"version":1})),
            ("/share", json!({"source":true})),
            ("/share", json!({"version":1,"source":true,"send":true})),
            ("/share/version", json!(2)),
            ("/share/version", Value::Null),
            ("/share/source", json!(false)),
            ("/share/source", Value::Null),
            ("/share/receivers", Value::Null),
            ("/share/receivers", json!([])),
            (
                "/share/receivers",
                json!([receiver.clone(), receiver.clone()]),
            ),
            (
                "/share/receivers",
                json!((0..9)
                    .map(|i| {
                        let mut r = receiver.clone();
                        r["id"] = json!(format!("r{i}"));
                        r
                    })
                    .collect::<Vec<_>>()),
            ),
            ("/share/receivers/0", Value::Null),
            (
                "/share/receivers/0",
                json!({"id":"r","title":"R","types":["text/plain"],"maxBytes":1}),
            ),
            (
                "/share/receivers/0",
                json!({"id":"r","title":"R","commandId":"default","types":["text/plain"],"maxBytes":1,"input":""}),
            ),
            ("/share/receivers/0/commandId", json!("translate")),
            ("/minimumHostVersion", json!("0.21.0")),
            ("/command/activationMode", json!("live")),
            ("/panel", Value::Null),
            ("/permissions", json!([])),
        ] {
            let mut invalid_value = value.clone();
            *invalid_value.pointer_mut(pointer).unwrap() = invalid;
            assert!(parse(&invalid_value).is_err(), "{pointer}: {invalid_value}");
        }
        for id in [
            "",
            "Upper",
            "a/b",
            "a_b",
            "é",
            &"a".repeat(65),
            "__proto__",
            "prototype",
            "constructor",
        ] {
            let mut invalid = value.clone();
            invalid["share"]["receivers"][0]["id"] = json!(id);
            assert!(parse(&invalid).is_err(), "id {id}");
        }
        for title in [
            "",
            &"😀".repeat(81),
            "a\n",
            "a\t",
            "a\0",
            "a\u{7f}",
            "a\u{85}",
        ] {
            let mut invalid = value.clone();
            invalid["share"]["receivers"][0]["title"] = json!(title);
            assert!(parse(&invalid).is_err(), "title {title:?}");
        }
        for types in [
            Value::Null,
            json!([]),
            json!(["text/html"]),
            json!(["text/plain", "text/plain"]),
        ] {
            let mut invalid = value.clone();
            invalid["share"]["receivers"][0]["types"] = types;
            assert!(parse(&invalid).is_err());
        }
        for max_bytes in [
            Value::Null,
            json!(0),
            json!(-1),
            json!(16385),
            json!(1.5),
            json!("8192"),
        ] {
            let mut invalid = value.clone();
            invalid["share"]["receivers"][0]["maxBytes"] = max_bytes;
            assert!(parse(&invalid).is_err());
        }
        for output in ["mainResult", "window"] {
            let mut invalid = value.clone();
            invalid["command"]["outputMode"] = json!(output);
            invalid.as_object_mut().unwrap().remove("panel");
            invalid["permissions"] = json!([]);
            if output == "window" {
                invalid["window"] = json!({"entry":"dist/window.html"});
                invalid["permissions"] = json!(["ui.window"]);
            }
            assert!(parse(&invalid).is_err());
        }
        let mut named = value.clone();
        let mut command = named.as_object_mut().unwrap().remove("command").unwrap();
        command["id"] = json!("share");
        command["outputMode"] = json!("mainResult");
        named["commands"] = json!([command]);
        named.as_object_mut().unwrap().remove("panel");
        named["permissions"] = json!([]);
        assert!(parse(&named).is_err());
        let old_host = PublicPluginHost {
            version: [0, 21, 0],
            ..host
        };
        assert!(parse_manifest(&serde_json::to_vec(&value).unwrap(), &old_host).is_err());
        let raw = serde_json::to_string(&value)
            .unwrap()
            .replace("\"source\":true", "\"source\":true,\"source\":true");
        assert!(parse_manifest(raw.as_bytes(), &host).is_err());
        let raw = serde_json::to_string(&value)
            .unwrap()
            .replace("翻译文本", "\\ud800");
        assert!(parse_manifest(raw.as_bytes(), &host).is_err());
        value.as_object_mut().unwrap().remove("share");
        value["minimumHostVersion"] = json!("0.3.0");
        assert!(parse(&value).is_ok());
    }

    #[test]
    fn image_panel_capability_contract() {
        let mut value = manifest(None);
        value["minimumHostVersion"] = serde_json::json!("0.21.0");
        value["command"]["inputCapabilities"] = serde_json::json!(["image.ocr"]);
        value["command"]["outputMode"] = serde_json::json!("panel");
        value["panel"] = serde_json::json!({"entry":"dist/panel.html", "runtimeActions":true});
        value["permissions"] = serde_json::json!(["ui.panel"]);
        let host = PublicPluginHost {
            version: [0, 21, 0],
            ..PublicPluginHost::current(PublicPlatform::Windows)
        };
        let parse = |v: &Value| parse_manifest(&serde_json::to_vec(v).unwrap(), &host);
        assert!(parse(&value).is_ok());
        for (pointer, invalid) in [
            ("/minimumHostVersion", serde_json::json!("0.20.0")),
            ("/panel/runtimeActions", serde_json::json!(false)),
            ("/permissions", serde_json::json!([])),
            ("/command/activationMode", serde_json::json!("live")),
            (
                "/supportedPlatforms",
                serde_json::json!(["windows", "macos"]),
            ),
        ] {
            let mut invalid_value = value.clone();
            *invalid_value.pointer_mut(pointer).unwrap() = invalid;
            assert!(parse(&invalid_value).is_err(), "{pointer}");
        }
        let mut named = value.clone();
        let mut command = named.as_object_mut().unwrap().remove("command").unwrap();
        command["id"] = serde_json::json!("ocr");
        named["commands"] = serde_json::json!([command]);
        assert!(parse(&named).is_err());
        let old_host = PublicPluginHost {
            version: [0, 20, 0],
            ..host
        };
        assert!(parse_manifest(&serde_json::to_vec(&value).unwrap(), &old_host).is_err());
    }

    #[test]
    fn image_ocr_capability_contract() {
        let mut value = manifest(None);
        value["minimumHostVersion"] = serde_json::json!("0.20.0");
        value["command"]["inputCapabilities"] = serde_json::json!(["image.ocr"]);
        let current_host = PublicPluginHost {
            version: [0, 20, 0],
            ..PublicPluginHost::current(PublicPlatform::Windows)
        };
        let parse_image =
            |v: &Value| parse_manifest(&serde_json::to_vec(v).unwrap(), &current_host);
        assert!(parse_image(&value).is_ok());
        let mut multi = value.clone();
        let mut command = multi.as_object_mut().unwrap().remove("command").unwrap();
        command["id"] = serde_json::json!("ocr");
        multi["commands"] = serde_json::json!([command]);
        assert!(parse_image(&multi).is_ok());
        for original in [&value, &multi] {
            for (field, invalid) in [
                ("inputCapabilities", serde_json::json!(["image.other"])),
                (
                    "inputCapabilities",
                    serde_json::json!(["image.ocr", "image.ocr"]),
                ),
                ("activationMode", serde_json::json!("live")),
                ("outputMode", serde_json::json!("panel")),
                ("outputMode", serde_json::json!("window")),
            ] {
                let mut invalid_value = original.clone();
                let command = if invalid_value.get("commands").is_some() {
                    &mut invalid_value["commands"][0]
                } else {
                    &mut invalid_value["command"]
                };
                command[field] = invalid.clone();
                if original.get("command").is_some() && field == "outputMode" {
                    let output = invalid.as_str().unwrap();
                    invalid_value[output] =
                        serde_json::json!({"entry": format!("dist/{output}.html")});
                    invalid_value["permissions"] = serde_json::json!([format!("ui.{output}")]);
                }
                assert!(parse_image(&invalid_value).is_err(), "{field}");
            }
            for (field, invalid) in [
                ("minimumHostVersion", serde_json::json!("0.19.0")),
                (
                    "supportedPlatforms",
                    serde_json::json!(["macos"]),
                ),
            ] {
                let mut invalid_value = original.clone();
                invalid_value[field] = invalid;
                assert!(parse_image(&invalid_value).is_err(), "{field}");
            }
        }
        let legacy = parse_image(&manifest(None)).unwrap();
        assert!(legacy
            .command_by_id("default")
            .unwrap()
            .input_capabilities
            .is_empty());
        assert!(serde_json::to_value(legacy).unwrap()["command"]
            .get("inputCapabilities")
            .is_none());
        let old_host = PublicPluginHost {
            version: [0, 19, 0],
            ..current_host
        };
        assert_eq!(
            parse_manifest(&serde_json::to_vec(&value).unwrap(), &old_host),
            Err(PublicPackageError::IncompatibleApi)
        );
    }

    #[test]
    fn speech_schema_artifact_matches_the_rust_generator() {
        let mut generated =
            serde_json::to_string_pretty(&crate::public_plugin_manifest_schema()).unwrap();
        generated.push('\n');
        assert_eq!(
            generated,
            include_str!("../../../docs/plugin-sdk/uipilot-plugin-v1.schema.json")
        );
    }
    #[test]
    fn speech_requires_opted_in_windows_panel_and_host_0_18() {
        let mut value = manifest(None);
        value["minimumHostVersion"] = serde_json::json!("0.18.0");
        value["command"]["outputMode"] = serde_json::json!("panel");
        value["panel"] = serde_json::json!({"entry":"dist/panel.html"});
        value["permissions"] = serde_json::json!(["ui.panel", "speech.speak"]);
        assert!(parse(&value).is_ok());
        value["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
        assert!(parse(&value).is_ok());
        let mut old = value.clone();
        old["minimumHostVersion"] = serde_json::json!("0.17.0");
        assert!(parse(&old).is_err());
        value["command"]["outputMode"] = serde_json::json!("mainResult");
        assert!(parse(&value).is_err());
    }

    #[test]
    fn clipboard_history_copy_requires_read_windows_panel_and_host_0_17() {
        let mut value = manifest(None);
        value["minimumHostVersion"] = serde_json::json!("0.17.0");
        value["command"] = serde_json::json!({"defaultName":"copy", "activationMode":"submit", "outputMode":"panel", "inputRequired":false});
        value["panel"] = serde_json::json!({"entry":"dist/panel.html"});
        value["permissions"] = serde_json::json!([
            "ui.panel",
            "clipboard.history.read",
            "clipboard.history.copy"
        ]);
        assert!(parse(&value).is_ok());
        let mut invalid = value.clone();
        invalid["minimumHostVersion"] = serde_json::json!("0.16.0");
        assert_eq!(parse(&invalid), Err(PublicPackageError::IncompatibleApi));
        invalid = value.clone();
        invalid["permissions"] = serde_json::json!(["ui.panel", "clipboard.history.copy"]);
        assert_eq!(parse(&invalid), Err(PublicPackageError::InvalidPackage));
        invalid = value.clone();
        invalid["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
        assert!(parse(&invalid).is_ok());
        invalid["permissions"].as_array_mut().unwrap().push(serde_json::json!("clipboard.history.paste"));
        assert_eq!(parse(&invalid), Err(PublicPackageError::IncompatibleApi));
        invalid = value;
        invalid["command"]["outputMode"] = serde_json::json!("mainResult");
        assert_eq!(parse(&invalid), Err(PublicPackageError::InvalidPackage));
    }

    #[test]
    fn selection_read_requires_windows_and_version_0_16() {
        let mut value = manifest(None);
        value["permissions"] = serde_json::json!(["selection.read"]);
        assert!(matches!(
            parse(&value),
            Err(PublicPackageError::IncompatibleApi)
        ));
        value["minimumHostVersion"] = serde_json::json!("0.16.0");
        assert!(parse(&value).is_ok());
        value["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
        assert!(matches!(
            parse(&value),
            Err(PublicPackageError::IncompatibleApi)
        ));
    }

    #[test]
    fn desktop_business_candidate_contract_on_windows_and_signed_mac() {
        let cases: Vec<Value> = serde_json::from_str(include_str!("../../../docs/plugin-sdk/tests/desktop-business-candidates.json")).unwrap();
        macro_rules! manifest_bytes {
            ($slug:literal) => { include_bytes!(concat!("../../../examples/public-plugins/com.uipilot.", $slug, "/package/plugin.json")).as_slice() };
        }
        for case in cases {
            let bytes = match case["source"].as_str().unwrap() {
                "baidu-ocr-mainresult" => include_bytes!("../../../tests/fixtures/public-plugins/baidu-ocr-mainresult/plugin.json").as_slice(),
                "macos-youdao" => include_bytes!("../../../tests/fixtures/public-plugins/macos-youdao/plugin.json").as_slice(),
                "notes" => manifest_bytes!("notes"), "pomodoro" => manifest_bytes!("pomodoro"),
                "clipboard-history" => manifest_bytes!("clipboard-history"), "ocr" => manifest_bytes!("ocr"),
                "translate" => manifest_bytes!("translate"), "text-snippet" => manifest_bytes!("text-snippet"),
                "demo-auth-check" => manifest_bytes!("demo-auth-check"), "demo-credentials" => manifest_bytes!("demo-credentials"),
                "demo-templates" => manifest_bytes!("demo-templates"), "demo-json-workbench" => manifest_bytes!("demo-json-workbench"),
                "demo-return" => manifest_bytes!("demo-return"), "demo-settings" => manifest_bytes!("demo-settings"),
                "demo-multi" => manifest_bytes!("demo-multi"), "demo-recovery" => manifest_bytes!("demo-recovery"),
                "demo-win" => manifest_bytes!("demo-win"),
                "clipboard-history-host-fixture" => include_bytes!("../../../tests/fixtures/public-plugins/clipboard-history-host-fixture/plugin.json").as_slice(),
                _ => unreachable!(),
            };
            let mut manifest: Value = serde_json::from_slice(bytes).unwrap();
            manifest["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
            if let Some(changes) = case["set"].as_object() {
                for (pointer, value) in changes {
                    if let Some(field) = manifest.pointer_mut(pointer) { *field = value.clone(); }
                    else { let name = pointer.strip_prefix('/').unwrap(); assert!(!name.contains('/')); manifest[name] = value.clone(); }
                }
            }
            let expected = case["valid"].as_bool().unwrap();
            let bytes = serde_json::to_vec(&manifest).unwrap();
            assert_eq!(parse_manifest(&bytes, &PublicPluginHost::current(PublicPlatform::Windows)).is_ok(), expected, "Windows: {}", case["label"]);
            #[cfg(all(target_os = "macos", feature = "macos-plugin-signed-presentation"))]
            {
                let host = PublicPluginHost::current(PublicPlatform::Macos);
                for platforms in [serde_json::json!(["windows", "macos"]), serde_json::json!(["macos"])] {
                    manifest["supportedPlatforms"] = platforms;
                    let signed_bytes = serde_json::to_vec(&manifest).unwrap();
                    let admitted = parse_manifest_profile(&signed_bytes, &host, true)
                        .is_ok_and(|parsed| parsed.signed_surface().is_some() || parsed.signed_main_result_package());
                    assert_eq!(admitted, expected, "Mac signed: {}", case["label"]);
                }
            }
        }
    }

    #[test]
    fn file_open_manifest_parity() {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../docs/plugin-sdk/tests/file-open-manifest-fixtures.json"
        ))
        .unwrap();
        for item in cases.as_array().unwrap() {
            assert_eq!(
                parse(&item["manifest"]).is_ok(),
                item["valid"].as_bool().unwrap(),
                "{}",
                item["name"]
            );
        }
    }
    #[test]
    fn result_action_manifest_shared_parity() {
        let cases: Value = serde_json::from_str(include_str!(
            "../../../docs/plugin-sdk/tests/result-action-manifest-fixtures.json"
        ))
        .unwrap();
        for case in cases.as_array().unwrap() {
            let mut value = manifest(None);
            value["runtime"] = case["runtime"].clone();
            value["minimumHostVersion"] = case["minimum"].clone();
            value["supportedPlatforms"] = case["platforms"].clone();
            if let Some(permissions) = case.get("permissions") {
                value["permissions"] = permissions.clone();
            }
            assert_eq!(
                parse(&value).is_ok(),
                case["valid"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
        }
    }
    #[test]
    fn window_action_opt_in_is_strict_and_requires_windows_host_0_9() {
        let mut value = manifest(None);
        value["minimumHostVersion"] = serde_json::json!("0.9.0");
        value["supportedPlatforms"] = serde_json::json!(["windows"]);
        value["command"]["activationMode"] = serde_json::json!("submit");
        value["command"]["outputMode"] = serde_json::json!("window");
        value["window"] = serde_json::json!({"entry":"dist/window.html"});
        value["permissions"] = serde_json::json!(["ui.window"]);
        assert!(parse(&value).is_ok());
        for opt in [serde_json::json!(false), serde_json::json!(true)] {
            value["window"]["runtimeActions"] = opt;
            assert!(parse(&value).is_ok());
        }
        for opt in [Value::Null, serde_json::json!(1), serde_json::json!("true")] {
            value["window"]["runtimeActions"] = opt;
            assert!(parse(&value).is_err());
        }
        value["window"]["runtimeActions"] = serde_json::json!(true);
        value["minimumHostVersion"] = serde_json::json!("0.8.0");
        assert!(parse(&value).is_err());
        value["minimumHostVersion"] = serde_json::json!("0.9.0");
        value["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
        assert!(parse(&value).is_ok());
        value["permissions"] = serde_json::json!(["ui.window", "notifications.publish"]);
        assert!(parse(&value).is_err());
    }

    #[test]
    fn panel_action_opt_in_is_strict_and_requires_windows_host_0_6() {
        let mut value = manifest(None);
        value["minimumHostVersion"] = serde_json::json!("0.6.0");
        value["supportedPlatforms"] = serde_json::json!(["windows"]);
        value["command"]["activationMode"] = serde_json::json!("submit");
        value["command"]["outputMode"] = serde_json::json!("panel");
        value["panel"] = serde_json::json!({"entry":"dist/panel.html"});
        value["permissions"] = serde_json::json!(["ui.panel"]);
        assert!(parse(&value).is_ok());
        for opt in [serde_json::json!(false), serde_json::json!(true)] {
            value["panel"]["runtimeActions"] = opt;
            assert!(parse(&value).is_ok());
        }
        for opt in [Value::Null, serde_json::json!(1), serde_json::json!("true")] {
            value["panel"]["runtimeActions"] = opt;
            assert!(parse(&value).is_err());
        }
        value["panel"]["runtimeActions"] = serde_json::json!(true);
        value["minimumHostVersion"] = serde_json::json!("0.5.0");
        assert!(parse(&value).is_err());
        value["minimumHostVersion"] = serde_json::json!("0.6.0");
        value["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
        assert!(parse(&value).is_ok());
    }

    #[test]
    fn generated_schema_covers_manifest_commands_settings_and_window_contracts() {
        let schema = serde_json::to_value(public_manifest_v1_schema()).unwrap();
        let serialized = serde_json::to_string(&schema).unwrap();
        for required in [
            "PublicManifestV1",
            "PublicCommandV1",
            "PublicSettingV1",
            "PublicPermission",
            "PublicWindowV1",
            "PublicPanelV1",
            "PanelHostKeyFocus",
            "hostKeyFocus",
            "PublicNetworkV1",
            "additionalProperties",
            "ui.window",
            "ui.panel",
            "network.https",
            "clipboard.write",
            "clipboard.history.read",
            "clipboard.history.paste",
            "timer.control",
            "Shift+Tab",
            "Enter",
        ] {
            assert!(
                serialized.contains(required),
                "missing schema fragment: {required}"
            );
        }
        assert_eq!(schema["additionalProperties"], false);
    }

    #[test]
    fn command_summary_is_optional_bounded_single_line_plain_text() {
        assert!(parse(&manifest(None)).is_ok());

        let parsed = parse(&manifest(Some(serde_json::json!("Run the summary demo")))).unwrap();
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["command"]["summary"],
            "Run the summary demo"
        );

        for invalid in [
            String::new(),
            "   ".into(),
            "line\nbreak".into(),
            "control\u{0007}".into(),
            "x".repeat(513),
        ] {
            assert_eq!(
                parse(&manifest(Some(Value::String(invalid)))),
                Err(PublicPackageError::InvalidPackage)
            );
        }
    }

    #[test]
    fn timer_control_requires_the_exact_windows_window_permission_bundle() {
        let mut valid = manifest(None);
        valid["supportedPlatforms"] = serde_json::json!(["windows"]);
        valid["command"] = serde_json::json!({
            "defaultName": "timer",
            "activationMode": "submit",
            "outputMode": "window",
            "inputRequired": false
        });
        valid["window"] = serde_json::json!({ "entry": "dist/window.html" });
        valid["permissions"] =
            serde_json::json!(["ui.window", "notifications.publish", "timer.control"]);
        assert!(parse(&valid).is_ok());

        for (label, candidate) in [
            ("missing-window-permission", {
                let mut candidate = valid.clone();
                candidate["permissions"] =
                    serde_json::json!(["notifications.publish", "timer.control"]);
                candidate
            }),
            ("missing-notification-permission", {
                let mut candidate = valid.clone();
                candidate["permissions"] = serde_json::json!(["ui.window", "timer.control"]);
                candidate
            }),
            ("wrong-output-mode", {
                let mut candidate = valid.clone();
                candidate["command"]["outputMode"] = serde_json::json!("mainResult");
                candidate
            }),
            ("wrong-activation-mode", {
                let mut candidate = valid.clone();
                candidate["command"]["activationMode"] = serde_json::json!("live");
                candidate
            }),
            ("missing-window-entry", {
                let mut candidate = valid.clone();
                candidate.as_object_mut().unwrap().remove("window");
                candidate
            }),
            ("panel-with-timer", {
                let mut candidate = valid.clone();
                candidate["command"]["outputMode"] = serde_json::json!("panel");
                candidate["panel"] = serde_json::json!({ "entry": "dist/panel.html" });
                candidate.as_object_mut().unwrap().remove("window");
                candidate["permissions"] =
                    serde_json::json!(["ui.panel", "notifications.publish", "timer.control"]);
                candidate
            }),
        ] {
            assert_eq!(
                parse(&candidate),
                Err(PublicPackageError::InvalidPackage),
                "{label}"
            );
        }

        let mut macos = valid;
        macos["supportedPlatforms"] = serde_json::json!(["macos"]);
        assert_eq!(
            parse_manifest(
                &serde_json::to_vec(&macos).unwrap(),
                &PublicPluginHost::current(PublicPlatform::Macos),
            ),
            Err(PublicPackageError::UnsupportedPermission)
        );
    }

    #[test]
    fn panel_output_mode_accepts_legal_matrix_and_rejects_illegal_combinations() {
        let mut valid = manifest(None);
        valid["minimumHostVersion"] = serde_json::json!("0.3.0");
        valid["command"] = serde_json::json!({
            "defaultName": "panel",
            "activationMode": "submit",
            "outputMode": "panel",
            "inputRequired": false
        });
        valid["panel"] = serde_json::json!({ "entry": "dist/panel.html" });
        valid["permissions"] = serde_json::json!(["ui.panel"]);
        assert!(parse(&valid).is_ok());

        let mut low_host = valid.clone();
        low_host["minimumHostVersion"] = serde_json::json!("0.2.0");
        assert_eq!(
            parse(&low_host),
            Err(PublicPackageError::IncompatibleApi),
            "panel package must require host 0.3.0"
        );

        for (label, candidate) in [
            ("live-activation", {
                let mut candidate = valid.clone();
                candidate["command"]["activationMode"] = serde_json::json!("live");
                candidate
            }),
            ("missing-panel-entry", {
                let mut candidate = valid.clone();
                candidate.as_object_mut().unwrap().remove("panel");
                candidate
            }),
            ("missing-ui-panel", {
                let mut candidate = valid.clone();
                candidate["permissions"] = serde_json::json!([]);
                candidate
            }),
            ("with-window-entry", {
                let mut candidate = valid.clone();
                candidate["window"] = serde_json::json!({ "entry": "dist/window.html" });
                candidate
            }),
            ("with-ui-window", {
                let mut candidate = valid.clone();
                candidate["permissions"] = serde_json::json!(["ui.panel", "ui.window"]);
                candidate
            }),
            ("with-timer-control", {
                let mut candidate = valid.clone();
                candidate["permissions"] =
                    serde_json::json!(["ui.panel", "notifications.publish", "timer.control"]);
                candidate
            }),
            ("main-result-with-panel", {
                let mut candidate = valid.clone();
                candidate["command"]["outputMode"] = serde_json::json!("mainResult");
                candidate["command"]["activationMode"] = serde_json::json!("live");
                candidate
            }),
            ("main-result-with-ui-panel", {
                let mut candidate = manifest(None);
                candidate["permissions"] = serde_json::json!(["ui.panel"]);
                candidate
            }),
        ] {
            assert_eq!(
                parse(&candidate),
                Err(PublicPackageError::InvalidPackage),
                "{label}"
            );
        }

        let mut older_host = valid.clone();
        older_host["minimumHostVersion"] = serde_json::json!("0.3.0");
        assert_eq!(
            parse_manifest(
                &serde_json::to_vec(&older_host).unwrap(),
                &PublicPluginHost {
                    platform: PublicPlatform::Windows,
                    version: [0, 2, 0],
                    api_version: 1,
                },
            ),
            Err(PublicPackageError::IncompatibleApi)
        );
    }

    #[test]
    fn clipboard_history_permissions_require_windows_panel_and_are_not_clipboard_read() {
        let mut valid = manifest(None);
        valid["minimumHostVersion"] = serde_json::json!("0.3.3");
        valid["command"] = serde_json::json!({
            "defaultName": "cliphist",
            "activationMode": "submit",
            "outputMode": "panel",
            "inputRequired": false
        });
        valid["panel"] = serde_json::json!({ "entry": "dist/panel.html" });
        valid["permissions"] = serde_json::json!([
            "ui.panel",
            "clipboard.history.read",
            "clipboard.history.paste"
        ]);
        assert!(parse(&valid).is_ok());

        let mut paste_without_read = valid.clone();
        paste_without_read["permissions"] =
            serde_json::json!(["ui.panel", "clipboard.history.paste"]);
        assert_eq!(
            parse(&paste_without_read),
            Err(PublicPackageError::InvalidPackage)
        );

        let mut read_on_main_result = valid.clone();
        read_on_main_result["command"]["outputMode"] = serde_json::json!("mainResult");
        read_on_main_result["panel"] = serde_json::Value::Null;
        read_on_main_result["permissions"] = serde_json::json!(["clipboard.history.read"]);
        assert_eq!(
            parse(&read_on_main_result),
            Err(PublicPackageError::InvalidPackage)
        );

        let mut reserved_clipboard_read = valid.clone();
        reserved_clipboard_read["permissions"] = serde_json::json!(["ui.panel", "clipboard.read"]);
        assert_eq!(
            parse(&reserved_clipboard_read),
            Err(PublicPackageError::UnsupportedPermission),
            "reserved clipboard.read must not alias clipboard.history.read"
        );

        let mut macos_candidate = valid.clone();
        macos_candidate["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
        assert_eq!(
            parse_manifest(
                &serde_json::to_vec(&macos_candidate).unwrap(),
                &PublicPluginHost {
                    platform: PublicPlatform::Macos,
                    version: [0, 3, 3],
                    api_version: 1,
                },
            ),
            Err(PublicPackageError::UnsupportedPermission)
        );

        let mut low_host = valid.clone();
        low_host["minimumHostVersion"] = serde_json::json!("0.3.2");
        assert_eq!(parse(&low_host), Err(PublicPackageError::IncompatibleApi));
    }

    #[test]
    fn delete_host_key_requires_host_0_16() {
        let mut panel = manifest(None);
        panel["minimumHostVersion"] = serde_json::json!("0.16.0");
        panel["command"] = serde_json::json!({
            "defaultName": "panel", "activationMode": "submit", "outputMode": "panel", "inputRequired": false
        });
        panel["panel"] =
            serde_json::json!({ "entry": "dist/panel.html", "hostKeys": ["Delete", "Tab"] });
        panel["permissions"] = serde_json::json!(["ui.panel"]);
        let parsed = parse(&panel).expect("Delete is supported on 0.16.0");
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["panel"]["hostKeys"],
            serde_json::json!(["Tab", "Delete"])
        );
        panel["minimumHostVersion"] = serde_json::json!("0.15.0");
        assert_eq!(parse(&panel), Err(PublicPackageError::IncompatibleApi));
    }

    #[test]
    fn panel_host_keys_are_strict_and_require_host_0_3_3_for_extended_keys() {
        let mut panel = manifest(None);
        panel["minimumHostVersion"] = serde_json::json!("0.3.3");
        panel["command"] = serde_json::json!({
            "defaultName": "panel",
            "activationMode": "submit",
            "outputMode": "panel",
            "inputRequired": false
        });
        panel["panel"] = serde_json::json!({
            "entry": "dist/panel.html",
            "hostKeys": ["Enter", "Shift+Tab", "Tab", "Primary+N", "ArrowUp", "ArrowDown"]
        });
        panel["permissions"] = serde_json::json!(["ui.panel"]);

        let parsed = parse(&panel).expect("known host keys are valid on 0.3.3");
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["panel"]["hostKeys"],
            serde_json::json!([
                "ArrowDown",
                "ArrowUp",
                "Primary+N",
                "Tab",
                "Shift+Tab",
                "Enter"
            ])
        );

        let mut low_host = panel.clone();
        low_host["minimumHostVersion"] = serde_json::json!("0.3.2");
        assert_eq!(parse(&low_host), Err(PublicPackageError::IncompatibleApi));

        low_host["panel"]["hostKeys"] = serde_json::json!(["ArrowDown", "Primary+N"]);
        low_host["minimumHostVersion"] = serde_json::json!("0.3.1");
        assert!(
            parse(&low_host).is_ok(),
            "existing host key declarations remain a 0.3.1 panel"
        );

        for (label, host_keys) in [
            ("unknown", serde_json::json!(["Space"])),
            ("duplicate", serde_json::json!(["ArrowDown", "ArrowDown"])),
            ("wrong-type", serde_json::json!("ArrowDown")),
            (
                "over-limit",
                serde_json::json!([
                    "ArrowDown",
                    "ArrowUp",
                    "Primary+N",
                    "ArrowDown",
                    "ArrowUp",
                    "Primary+N",
                    "ArrowDown",
                    "ArrowUp",
                    "Primary+N"
                ]),
            ),
        ] {
            let mut candidate = panel.clone();
            candidate["panel"]["hostKeys"] = host_keys;
            assert!(parse(&candidate).is_err(), "{label}");
        }
    }

    #[test]
    fn panel_host_key_focus_is_optional_strict_and_requires_host_0_3_4_when_present() {
        let mut panel = manifest(None);
        panel["minimumHostVersion"] = serde_json::json!("0.3.4");
        panel["command"] = serde_json::json!({
            "defaultName": "panel",
            "activationMode": "submit",
            "outputMode": "panel",
            "inputRequired": false
        });
        panel["panel"] = serde_json::json!({
            "entry": "dist/panel.html",
            "hostKeys": ["Tab"],
            "hostKeyFocus": "host"
        });
        panel["permissions"] = serde_json::json!(["ui.panel"]);
        let host_0_3_4 = PublicPluginHost {
            platform: PublicPlatform::Windows,
            version: [0, 3, 4],
            api_version: 1,
        };
        let parse_for_0_3_4 =
            |value: &Value| parse_manifest(&serde_json::to_vec(value).unwrap(), &host_0_3_4);

        let parsed = parse_for_0_3_4(&panel).expect("host focus is valid on host 0.3.4");
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["panel"]["hostKeyFocus"],
            serde_json::json!("host")
        );

        let mut omitted = panel.clone();
        omitted["minimumHostVersion"] = serde_json::json!("0.3.3");
        omitted["panel"]
            .as_object_mut()
            .unwrap()
            .remove("hostKeyFocus");
        let omitted = parse_for_0_3_4(&omitted).unwrap();
        assert_eq!(
            omitted.panel.as_ref().unwrap().host_key_focus(),
            PanelHostKeyFocus::Content
        );
        let serialized = serde_json::to_value(omitted).unwrap();
        assert!(serialized["panel"].get("hostKeyFocus").is_none());

        let mut explicit_content = panel.clone();
        explicit_content["panel"]["hostKeyFocus"] = serde_json::json!("content");
        assert!(parse_for_0_3_4(&explicit_content).is_ok());

        let mut old_minimum = panel.clone();
        old_minimum["minimumHostVersion"] = serde_json::json!("0.3.3");
        assert_eq!(
            parse_for_0_3_4(&old_minimum),
            Err(PublicPackageError::IncompatibleApi)
        );

        for invalid in [
            serde_json::json!("main"),
            serde_json::json!(false),
            Value::Null,
        ] {
            let mut candidate = panel.clone();
            candidate["panel"]["hostKeyFocus"] = invalid;
            assert_eq!(
                parse_for_0_3_4(&candidate),
                Err(PublicPackageError::InvalidPackage)
            );
        }
    }

    #[test]
    fn plugin_network_manifest_contract_is_strict_versioned_and_canonical() {
        let old_serialized = serde_json::to_value(parse(&manifest(None)).unwrap()).unwrap();
        assert!(old_serialized.get("network").is_none());
        assert!(parse(&old_serialized).is_ok());
        let schema = serde_json::to_value(public_manifest_v1_schema()).unwrap();
        assert!(schema["properties"]["network"].get("default").is_none());

        let mut one_host = manifest(None);
        one_host["minimumHostVersion"] = serde_json::json!("0.3.2");
        one_host["permissions"] = serde_json::json!(["network.https"]);
        one_host["network"] = serde_json::json!({ "httpsHosts": ["api.example.com"] });
        assert_eq!(
            serde_json::to_value(parse(&one_host).unwrap()).unwrap()["network"]["httpsHosts"],
            serde_json::json!(["api.example.com"])
        );

        let mut eight_hosts = one_host.clone();
        eight_hosts["network"]["httpsHosts"] = serde_json::json!([
            "h.example.com",
            "g.example.com",
            "f.example.com",
            "e.example.com",
            "d.example.com",
            "c.example.com",
            "b.example.com",
            "a.example.com"
        ]);
        assert_eq!(
            serde_json::to_value(parse(&eight_hosts).unwrap()).unwrap()["network"]["httpsHosts"],
            serde_json::json!([
                "a.example.com",
                "b.example.com",
                "c.example.com",
                "d.example.com",
                "e.example.com",
                "f.example.com",
                "g.example.com",
                "h.example.com"
            ])
        );

        let mut missing_permission = one_host.clone();
        missing_permission["permissions"] = serde_json::json!([]);
        assert_eq!(
            parse(&missing_permission),
            Err(PublicPackageError::InvalidPackage)
        );

        let mut missing_network = one_host.clone();
        missing_network.as_object_mut().unwrap().remove("network");
        assert_eq!(
            parse(&missing_network),
            Err(PublicPackageError::InvalidPackage)
        );

        let mut explicit_null = manifest(None);
        explicit_null["network"] = serde_json::Value::Null;
        assert_eq!(
            parse(&explicit_null),
            Err(PublicPackageError::InvalidPackage)
        );

        let mut low_host = one_host.clone();
        low_host["minimumHostVersion"] = serde_json::json!("0.3.1");
        assert_eq!(parse(&low_host), Err(PublicPackageError::IncompatibleApi));

        for network in [
            serde_json::Value::Null,
            serde_json::json!({ "httpsHosts": "api.example.com" }),
            serde_json::json!({ "httpsHosts": [] }),
            serde_json::json!({ "httpsHosts": ["api.example.com", "api.example.com"] }),
            serde_json::json!({ "httpsHosts": [
                "a.example.com", "b.example.com", "c.example.com", "d.example.com",
                "e.example.com", "f.example.com", "g.example.com", "h.example.com",
                "i.example.com"
            ] }),
            serde_json::json!({ "httpsHosts": ["api.example.com"], "unknown": true }),
        ] {
            let mut candidate = one_host.clone();
            candidate["network"] = network;
            assert_eq!(parse(&candidate), Err(PublicPackageError::InvalidPackage));
        }

        let mut macos = one_host;
        macos["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
        assert_eq!(
            parse_manifest(
                &serde_json::to_vec(&macos).unwrap(),
                &PublicPluginHost::current(PublicPlatform::Macos)
            ),
            Err(PublicPackageError::UnsupportedPermission)
        );
        let mut boundary_host = PublicPluginHost::current(PublicPlatform::Windows);
        boundary_host.version = [0, 3, 2];
        assert!(parse_manifest(&serde_json::to_vec(&eight_hosts).unwrap(), &boundary_host).is_ok());
        boundary_host.version = [0, 3, 1];
        assert_eq!(
            parse_manifest(&serde_json::to_vec(&eight_hosts).unwrap(), &boundary_host),
            Err(PublicPackageError::IncompatibleApi)
        );
    }

    #[test]
    fn plugin_network_manifest_host_policy_matches_shared_fixtures() {
        let fixtures: Value = serde_json::from_str(include_str!(
            "../../../docs/plugin-sdk/tests/network-host-fixtures.json"
        ))
        .unwrap();
        for fixture in fixtures.as_array().unwrap() {
            let mut candidate = manifest(None);
            candidate["minimumHostVersion"] = serde_json::json!("0.3.2");
            candidate["permissions"] = serde_json::json!(["network.https"]);
            candidate["network"] =
                serde_json::json!({ "httpsHosts": [fixture["host"].as_str().unwrap()] });
            assert_eq!(
                parse(&candidate).is_ok(),
                fixture["valid"].as_bool().unwrap(),
                "fixture {}",
                fixture["name"].as_str().unwrap()
            );
        }
    }
    #[test]
    fn credential_manifest_contract() {
        let mut value = manifest(None);
        value["minimumHostVersion"] = serde_json::json!("0.4.0");
        value["permissions"] = serde_json::json!(["network.https"]);
        value["settings"] =
            serde_json::json!([{ "type": "secret", "key": "api-token", "label": "Token" }]);
        let a = serde_json::json!({ "id": "a", "settingKey": "api-token", "host": "api.example.com", "type": "bearer" });
        let mut b = a.clone();
        b["id"] = serde_json::json!("b");
        value["network"] = serde_json::json!({ "httpsHosts": ["api.example.com"], "credentials": [b.clone(), a.clone()] });
        let mut host = PublicPluginHost::current(PublicPlatform::Windows);
        host.version = [0, 4, 0];
        let parse_new = |v: &Value| parse_manifest(&serde_json::to_vec(v).unwrap(), &host);
        let canonical = parse_new(&value).unwrap();
        assert_eq!(
            serde_json::to_value(&canonical).unwrap()["network"]["credentials"][0]["id"],
            "a"
        );
        value["network"]["credentials"] = serde_json::json!([a.clone(), b]);
        assert_eq!(parse_new(&value).unwrap(), canonical);
        let old_host = PublicPluginHost {
            version: [0, 3, 4],
            ..host
        };
        assert_eq!(
            parse_manifest(&serde_json::to_vec(&value).unwrap(), &old_host),
            Err(PublicPackageError::IncompatibleApi)
        );
        assert_eq!(parse(&value).unwrap(), canonical);
        for invalid in [
            Value::Null,
            serde_json::json!([]),
            serde_json::json!([a.clone(), a.clone()]),
            serde_json::json!(vec![a.clone(); 9]),
        ] {
            let mut v = value.clone();
            v["network"]["credentials"] = invalid;
            assert_eq!(parse_new(&v), Err(PublicPackageError::InvalidPackage));
        }
        for (field, invalid) in [
            ("id", "A"),
            ("id", ""),
            ("id", " a"),
            ("settingKey", "missing"),
            ("host", "other.example.com"),
            ("host", "https://api.example.com"),
            ("type", "basic"),
            ("unknown", "value"),
        ] {
            let mut v = value.clone();
            v["network"]["credentials"][0][field] = serde_json::json!(invalid);
            assert_eq!(
                parse_new(&v),
                Err(PublicPackageError::InvalidPackage),
                "{field}: {invalid}"
            );
        }
        let mut absent = value.clone();
        absent["network"]
            .as_object_mut()
            .unwrap()
            .remove("credentials");
        assert!(
            serde_json::to_value(parse_new(&absent).unwrap()).unwrap()["network"]
                .get("credentials")
                .is_none()
        );
        let mut eight = value.clone();
        eight["network"]["credentials"] = serde_json::json!((0..8)
            .map(|i| {
                let mut c = a.clone();
                c["id"] = serde_json::json!(format!("token-{i}"));
                c
            })
            .collect::<Vec<_>>());
        assert!(parse_new(&eight).is_ok());
        let mut missing = value.clone();
        missing["network"]["credentials"][0]
            .as_object_mut()
            .unwrap()
            .remove("host");
        assert_eq!(parse_new(&missing), Err(PublicPackageError::InvalidPackage));
        let mut long_id = value.clone();
        long_id["network"]["credentials"][0]["id"] = serde_json::json!("a".repeat(65));
        assert_eq!(parse_new(&long_id), Err(PublicPackageError::InvalidPackage));
        let mut ordinary = value.clone();
        ordinary["settings"][0]["type"] = serde_json::json!("text");
        assert_eq!(
            parse_new(&ordinary),
            Err(PublicPackageError::InvalidPackage)
        );
        let mut low = value.clone();
        low["minimumHostVersion"] = serde_json::json!("0.3.4");
        assert_eq!(parse_new(&low), Err(PublicPackageError::IncompatibleApi));
        let raw = serde_json::to_string(&value)
            .unwrap()
            .replace("\"id\":\"a\"", "\"id\":\"a\",\"id\":\"a\"");
        assert_eq!(
            parse_manifest(raw.as_bytes(), &host),
            Err(PublicPackageError::InvalidPackage)
        );
    }
}
