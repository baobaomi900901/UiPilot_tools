use serde::Serialize;
use tauri::WebviewWindow;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HostCapabilities {
    version: u8,
    platform: &'static str,
    plugins: bool,
    plugin_management: bool,
    mac_plugin_permissions: bool,
    mac_plugin_command_shortcut_settings: bool,
    mac_selection_shortcut_settings: bool,
    mac_plugin_main_results: bool,
    mac_plugin_panels: bool,
    mac_plugin_share: bool,
    mac_plugin_windows: bool,
    files: bool,
    screenshot: bool,
    mac_screenshot_windows: bool,
    messages: bool,
    credentials: bool,
    builtin_features: bool,
    command_hotkeys: bool,
    autostart: bool,
    double_tap: bool,
    web_search: bool,
    quicklinks: bool,
    login_items: bool,
    official_updates: bool,
}

fn local_webview(label: &str, expected: &str, page: &url::Url, origin: &url::Url) -> bool {
    label == expected && page.scheme() == origin.scheme() && page.host_str() == origin.host_str()
        && page.port_or_known_default() == origin.port_or_known_default()
        && page.username().is_empty() && page.password().is_none()
}

pub(crate) fn launcher_origin(config: &tauri::Config) -> Option<url::Url> {
    if tauri::is_dev() {
        config.build.dev_url.as_ref()
            .filter(|url| url.scheme() == "http" && url.host_str() == Some("127.0.0.1"))
            .cloned()
    } else {
        let production = if cfg!(windows) { "http://tauri.localhost" } else { "tauri://localhost" };
        Some(url::Url::parse(production).expect("valid packaged origin"))
    }
}

fn trusted_caller(label: &str, expected: &str, page: &url::Url, config: &tauri::Config) -> bool {
    let Some(origin) = launcher_origin(config) else { return false };
    local_webview(label, expected, page, &origin)
}

pub(crate) fn mac_find_enabled() -> bool {
    #[cfg(all(target_os = "macos", feature = "macos-find-system-qa"))]
    {
        std::env::var_os("UIPILOT_FIND_ISOLATED_QA").as_deref() == Some(std::ffi::OsStr::new("1"))
            && std::env::var_os("UIPILOT_FIND_QA_VERIFIED_ROOTS").is_some_and(|roots| !roots.is_empty())
            && crate::macos_find_results::qa_account_eligible()
    }
    #[cfg(not(all(target_os = "macos", feature = "macos-find-system-qa")))]
    { cfg!(all(target_os = "macos", feature = "macos-find-preview")) }
}

pub(crate) fn trusted_page(label: &str, page: &url::Url, config: &tauri::Config) -> bool {
    trusted_caller(label, "main", page, config) ||
        (mac_find_enabled() &&
            trusted_caller(label, "find", page, config))
}

pub(crate) fn mac_screenshot_enabled() -> bool {
    cfg!(all(target_os = "macos", feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))
}

#[cfg(all(target_os = "macos", feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
pub(crate) fn screenshot_page(label: &str, page: &url::Url, config: &tauri::Config) -> bool {
    label.starts_with("mac-shot-") && local_screenshot_document(label, page, config)
}

#[cfg(all(target_os = "macos", feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
pub(crate) fn pin_editor_page(label: &str, parent: &str, page: &url::Url, config: &tauri::Config) -> bool {
    crate::macos_screenshot::pin::editor_belongs_to(label, parent)
        && local_screenshot_document(label, page, config)
}

#[cfg(all(target_os = "macos", feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
fn local_screenshot_document(label: &str, page: &url::Url, config: &tauri::Config) -> bool {
    page.path() == "/macos-screenshot.html" && page.query().is_none() && page.fragment().is_none()
        && trusted_caller(label, label, page, config)
}

fn require(window: &WebviewWindow, expected: &str) -> Result<(), &'static str> {
    use tauri::Manager;
    let page = window.url().map_err(|_| "invalidCaller")?;
    trusted_caller(window.label(), expected, &page, window.app_handle().config())
        .then_some(()).ok_or("invalidCaller")
}

pub(crate) fn require_main(window: &WebviewWindow) -> Result<(), &'static str> {
    require(window, "main")
}

#[cfg(all(target_os = "macos", feature = "macos-find-preview"))]
pub(crate) fn require_find(window: &WebviewWindow) -> Result<(), &'static str> {
    if !mac_find_enabled() { return Err("invalidCaller"); }
    require(window, "find")
}

#[tauri::command]
pub(crate) fn get_host_capabilities(window: WebviewWindow) -> Result<HostCapabilities, &'static str> {
    require_main(&window)?;
    let windows = cfg!(windows);
    #[cfg(target_os = "macos")]
    let mac_plugin_main_results = crate::macos_apps::plugin_main_results_available(&window);
    #[cfg(not(target_os = "macos"))]
    let mac_plugin_main_results = false;
    #[cfg(target_os = "macos")]
    let surfaces = {
        use tauri::Manager;
        let app = window.app_handle();
        (crate::macos_apps::panel_presentation_available(app), crate::macos_apps::window_presentation_available(app))
    };
    #[cfg(not(target_os = "macos"))]
    let surfaces = (false, false);
    #[cfg(any(target_os = "macos", all(windows, any(test, not(feature = "test-instrumentation")))))]
    let official_updates = {
        use tauri::Manager;
        window.try_state::<std::sync::Arc<crate::updates::UpdateService>>()
            .is_some_and(|service| service.enabled())
    };
    #[cfg(not(any(target_os = "macos", all(windows, any(test, not(feature = "test-instrumentation"))))))]
    let official_updates = false;
    Ok(HostCapabilities {
        official_updates,
        version: 1, platform: if windows { "windows" } else { "macos" },
        mac_plugin_permissions: cfg!(target_os = "macos"),
        mac_plugin_command_shortcut_settings: cfg!(target_os = "macos"),
        mac_selection_shortcut_settings: cfg!(target_os = "macos"),
        mac_plugin_main_results,
        mac_plugin_share: cfg!(all(target_os = "macos", any(feature = "macos-plugin-local-qa", feature = "macos-plugin-signed-presentation"))) && surfaces.0,
        mac_plugin_panels: surfaces.0, mac_plugin_windows: surfaces.1,
        plugin_management: cfg!(target_os = "macos"),
        plugins: windows, files: windows || mac_find_enabled(), screenshot: windows || mac_screenshot_enabled(), messages: windows || cfg!(target_os = "macos"), credentials: windows || cfg!(target_os = "macos"),
        mac_screenshot_windows: mac_screenshot_enabled() && cfg!(feature = "macos-screenshot-elements"),
        login_items: cfg!(all(target_os = "macos", feature = "macos-login-item-preview")),
        quicklinks: true, web_search: true, builtin_features: windows, command_hotkeys: windows, autostart: windows, double_tap: cfg!(any(windows, target_os = "macos")),
    })
}

#[cfg(test)]
mod platform_bootstrap {
    use super::*;
    #[test]
    fn identity_precedes_state_and_port_is_part_of_dev_origin() {
        let url = |s| url::Url::parse(s).unwrap();
        let dev = url("http://127.0.0.1:14321");
        assert!(local_webview("main", "main", &dev, &dev));
        assert!(!local_webview("find", "main", &dev, &dev));
        assert!(!local_webview("main", "main", &url("http://127.0.0.1:14328"), &dev));
        assert!(!local_webview("main", "find", &dev, &dev));
        assert!(local_webview("find", "find", &dev, &dev));
        let packaged = url("tauri://localhost");
        assert!(local_webview("main", "main", &url("tauri://localhost/index.html"), &packaged));
        assert!(!local_webview("main", "main", &dev, &packaged));
        assert!(!local_webview("main", "main", &url("tauri://localhost.attacker.test"), &packaged));
    }

    #[cfg(all(target_os = "macos", feature = "macos-screenshot-preview", not(feature = "macos-g0-validator")))]
    #[test]
    fn local_navigation_allows_only_the_bound_pin_editors_exact_screenshot_document() {
        let mut config = tauri::Config::default();
        config.build.dev_url = Some(url::Url::parse("http://127.0.0.1:14321").unwrap());
        let origin = launcher_origin(&config).unwrap();
        let page = origin.join("/macos-screenshot.html").unwrap();
        let parent = format!("mac-pin-{}", "a".repeat(48));
        let editor = format!("mac-pin-editor-{}-{}", "a".repeat(48), "b".repeat(48));
        let can_open = |label: &str, owner: &str, url: &url::Url|
            crate::macos_host::local_navigation_allowed(label, owner, url, &config);
        assert!(can_open(&editor, &parent, &page));
        assert!(can_open("mac-shot-1-fixture", "mac-shot-1-fixture", &page));
        assert!(!screenshot_page(&editor, &page, &config));
        assert!(!can_open(&editor, "main", &page));
        assert!(!can_open(&editor, &format!("mac-pin-{}", "c".repeat(48)), &page));
        assert!(!can_open(&parent, &parent, &page));
        assert!(!can_open("mac-pin-editor-short-label", &parent, &page));
        for path in ["/index.html", "/macos-screenshot.html?draft=1", "/macos-screenshot.html#draft"] {
            assert!(!can_open(&editor, &parent, &origin.join(path).unwrap()));
        }
        let remote = url::Url::parse("https://example.invalid/macos-screenshot.html").unwrap();
        assert!(!can_open(&editor, &parent, &remote));
    }

}
