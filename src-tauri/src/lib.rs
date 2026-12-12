mod dev_startup;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod translation_languages;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod command_hotkeys;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod selection_capture;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod selection_translation;
#[cfg(any(test, not(feature = "test-instrumentation")))]
use std::sync::Arc;

#[cfg(any(test, not(feature = "test-instrumentation")))]
use tauri::Manager;

#[cfg(any(test, not(feature = "test-instrumentation")))]
use find_window::{FocusEffect, WindowLabel};
#[cfg(any(test, not(feature = "test-instrumentation")))]
use lifecycle::ShowTarget;

#[cfg(any(test, not(feature = "test-instrumentation")))]
use plugins::{PluginManager, Version};

#[cfg(any(test, not(feature = "test-instrumentation")))]
const HOTKEY_RECORDING_CURRENT_EVENT: &str = "hotkey-recording://current";

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod atomic_file;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod updates;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod message_center;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod native_attention;

#[cfg(any(test, not(feature = "test-instrumentation")))]
#[allow(dead_code, reason = "The launcher uses the single-process operations")]
mod process_control;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod process_launcher;

#[cfg(any(test, not(feature = "test-instrumentation")))]
#[allow(dead_code, reason = "Task 2 supplies the private protocol boundary")]
mod process_elevation;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod commands;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod credentials;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod quick_evaluation;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod browser_open;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod webview_reload_guard;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod window_geometry;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod web_search;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod apps;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod model;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod quicklinks;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod result_paste;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod result_registry;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod clipboard_history;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod screenshot;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod clipboard_image;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod public_plugins;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod find_window;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod settings;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod hotkey;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod double_tap;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod hotkey_hook;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod lifecycle;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod file_index;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod file_search;

#[cfg(any(test, not(feature = "test-instrumentation")))]
mod plugin_panel;
mod plugin_share;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod panel_effects;
mod panel_status;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod plugin_window;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod plugins;
#[cfg(any(test, not(feature = "test-instrumentation")))]
mod window_transfer;

#[cfg(any(test, not(feature = "test-instrumentation")))]
#[doc(hidden)]
pub fn public_plugin_manifest_schema() -> serde_json::Value {
    serde_json::to_value(public_plugins::public_manifest_v1_schema())
        .expect("public plugin schema must serialize")
}

#[cfg(all(not(test), feature = "test-instrumentation"))]
mod security_probe;

#[cfg(any(test, not(feature = "test-instrumentation")))]
fn load_settings_store(
    app_data_dir: &std::path::Path,
) -> Result<settings::SettingsStore, settings::SettingsError> {
    settings::SettingsStore::load(app_data_dir)
}

#[cfg(any(test, not(feature = "test-instrumentation")))]
fn load_exchange_rate_service(
    app_data_dir: &std::path::Path,
) -> Arc<quick_evaluation::currency::service::ExchangeRateService> {
    Arc::new(
        quick_evaluation::currency::service::ExchangeRateService::load_or_unavailable(app_data_dir),
    )
}

#[cfg(any(test, not(feature = "test-instrumentation")))]
fn lifecycle_setup_error() -> std::io::Error {
    std::io::Error::other("lifecycle setup failed")
}

#[cfg(any(test, not(feature = "test-instrumentation")))]
fn setup_production_lifecycle(
    app: &mut tauri::App,
    app_cache: &Arc<apps::AppCache>,
    coordinator: &Arc<lifecycle::LifecycleCoordinator>,
    plugin_manager: &Arc<PluginManager>,
    public_plugin_service: &Arc<public_plugins::PublicPluginService>,
) -> Result<(), Box<dyn std::error::Error>> {
    dev_startup::stage("读取本地配置与旧版插件");
    let app_data_dir = app.path().app_data_dir()?;
    app.manage(credentials::CredentialStore::for_app_data(&app_data_dir));
    let exchange_rate_service = load_exchange_rate_service(&app_data_dir);
    if !app.manage(Arc::clone(&exchange_rate_service)) {
        return Err(lifecycle_setup_error().into());
    }
    plugin_manager.load(&app_data_dir, Version::new(0, 3, 0))?;
    dev_startup::stage("创建旧版插件运行时");
    plugin_manager.create_runtimes(app, &app_data_dir)?;
    dev_startup::stage("读取消息、设置与快捷入口");
    let message_center = Arc::new(message_center::MessageCenterService::load(&app_data_dir));
    if !app.manage(Arc::clone(&message_center)) {
        return Err(lifecycle_setup_error().into());
    }
    let settings = load_settings_store(&app_data_dir)?;
    let persisted_settings = settings.snapshot();
    if !app.manage(settings) {
        return Err(lifecycle_setup_error().into());
    }
    let quicklinks_store = Arc::new(quicklinks::QuicklinksStore::new(app_data_dir.clone()));
    let quicklink_reserved_names = quicklinks_store.commands();
    if !app.manage(Arc::clone(&quicklinks_store)) {
        return Err(lifecycle_setup_error().into());
    }

    let window = app
        .get_webview_window("main")
        .ok_or_else(lifecycle_setup_error)?;
    let panel_controller = Arc::clone(
        app.state::<Arc<plugin_panel::PluginPanelController>>()
            .inner(),
    );
    plugin_panel::register_main_focus_events(
        app.handle(),
        &window,
        Arc::clone(&panel_controller),
        Arc::clone(coordinator),
    )
    .map_err(|_| lifecycle_setup_error())?;
    let event_app = app.handle().clone();
    let event_window = window.clone();
    let event_coordinator = Arc::clone(coordinator);
    let event_panel_controller = Arc::clone(&panel_controller);
    window.on_window_event(move |event| match event {
        tauri::WindowEvent::ScaleFactorChanged { .. } => {
            lifecycle::schedule_main_window_geometry_restore(&event_window);
        }
        tauri::WindowEvent::Focused(focused) => {
            if !*focused && event_coordinator.settings_pinned() {
                return;
            }
            let transfers =
                event_app.state::<Arc<window_transfer::MainWindowTransferCoordinator>>();
            let expected_blur = !*focused && transfers.consume_expected_main_blur();
            let main_owns_native_foreground =
                lifecycle::main_window_owns_native_foreground(&event_app);
            event_coordinator.observe_main_activation_focus(main_owns_native_foreground);
            if lifecycle::should_ignore_main_focus_loss(
                *focused,
                expected_blur,
                main_owns_native_foreground,
            ) {
                return;
            }
            if !*focused && !expected_blur && event_coordinator.main_activation_blur_suppressed() {
                dev_startup::note("launcher: ignored blur during activation");
                return;
            }
            event_app
                .state::<Arc<message_center::MessageCenterService>>()
                .observe_main_focus(*focused);
            if expected_blur {
                return;
            }
            if !*focused
                && event_panel_controller.consume_internal_main_blur(std::time::Instant::now())
            {
                return;
            }
            let registries = event_app.state::<result_registry::ResultRegistries>();
            let controller = event_app.state::<Arc<find_window::FindWindowController>>();
            let effect = controller.observe_focus(WindowLabel::Main, *focused);
            if effect == FocusEffect::ClearAndHideMain {
                let _ = event_coordinator.handle_focus_event_with(*focused, || {
                    dev_startup::note("launcher: hiding after confirmed foreground loss");
                    commands::clear_and_hide(registries.main(), &event_window).map_err(|_| ())
                });
            } else {
                let _ = lifecycle::handle_find_focus_effect(
                    &event_app,
                    controller.inner().as_ref(),
                    &registries,
                    effect,
                );
            }
        }
        tauri::WindowEvent::CloseRequested { api, .. }
            if event_coordinator.should_prevent_close() =>
        {
            api.prevent_close();
            let registries = event_app.state::<result_registry::ResultRegistries>();
            let _ = commands::clear_and_hide(registries.main(), &event_window);
        }
        _ => {}
    });

    let find = app
        .get_webview_window("find")
        .ok_or_else(lifecycle_setup_error)?;
    let find_app = app.handle().clone();
    let find_window = find.clone();
    let find_coordinator = Arc::clone(coordinator);
    find.on_window_event(move |event| match event {
        tauri::WindowEvent::Focused(focused) => {
            let registries = find_app.state::<result_registry::ResultRegistries>();
            let controller = find_app.state::<Arc<find_window::FindWindowController>>();
            let effect = controller.observe_focus(WindowLabel::Find, *focused);
            let _ = lifecycle::handle_find_focus_effect(
                &find_app,
                controller.inner().as_ref(),
                &registries,
                effect,
            );
        }
        tauri::WindowEvent::CloseRequested { api, .. } => {
            if find_coordinator.should_prevent_close() {
                api.prevent_close();
                let registries = find_app.state::<result_registry::ResultRegistries>();
                let controller = find_app.state::<Arc<find_window::FindWindowController>>();
                if let Some(invocation_id) = controller.current_invocation() {
                    let hidden = find_window.hide().is_ok();
                    controller.finish_explicit_hide(&invocation_id, hidden, &registries);
                } else {
                    let _ = find_window.hide();
                }
            }
        }
        _ => {}
    });

    dev_startup::stage("创建托盘与通知服务");
    let open_launcher = tauri::menu::MenuItem::with_id(
        app,
        lifecycle::TRAY_OPEN_LAUNCHER,
        "打开主界面",
        true,
        None::<&str>,
    )
    .map_err(|_| lifecycle_setup_error())?;
    let open_settings = tauri::menu::MenuItem::with_id(
        app,
        lifecycle::TRAY_OPEN_SETTINGS,
        "打开设置",
        true,
        None::<&str>,
    )
    .map_err(|_| lifecycle_setup_error())?;
    let quit =
        tauri::menu::MenuItem::with_id(app, lifecycle::TRAY_QUIT, "退出", true, None::<&str>)
            .map_err(|_| lifecycle_setup_error())?;
    let menu = tauri::menu::Menu::with_items(app, &[&open_launcher, &open_settings, &quit])
        .map_err(|_| lifecycle_setup_error())?;
    let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-windows.png"))?;
    let tray_coordinator = Arc::clone(coordinator);
    let tray = tauri::tray::TrayIconBuilder::new()
        .icon(tray_icon.clone())
        .menu(&menu)
        .on_menu_event(
            move |app, event| match lifecycle::tray_action(event.id().as_ref()) {
                Some(lifecycle::TrayAction::Show(target)) => {
                    let _ = tray_coordinator.request_tray_show(app, target);
                }
                Some(lifecycle::TrayAction::Quit) => tray_coordinator.request_tray_quit(app),
                _ => {}
            },
        )
        .build(app)
        .map_err(|_| lifecycle_setup_error())?;

    let notification_app = app.handle().clone();
    let notification_coordinator = Arc::clone(coordinator);
    let route_messages: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let _ = notification_coordinator.request_show(&notification_app, ShowTarget::Messages);
    });
    let toast = native_attention::windows_toast();
    let tray_attention = native_attention::tauri_tray(tray, tray_icon);
    let message_sound = app
        .path()
        .resolve(
            "resources/sounds/message-notification.wav",
            tauri::path::BaseDirectory::Resource,
        )
        .map_err(|_| lifecycle_setup_error())?;
    let attention_audio = native_attention::windows_audio(message_sound);
    message_center
        .install_native_effects(toast, tray_attention, attention_audio)
        .map_err(|_| lifecycle_setup_error())?;
    let mut reserved_plugin_names = vec!["find".into(), "kill".into(), "math".into()];
    reserved_plugin_names.extend(quicklink_reserved_names);
    dev_startup::stage("初始化公开插件与剪贴板服务");
    public_plugin_service.initialize(
        app.handle(),
        &app_data_dir,
        reserved_plugin_names,
        Arc::clone(&message_center),
        native_attention::attention_route(route_messages),
    )?;

    dev_startup::stage("安装窗口钩子与注册快捷键");
    lifecycle::install_session_end_hook(app.handle(), &window)
        .map_err(|_| lifecycle_setup_error())?;
    lifecycle::install_find_position_hook(app.handle(), &find)
        .map_err(|_| lifecycle_setup_error())?;
    let hwnd = window.hwnd().map_err(|_| lifecycle_setup_error())?;
    app.state::<Arc<file_index::FileIndex>>()
        .install_main_window_hwnd(hwnd.0 as isize)
        .map_err(|_| lifecycle_setup_error())?;
    let _ = coordinator.reconcile_runtime_settings(app.handle(), &persisted_settings);
    let _ = coordinator.reconcile_command_hotkeys(app.handle());
    let _ = coordinator.reconcile_screenshot_hotkey(app.handle());
    let _ = coordinator.reconcile_builtin_hotkeys(app.handle());
    updates::UpdateService::start(app.handle(), public_plugin_service);
    let _ = apps::start_initial_refresh(Arc::clone(app_cache))?;
    coordinator
        .mark_setup_ready(app.handle())
        .map_err(|_| lifecycle_setup_error())?;
    Ok(())
}

pub fn prepare_windows_identity() {
    dev_startup::stage("初始化 Windows 进程标识");
    #[cfg(any(test, not(feature = "test-instrumentation")))]
    native_attention::prepare_process_identity();
}

pub fn run() {
    dev_startup::stage("创建宿主服务与 Tauri Builder");
    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let app_cache = Arc::new(apps::AppCache::new());

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let coordinator = Arc::new(lifecycle::LifecycleCoordinator::default());

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let result_registries = result_registry::ResultRegistries::default();

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let find_controller = Arc::new(find_window::FindWindowController::default());

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let plugin_window_controller = Arc::new(plugin_window::PluginWindowController::default());

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let plugin_panel_controller = Arc::new(plugin_panel::PluginPanelController::default());

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let main_window_transfers = Arc::new(window_transfer::MainWindowTransferCoordinator::default());

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let file_index = Arc::new(file_index::FileIndex::new(
        Arc::clone(&coordinator),
        result_registries.find().clone(),
    ));

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let plugin_manager = Arc::new(PluginManager::new());

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let public_plugin_service = Arc::new(public_plugins::PublicPluginService::default());

    let builder = tauri::Builder::default();

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let single_instance_coordinator = Arc::clone(&coordinator);

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let shortcut_coordinator = Arc::clone(&coordinator);

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let (shortcut_sender, shortcut_receiver) =
        std::sync::mpsc::channel::<(tauri::AppHandle, lifecycle::NativeHotkeyEvent)>();
    #[cfg(any(test, not(feature = "test-instrumentation")))]
    {
        let coordinator = Arc::clone(&coordinator);
        std::thread::Builder::new()
            .name("uipilot-hotkey-events".into())
            .spawn(move || {
                while let Ok((app, event)) = shortcut_receiver.recv() {
                    coordinator.dispatch_queued_native_hotkey(&app, event);
                }
            })
            .expect("native hotkey event worker failed");
    }

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let builder = builder
        .plugin(webview_reload_guard::init())
        .plugin(tauri_plugin_single_instance::init(
            move |app, _args, _cwd| {
                let _ = single_instance_coordinator.request_show(app, ShowTarget::Launcher);
            },
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state == tauri_plugin_global_shortcut::ShortcutState::Released {
                        for feature in settings::ManagedBuiltinFeature::ALL {
                            shortcut_coordinator
                                .builtin_hotkeys(feature)
                                .release(*shortcut);
                        }
                    }
                    if event.state == tauri_plugin_global_shortcut::ShortcutState::Pressed
                        && settings::ManagedBuiltinFeature::ALL
                            .into_iter()
                            .all(|feature| {
                                shortcut_coordinator
                                    .builtin_hotkeys(feature)
                                    .accepts_press(*shortcut)
                            })
                    {
                        if let Some(event) = shortcut_coordinator.capture_native_hotkey(*shortcut) {
                            let _ = shortcut_sender.send((app.clone(), event));
                        }
                    }
                })
                .build(),
        )
        .plugin(tauri_plugin_autostart::Builder::new().build())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(Arc::clone(&app_cache))
        .manage(Arc::clone(&coordinator))
        .manage(Arc::clone(&file_index))
        .manage(Arc::clone(&plugin_manager))
        .register_uri_scheme_protocol("uipilot-public-plugin", {
            let public_plugin_service = Arc::clone(&public_plugin_service);
            move |ctx, request| {
                public_plugin_service.asset_response(
                    ctx.webview_label(),
                    request.uri().path(),
                    request.uri().query(),
                )
            }
        })
        .manage(Arc::clone(&public_plugin_service))
        .register_uri_scheme_protocol("uipilot-plugin", {
            let plugin_manager = Arc::clone(&plugin_manager);
            move |ctx, request| {
                plugin_manager.asset_response(ctx.webview_label(), request.uri().path())
            }
        })
        .manage(result_registries)
        .manage(process_launcher::ProcessLauncher::default())
        .manage(Arc::clone(&find_controller))
        .manage(Arc::clone(&plugin_window_controller))
        .manage(Arc::clone(&plugin_panel_controller))
        .manage(Arc::clone(&main_window_transfers))
        .manage(Arc::new(screenshot::window::ScreenshotHost::default()))
        .invoke_handler(tauri::generate_handler![
            host_capabilities::get_host_capabilities,
            updates::service::update_status,
            updates::service::update_action,
            commands::prepare_official_plugin_update,
            screenshot::commands::start_screenshot,
            screenshot::commands::get_screenshot_state,
            screenshot::commands::read_screenshot_image,
            screenshot::commands::release_screenshot_image,
            screenshot::commands::copy_screenshot,
            screenshot::commands::save_screenshot,
            screenshot::commands::retake_screenshot,
            screenshot::commands::close_screenshot,
            commands::open_find_window,
            commands::prepare_find_initialization,
            commands::commit_find_ready,
            commands::get_find_ready_status,
            commands::set_find_pinned,
            commands::set_settings_pinned,
            commands::validate_youdao_translation,
            credentials::list_credentials,
            credentials::add_credential,
            credentials::save_credential,
            credentials::set_credential_enabled,
            credentials::delete_credential,
            commands::set_find_preview_preference,
            commands::load_find_thumbnail,
            commands::hide_find_window,
            commands::select_public_plugin_directory,
            commands::list_builtin_features,
            commands::set_builtin_feature_enabled,
            commands::set_builtin_feature_name,
            commands::set_builtin_feature_hotkey,
            commands::get_builtin_feature_access,
            commands::list_public_plugins,
            commands::cancel_translation_selection,
            commands::get_translation_selection_settings,
            commands::set_translation_selection_hotkey,
            commands::set_public_plugin_command_hotkey,
            commands::resolve_public_plugin_command_entry,
            commands::list_quicklinks,
            process_launcher::list_launcher_processes,
            process_launcher::list_launcher_process_icons,
            process_launcher::stop_launcher_process,
            commands::save_quicklink,
            commands::delete_quicklink,
            commands::choose_quicklink_icon,
            commands::prepare_public_plugin_install,
            commands::get_public_plugin_diagnostics,
            commands::copy_public_plugin_diagnostics,
            commands::commit_public_plugin_install,
            commands::cancel_public_plugin_install,
            commands::set_plugin_enabled,
            commands::set_public_plugin_network_access,
            commands::set_public_plugin_permission_access,
            commands::set_plugin_favorite,
            commands::set_plugin_effective_name,
            commands::save_plugin_settings,
            commands::uninstall_plugin,
            commands::plugin_network_request,
            commands::plugin_youdao_translate,
            commands::plugin_baidu_ocr,
            commands::import_launcher_image,
            commands::clear_launcher_image,
            commands::get_launcher_clipboard_sequence,
            commands::plugin_api_call,
            commands::complete_plugin_command,
            commands::plugin_window_content_ready,
            commands::plugin_window_content_ack,
            commands::plugin_window_content_close,
            commands::plugin_window_content_toggle_pin,
            commands::plugin_window_storage_get,
            commands::plugin_window_storage_set,
            commands::plugin_window_storage_remove,
            commands::plugin_window_timer_get_state,
            commands::plugin_window_timer_start,
            commands::plugin_window_timer_stop,
            commands::plugin_window_timer_reset,
            commands::plugin_share_begin,
            commands::plugin_share_state,
            commands::plugin_share_select,
            commands::plugin_share_claim,
            commands::plugin_share_received,
            commands::plugin_share_ready_failed,
            commands::plugin_share_end,
            commands::plugin_panel_content_ready,
            commands::plugin_panel_content_ack,
            commands::plugin_panel_host_key_enqueue,
            commands::plugin_panel_host_key_ack,
            commands::plugin_panel_request_hide_admit,
            commands::plugin_panel_request_hide_admit_observed,
            commands::plugin_panel_request_hide_commit,
            commands::plugin_panel_focus_host_input,
            commands::plugin_panel_set_status,
            commands::plugin_panel_actions_submit,
            commands::plugin_panel_focus_host_input_ack,
            commands::plugin_window_open_text,
            commands::plugin_window_request,
            commands::plugin_panel_request,
            commands::plugin_panel_clear_image,
            commands::plugin_panel_storage_get,
            commands::plugin_panel_storage_set,
            commands::plugin_panel_storage_remove,
            commands::plugin_panel_clipboard_history_list,
            commands::plugin_panel_clipboard_history_copy,
            commands::plugin_panel_clipboard_write_text,
            commands::plugin_panel_speech_voices,
            commands::plugin_panel_speech_play,
            commands::plugin_panel_speech_stop,
            commands::plugin_panel_speech_state,
            commands::plugin_panel_clipboard_history_paste,
            commands::plugin_panel_clipboard_history_remove,
            commands::plugin_panel_clipboard_history_clear,
            commands::open_plugin_panel,
            commands::open_plugin_panel_actions,
            commands::submit_plugin_panel,
            commands::set_plugin_panel_bounds,
            commands::close_plugin_panel,
            commands::commit_plugin_window_transfer,
            commands::get_public_plugin_window_identity,
            commands::set_plugin_window_pinned,
            commands::close_plugin_window,
            commands::get_message_summary,
            commands::open_message_center,
            commands::read_message_center,
            commands::clear_messages,
            commands::search_apps,
            commands::publish_plugin_results,
            commands::search_files,
            commands::execute_result,
            commands::execute_result_action,
            commands::retire_result_actions,
            commands::list_plugins,
            commands::install_plugin,
            commands::reload_plugin,
            commands::delete_plugin,
            commands::load_settings,
            commands::save_settings,
            commands::save_hotkey,
            commands::set_screenshot_hotkey,
            commands::select_screenshot_save_directory,
            commands::set_screenshot_save_directory,
            commands::set_hotkey_recording,
            commands::set_file_preview_preference,
            commands::set_theme_preference,
            commands::set_web_search_engine,
            commands::set_builtin_feature_favorite,
            commands::hide_launcher,
            commands::launcher_hidden_painted,
        ]);

    #[cfg(all(not(test), feature = "test-instrumentation"))]
    let builder = builder.invoke_handler(tauri::generate_handler![security_probe::load_settings]);

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let run_coordinator = Arc::clone(&coordinator);

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let run_file_index = Arc::clone(&file_index);

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let run_find_controller = Arc::clone(&find_controller);

    #[cfg(any(test, not(feature = "test-instrumentation")))]
    let run_public_plugin_service = Arc::clone(&public_plugin_service);

    dev_startup::stage("创建 Tauri 窗口与 WebView2");
    let app = builder
        .on_page_load(|webview, payload| {
            if webview.label() == "main" {
                dev_startup::note(match payload.event() {
                    tauri::webview::PageLoadEvent::Started => "主窗口页面开始加载",
                    tauri::webview::PageLoadEvent::Finished => "主窗口页面加载完成（等待前端连接）",
                });
            }
        })
        .setup(move |_app| {
            dev_startup::stage("进入宿主 setup");
            #[cfg(all(not(test), feature = "test-instrumentation"))]
            security_probe::setup(_app)?;

            #[cfg(any(test, not(feature = "test-instrumentation")))]
            {
                let resource_directory = _app.path().resource_dir().ok();
                let everything_runtime = Arc::new(
                    file_search::everything_runtime::EverythingRuntimeSupervisor::production(
                        resource_directory,
                    ),
                );
                let everything_search = Arc::new(
                    file_search::everything::EverythingSearchState::with_provider(Arc::clone(
                        &everything_runtime,
                    )
                        as Arc<dyn file_search::everything_runtime::ReadyClientProvider>),
                );
                if !_app.manage(Arc::clone(&everything_runtime)) || !_app.manage(everything_search)
                {
                    return Err(lifecycle_setup_error().into());
                }
                setup_production_lifecycle(
                    _app,
                    &app_cache,
                    &coordinator,
                    &plugin_manager,
                    &public_plugin_service,
                )?;
                everything_runtime.start_async();
                dev_startup::stage("宿主 setup 完成，等待主窗口前端连接");
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while running Tauri application");

    app.run(move |_app, _event| {
        #[cfg(any(test, not(feature = "test-instrumentation")))]
        match _event {
            tauri::RunEvent::ExitRequested { api, .. } if run_coordinator.should_prevent_exit() => {
                api.prevent_exit();
            }
            tauri::RunEvent::Exit => {
                _app.state::<Arc<screenshot::window::ScreenshotHost>>()
                    .shutdown(_app);
                if let Some(everything_runtime) = _app
                    .try_state::<Arc<file_search::everything_runtime::EverythingRuntimeSupervisor>>(
                    )
                {
                    everything_runtime.shutdown();
                }
                run_public_plugin_service.shutdown();
                _app.state::<Arc<message_center::MessageCenterService>>()
                    .shutdown();
                run_find_controller.shutdown();
                run_file_index.enter_terminal();
                run_coordinator.unregister_command_hotkeys_for_exit(_app);
                run_coordinator.uninstall_hook_for_exit();
                run_coordinator.observe_run_exit();
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
        sync::atomic::{AtomicU64, Ordering},
    };

    use super::{
        apps::{AppCache, Application, ApplicationLaunchTarget},
        load_exchange_rate_service, load_settings_store,
        quick_evaluation::currency::CurrencyClassification,
        settings::Settings,
    };

    const APP_A: &str = "app-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    struct TestDir(PathBuf);

    impl TestDir {
        fn new() -> Self {
            let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
            Self(std::env::temp_dir().join(format!(
                "uipilot-settings-setup-{}-{id}",
                std::process::id()
            )))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            if self.0.exists() {
                fs::remove_dir_all(&self.0).unwrap();
            }
        }
    }

    fn has_forbidden_production_lint_suppression(source: &str) -> bool {
        let compact = source
            .chars()
            .filter(|character| !character.is_whitespace())
            .collect::<String>();
        let test_only = "#[cfg_attr(test,allow(dead_code))]";
        let enum_variant_names = "#[allow(clippy::enum_variant_names)]";
        let unapproved = compact
            .replace(test_only, "")
            .replace(enum_variant_names, "");
        let has_directive = |keyword: &str| {
            unapproved.match_indices(keyword).any(|(index, _)| {
                let previous = unapproved[..index].chars().next_back();
                let has_boundary = !matches!(
                    previous,
                    Some(character)
                        if character.is_ascii_alphanumeric()
                            || character == '_'
                            || character == '.'
                );
                let next = unapproved[index + keyword.len()..].chars().next();
                let has_next_boundary = !matches!(
                    next,
                    Some(character) if character.is_ascii_alphanumeric() || character == '_'
                );
                has_boundary && has_next_boundary
            })
        };

        has_directive("allow") || has_directive("expect")
    }

    #[tokio::test]
    async fn host_manages_exchange_rate_service_once_and_cache_failure_is_nonfatal() {
        let dir = TestDir::new();
        fs::create_dir_all(dir.path()).unwrap();
        fs::write(
            dir.path().join("exchange-rate-cache.json"),
            b"not valid exchange-rate cache json",
        )
        .unwrap();

        let service = load_exchange_rate_service(dir.path());
        let CurrencyClassification::Ready(intent) =
            super::quick_evaluation::currency::classify("12.5 USD to USD")
        else {
            panic!("expected same-code currency intent");
        };
        assert_eq!(service.resolve(intent).await.unwrap().title, "12.5 USD");

        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        assert_eq!(
            production
                .matches(".manage(Arc::clone(&exchange_rate_service))")
                .count(),
            1
        );
        let app_data_dir = production
            .find("let app_data_dir = app.path().app_data_dir()?;")
            .expect("app data directory must be loaded during setup");
        let load = production
            .find("let exchange_rate_service = load_exchange_rate_service(&app_data_dir);")
            .expect("exchange-rate service must be loaded during setup");
        let manage = production
            .find(".manage(Arc::clone(&exchange_rate_service))")
            .expect("exchange-rate service must be managed");
        assert!(app_data_dir < load && load < manage);
    }

    #[test]
    fn load_settings_store_uses_the_same_persisted_path_on_reload() {
        let dir = TestDir::new();
        let store = load_settings_store(dir.path()).unwrap();
        assert_eq!(store.snapshot(), Settings::default());
        let cache = AppCache::from_apps(vec![Application {
            app_id: APP_A.into(),
            display_name: "App".into(),
            target: ApplicationLaunchTarget::Shortcut {
                shortcut: PathBuf::from(r"C:\Menu\App.lnk"),
                executable: None,
            },
            icon: None,
            use_count: 0,
        }]);
        store.increment_use_count(APP_A, &cache).unwrap();
        drop(store);

        let reloaded = load_settings_store(dir.path()).unwrap();

        assert_eq!(reloaded.snapshot().use_counts[APP_A], 1);
    }

    #[test]
    fn production_has_no_retired_validation_subsystem() {
        let lib = include_str!("lib.rs").replace("\r\n", "\n");
        let commands_source = include_str!("commands.rs").replace("\r\n", "\n");
        let lifecycle_source = include_str!("lifecycle.rs").replace("\r\n", "\n");
        let production = lib
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        let commands = commands_source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("commands test module marker is missing");
        let lifecycle = lifecycle_source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("lifecycle test module marker is missing");
        let build = include_str!("../build.rs");
        let capability = include_str!("../capabilities/main.json");

        for forbidden in [
            "validation_data",
            "validation_export",
            "session_marker",
            "load_and_open_validation_store",
            "rescan_apps",
            "export_validation_data",
            "clear_validation_data",
            "ValidationFailed",
            "validationFailed",
        ] {
            assert!(
                ![production, commands, lifecycle, build, capability]
                    .iter()
                    .any(|source| source.contains(forbidden)),
                "retired validation surface remains: {forbidden}"
            );
        }
    }

    #[test]
    fn production_commands_are_exact_and_feature_handler_stays_probe_only() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let production_marker = [
            "#[cfg(any(test, not(feature = ",
            "\"test-instrumentation\"",
            ")))]\n    let builder = builder",
        ]
        .concat();
        let production_start = source
            .find(&production_marker)
            .expect("production handler cfg is missing");
        let production = &source[production_start..];
        let feature_marker = [
            "\n\n    #[cfg(all(not(test), feature = ",
            "\"test-instrumentation\"",
            "))]",
        ]
        .concat();
        let production_end = production
            .find(&feature_marker)
            .expect("production handler block is not narrow");
        let production = &production[..production_end];

        let registered = production
            .split_once("tauri::generate_handler![")
            .and_then(|(_, tail)| tail.split_once("]"))
            .map(|(commands, _)| commands)
            .expect("production command registration is missing");
        let mut actual = registered
            .split(',')
            .map(str::trim)
            .filter(|command| !command.is_empty())
            .collect::<Vec<_>>();
        let mut expected = vec![
            "host_capabilities::get_host_capabilities",
            "updates::service::update_status",
            "updates::service::update_action",
            "commands::prepare_official_plugin_update",
            "commands::open_find_window",
            "commands::prepare_find_initialization",
            "commands::commit_find_ready",
            "commands::get_find_ready_status",
            "commands::set_find_pinned",
            "commands::set_settings_pinned",
            "commands::validate_youdao_translation",
            "commands::set_find_preview_preference",
            "commands::load_find_thumbnail",
            "commands::hide_find_window",
            "commands::select_public_plugin_directory",
            "commands::list_builtin_features",
            "commands::set_builtin_feature_enabled",
            "commands::set_builtin_feature_name",
            "commands::set_builtin_feature_hotkey",
            "commands::get_builtin_feature_access",
            "commands::list_public_plugins",
            "commands::cancel_translation_selection",
            "commands::get_translation_selection_settings",
            "commands::set_translation_selection_hotkey",
            "commands::set_public_plugin_command_hotkey",
            "commands::resolve_public_plugin_command_entry",
            "commands::list_quicklinks",
            "process_launcher::list_launcher_processes",
            "process_launcher::list_launcher_process_icons",
            "process_launcher::stop_launcher_process",
            "commands::save_quicklink",
            "commands::delete_quicklink",
            "commands::choose_quicklink_icon",
            "commands::prepare_public_plugin_install",
            "commands::get_public_plugin_diagnostics",
            "commands::copy_public_plugin_diagnostics",
            "commands::commit_public_plugin_install",
            "commands::cancel_public_plugin_install",
            "commands::set_plugin_enabled",
            "commands::set_public_plugin_network_access",
            "commands::set_public_plugin_permission_access",
            "commands::set_plugin_favorite",
            "commands::set_plugin_effective_name",
            "commands::save_plugin_settings",
            "commands::uninstall_plugin",
            "commands::plugin_network_request",
            "commands::plugin_youdao_translate",
            "commands::plugin_baidu_ocr",
            "commands::import_launcher_image",
            "commands::clear_launcher_image",
            "commands::get_launcher_clipboard_sequence",
            "commands::plugin_api_call",
            "commands::complete_plugin_command",
            "commands::plugin_window_content_ready",
            "commands::plugin_window_content_ack",
            "commands::plugin_window_content_close",
            "commands::plugin_window_content_toggle_pin",
            "commands::plugin_window_storage_get",
            "commands::plugin_window_storage_set",
            "commands::plugin_window_storage_remove",
            "commands::plugin_window_timer_get_state",
            "commands::plugin_window_timer_start",
            "commands::plugin_window_timer_stop",
            "commands::plugin_window_timer_reset",
            "commands::plugin_panel_content_ready",
            "commands::plugin_panel_content_ack",
            "commands::plugin_panel_host_key_enqueue",
            "commands::plugin_panel_host_key_ack",
            "commands::plugin_panel_request_hide_admit",
            "commands::plugin_panel_request_hide_admit_observed",
            "commands::plugin_panel_request_hide_commit",
            "commands::plugin_panel_request",
            "commands::plugin_panel_clear_image",
            "commands::plugin_share_begin",
            "commands::plugin_share_state",
            "commands::plugin_share_select",
            "commands::plugin_share_claim",
            "commands::plugin_share_received",
            "commands::plugin_share_ready_failed",
            "commands::plugin_share_end",
            "commands::plugin_window_open_text",
            "commands::plugin_window_request",
            "commands::plugin_panel_storage_get",
            "commands::plugin_panel_storage_set",
            "commands::plugin_panel_storage_remove",
            "commands::plugin_panel_clipboard_history_list",
            "commands::plugin_panel_clipboard_history_copy",
            "commands::plugin_panel_clipboard_write_text",
            "commands::plugin_panel_speech_voices",
            "commands::plugin_panel_speech_play",
            "commands::plugin_panel_speech_stop",
            "commands::plugin_panel_speech_state",
            "commands::plugin_panel_clipboard_history_paste",
            "commands::plugin_panel_clipboard_history_remove",
            "commands::plugin_panel_clipboard_history_clear",
            "commands::plugin_panel_focus_host_input",
            "commands::plugin_panel_set_status",
            "commands::plugin_panel_actions_submit",
            "commands::plugin_panel_focus_host_input_ack",
            "commands::open_plugin_panel",
            "commands::open_plugin_panel_actions",
            "commands::submit_plugin_panel",
            "commands::set_plugin_panel_bounds",
            "commands::close_plugin_panel",
            "commands::commit_plugin_window_transfer",
            "commands::get_public_plugin_window_identity",
            "commands::set_plugin_window_pinned",
            "commands::close_plugin_window",
            "commands::get_message_summary",
            "commands::open_message_center",
            "commands::read_message_center",
            "commands::clear_messages",
            "commands::search_apps",
            "commands::publish_plugin_results",
            "commands::search_files",
            "commands::execute_result",
            "commands::execute_result_action",
            "commands::retire_result_actions",
            "commands::list_plugins",
            "commands::install_plugin",
            "commands::reload_plugin",
            "commands::delete_plugin",
            "commands::load_settings",
            "commands::save_settings",
            "commands::save_hotkey",
            "commands::set_screenshot_hotkey",
            "commands::set_hotkey_recording",
            "commands::set_file_preview_preference",
            "commands::set_theme_preference",
            "commands::set_web_search_engine",
            "commands::set_builtin_feature_favorite",
            "commands::hide_launcher",
            "commands::launcher_hidden_painted",
            "commands::select_screenshot_save_directory",
            "commands::set_screenshot_save_directory",
            "screenshot::commands::start_screenshot",
            "screenshot::commands::get_screenshot_state",
            "screenshot::commands::read_screenshot_image",
            "screenshot::commands::release_screenshot_image",
            "screenshot::commands::copy_screenshot",
            "screenshot::commands::save_screenshot",
            "screenshot::commands::retake_screenshot",
            "screenshot::commands::close_screenshot",
            "credentials::list_credentials",
            "credentials::add_credential",
            "credentials::save_credential",
            "credentials::set_credential_enabled",
            "credentials::delete_credential",
        ];
        actual.sort_unstable();
        expected.sort_unstable();
        assert_eq!(actual, expected, "production command allowlist changed");
        let production_root = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        assert_eq!(
            production_root
                .matches("result_registry::ResultRegistries::default()")
                .count(),
            1
        );
        assert!(production_root
            .contains("let result_registries = result_registry::ResultRegistries::default();"));
        assert!(production_root.contains(
            "let file_index = Arc::new(file_index::FileIndex::new(\n        Arc::clone(&coordinator),\n        result_registries.find().clone(),\n    ));"
        ));
        assert_eq!(
            production_root
                .matches(".manage(result_registries)")
                .count(),
            1
        );

        let probe_handler = [
            "#[cfg(all(not(test), feature = ",
            "\"test-instrumentation\"",
            "))]\n    let builder = builder.invoke_handler(tauri::generate_handler![",
            "security_probe::load_settings",
            "]);",
        ]
        .concat();
        assert!(source.contains(&probe_handler));
        assert!(source.contains(
            "#[cfg(all(not(test), feature = \"test-instrumentation\"))]\nmod security_probe;"
        ));
    }

    #[test]
    fn save_hotkey_command_is_declared_and_allowed() {
        assert!(include_str!("../build.rs").contains("\"save_hotkey\","));
        assert!(include_str!("../capabilities/main.json").contains("\"allow-save-hotkey\""));
    }

    #[test]
    fn screenshot_hotkey_commands_are_main_only() {
        for command in [
            "set_screenshot_hotkey",
            "set_hotkey_recording",
            "select_screenshot_save_directory",
            "set_screenshot_save_directory",
        ] {
            assert!(include_str!("../build.rs").contains(&format!("\"{command}\",")));
            let permission = command.replace('_', "-");
            assert!(
                include_str!("../capabilities/main.json").contains(&format!("allow-{permission}"))
            );
            for other in [
                include_str!("../capabilities/screenshot.json"),
                include_str!("../capabilities/find.json"),
                include_str!("../capabilities/plugin-runtime.json"),
            ] {
                assert!(!other.contains(&permission));
            }
        }
    }

    #[test]
    fn screenshot_preview_commands_and_transfer_ack_are_preview_only() {
        for command in [
            "get_screenshot_state",
            "read_screenshot_image",
            "release_screenshot_image",
            "copy_screenshot",
            "save_screenshot",
            "retake_screenshot",
            "close_screenshot",
        ] {
            assert!(include_str!("../build.rs").contains(&format!("\"{command}\",")));
            let permission = format!("allow-{}", command.replace('_', "-"));
            assert!(include_str!("../capabilities/screenshot.json")
                .contains(&format!("\"{permission}\"")));
            for other in [
                include_str!("../capabilities/main.json"),
                include_str!("../capabilities/find.json"),
                include_str!("../capabilities/plugin-runtime.json"),
            ] {
                assert!(!other.contains(&permission));
            }
        }
    }

    #[test]
    fn theme_preference_command_is_declared_and_main_only() {
        assert!(include_str!("../build.rs").contains("\"set_theme_preference\","));
        assert!(
            include_str!("../capabilities/main.json").contains("\"allow-set-theme-preference\"")
        );
        assert!(
            !include_str!("../capabilities/plugin-runtime.json").contains("set-theme-preference")
        );
    }

    #[test]
    fn builtin_management_commands_resolve_only_for_main_webview() {
        use tauri::utils::{acl::resolved::Resolved, acl::ExecutionContext, platform::Target};

        let manifests = serde_json::from_str(include_str!("../gen/schemas/acl-manifests.json"))
            .expect("build-generated permission manifests must parse");
        let capabilities = serde_json::from_str(include_str!("../gen/schemas/capabilities.json"))
            .expect("build-generated capabilities must parse");
        let resolved = Resolved::resolve(&manifests, capabilities, Target::Windows)
            .expect("production capabilities must resolve");
        assert!(resolved.has_app_acl);
        for command in [
            "list_builtin_features",
            "set_builtin_feature_enabled",
            "set_builtin_feature_name",
            "set_builtin_feature_hotkey",
        ] {
            let permissions = resolved
                .allowed_commands
                .get(command)
                .unwrap_or_else(|| panic!("main WebView cannot invoke {command}"));
            assert_eq!(permissions.len(), 1, "unexpected grants for {command}");
            let permission = &permissions[0];
            assert_eq!(permission.context, ExecutionContext::Local);
            assert!(permission.windows.is_empty());
            assert_eq!(permission.webviews.len(), 1);
            assert_eq!(permission.webviews[0].as_str(), "main");
            assert!(!resolved.denied_commands.contains_key(command));
        }
    }

    #[test]
    fn builtin_feature_favorite_command_is_declared_and_main_only() {
        let build = include_str!("../build.rs");
        let main = include_str!("../capabilities/main.json");
        let runtime = include_str!("../capabilities/plugin-runtime.json");
        let shell = include_str!("../capabilities/plugin-window-shell.json");
        let content = include_str!("../capabilities/plugin-window-content.json");
        let panel = include_str!("../capabilities/plugin-panel-content.json");
        let find = include_str!("../capabilities/find.json");

        assert!(build.contains("\"set_builtin_feature_favorite\","));
        assert!(main.contains("\"allow-set-builtin-feature-favorite\""));
        for capability in [runtime, shell, content, panel, find] {
            assert!(!capability.contains("set-builtin-feature-favorite"));
        }
    }

    #[test]
    fn public_plugin_commands_have_non_overlapping_exact_capabilities() {
        let build = include_str!("../build.rs");
        let main = include_str!("../capabilities/main.json");
        let runtime = include_str!("../capabilities/plugin-runtime.json");
        let shell = include_str!("../capabilities/plugin-window-shell.json");
        let content = include_str!("../capabilities/plugin-window-content.json");
        let panel = include_str!("../capabilities/plugin-panel-content.json");
        let find = include_str!("../capabilities/find.json");
        for command in [
            "get_builtin_feature_access",
            "list_public_plugins",
            "import_launcher_image",
            "clear_launcher_image",
            "get_launcher_clipboard_sequence",
            "cancel_translation_selection",
            "get_translation_selection_settings",
            "set_translation_selection_hotkey",
            "set_public_plugin_command_hotkey",
            "resolve_public_plugin_command_entry",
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
            "open_plugin_panel",
            "open_plugin_panel_actions",
            "submit_plugin_panel",
            "set_plugin_panel_bounds",
            "close_plugin_panel",
        ] {
            assert!(build.contains(&format!("\"{command}\",")));
            let permission = format!("\"allow-{}\"", command.replace('_', "-"));
            assert!(main.contains(&permission));
            assert!(!runtime.contains(&permission));
        }
        for command in [
            "plugin_api_call",
            "plugin_network_request",
            "plugin_youdao_translate",
            "plugin_baidu_ocr",
            "complete_plugin_command",
        ] {
            assert!(build.contains(&format!("\"{command}\",")));
            let permission = format!("\"allow-{}\"", command.replace('_', "-"));
            assert!(runtime.contains(&permission));
            assert!(!main.contains(&permission));
            assert!(!find.contains(&permission));
            assert!(!shell.contains(&permission));
            assert!(!content.contains(&permission));
            assert!(!panel.contains(&permission));
        }
        assert!(main.contains("allow-commit-plugin-window-transfer"));
        assert!(!shell.contains("commit-plugin-window-transfer"));
        assert!(!content.contains("commit-plugin-window-transfer"));
        assert!(!panel.contains("commit-plugin-window-transfer"));
        assert!(shell.contains("\"webviews\": [\"plugin-shell-*\"]"));
        for command in [
            "get_public_plugin_window_identity",
            "set_plugin_window_pinned",
            "close_plugin_window",
        ] {
            let permission = format!("allow-{}", command.replace('_', "-"));
            assert!(build.contains(&format!("\"{command}\",")));
            assert!(shell.contains(&permission));
            assert!(!main.contains(&permission));
            assert!(!runtime.contains(&permission));
            assert!(!content.contains(&permission));
            assert!(!panel.contains(&permission));
        }
        assert!(content.contains("\"webviews\": [\"plugin-content-*\"]"));
        for command in [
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
        ] {
            let permission = format!("allow-{}", command.replace('_', "-"));
            assert!(build.contains(&format!("\"{command}\",")));
            assert!(content.contains(&permission));
            assert!(!main.contains(&permission));
            assert!(!runtime.contains(&permission));
            assert!(!shell.contains(&permission));
            assert!(!panel.contains(&permission));
        }
        assert!(panel.contains("\"webviews\": [\"plugin-panel-content-*\"]"));
        for command in [
            "plugin_panel_content_ready",
            "plugin_panel_content_ack",
            "plugin_panel_host_key_ack",
            "plugin_panel_request_hide_admit",
            "plugin_panel_request_hide_admit_observed",
            "plugin_panel_request_hide_commit",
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
            "plugin_panel_focus_host_input",
            "plugin_panel_set_status",
            "plugin_panel_actions_submit",
        ] {
            let permission = format!("\"allow-{}\"", command.replace('_', "-"));
            assert!(build.contains(&format!("\"{command}\",")));
            assert!(panel.contains(&permission));
            assert!(!main.contains(&permission));
            assert!(!runtime.contains(&permission));
            assert!(!shell.contains(&permission));
            assert!(!content.contains(&permission));
            assert!(!find.contains(&permission));
        }
        let host_key_enqueue = "allow-plugin-panel-host-key-enqueue";
        assert!(main.contains(host_key_enqueue));
        assert!(!panel.contains(host_key_enqueue));
        let host_key_ack = "allow-plugin-panel-host-key-ack";
        assert!(panel.contains(host_key_ack));
        assert!(!main.contains(host_key_ack));
        let focus_ack = ["allow", "-plugin-panel-focus-host-input-ack"].concat();
        assert!(main.contains(&focus_ack));
        assert!(!runtime.contains(&focus_ack));
        assert!(!shell.contains(&focus_ack));
        assert!(!content.contains(&focus_ack));
        assert!(!panel.contains(&focus_ack));
        assert!(!find.contains(&focus_ack));
        assert!(main.contains("\"webviews\": [\"main\"]"));
        assert!(!main.contains("\"windows\":"));
        for capability in [main, runtime, shell, content, panel, find] {
            assert!(!capability.contains("\"shell:"));
        }
        assert!(runtime.contains("\"windows\": [\"plugin-runtime-*\"]"));
        assert!(!runtime.contains("\"plugin-*\""));
        assert!(!runtime.contains("plugin-shell-"));
        assert!(!runtime.contains("plugin-content-"));
        assert!(!runtime.contains("plugin-panel-content-"));
        assert!(!content.contains("plugin-panel-"));
        assert!(!panel.contains("plugin-window-"));
        assert!(!panel.contains("timer"));
    }

    #[test]
    fn launcher_image_commands_have_exact_window_capabilities() {
        let main = include_str!("../capabilities/main.json");
        let runtime = include_str!("../capabilities/plugin-runtime.json");
        let build = include_str!("../build.rs");
        for command in ["import_launcher_image", "clear_launcher_image", "get_launcher_clipboard_sequence"] {
            assert!(build.contains(&format!("\"{command}\",")));
            let permission = format!("allow-{}", command.replace('_', "-"));
            assert!(main.contains(&permission));
            assert!(!runtime.contains(&permission));
            for capability in [
                include_str!("../capabilities/find.json"),
                include_str!("../capabilities/plugin-panel-content.json"),
                include_str!("../capabilities/plugin-window-content.json"),
                include_str!("../capabilities/screenshot.json"),
            ] {
                assert!(!capability.contains(&permission));
            }
        }
        assert!(build.contains("\"plugin_baidu_ocr\","));
        assert!(runtime.contains("allow-plugin-baidu-ocr"));
        assert!(!main.contains("allow-plugin-baidu-ocr"));
    }

    #[test]
    fn plugin_panel_bounds_command_is_registered_for_main_only() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        let build = include_str!("../build.rs");
        let main = include_str!("../capabilities/main.json");
        let runtime = include_str!("../capabilities/plugin-runtime.json");
        let panel = include_str!("../capabilities/plugin-panel-content.json");

        assert_eq!(
            production
                .matches("commands::set_plugin_panel_bounds,")
                .count(),
            1
        );
        assert!(build.contains("\"set_plugin_panel_bounds\","));
        assert!(main.contains("\"allow-set-plugin-panel-bounds\""));
        assert!(!runtime.contains("allow-set-plugin-panel-bounds"));
        assert!(!panel.contains("allow-set-plugin-panel-bounds"));
    }

    #[test]
    fn production_lifecycle_wires_one_coordinator_and_exact_event_sources() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        assert_eq!(
            production
                .matches(".manage(Arc::clone(&coordinator))")
                .count(),
            1
        );
        assert_eq!(
            production
                .matches(".manage(Arc::clone(&plugin_manager))")
                .count(),
            1
        );
        for fragment in [
            "let coordinator = Arc::new(lifecycle::LifecycleCoordinator::default());",
            "let plugin_manager = Arc::new(PluginManager::new());",
            "tauri_plugin_single_instance::init(",
            "move |app, _args, _cwd|",
            "tauri_plugin_global_shortcut::Builder::new()",
            "tauri_plugin_global_shortcut::ShortcutState::Pressed",
            "shortcut_coordinator.capture_native_hotkey(*shortcut)",
            "HOTKEY_RECORDING_CURRENT_EVENT",
            "setup_production_lifecycle(",
            "&public_plugin_service,",
            "let public_plugin_service = Arc::new(public_plugins::PublicPluginService::default());",
            "let plugin_window_controller = Arc::new(plugin_window::PluginWindowController::default());",
            "let plugin_panel_controller = Arc::new(plugin_panel::PluginPanelController::default());",
            "window_transfer::MainWindowTransferCoordinator::default()",
            ".manage(Arc::clone(&plugin_window_controller))",
            ".manage(Arc::clone(&plugin_panel_controller))",
            ".manage(Arc::clone(&main_window_transfers))",
            "transfers.consume_expected_main_blur()",
            "public_plugin_service.initialize(",
            ".register_uri_scheme_protocol(\"uipilot-public-plugin\"",
            ".manage(Arc::clone(&public_plugin_service))",
            "plugin_manager.load(&app_data_dir, Version::new(0, 3, 0))?;",
            "plugin_manager.create_runtimes(app, &app_data_dir)?;",
            "lifecycle::install_session_end_hook",
            "lifecycle::install_find_position_hook",
            "tauri::tray::TrayIconBuilder::new()",
            "tauri::WindowEvent::Focused(focused)",
            "handle_focus_event_with(",
            "*focused,",
            "tauri::WindowEvent::CloseRequested",
            "tauri::RunEvent::ExitRequested",
            "tauri::RunEvent::Exit",
            "uninstall_hook_for_exit",
        ] {
            assert!(
                production.contains(fragment),
                "missing production wiring: {fragment}"
            );
        }
        assert_eq!(production.matches(".mark_setup_ready(").count(), 1);
        let hook = production
            .find("lifecycle::install_session_end_hook")
            .unwrap();
        let hwnd = production.find(".install_main_window_hwnd(").unwrap();
        let ready = production.find(".mark_setup_ready(").unwrap();
        assert!(hook < hwnd && hwnd < ready);
        assert_eq!(production.matches(".install_main_window_hwnd(").count(), 1);
        assert_eq!(
            production
                .matches("request_show(app, ShowTarget::Launcher)")
                .count(),
            1
        );
        assert!(production.contains("lifecycle::TRAY_OPEN_LAUNCHER"));
        assert!(production.contains("打开主界面"));
        assert!(production.contains("Some(lifecycle::TrayAction::Show(target))"));
        assert!(production.contains("tray_coordinator.request_tray_show(app, target)"));
        assert!(production.contains("lifecycle::TRAY_OPEN_SETTINGS"));
    }

    #[test]
    fn public_plugin_cleanup_recovery_precedes_activation() {
        let lifecycle = include_str!("lib.rs").replace("\r\n", "\n");
        let production = lifecycle
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        let settings = production
            .find("let settings = load_settings_store(&app_data_dir)?;")
            .expect("settings must load before public plugins");
        let initialize = production
            .find("public_plugin_service.initialize(")
            .expect("public plugin initialization is missing");
        assert!(settings < initialize);

        let service = include_str!("public_plugins.rs").replace("\r\n", "\n");
        let initialize_body = service
            .split("pub(crate) fn initialize(")
            .nth(1)
            .and_then(|tail| tail.split("pub(crate) fn manager(").next())
            .expect("public plugin initialize body is missing");
        let recovery = initialize_body
            .find("retry_pending_owner_cleanup(")
            .expect("owner cleanup recovery is missing");
        let manager_load = initialize_body
            .find("PublicPluginManager::load(")
            .expect("manager load is missing");
        assert!(recovery < manager_load);
    }

    #[test]
    fn process_identity_is_prepared_before_tauri_builder() {
        let main = include_str!("main.rs");
        let prepare = main
            .find("uipilot_lib::prepare_windows_identity()")
            .expect("process identity preparation is missing");
        let run = main
            .find("uipilot_lib::run()")
            .expect("application run call is missing");
        assert!(prepare < run);

        let library = include_str!("lib.rs");
        let identity = library
            .find("native_attention::prepare_process_identity()")
            .expect("native identity call is missing");
        let builder = library
            .find("let builder = tauri::Builder::default();")
            .expect("Tauri builder is missing");
        assert!(identity < builder);
    }

    #[test]
    fn delayed_plugin_messages_start_with_app_and_stop_before_native_effects() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        assert!(production.contains(
            "public_plugin_service.initialize(\n        app.handle(),\n        &app_data_dir,"
        ));
        assert!(production
            .contains("let run_public_plugin_service = Arc::clone(&public_plugin_service);"));
        let run_exit = production
            .split("tauri::RunEvent::Exit => {")
            .nth(1)
            .and_then(|tail| tail.split("_ => {}").next())
            .expect("run exit branch is missing");
        let delayed_shutdown = run_exit
            .find("run_public_plugin_service.shutdown();")
            .expect("delayed scheduler shutdown is missing");
        let native_shutdown = run_exit
            .find("_app.state::<Arc<message_center::MessageCenterService>>()")
            .expect("message center shutdown is missing");
        assert!(delayed_shutdown < native_shutdown);
    }

    #[test]
    fn main_focus_filters_spurious_blur_before_attention_and_expected_return() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        let focused_branch = production
            .split("tauri::WindowEvent::Focused(focused) => {")
            .nth(1)
            .and_then(|tail| tail.split("tauri::WindowEvent::CloseRequested").next())
            .expect("main focused branch is missing");
        let observe = focused_branch
            .find("observe_main_focus(*focused)")
            .expect("tray attention focus observation is missing");
        let consume = focused_branch
            .find("consume_expected_main_blur()")
            .expect("expected main blur handling is missing");
        let filter = focused_branch
            .find("should_ignore_main_focus_loss(")
            .expect("spurious main blur filter is missing");
        let activation = focused_branch
            .find("main_activation_blur_suppressed()")
            .expect("early blur must be checked before it can dismiss a new activation");
        let early_return = focused_branch
            .find("if expected_blur")
            .expect("expected blur early return is missing");

        assert!(
            consume < filter
                && filter < activation
                && activation < observe
                && observe < early_return
        );
    }

    #[test]
    fn main_focus_checks_webview_content_ownership_before_hide_dispatch() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let focused_branch = source
            .split("tauri::WindowEvent::Focused(focused) => {")
            .nth(1)
            .and_then(|tail| tail.split("tauri::WindowEvent::CloseRequested").next())
            .expect("main focused branch is missing");
        let expected_blur = focused_branch
            .find("consume_expected_main_blur()")
            .expect("expected main blur handling is missing");
        let panel_focus = focused_branch
            .find("consume_internal_main_blur(std::time::Instant::now())")
            .expect("webview content focus normalization is missing");
        let hide = focused_branch
            .find("commands::clear_and_hide(")
            .expect("main hide dispatch is missing");

        assert!(expected_blur < panel_focus);
        assert!(panel_focus < hide);
        assert!(!focused_branch.contains("main_content_got_focus()"));
    }

    #[test]
    fn startup_public_plugin_runtime_waits_for_main_frontend_ready() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        let commands_source = include_str!("commands.rs").replace("\r\n", "\n");
        let commands = commands_source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("commands test module marker is missing");
        let public_source = include_str!("public_plugins.rs").replace("\r\n", "\n");
        let starter = public_source
            .split("pub(crate) fn start_enabled_runtimes(")
            .nth(1)
            .and_then(|tail| tail.split("\n    pub(crate) fn ").next())
            .expect("public plugin frontend-ready starter is missing");
        let setup = production
            .split("fn setup_production_lifecycle(")
            .nth(1)
            .and_then(|tail| tail.split("pub fn run() {").next())
            .expect("production setup markers are missing");
        let load_settings = commands
            .split("pub(crate) fn load_settings(")
            .nth(1)
            .and_then(|tail| tail.split("\n#[tauri::command]").next())
            .expect("load_settings command is missing");
        let ready = load_settings
            .find("mark_frontend_ready")
            .expect("main frontend ready signal is missing");
        let start = load_settings
            .find("start_enabled_runtimes")
            .expect("public Runtime startup must follow main frontend readiness");
        let claim = starter
            .find("compare_exchange")
            .expect("public Runtime startup must be one-shot");
        let spawn = starter
            .find("tauri::async_runtime::spawn_blocking")
            .expect("public Runtime readiness must leave the command thread");
        let create = starter
            .find(".create_runtime(")
            .expect("public Runtime startup creation is missing");

        assert!(ready < start);
        assert!(claim < spawn && spawn < create);
        assert!(!setup.contains("start_enabled_runtimes"));
        assert!(!setup.contains(".create_runtime("));
    }

    #[test]
    fn background_runtime_creation_does_not_request_webview_focus() {
        for (source, constructor) in [
            (include_str!("public_plugins.rs"), "fn create_runtime("),
            (include_str!("plugins.rs"), "fn create_runtime_window("),
        ] {
            let builder = source
                .split_once(constructor)
                .and_then(|(_, body)| body.split_once("WebviewWindowBuilder::new("))
                .and_then(|(_, builder)| builder.split_once(".build()"))
                .expect("background runtime builder is missing")
                .0;
            assert!(builder.contains(".visible(false)"));
            assert!(builder.contains(".focused(false)"));
            assert!(builder.contains(".focusable(false)"));
        }
    }

    #[test]
    fn tray_show_does_not_wait_for_application_discovery() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        let tray_callback = production
            .split(".on_menu_event(")
            .nth(1)
            .and_then(|tail| tail.split(".build(app)").next())
            .expect("tray callback markers are missing");
        assert!(tray_callback.contains("tray_coordinator.request_tray_show(app, target)"));
        for forbidden in [
            "start_initial_refresh",
            "discover",
            "icon::",
            "GetImage",
            "WIC",
            ".join(",
            ".recv(",
        ] {
            assert!(
                !tray_callback.contains(forbidden),
                "tray callback waits for application discovery: {forbidden}"
            );
        }

        let setup = production
            .split("fn setup_production_lifecycle(")
            .nth(1)
            .and_then(|tail| tail.split("pub fn run() {").next())
            .expect("production setup markers are missing");
        let background_start = "let _ = apps::start_initial_refresh(Arc::clone(app_cache))?;";
        assert_eq!(setup.matches(background_start).count(), 1);
        for forbidden in [".join(", ".recv(", "apps::discover", "GetImage", "WIC"] {
            assert!(
                !setup.contains(forbidden),
                "production setup waits for application discovery: {forbidden}"
            );
        }
    }

    #[test]
    fn application_icon_module_is_covered_by_the_lint_oracle() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let expected = ["(\"apps/icon.rs\", include_str!(\"apps/", "icon.rs\"))"].concat();
        assert!(source.contains(&expected));
    }

    #[test]
    fn feature_only_lifecycle_keeps_every_production_plugin_behind_the_product_cfg() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let run = source
            .split("pub fn run() {")
            .nth(1)
            .and_then(|tail| tail.split("#[cfg(test)]\nmod tests").next())
            .expect("run source markers are missing");
        let production_marker = concat!(
            "#[cfg(any(test, not(feature = \"test-instrumentation\")))]\n",
            "    let coordinator = Arc::new(lifecycle::LifecycleCoordinator::default());",
        );
        let production_start = run
            .find(production_marker)
            .expect("production lifecycle cfg is missing");
        let common = &run[..production_start];
        for forbidden in [
            "tauri_plugin_single_instance",
            "tauri_plugin_global_shortcut",
            "tauri_plugin_autostart",
            "setup_production_lifecycle",
            "launcher://shown",
        ] {
            assert!(
                !common.contains(forbidden),
                "feature-only common builder contains {forbidden}"
            );
        }
        assert!(run.contains(concat!(
            "#[cfg(all(not(test), feature = \"test-instrumentation\"))]\n",
            "    let builder = builder.invoke_handler(tauri::generate_handler![",
            "security_probe::load_settings",
            "]);",
        )));
        assert!(run.contains(concat!(
            "#[cfg(all(not(test), feature = \"test-instrumentation\"))]\n",
            "            security_probe::setup(_app)?;",
        )));
    }

    #[test]
    fn lint_oracle_rejects_unapproved_production_suppressions() {
        for fixture in [
            ["#![", "allow(", "dead_code", ")]"].concat(),
            ["#![", "allow /*gap*/ (", "dead_code", ")]"].concat(),
            ["#![", "allow(", "unused", ")]"].concat(),
            ["#![", "allow(", "warnings", ")]"].concat(),
            ["#[", "allow(", "clippy::all", ")] enum Broad {}"].concat(),
            ["#[", "allow(", "nonstandard_style", ")] struct Broad;"].concat(),
            ["#[", "expect(", "dead_code", ")] fn expected() {}"].concat(),
            "macro_rules! linted { ($level:ident, $lint:ident, $item:item) => { #[$level($lint)] $item }; } linted!(allow, dead_code, fn unused() {});".into(),
            ["#![cfg_attr(not(test), ", "allow(", "unused_imports", "))]"].concat(),
            ["#[", "allow(", "dead_code", ")] mod nested;"].concat(),
            ["#[", "allow(", "dead_code", ")] fn unapproved() {}"].concat(),
            [
                "#[",
                "allow(",
                "dead_code",
                ")] #[doc = \"x\"] mod nested {}",
            ]
            .concat(),
            [
                "#[cfg_attr(not(test), ",
                "allow(",
                "unused_imports",
                "))] pub(crate) mod nested;",
            ]
            .concat(),
        ] {
            assert!(has_forbidden_production_lint_suppression(&fixture));
        }

        let approved_item = [
            "#[cfg_attr(all(not(test), not(feature = \"test-instrumentation\")), ",
            "allow(",
            "dead_code",
            "))] fn reserved_for_task6() {}",
        ]
        .concat();
        assert!(has_forbidden_production_lint_suppression(&approved_item));
    }

    #[test]
    fn process_authority_is_wired_only_through_the_launcher_adapter() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        let declaration = concat!(
            "#[cfg(any(test, not(feature = \"test-instrumentation\")))]\n",
            "#[allow(dead_code, reason = \"The launcher uses the single-process operations\")]\n",
            "mod process_control;"
        );

        assert_eq!(production.matches(declaration).count(), 1);
        assert_eq!(production.matches("process_control").count(), 1);
        assert_eq!(production.matches("process_launcher::list_launcher_processes").count(), 1);
        assert_eq!(production.matches("process_launcher::list_launcher_process_icons").count(), 1);
        assert_eq!(production.matches("process_launcher::stop_launcher_process").count(), 1);
        for forbidden in [
            ".manage(process_control",
            ".manage(Arc::new(process_control",
            "process_control::command",
            "process_control::build_capability",
            "process_control::register_frontend",
            "generate_handler![process_control",
        ] {
            assert!(
                !production.contains(forbidden),
                "Unexpected direct process authority wiring: {forbidden}"
            );
        }
    }

    #[test]
    fn production_modules_have_no_task6_lint_exceptions() {
        let source = include_str!("lib.rs").replace("\r\n", "\n");
        let product_cfg = "#[cfg(any(test, not(feature = \"test-instrumentation\")))]";
        for module in [
            "atomic_file",
            "apps",
            "commands",
            "model",
            "result_registry",
            "find_window",
            "settings",
            "hotkey",
            "double_tap",
            "hotkey_hook",
            "lifecycle",
            "file_index",
            "plugins",
        ] {
            assert!(
                source.contains(&format!("{product_cfg}\nmod {module};")),
                "product module has the wrong cfg: {module}"
            );
        }

        let production_root = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("test module marker is missing");
        let process_control_exception = concat!(
            "#[allow(dead_code, reason = \"The launcher uses the single-process operations\")]\n",
            "mod process_control;"
        );
        assert_eq!(
            production_root.matches(process_control_exception).count(),
            1
        );
        let production_root_without_process_control_exception =
            production_root.replacen(process_control_exception, "mod process_control;", 1);
        let process_elevation_exception = concat!(
            "#[allow(dead_code, reason = \"Task 2 supplies the private protocol boundary\")]\n",
            "mod process_elevation;"
        );
        assert_eq!(
            production_root.matches(process_elevation_exception).count(),
            1
        );
        let production_root_without_process_control_exception =
            production_root_without_process_control_exception.replacen(
                process_elevation_exception,
                "mod process_elevation;",
                1,
            );
        let allow_prefix = ["allow", "("].concat();
        assert!(!production_root_without_process_control_exception.contains(&allow_prefix));

        let commands_source = include_str!("commands.rs").replace("\r\n", "\n");
        let commands = commands_source
            .split("\n#[cfg(test)]\nmod tests")
            .next()
            .expect("commands test module marker is missing");
        let action = include_str!("apps/action.rs").replace("\r\n", "\n");
        let cache = include_str!("apps/cache.rs").replace("\r\n", "\n");
        let file_index = include_str!("file_index/mod.rs").replace("\r\n", "\n");
        let file_store = include_str!("file_index/store.rs").replace("\r\n", "\n");
        let file_windows = include_str!("file_index/windows_backend.rs").replace("\r\n", "\n");
        let file_search = include_str!("file_search/mod.rs").replace("\r\n", "\n");
        let path_auth = include_str!("file_search/windows/path_auth.rs").replace("\r\n", "\n");
        let file_windows_production = file_windows
            .split("\n#[cfg(test)]\nmod tests")
            .next()
            .expect("windows backend test module marker is missing");
        let search_files_allow = "#[allow(clippy::too_many_arguments)]";
        let search_files_command =
            format!("{search_files_allow}\n#[tauri::command]\npub(crate) async fn search_files(");
        assert_eq!(commands.matches(search_files_allow).count(), 1);
        assert!(commands.contains(&search_files_command));
        let commands_without_search_files_allow = commands.replacen(search_files_allow, "", 1);
        assert!(has_forbidden_production_lint_suppression(&format!(
            "{search_files_allow}\n#[tauri::command]\nfn near_miss() {{}}"
        )));
        assert!(has_forbidden_production_lint_suppression(&format!(
            "{commands_without_search_files_allow}\n{search_files_allow}"
        )));
        let product_sources = [
            (
                "lib.rs",
                production_root_without_process_control_exception.as_str(),
            ),
            ("atomic_file.rs", include_str!("atomic_file.rs")),
            ("commands.rs", commands_without_search_files_allow.as_str()),
            ("apps/mod.rs", include_str!("apps/mod.rs")),
            ("apps/action.rs", action.as_str()),
            ("apps/cache.rs", cache.as_str()),
            ("apps/discovery.rs", include_str!("apps/discovery.rs")),
            ("apps/icon.rs", include_str!("apps/icon.rs")),
            ("apps/rank.rs", include_str!("apps/rank.rs")),
            ("apps/shortcut.rs", include_str!("apps/shortcut.rs")),
            (
                "apps/windows_backend.rs",
                include_str!("apps/windows_backend.rs"),
            ),
            ("hotkey.rs", include_str!("hotkey.rs")),
            ("double_tap.rs", include_str!("double_tap.rs")),
            ("hotkey_hook.rs", include_str!("hotkey_hook.rs")),
            ("lifecycle.rs", include_str!("lifecycle.rs")),
            ("file_index/mod.rs", file_index.as_str()),
            ("file_index/store.rs", file_store.as_str()),
            ("file_index/windows_backend.rs", file_windows_production),
            ("file_search/mod.rs", file_search.as_str()),
            ("file_search/windows/path_auth.rs", path_auth.as_str()),
            ("model.rs", include_str!("model.rs")),
            ("result_registry.rs", include_str!("result_registry.rs")),
            ("find_window.rs", include_str!("find_window.rs")),
            (
                "webview_reload_guard.rs",
                include_str!("webview_reload_guard.rs"),
            ),
            ("settings.rs", include_str!("settings.rs")),
            ("plugins.rs", include_str!("plugins.rs")),
        ];

        for (name, product_source) in product_sources {
            assert!(
                !has_forbidden_production_lint_suppression(product_source),
                "unapproved production lint suppression is forbidden: {name}"
            );
        }

        for (name, product_source) in [
            ("file_index/mod.rs", file_index.as_str()),
            ("file_index/store.rs", file_store.as_str()),
            ("file_index/windows_backend.rs", file_windows_production),
        ] {
            for directive in ["#[allow(dead_code)]", "#[expect(dead_code)]"] {
                assert!(
                    has_forbidden_production_lint_suppression(&format!(
                        "{product_source}\n{directive}\nfn injected() {{}}"
                    )),
                    "file index lint fixture was accepted: {name} {directive}"
                );
            }
        }

        let enum_variant_allow = "#[allow(clippy::enum_variant_names)]";
        assert_eq!(
            product_sources
                .iter()
                .map(|(_, product_source)| product_source.matches(enum_variant_allow).count())
                .sum::<usize>(),
            2
        );
        assert!(commands.contains(&format!(
            "{enum_variant_allow}\npub(crate) enum ExecuteOutcome"
        )));
        assert!(action.contains(&format!(
            "{enum_variant_allow}\npub(crate) enum ApplicationActionOutcome"
        )));
    }

    #[test]
    fn host_uses_builtin_calculator_without_legacy_math_command() {
        let lib_source = include_str!("lib.rs").replace("\r\n", "\n");
        let product_lib = lib_source.split("#[cfg(test)]\nmod tests").next().unwrap();
        assert!(product_lib.contains("mod quick_evaluation;"));
        assert!(!product_lib.contains("mod calculator;"));
        let quick_evaluation_source = include_str!("quick_evaluation/mod.rs");
        assert!(quick_evaluation_source.contains("mod arithmetic;"));
        let plugin_source = include_str!("plugins.rs");
        assert!(plugin_source.contains("fn retired_plugin_id("));
        let forbidden_command = ["/", "math"].concat();
        for source in [product_lib, plugin_source] {
            assert!(!source.contains(&forbidden_command));
        }

        let legacy = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("examples")
            .join("plugins")
            .join("internal.math");
        assert!(!legacy.exists());
    }

    #[test]
    fn plugin_runtime_capability_is_narrow() {
        let capability = include_str!("../capabilities/plugin-runtime.json");
        assert!(capability.contains("\"windows\": [\"plugin-runtime-*\"]"));
        assert!(capability.contains("\"allow-plugin-api-call\""));
        assert!(capability.contains("\"allow-complete-plugin-command\""));
        assert!(capability.contains("\"core:event:allow-listen\""));
        assert!(capability.contains("\"core:event:allow-unlisten\""));
        for forbidden in [
            "\"*\"",
            "clipboard",
            "allow-search-apps",
            "allow-publish-plugin-results",
            "plugin-shell-",
            "plugin-content-",
            "main",
        ] {
            assert!(!capability.contains(forbidden));
        }
    }

    #[test]
    fn plugin_runtime_wiring_is_narrow() {
        let lib = include_str!("lib.rs").replace("\r\n", "\n");
        let plugins = include_str!("plugins.rs").replace("\r\n", "\n");
        for fragment in [
            ".register_uri_scheme_protocol(\"uipilot-plugin\",",
            "ctx.webview_label()",
            "plugin_manager.asset_response(",
            "plugin_manager.create_runtimes(app, &app_data_dir)?;",
        ] {
            assert!(lib.contains(fragment), "missing runtime wiring: {fragment}");
        }
        for fragment in [
            "WebviewWindowBuilder::new(",
            "WebviewUrl::CustomProtocol(url)",
            ".visible(false)",
            ".focusable(false)",
            ".skip_taskbar(true)",
            ".incognito(true)",
            ".data_directory(data_directory)",
            ".on_navigation(",
            ".on_new_window(|_, _| NewWindowResponse::Deny)",
            ".on_download(|_, _| false)",
            ".on_document_title_changed(",
            ".initialization_script(PLUGIN_BRIDGE)",
            "WebviewWindow::with_webview",
            "ProcessFailedEventHandler",
            "disable_runtime",
        ] {
            assert!(
                plugins.contains(fragment),
                "missing runtime builder: {fragment}"
            );
        }
        for forbidden in [
            [".visible", "(true)"].concat(),
            "NewWindowResponse::Allow".into(),
            "ShellOpen".into(),
            "open_path".into(),
            "asset://".into(),
            "file://".into(),
            "appDataDir".into(),
        ] {
            assert!(
                !plugins.contains(&forbidden),
                "forbidden plugin runtime wiring: {forbidden}"
            );
        }
    }
}

#[cfg(test)]
mod lib {
    mod tests {
        #[test]
        fn production_file_search_state_commands_and_permissions_are_exact() {
            let source = include_str!("lib.rs").replace("\r\n", "\n");
            let production = source
                .split("#[cfg(test)]\nmod tests")
                .next()
                .expect("test module marker is missing");

            assert!(!production.contains("retain_legacy_file_search_linkage"));
            assert!(!production.contains("FileIndex::search"));
            for forbidden in ["#[allow(dead_code)]", "#[expect(dead_code)]"] {
                assert!(!production.contains(forbidden));
                assert!(!include_str!("file_search/windows/path_auth.rs").contains(forbidden));
            }
            assert_eq!(
                production
                    .matches("let file_index = Arc::new(file_index::FileIndex::new(")
                    .count(),
                1
            );
            assert!(production.contains(
                "let file_index = Arc::new(file_index::FileIndex::new(\n        Arc::clone(&coordinator),\n        result_registries.find().clone(),\n    ));"
            ));
            assert_eq!(
                production
                    .matches(".manage(Arc::clone(&file_index))")
                    .count(),
                1
            );
            let runtime = production
                .find("EverythingRuntimeSupervisor::production(")
                .expect("production Everything supervisor is missing");
            assert!(production.contains("_app.path().resource_dir().ok()"));
            assert!(!production.contains("_app.path().resource_dir()?"));
            let search = production
                .find("EverythingSearchState::with_provider(")
                .expect("owned-client search provider wiring is missing");
            assert!(runtime < search);
            assert_eq!(
                production
                    .matches(".manage(Arc::clone(&everything_runtime))")
                    .count(),
                1
            );
            assert_eq!(production.matches(".manage(everything_search)").count(), 1);
            assert_eq!(
                production
                    .matches("everything_runtime.start_async();")
                    .count(),
                1
            );
            assert_eq!(
                production
                    .matches("let run_file_index = Arc::clone(&file_index);")
                    .count(),
                1
            );
            assert!(production.contains(
                "app.state::<Arc<file_index::FileIndex>>()\n        .install_main_window_hwnd(hwnd.0 as isize)"
            ));

            let run_exit = production
                .split("tauri::RunEvent::Exit => {")
                .nth(1)
                .and_then(|tail| tail.split("_ => {}").next())
                .expect("run exit branch is missing");
            assert!(run_exit.contains("run_file_index.enter_terminal();"));
            assert!(run_exit.contains("everything_runtime.shutdown();"));
            assert!(run_exit.contains("run_coordinator.uninstall_hook_for_exit();"));
            assert!(run_exit.contains("run_coordinator.observe_run_exit();"));
            assert!(
                run_exit.find("run_file_index.enter_terminal();").unwrap()
                    < run_exit
                        .find("run_coordinator.observe_run_exit();")
                        .unwrap()
            );

            let main_capability = include_str!("../capabilities/main.json");
            let find_capability = include_str!("../capabilities/find.json");
            let build = include_str!("../build.rs");
            assert!(!main_capability.contains("\"allow-search-files\""));
            assert!(find_capability.contains("\"allow-search-files\""));
            assert!(!main_capability.contains("\"allow-load-find-thumbnail\""));
            assert!(find_capability.contains("\"allow-load-find-thumbnail\""));
            assert!(main_capability.contains("\"allow-execute-result\""));
            assert!(find_capability.contains("\"allow-execute-result\""));
            assert_eq!(production.matches("commands::search_files,").count(), 1);
            assert_eq!(
                production.matches("commands::load_find_thumbnail,").count(),
                1
            );
            assert_eq!(production.matches("commands::execute_result,").count(), 1);
            for forbidden in ["refresh_files", "refresh-files"] {
                assert!(!production.contains(forbidden));
                assert!(!build.contains(forbidden));
                assert!(!main_capability.contains(forbidden));
            }
            let autogenerated = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("permissions")
                .join("autogenerated")
                .join("refresh_files.toml");
            assert!(!autogenerated.exists());
            assert!(!main_capability.contains("\"core:window:allow-start-dragging\""));
            assert!(!find_capability.contains("\"core:window:default\""));
            let probe_load_settings = ["security_probe", "::", "load_settings"].concat();
            assert_eq!(source.matches(&probe_load_settings).count(), 3);
            let probe_search_files = ["security_probe", "::", "search_files"].concat();
            assert!(!source.contains(&probe_search_files));
        }
    }
}
mod launcher_image;
mod panel_image;
