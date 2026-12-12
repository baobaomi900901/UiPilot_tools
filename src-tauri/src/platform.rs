// The standalone installer helper does not use the host.
#![cfg(not(feature = "installer-helper-build"))]

// The Windows GNU library test executable imports Common Controls 6 before main.
#[cfg(all(test, windows, target_env = "gnu"))]
#[link(name = "uipilot_test_resources", kind = "static", modifiers = "+whole-archive")]
unsafe extern "C" {}

mod host_capabilities;

#[cfg(target_os = "macos")]
mod updates;

#[cfg(windows)]
include!("lib.rs");

#[cfg(target_os = "macos")]
#[path = "atomic_file_macos.rs"]
mod atomic_file;
#[cfg(target_os = "macos")]
mod settings;
// Share clipboard value/preview semantics without installing an observer or
// exposing the still-unavailable macOS history service.
#[cfg(target_os = "macos")]
mod clipboard_history;
#[cfg(target_os = "macos")]
mod panel_status;
#[cfg(target_os="macos")]
mod panel_effects;
#[cfg(target_os = "macos")]
mod macos_keychain;
#[cfg(target_os = "macos")]
mod credentials;
#[cfg(target_os = "macos")]
mod translation_languages;
#[cfg(target_os = "macos")]
mod quick_evaluation;
#[cfg(target_os = "macos")]
mod macos_quick_evaluation;
#[cfg(target_os = "macos")]
mod macos_builtin_management;
#[cfg(target_os = "macos")]
mod macos_builtin_language_services;
#[cfg(target_os = "macos")]
mod macos_messages;
#[cfg(target_os = "macos")]
mod web_search;
#[cfg(target_os = "macos")]
mod quicklinks;
#[cfg(target_os = "macos")]
mod macos_quicklinks;
#[cfg(target_os = "macos")]
mod macos_browser_open;
#[cfg(target_os = "macos")]
mod macos_login_item;
// Shared plugin foundations and management; plugin execution remains closed.
#[cfg(target_os = "macos")]
#[path = "public_plugins_macos.rs"]
mod public_plugins;
#[cfg(target_os = "macos")]
mod webview_reload_guard;
#[cfg(target_os = "macos")]
mod apps;
#[cfg(target_os = "macos")]
mod result_registry;
#[cfg(target_os = "macos")]
mod model;
#[cfg(target_os = "macos")]
mod process_launcher;
#[cfg(target_os = "macos")]
mod macos_apps;
#[cfg(all(target_os = "macos", any(feature = "macos-plugin-local-qa", feature = "macos-plugin-signed-presentation")))]
mod macos_panel_sharing;
#[cfg(target_os = "macos")]
mod macos_command_tap;
#[cfg(target_os = "macos")]
mod macos_host;
#[cfg(all(target_os = "macos", not(feature = "macos-g0-validator")))]
mod macos_home_browser;
#[cfg(target_os = "macos")]
mod macos_plugin_management;
#[cfg(target_os = "macos")]
mod macos_launcher_image;
#[cfg(target_os = "macos")]
mod macos_launcher_image_session;
#[cfg(all(target_os = "macos", not(feature = "macos-g0-validator")))]
pub use macos_host::run;
#[cfg(all(target_os = "macos", feature = "macos-g0-validator"))]
pub use macos_g0::host::run;

#[cfg(all(target_os = "macos", any(feature = "macos-g0-validator", feature = "macos-screenshot-elements")))]
#[cfg_attr(not(feature = "macos-g0-validator"), allow(dead_code))]
mod macos_g0;

#[cfg(all(target_os = "macos", feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
mod macos_capture;
#[cfg(all(target_os = "macos", feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
mod macos_screenshot;
#[cfg(all(target_os = "macos", feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
#[path = "screenshot/hotkey.rs"]
mod macos_screenshot_hotkeys;

// The schema generator uses the same Rust model without loading a plugin service.
#[cfg(target_os = "macos")]
#[path = "public_plugins/manifest.rs"]
#[allow(dead_code)]
pub(crate) mod manifest;
#[cfg(target_os = "macos")]
pub fn public_plugin_manifest_schema() -> serde_json::Value {
    serde_json::to_value(manifest::public_manifest_v1_schema())
        .expect("public plugin schema must serialize")
}

#[cfg(target_os = "macos")]
#[allow(dead_code)] // Awaiting the Find backend and its independent authorization checks.
mod macos_find_identity;

#[cfg(target_os = "macos")]
#[allow(dead_code)] // Private worker bridge, pending Find controller and scope integration.
mod macos_find_query;

#[cfg(all(target_os = "macos", feature = "macos-find-preview"))]
mod find_window;
#[cfg(target_os = "macos")]
#[allow(dead_code)] // Neither the default host nor plugin windows register file search IPC.
mod macos_find_results;
#[cfg(all(target_os = "macos", feature = "macos-find-qa-probe"))]
pub fn run_system_qa_probe() -> Result<(), String> {
    macos_find_results::run_system_qa_probe()
}
#[cfg(all(target_os = "macos", feature = "macos-find-qa-probe"))]
pub fn qa_shared_workspace_identity() -> Result<String, &'static str> {
    macos_find_results::qa_shared_workspace_identity()
}
#[cfg(all(target_os = "macos", feature = "macos-find-preview"))]
mod macos_find_host;


#[cfg(all(target_os = "macos", feature = "macos-plugin-local-qa"))]
pub use public_plugins::local_qa_validate_archive;

/// Local eligibility check for the actual signed host and its embedded service.
#[cfg(target_os = "macos")]
pub fn plugin_runtime_preflight() -> bool {
    unsafe extern "C" { fn uipilot_runtime_host_preflight() -> bool; }
    unsafe { uipilot_runtime_host_preflight() }
}

#[cfg(all(target_os = "macos", feature = "macos-plugin-local-qa"))]
pub fn plugin_runtime_local_qa_preflight() -> bool {
    unsafe extern "C" { fn uipilot_runtime_local_qa_host_preflight() -> bool; }
    unsafe { uipilot_runtime_local_qa_host_preflight() }
}

#[cfg(all(target_os = "macos", feature = "macos-plugin-local-qa"))]
pub fn plugin_runtime_local_qa_smoke() -> (i32, String) {
    if !plugin_runtime_local_qa_preflight() {
        return (3, r#"{"status":"localQaIdentityRejected","connectionsCreated":0}"#.into());
    }
    match public_plugins::launcher_runtime_macos::signed_smoke::run() {
        Ok(()) => (0, r#"{"status":"localQaSmokePassed","commandsPublished":2,"sandboxDenied":true}"#.into()),
        Err(phase) => (4, phase.report().replace("signedSmokeFailed", "localQaSmokeFailed")),
    }
}

#[cfg(all(target_os = "macos", feature = "macos-plugin-local-qa"))]
pub fn plugin_runtime_local_qa_renderer_smoke() -> (i32, &'static str) {
    if !plugin_runtime_local_qa_preflight() {
        return (3, r#"{"status":"localQaIdentityRejected","rendererStarts":0}"#);
    }
    if public_plugins::panel_native_macos::cef_launcher::probe() {
        (0, r#"{"status":"localQaRendererReady","panel":true,"window":true,"pluginCommandsExecuted":0}"#)
    } else {
        (4, r#"{"status":"localQaRendererFailed"}"#)
    }
}

#[cfg(all(target_os = "macos", feature = "macos-plugin-runtime-acceptance"))]
pub fn plugin_runtime_signed_smoke() -> (i32, &'static str) {
    if cfg!(feature = "macos-plugin-local-qa") {
        return (2, r#"{"status":"signedBuildRequired","connectionsCreated":0}"#);
    }
    if !std::env::args_os().skip(1).eq([std::ffi::OsString::from("--plugin-runtime-signed-smoke")]) {
        return (2, r#"{"status":"invalidArguments","connectionsCreated":0}"#);
    }
    if !plugin_runtime_preflight() {
        return (3, r#"{"status":"blockedSigningIdentity","connectionsCreated":0}"#);
    }
    match public_plugins::launcher_runtime_macos::signed_smoke::run() {
        Ok(()) => (0, r#"{"status":"signedSmokePassed","commandsPublished":2,"sandboxDenied":true}"#),
        Err(phase) => (4, phase.report()),
    }
}

#[cfg(all(
    target_os = "macos",
    feature = "macos-plugin-renderer-acceptance",
    feature = "macos-plugin-runtime-acceptance"
))]
pub struct FixedRendererTemplatesStore(
    public_plugins::launcher_runtime_macos::signed_smoke::FixedStore,
);

#[cfg(all(
    target_os = "macos",
    feature = "macos-plugin-renderer-acceptance",
    feature = "macos-plugin-runtime-acceptance"
))]
impl FixedRendererTemplatesStore {
    #[cfg(feature = "macos-plugin-signed-installed-acceptance")]
    pub const PANEL_POLICY: &'static str = public_plugins::panel_document_macos::CSP;

    pub fn prepare(root: &std::path::Path) -> Option<Self> {
        let allowed = |flag: &str| std::env::args_os().skip(1).eq([std::ffi::OsString::from(flag)]);
        if !(allowed("--plugin-renderer-signed-templates-runtime-smoke") ||
            cfg!(feature = "macos-plugin-signed-installed-acceptance") && allowed("--plugin-renderer-signed-installed-smoke")) {
            return None;
        }
        public_plugins::launcher_runtime_macos::signed_smoke::prepare_fixed_store(root).map(Self)
    }
    #[cfg(feature = "macos-plugin-signed-installed-acceptance")]
    pub fn workbench_first(self, request: &str, peer: std::os::fd::OwnedFd, deadline: std::time::Instant) -> Option<Vec<u8>> {
        if !std::env::args_os().skip(1).eq([std::ffi::OsString::from("--plugin-renderer-signed-installed-smoke")]) { return None; }
        public_plugins::launcher_runtime_macos::signed_smoke::frozen_workbench_first(self.0, request, peer, deadline)
    }

    pub fn first(
        self,
        module: &[u8],
        request: &str,
        peer: std::os::fd::OwnedFd,
        deadline: std::time::Instant,
    ) -> Option<Vec<u8>> {
        public_plugins::launcher_runtime_macos::signed_smoke::frozen_templates_first(
            self.0, module, request, peer, deadline,
        )
    }
}

#[cfg(all(target_os="macos",feature="macos-plugin-local-qa",not(feature="macos-g0-validator")))]
mod local_launcher_smoke;
#[cfg(all(target_os="macos",feature="macos-plugin-local-qa",not(feature="macos-g0-validator")))]
pub use local_launcher_smoke::run as local_launcher_smoke;

#[cfg(all(target_os="macos",feature="macos-plugin-local-qa"))]
mod local_window_timing;
#[cfg(all(target_os="macos",feature="macos-plugin-local-qa"))]
pub use local_window_timing::enable as enable_local_window_timing;
