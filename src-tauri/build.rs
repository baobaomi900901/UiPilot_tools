fn main() {
    for key in ["UIPILOT_APP_RELEASE_REPO", "UIPILOT_PLUGIN_RELEASE_REPO",
        "UIPILOT_APP_UPDATE_PUBKEY", "UIPILOT_PLUGIN_UPDATE_PUBKEY"] {
        println!("cargo:rerun-if-env-changed={key}");
    }
    // Tauri supplies the merged CLI overrides to Cargo. Plugin v1 reports and
    // compares only the numeric release, including for development builds.
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    let overrides: serde_json::Value = std::env::var("TAURI_CONFIG")
        .ok()
        .map(|s| serde_json::from_str(&s).expect("invalid TAURI_CONFIG"))
        .unwrap_or_default();
    let version = overrides["version"].as_str().unwrap_or(env!("CARGO_PKG_VERSION"));
    let release = version.split(['-', '+']).next().unwrap();
    println!("cargo:rustc-env=UIPILOT_HOST_RELEASE={release}");
    if std::env::var_os("CARGO_FEATURE_MACOS_G0_VALIDATOR").is_some()
        || std::env::var_os("CARGO_FEATURE_MACOS_SCREENSHOT_ELEMENTS").is_some()
    {
        g0_contracts();
    }
    let helper_build = std::env::var_os("CARGO_FEATURE_INSTALLER_HELPER_BUILD").is_some();
    #[cfg(target_os = "windows")]
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        if helper_build {
            let manifest = std::path::Path::new("windows/uipilot-everything-installer.manifest")
                .canonicalize()
                .expect("installer Helper manifest must exist");
            println!("cargo:rerun-if-changed={}", manifest.display());
            println!(
                "cargo:rustc-link-arg-bin=uipilot-everything-installer=/MANIFESTUAC:level='asInvoker' uiAccess='false'"
            );
            println!(
                "cargo:rustc-link-arg-bin=uipilot-everything-installer=/MANIFESTINPUT:{}",
                manifest.display()
            );
            println!("cargo:rustc-link-arg-bin=uipilot-everything-installer=/MANIFEST:EMBED");
        } else {
            // tauri-build links resource.lib into library tests as well as binaries.
            // Its manifest already includes Common Controls 6. Avoid duplicate ID 1.
            println!("cargo:rustc-link-arg=/MANIFEST:NO");
        }
    }
    if helper_build {
        return;
    }
    #[cfg(target_os = "macos")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        for file in ["paste.m","selection.m","speech.m", "timer_audio.m", "notification.m", "host.m", "identity.m", "identity.h", "product.h", "finish_protocol.h", "exit_watch.c", "exit_watch.h"] {
            println!("cargo:rerun-if-changed=macos-plugin-runtime/{file}");
        }
        let local_qa = std::env::var_os("CARGO_FEATURE_MACOS_PLUGIN_LOCAL_QA").is_some();
        if std::env::var_os("CARGO_FEATURE_MACOS_PLUGIN_RENDERER_ACCEPTANCE").is_some() || local_qa {
            for path in ["smoke.c","smoke.h","peer.m"] {
                println!("cargo:rerun-if-changed=macos-plugin-renderer/{path}");
            }
            let mut smoke = cc::Build::new();
            if std::env::var_os("CARGO_FEATURE_MACOS_PLUGIN_SIGNED_INSTALLED_ACCEPTANCE").is_some() {
                assert!(!local_qa, "signed installed acceptance and local QA are separate build profiles");
                smoke.define("UIPILOT_SIGNED_INSTALLED", None);
            }
            if local_qa { smoke.define("UIPILOT_RUNTIME_LOCAL_QA", None); }
            smoke.file("macos-plugin-renderer/smoke.c").compile("uipilot_renderer_smoke");
            cc::Build::new().file("macos-plugin-renderer/peer.m").flag("-fobjc-arc").compile("uipilot_renderer_peer");
        }
        if local_qa || std::env::var_os("CARGO_FEATURE_MACOS_PLUGIN_SIGNED_PRESENTATION").is_some() {
            for file in ["panel_view.mm", "panel_pixels.h", "panel_channel.h"] {
                println!("cargo:rerun-if-changed=macos-plugin-renderer/{file}");
            }
            let mut viewport=cc::Build::new();
            if local_qa {viewport.define("UIPILOT_RUNTIME_LOCAL_QA", None);}
            viewport.cpp(true).file("macos-plugin-renderer/panel_view.mm")
                .flag("-std=c++20").flag("-fobjc-arc").flag("-mmacosx-version-min=15.7.4")
                .compile("uipilot_renderer_panel_view");
            println!("cargo:rustc-link-lib=framework=QuartzCore");
            println!("cargo:rustc-link-lib=framework=CoreGraphics");
            println!("cargo:rustc-link-lib=framework=AppKit");
        }
        println!("cargo:rerun-if-changed=src/updates/macos.m");
        println!("cargo:rustc-link-lib=framework=SystemConfiguration");
        let mut update = cc::Build::new();
        if std::env::var_os("CARGO_FEATURE_MACOS_UPDATE_FIXTURE").is_some() {
            assert!(!local_qa && std::env::var_os("CARGO_FEATURE_MACOS_PLUGIN_SIGNED_PRESENTATION").is_none(),
                "isolated update fixture must not use the product or QA plugin identity");
            update.define("UIPILOT_UPDATE_FIXTURE", None);
        }
        if std::env::var_os("CARGO_FEATURE_MACOS_UPDATE_ADHOC").is_some() {
            for incompatible in ["MACOS_UPDATE_FIXTURE", "MACOS_PLUGIN_RUNTIME_ACCEPTANCE",
                "MACOS_PLUGIN_RENDERER_ACCEPTANCE", "MACOS_G0_VALIDATOR", "TEST_INSTRUMENTATION"] {
                assert!(std::env::var_os(format!("CARGO_FEATURE_{incompatible}")).is_none(),
                    "ad-hoc distribution is incompatible with {incompatible}");
            }
            update.define("UIPILOT_UPDATE_ADHOC", None);
        }
        update.file("src/updates/macos.m").flag("-fobjc-arc").compile("uipilot_update");
        let mut build = cc::Build::new();
        if std::env::var_os("CARGO_FEATURE_MACOS_PLUGIN_LOCAL_QA").is_some() {
            build.define("UIPILOT_RUNTIME_LOCAL_QA", None);
        }
        if std::env::var_os("CARGO_FEATURE_MACOS_PLUGIN_RUNTIME_ACCEPTANCE").is_some() {
            cc::Build::new().file("macos-plugin-runtime/exit_watch.c").compile("uipilot_runtime_exit_watch");
            build.define("UIPILOT_RUNTIME_ACCEPTANCE", None);
            for file in ["port.m", "port.h", "bootstrap.js"] {
                println!("cargo:rerun-if-changed=macos-plugin-panel/{file}");
            }
            cc::Build::new().file("macos-plugin-panel/port.m")
                .flag("-fobjc-arc").flag("-fblocks").flag("-mmacosx-version-min=15.7.4").compile("uipilot_panel_port");
            println!("cargo:rustc-link-lib=framework=WebKit");
            println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
        }
        println!("cargo:rustc-link-lib=framework=ApplicationServices");
        println!("cargo:rustc-link-lib=framework=AVFAudio");
        println!("cargo:rustc-link-lib=framework=UserNotifications");
        build.files(["macos-plugin-runtime/paste.m","macos-plugin-runtime/selection.m","macos-plugin-runtime/speech.m","macos-plugin-runtime/timer_audio.m","macos-plugin-runtime/notification.m", "macos-plugin-runtime/identity.m", "macos-plugin-runtime/host.m"])
            .flag("-fobjc-arc").flag("-fblocks").flag("-mmacosx-version-min=15.7.4").compile("uipilot_runtime_identity");
        println!("cargo:rustc-link-lib=framework=Carbon");
        println!("cargo:rustc-link-lib=framework=Security");
        println!("cargo:rustc-link-lib=framework=Foundation");
    }
    // Refresh bundled resources and embedded images when only the artwork changes.
    println!("cargo:rerun-if-changed=icons");
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "g0_status", "g0_directory", "g0_copy_logs", "g0_clear_logs", "g0_passive", "g0_begin", "g0_overlay_info", "g0_overlay_ready", "g0_end",
            "get_host_capabilities",
            "update_status",
            "update_action",
            "prepare_official_plugin_update",
            "list_macos_builtin_features",
            "set_macos_builtin_enabled",
            "manage_macos_history_folder",
            "list_macos_plugins",
            "prepare_macos_plugin_install",
            "commit_macos_plugin_install",
            "cancel_macos_plugin_install",
            "set_macos_plugin_enabled",
            "set_macos_plugin_permission",
            "save_macos_plugin_settings",
            "purge_macos_plugin",
            "change_macos_plugin_secret",
            "get_macos_plugin_diagnostics",
            "copy_macos_plugin_diagnostics",
            "get_macos_plugin_secret_status",
            "list_macos_launcher_image_commands",
            "import_macos_launcher_image",
            "clear_macos_launcher_image",
            "save_macos_plugin_command",
            "remove_macos_plugin",

            "open_find_window",
            "cancel_find_query",
            "open_find_document",
            "get_find_documents_access",
            "grant_find_documents_access",
            "revoke_find_documents_access",
            "prepare_find_initialization",
            "commit_find_ready",
            "get_find_ready_status",
            "set_find_pinned",
            "set_settings_pinned",
            "validate_youdao_translation",
            "unlock_macos_credentials",
            "list_credentials",
            "add_credential",
            "save_credential",
            "set_credential_enabled",
            "delete_credential",
            "set_find_preview_preference",
            "load_find_thumbnail",
            "hide_find_window",
            "select_public_plugin_directory",
            "list_builtin_features",
            "set_builtin_feature_enabled",
            "set_builtin_feature_name",
            "set_builtin_feature_hotkey",
            "get_builtin_feature_access",
            "list_public_plugins",
            "cancel_translation_selection",
            "get_translation_selection_settings",
            "set_translation_selection_hotkey",
            "set_public_plugin_command_hotkey",
            "resolve_public_plugin_command_entry",
            "get_public_plugin_diagnostics",
            "copy_public_plugin_diagnostics",
            "list_quicklinks",
            "list_launcher_processes",
            "mac_builtin_take_selection",
            "mac_builtin_language_copy",
            "mac_builtin_share_begin",
            "mac_builtin_share_take_translation",
            "mac_builtin_ocr",
            "mac_builtin_translate",
            "mac_home_list",
            "mac_home_artwork",
            "mac_home_open",
            "list_launcher_process_icons",
            "stop_launcher_process",
            "save_quicklink",
            "delete_quicklink",
            "choose_quicklink_icon",
            "prepare_public_plugin_install",
            "commit_public_plugin_install",
            "cancel_public_plugin_install",
            "set_plugin_enabled",
            "set_public_plugin_network_access",
            "set_public_plugin_permission_access",
            "set_plugin_favorite",
            "set_plugin_effective_name",
            "save_plugin_settings",
            "uninstall_plugin",
            "plugin_network_request",
            "plugin_youdao_translate",
            "plugin_baidu_ocr",
            "import_launcher_image",
            "clear_launcher_image",
            "get_launcher_clipboard_sequence",
            "plugin_api_call",
            "complete_plugin_command",
            "plugin_window_content_ready",
            "plugin_window_content_ack",
            "plugin_window_content_close",
            "plugin_window_content_toggle_pin",
            "plugin_window_storage_get",
            "plugin_window_storage_set",
            "plugin_window_storage_remove",
            "plugin_window_timer_get_state",
            "plugin_window_timer_start",
            "plugin_window_timer_stop",
            "plugin_window_timer_reset",
            "plugin_share_begin",
            "plugin_share_state",
            "plugin_share_select",
            "plugin_share_claim",
            "plugin_share_received",
            "plugin_share_ready_failed",
            "plugin_share_end",
            "plugin_panel_content_ready",
            "plugin_panel_content_ack",
            "plugin_panel_host_key_enqueue",
            "plugin_panel_host_key_ack",
            "plugin_panel_request_hide_admit",
            "plugin_panel_request_hide_admit_observed",
            "plugin_panel_request_hide_commit",
            "plugin_panel_focus_host_input",
            "plugin_panel_set_status",
            "plugin_panel_actions_submit",
            "plugin_panel_focus_host_input_ack",
            "plugin_window_open_text",
            "plugin_window_request",
            "plugin_panel_request",
            "plugin_panel_clear_image",
            "plugin_panel_storage_get",
            "plugin_panel_storage_set",
            "plugin_panel_storage_remove",
            "plugin_panel_clipboard_history_list",
            "plugin_panel_clipboard_history_copy",
            "plugin_panel_clipboard_write_text",
            "plugin_panel_speech_voices",
            "plugin_panel_speech_play",
            "plugin_panel_speech_stop",
            "plugin_panel_speech_state",
            "plugin_panel_clipboard_history_paste",
            "plugin_panel_clipboard_history_remove",
            "plugin_panel_clipboard_history_clear",
            "open_plugin_panel",
            "open_plugin_panel_actions",
            "submit_plugin_panel",
            "set_plugin_panel_bounds",
            "close_plugin_panel",
            "commit_plugin_window_transfer",
            "get_public_plugin_window_identity",
            "set_plugin_window_pinned",
            "close_plugin_window",
            "get_message_summary",
            "open_message_center",
            "read_message_center",
            "clear_messages",
            "search_apps",
            "publish_plugin_results",
            "search_files",
            "execute_result",
            "execute_result_action",
            "retire_result_actions",
            "list_plugins",
            "install_plugin",
            "reload_plugin",
            "delete_plugin",
            "load_settings",
            "save_settings",
            "save_hotkey",
            "set_screenshot_hotkey",
            "select_screenshot_save_directory",
            "set_screenshot_save_directory",
            "set_hotkey_recording",
            "set_file_preview_preference",
            "set_theme_preference",
            "start_screenshot",
            "mac_shot_info", "mac_shot_ready", "mac_shot_probe", "mac_shot_window", "mac_shot_preview_painted", "mac_shot_select", "mac_shot_span", "mac_shot_output", "mac_shot_cancel", "mac_shot_frame", "mac_shot_typing", "mac_shot_output_edited",
            "mac_pin_edit_info", "mac_pin_edit_ready", "mac_pin_edit_chrome", "mac_pin_edit_frame", "mac_pin_edit_typing", "mac_pin_edit_output", "mac_pin_edit_cancel",
            "get_screenshot_state",
            "read_screenshot_image",
            "release_screenshot_image",
            "copy_screenshot",
            "save_screenshot",
            "retake_screenshot",
            "close_screenshot",
            "set_web_search_engine",
            "get_launcher_hotkey_status",
            "get_macos_login_item",
            "set_macos_login_item",
            "open_macos_login_item_settings",
            "set_builtin_feature_favorite",
            "hide_launcher",
            "launcher_hidden_painted",
        ]),
    ))
    .expect("failed to build Tauri application");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu")
    {
        // Tauri supplies resource.lib to binaries. The library test harness links it separately.
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        cc::Build::new().cargo_metadata(false).object(out.join("resource.lib"))
            .compile("uipilot_test_resources");
        println!("cargo:rustc-link-search=native={}", out.display());
    }
}

#[path = "src/macos_g0/diagnostic_vocabulary.rs"]
mod g0_diagnostic_vocabulary;

fn g0_contracts() {
    use sha2::{Digest, Sha256};
    use std::{env, fs};
    println!("cargo:rustc-check-cfg=cfg(uipilot_g0_offline_fixture)");
    println!("cargo:rerun-if-env-changed=UIPILOT_G0_CANDIDATE2_DIR");
    println!("cargo:rerun-if-env-changed=UIPILOT_G0_PROVIDER_PACKAGE");
    println!("cargo:rerun-if-env-changed=UIPILOT_LOCAL_SCREENSHOT_PINS");
    let pins = env::var("UIPILOT_LOCAL_SCREENSHOT_PINS").ok();
    let defaults = ["67cacf01ae14bd2efbdfc6d36c117c1f9b5fa6edf0e3399999843c6374ef07b2",
                    "83c9e8c44ed4550bfe292724a81e28973f894df9abcca738a4dc044dd00e982c",
                    "9affc745bbc769a15a7c304e80f6dc02a772088a5a849186d8cc9e6306ead416"];
    let [manifest_pin, provider_pin, finder_pin] = match pins.as_deref() {
        None => defaults,
        Some(value) => {
            assert!(env::var_os("CARGO_FEATURE_MACOS_SCREENSHOT_ELEMENTS").is_some()
                && env::var_os("CARGO_FEATURE_MACOS_G0_VALIDATOR").is_none()
                && env::var_os("UIPILOT_G0_PROVIDER_PACKAGE").is_some(), "local pins require an internal screenshot host");
            let pins: [&str; 3] = value.split(',').collect::<Vec<_>>().try_into().expect("three screenshot pins");
            assert!(pins.iter().all(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())));
            pins
        }
    };
    println!("cargo:rustc-env=UIPILOT_EMBEDDED_PROVIDER_SHA={provider_pin}");
    println!("cargo:rustc-env=UIPILOT_EMBEDDED_FINDER_SHA={finder_pin}");
    if let Some(dir) = env::var_os("UIPILOT_G0_CANDIDATE2_DIR") {
        assert!(env::var_os("UIPILOT_G0_PROVIDER_PACKAGE").is_none(), "fixture and Provider package cannot be combined");
        assert_ne!(env::var("PROFILE").as_deref(), Ok("release"), "candidate-2 fixture is forbidden in release builds");
        let root = std::path::PathBuf::from(dir);
        let out = std::path::PathBuf::from(env::var_os("OUT_DIR").unwrap());
        for (name, expected) in [
            ("screenshot.schema.json", "7fae8c4204b1478c9ce5a3c28de56e5d324832775cc2f6512626eda5bbe89505"),
            ("examples.json", "d6c423b35d3c1ba6d1235ca5f28fe89c3c3dc123efd751aef7ca926a795115a7"),
            ("negative-examples.json", "90c7c366a544fbaa16dc3080c15601959fb1f87ca73ec630a386c91a4c00f6cc"),
            ("d05-fixtures.json", "9ccc34039fb8433847587595a3f2b2f3147e6f15a414ed3ac3ca717c2c7cf432"),
        ] {
            let path = root.join(name);
            let bytes = fs::read(&path).expect("reviewed candidate-2 input missing");
            assert_eq!(format!("{:x}", Sha256::digest(&bytes)), expected, "unreviewed candidate-2 input: {name}");
            println!("cargo:rerun-if-changed={}", path.display());
            fs::write(out.join(name), bytes).unwrap();
        }
        println!("cargo:rustc-cfg=uipilot_g0_offline_fixture");
        return;
    }
    use std::path::{Component, PathBuf};
    let root = PathBuf::from(env::var_os("UIPILOT_G0_PROVIDER_PACKAGE").expect("reviewed candidate-2 Provider package required"))
        .canonicalize().expect("Provider package missing");
    let manifest_path = root.join("manifest.json");
    assert!(!fs::symlink_metadata(&manifest_path).unwrap().file_type().is_symlink(), "manifest symlink forbidden");
    let bytes = fs::read(&manifest_path).expect("Provider manifest missing");
    assert_eq!(format!("{:x}", Sha256::digest(&bytes)), manifest_pin, "unexpected Provider manifest");
    println!("cargo:rerun-if-changed={}", manifest_path.display());
    let manifest: serde_json::Value = serde_json::from_slice(&bytes).expect("invalid manifest");
    assert_eq!(manifest["package_version"], "0.1.0-g0.4.0-internal.1");
    assert_eq!(manifest["candidate_contract"], "g0-candidate-2");
    assert_eq!(manifest["redistribution"], "uipilot_internal_only");
    assert_eq!(manifest["features"]["screenshot_probe_v1"]["domain_id"], "axwindow_rooted_v1");
    assert_eq!(manifest["features"]["screenshot_probe_v1"]["association_policy"], "reject_if_exclusions_v1");
    assert_eq!(manifest["features"]["screenshot_probe_v1"]["validation_stage"], "g0_pending");
    assert_eq!(manifest["binary"]["sha256"], provider_pin);
    let files = manifest["files"].as_object().expect("manifest files missing");
    let sizes = manifest["file_sizes"].as_object().expect("manifest sizes missing");
    assert_eq!(files.len(), sizes.len());
    for (name, hash) in files {
        let mut path = root.clone();
        for component in std::path::Path::new(name).components() {
            let Component::Normal(part) = component else { panic!("unsafe Provider path"); };
            path.push(part);
            assert!(!fs::symlink_metadata(&path).unwrap().file_type().is_symlink(), "Provider symlink forbidden");
        }
        assert!(fs::symlink_metadata(&path).unwrap().is_file());
        let content = fs::read(&path).expect("Provider file missing");
        assert_eq!(format!("{:x}", Sha256::digest(&content)), hash.as_str().unwrap(), "Provider hash mismatch: {name}");
        assert_eq!(content.len() as u64, sizes[name].as_u64().unwrap(), "Provider size mismatch: {name}");
        println!("cargo:rerun-if-changed={}", path.display());
    }
    assert_eq!(files["bin/mac-acc-provider"], manifest["binary"]["sha256"]);
    check_g0_diagnostic_schema(&root, 3);
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    for name in ["screenshot.schema.json", "examples.json", "negative-examples.json", "d05-fixtures.json"] {
        fs::copy(root.join("contracts/g0-candidate-2").join(name), out.join(name)).expect("candidate-2 contract missing");
    }
}

fn check_g0_diagnostic_schema(root: &std::path::Path, revision: u8) {
    use g0_diagnostic_vocabulary::{
        ANCESTRY_CLASSES, ANCESTRY_STAGE, KINDS, ROLE_CLASSES, ROLE_CLASSIFICATION_STAGE, STAGES,
        UNEXPECTED_ROLE_KIND,
    };
    use serde_json::json;

    let schema: serde_json::Value = serde_json::from_slice(
        &std::fs::read(root.join("directory-diagnostics.schema.json")).expect("directory diagnostics schema missing"),
    ).expect("invalid directory diagnostics schema");
    let classifications = [
        (2, ROLE_CLASSIFICATION_STAGE, "role_class", ROLE_CLASSES),
        (3, ANCESTRY_STAGE, "ancestry_class", ANCESTRY_CLASSES),
    ];
    let stages: Vec<_> = STAGES
        .iter()
        .copied()
        .filter(|stage| {
            !classifications.iter().any(|(since, classification, ..)| {
                revision < *since && stage == classification
            })
        })
        .collect();
    let mut expected = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": "Directory diagnostic stderr record (not JSON-RPC)",
        "type": "object",
        "required": ["stage", "kind"],
        "additionalProperties": false,
        "properties": {
            "stage": {"enum": stages},
            "kind": {"enum": KINDS},
        },
    });
    let mut conditions = Vec::new();
    for (since, stage, field, values) in classifications {
        if revision < since {
            continue;
        }
        expected["properties"][field] = json!({"enum": values});
        conditions.push(json!({
            "if": {"properties": {"stage": {"const": stage}}},
            "then": {
                "required": [field],
                "properties": {"kind": {"const": UNEXPECTED_ROLE_KIND}},
            },
            "else": {"not": {"required": [field]}},
        }));
    }
    if !conditions.is_empty() {
        expected["allOf"] = json!(conditions);
    }
    assert_eq!(schema, expected, "directory diagnostics allowlist/schema mismatch");
}
