use serde::Serialize;

use crate::settings::BuiltinFeature;
#[cfg(windows)]
use crate::public_plugins::valid_plugin_id;
#[cfg(target_os = "macos")]
use crate::manifest::valid_plugin_id;
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResultActionMetadata {
    pub(crate) actions: Vec<ResultActionDisplay>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) default_action_id: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResultActionDisplay {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) process: Option<ProcessConfirmation>,
    pub(crate) action_id: String,
    pub(crate) title: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub(crate) struct ProcessConfirmation {
    pub(crate) pid: u32,
    pub(crate) name: String,
    pub(crate) force: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ResultIconKind {
    #[cfg(any(windows, target_os = "macos"))]
    Ocr,
    #[cfg(any(windows, target_os = "macos"))]
    Translate,
    Find,
    Kill,
    Quicklinks,
    Screenshot,
    Calculator,
    Currency,
    Date,
    TimeZone,
    Unit,
    WebSearch,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum ResultFavoriteTarget {
    PublicPlugin {
        #[serde(rename = "pluginId")]
        plugin_id: String,
        #[serde(rename = "commandId")]
        command_id: String,
    },
    Builtin {
        feature: BuiltinFeature,
    },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResultFavorite {
    pub(crate) target: ResultFavoriteTarget,
    pub(crate) favorite: bool,
}

impl ResultFavorite {
    pub(crate) fn public_plugin(
        plugin_id: String,
        command_id: String,
        favorite: bool,
    ) -> Option<Self> {
        (valid_plugin_id(&plugin_id) && valid_launcher_command(&command_id))
            .then_some(Self {
                target: ResultFavoriteTarget::PublicPlugin {
                    plugin_id,
                    command_id,
                },
                favorite,
            })
    }

    pub(crate) fn builtin(feature: BuiltinFeature, favorite: bool) -> Self {
        Self {
            target: ResultFavoriteTarget::Builtin { feature },
            favorite,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum LauncherResultActivation {
    Completion {
        #[serde(rename = "completionText")]
        completion_text: String,
    },
    WindowActivation {
        #[serde(rename = "commandId")]
        command_id: String,
        #[serde(rename = "pluginId")]
        plugin_id: String,
        #[serde(rename = "commandLabel")]
        command_label: String,
        #[serde(rename = "initialArgument")]
        initial_argument: String,
        favorite: bool,
    },
    MainResultActivation {
        #[serde(rename = "commandId")]
        command_id: String,
        #[serde(rename = "pluginId")]
        plugin_id: String,
        #[serde(rename = "commandLabel")]
        command_label: String,
        #[serde(rename = "initialArgument")]
        initial_argument: String,
        favorite: bool,
    },
    PanelActivation {
        #[serde(rename = "commandId")]
        command_id: String,
        #[serde(rename = "pluginId")]
        plugin_id: String,
        #[serde(rename = "initialArgument")]
        initial_argument: String,
        favorite: bool,
    },
    BuiltinActivation {
        feature: crate::settings::ManagedBuiltinFeature,
        #[serde(rename = "initialArgument")]
        initial_argument: String,
    },
    #[cfg(target_os = "macos")]
    OpenMacLanguage { feature: BuiltinFeature, query: String },
    OpenProcessControl { query: String },
    OpenQuicklinks,
    OpenScreenshot,
    OpenFind {
        query: String,
    },
    UnavailablePlugin {
        #[serde(rename = "pluginId")]
        plugin_id: String,
        #[serde(rename = "commandId")]
        command_id: String,
        favorite: bool,
    },
    Informational,
    ExecuteResult,
}

impl LauncherResultActivation {
    pub(crate) fn completion(completion_text: String) -> Option<Self> {
        valid_launcher_completion(&completion_text).then_some(Self::Completion { completion_text })
    }

    pub(crate) fn window_activation(
        plugin_id: String,
        command_id: String,
        command_label: String,
        initial_argument: String,
        favorite: bool,
    ) -> Option<Self> {
        (valid_plugin_id(&plugin_id)
            && valid_launcher_command(&command_id)
            && valid_launcher_command(&command_label)
            && valid_panel_initial_argument(&initial_argument))
        .then_some(Self::WindowActivation {
            command_id,
            plugin_id,
            command_label,
            initial_argument,
            favorite,
        })
    }

    pub(crate) fn main_result_activation(
        plugin_id: String,
        command_id: String,
        command_label: String,
        initial_argument: String,
        favorite: bool,
    ) -> Option<Self> {
        (valid_plugin_id(&plugin_id)
            && valid_launcher_command(&command_id)
            && valid_launcher_command(&command_label)
            && valid_panel_initial_argument(&initial_argument))
        .then_some(Self::MainResultActivation {
            command_id,
            plugin_id,
            command_label,
            initial_argument,
            favorite,
        })
    }

    pub(crate) fn panel_activation(
        plugin_id: String,
        command_id: String,
        initial_argument: String,
        favorite: bool,
    ) -> Option<Self> {
        (valid_plugin_id(&plugin_id)
            && valid_launcher_command(&command_id)
            && valid_panel_initial_argument(&initial_argument))
        .then_some(Self::PanelActivation {
            command_id,
            plugin_id,
            initial_argument,
            favorite,
        })
    }
}

pub(crate) fn valid_panel_initial_argument(value: &str) -> bool {
    value.len() <= 65_536
        && value.trim() == value
        && !value
            .chars()
            .any(|character| character.is_control() || matches!(character, '\u{2028}' | '\u{2029}'))
}

pub(crate) fn valid_launcher_completion(value: &str) -> bool {
    if value.len() > 65_536 {
        return false;
    }
    let Some(value) = value.strip_prefix('/') else {
        return false;
    };
    let Some((command, argument)) = value.split_once(' ') else {
        return false;
    };
    if !valid_launcher_command(command) {
        return false;
    }
    if argument.is_empty() {
        return true;
    }
    argument.trim() == argument
        && !argument
            .chars()
            .any(|character| character.is_control() || matches!(character, '\u{2028}' | '\u{2029}'))
}

pub(crate) fn valid_launcher_command(command: &str) -> bool {
    !command.is_empty()
        && command.len() <= 32
        && command.bytes().enumerate().all(|(index, byte)| {
            byte.is_ascii_lowercase() || (index > 0 && (byte.is_ascii_digit() || byte == b'-'))
        })
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MainResultCommandContext {
    pub(crate) command_id: String,
    pub(crate) plugin_id: String,
    pub(crate) command_label: String,
    pub(crate) argument: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SearchResponse {
    pub(crate) request_id: String,
    pub(crate) items: Vec<ResultItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) command_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) main_result_command: Option<MainResultCommandContext>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) window_transfer_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) auto_execute_result_id: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) replace_local_results: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) refresh_at_utc: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ResultItem {
    #[serde(flatten)]
    pub(crate) result_actions: Option<ResultActionMetadata>,
    pub(crate) result_id: String,
    pub(crate) activation: LauncherResultActivation,
    pub(crate) title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) plugin_icon_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) icon_kind: Option<ResultIconKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) favorite: Option<ResultFavorite>,
    pub(crate) has_default_action: bool,
}

pub(crate) fn find_item(query: String, subtitle: String, favorite: bool) -> ResultItem {
    ResultItem {
        result_actions: None,
        result_id: String::new(),
        activation: LauncherResultActivation::OpenFind { query },
        title: "/find".into(),
        subtitle: Some(subtitle),
        icon: None,
        plugin_icon_url: None,
        icon_kind: Some(ResultIconKind::Find),
        detail: None,
        favorite: Some(ResultFavorite::builtin(BuiltinFeature::Find, favorite)),
        has_default_action: false,
    }
}

pub(crate) fn search_response(
    request_id: String,
    items: Vec<(String, crate::model::ResultItem)>,
) -> SearchResponse {
    SearchResponse {
        request_id,
        items: items
            .into_iter()
            .map(|(result_id, mut item)| {
                item.result_id = result_id;
                item
            })
            .collect(),
        command_hint: None,
        main_result_command: None,
        window_transfer_token: None,
        auto_execute_result_id: None,
        replace_local_results: false,
        refresh_at_utc: None,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        valid_launcher_completion, LauncherResultActivation, ResultIconKind, ResultItem,
        SearchResponse,
    };

    #[test]
    fn search_response_omits_missing_refresh_and_serializes_present_refresh_as_camel_case() {
        let response = |refresh_at_utc| SearchResponse {
            request_id: "request".into(),
            items: Vec::new(),
            command_hint: None,
            main_result_command: None,
            window_transfer_token: None,
            auto_execute_result_id: None,
            replace_local_results: false,
            refresh_at_utc,
        };

        let missing = serde_json::to_value(response(None)).unwrap();
        assert!(missing.get("refreshAtUtc").is_none());
        assert!(missing.get("refresh_at_utc").is_none());

        let present = serde_json::to_value(response(Some("2026-09-03T14:36:00Z".into()))).unwrap();
        assert_eq!(
            present["refreshAtUtc"],
            serde_json::json!("2026-09-03T14:36:00Z")
        );
        assert!(present.get("refresh_at_utc").is_none());
    }

    #[test]
    fn time_zone_icon_kind_serializes_as_exact_host_wire_value() {
        assert_eq!(
            serde_json::to_value(ResultIconKind::TimeZone).unwrap(),
            serde_json::json!("timeZone")
        );
    }

    #[test]
    fn unit_icon_kind_serializes_as_exact_host_wire_value() {
        assert_eq!(
            serde_json::to_value(ResultIconKind::Unit).unwrap(),
            serde_json::json!("unit")
        );
    }

    #[test]
    fn informational_activation_serializes_as_an_exact_unit_variant() {
        assert_eq!(
            serde_json::to_value(LauncherResultActivation::Informational).unwrap(),
            serde_json::json!({ "kind": "informational" })
        );
    }

    #[test]
    fn informational_result_serializes_explicit_false_default_action() {
        let value = serde_json::to_value(ResultItem {
            result_actions: None,
            result_id: "info".into(),
            activation: LauncherResultActivation::Informational,
            title: "不支持的货币代码".into(),
            subtitle: Some("请检查三字母 ISO 4217 代码".into()),
            icon: None,
            plugin_icon_url: None,
            icon_kind: Some(ResultIconKind::Currency),
            detail: None,
            favorite: None,
            has_default_action: false,
        })
        .unwrap();

        assert_eq!(value["hasDefaultAction"], serde_json::json!(false));
    }

    #[test]
    fn launcher_completion_accepts_only_the_frozen_single_line_grammar() {
        let boundary = format!("/d {}", "a".repeat(65_533));
        let oversized = format!("/d {}", "a".repeat(65_534));
        let cases = [
            ("/demo-win ", true),
            ("/demo-win da", true),
            ("/demo-win da  value", true),
            (boundary.as_str(), true),
            (oversized.as_str(), false),
            ("/Demo-win ", false),
            ("/demo_win ", false),
            ("/demo-win", false),
            ("/demo-win  da", false),
            ("/demo-win da ", false),
            ("/demo-win \0", false),
            ("/demo-win da\rvalue", false),
            ("/demo-win da\nvalue", false),
            ("/demo-win da\u{2028}value", false),
            ("/demo-win da\u{2029}value", false),
            ("/demo-win da\u{0085}value", false),
        ];

        for (completion, expected) in cases {
            assert_eq!(
                valid_launcher_completion(completion),
                expected,
                "unexpected result for {completion:?}"
            );
        }
    }

    #[test]
    fn window_activation_serializes_command_and_rejects_invalid_values() {
        let activation = LauncherResultActivation::window_activation(
            "com.uipilot.pomodoro".into(),
            "default".into(),
            "pomodoro".into(),
            "focus".into(),
            true,
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(activation).unwrap(),
            serde_json::json!({
                "kind": "windowActivation",
                "commandId": "default",
                "pluginId": "com.uipilot.pomodoro",
                "commandLabel": "pomodoro",
                "initialArgument": "focus",
                "favorite": true
            })
        );
        assert!(LauncherResultActivation::window_activation(
            "Invalid Plugin".into(),
            "default".into(),
            "pomodoro".into(),
            "".into(),
            false,
        )
        .is_none());
        assert!(LauncherResultActivation::window_activation(
            "com.uipilot.pomodoro".into(),
            "default".into(),
            "Pomodoro".into(),
            "".into(),
            false,
        )
        .is_none());
        assert!(LauncherResultActivation::window_activation(
            "com.uipilot.pomodoro".into(),
            "default".into(),
            "pomodoro".into(),
            "bad\narg".into(),
            false,
        )
        .is_none());
    }

    #[test]
    fn panel_activation_serializes_initial_argument_and_rejects_invalid_identity() {
        let activation = LauncherResultActivation::panel_activation(
            "com.uipilot.demo-panel".into(),
            "default".into(),
            "hello".into(),
            true,
        )
        .unwrap();
        assert_eq!(
            serde_json::to_value(activation).unwrap(),
            serde_json::json!({
                "kind": "panelActivation",
                "commandId": "default",
                "pluginId": "com.uipilot.demo-panel",
                "initialArgument": "hello",
                "favorite": true
            })
        );
        assert!(LauncherResultActivation::panel_activation(
            "Invalid Plugin".into(),
            "default".into(),
            "".into(),
            false,
        )
        .is_none());
        assert!(LauncherResultActivation::panel_activation(
            "com.uipilot.demo-panel".into(),
            "default".into(),
            "bad\narg".into(),
            false,
        )
        .is_none());
    }
}
