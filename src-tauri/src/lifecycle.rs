use std::{
    ffi::c_void,
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering},
        Arc, Condvar, Mutex,
    },
    time::{Duration, Instant},
};

use serde::Serialize;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalRect, PhysicalSize, WebviewWindow,
};
use tauri_plugin_autostart::ManagerExt as AutostartExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    System::Threading::GetCurrentProcessId,
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetAncestor, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId, IsChild,
            IsWindow, SetForegroundWindow, GA_ROOT, GA_ROOTOWNER, WM_ENDSESSION, WM_ENTERSIZEMOVE,
            WM_EXITSIZEMOVE, WM_NCDESTROY, WM_QUERYENDSESSION,
        },
    },
};

use crate::{
    command_hotkeys::{CommandEntry, CommandHotkeys},
    commands::clear_and_hide,
    file_index::FileIndex,
    file_search::everything_runtime::EverythingRuntimeSupervisor,
    find_window::{
        FindWindowController, FocusEffect, ForegroundWindow, ForwardFinish, NativeFocusSnapshot,
        TransferFocusResult,
    },
    hotkey::{DoubleTapModifier, HotkeyKind},
    hotkey_hook::HotkeyHook,
    message_center::MessageCenterService,
    plugin_panel::PluginPanelController,
    plugin_window::{self, PluginWindowController},
    public_plugins::PublicPluginService,
    result_registry::ResultRegistries,
    settings::{Settings, SettingsStore, SettingsUpdate, WindowPosition},
    window_transfer::{MainWindowSnapshot, MainWindowTransferCoordinator, TransferTarget},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ShowTarget {
    Launcher,
    Settings,
    Messages,
}

pub(crate) const TRAY_OPEN_LAUNCHER: &str = "uipilot.tray.open-launcher";
pub(crate) const TRAY_OPEN_SETTINGS: &str = "uipilot.tray.open-settings";
pub(crate) const TRAY_QUIT: &str = "uipilot.tray.quit";
const SESSION_SUBCLASS_ID: usize = 0x5550_494c;
const FIND_POSITION_SUBCLASS_ID: usize = 0x5550_494d;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TrayAction {
    Show(ShowTarget),
    Quit,
}

pub(crate) fn tray_action(id: &str) -> Option<TrayAction> {
    match id {
        TRAY_OPEN_LAUNCHER => Some(TrayAction::Show(ShowTarget::Launcher)),
        TRAY_OPEN_SETTINGS => Some(TrayAction::Show(ShowTarget::Settings)),
        TRAY_QUIT => Some(TrayAction::Quit),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum LifecycleNotice {
    SettingsFailed,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct LauncherShown {
    invocation_id: String,
    target: ShowTarget,
    notice: Option<LifecycleNotice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    command_entry: Option<CommandEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selection_translation: Option<crate::selection_translation::SelectionTranslation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    builtin_entry: Option<crate::settings::ManagedBuiltinFeature>,
}

#[cfg(windows)]
fn take_prepared_show(slot: &mut Option<LauncherShown>, invocation_id: &str) -> Option<LauncherShown> {
    if slot.as_ref().is_some_and(|payload| payload.invocation_id == invocation_id) {
        slot.take()
    } else {
        None
    }
}

#[cfg(all(test, windows))]
#[test]
fn only_the_latest_prepared_view_can_reveal_the_native_window() {
    let lifecycle = LifecycleCoordinator::default();
    let launcher = lifecycle.next_launcher_shown(ShowTarget::Launcher).unwrap();
    let settings = lifecycle.next_launcher_shown(ShowTarget::Settings).unwrap();
    let mut pending = Some(launcher.clone());
    pending.replace(settings.clone());
    assert!(take_prepared_show(&mut pending, &launcher.invocation_id).is_none());
    assert_eq!(take_prepared_show(&mut pending, &settings.invocation_id), Some(settings));
    assert!(pending.is_none());
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ForegroundCapture {
    show_generation: u64,
    hwnd: isize,
    pid: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ClipboardPasteTarget {
    pub(crate) show_generation: u64,
    pub(crate) hwnd: isize,
    pub(crate) pid: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ResultPasteLease {
    pub(crate) state_generation: u64,
    pub(crate) target: ClipboardPasteTarget,
}

impl From<ForegroundCapture> for ClipboardPasteTarget {
    fn from(capture: ForegroundCapture) -> Self {
        Self {
            show_generation: capture.show_generation,
            hwnd: capture.hwnd,
            pid: capture.pid,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ForegroundObservation {
    UiPilot,
    Shell,
    External { hwnd: isize, pid: u32 },
    Missing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MainForegroundOwnership {
    MainWindow,
    MainWindowFamily,
    Other,
}

#[cfg(windows)]
#[derive(Clone, Debug, Eq, PartialEq)]
struct NativeWindowTrace {
    hwnd: isize,
    root_hwnd: isize,
    root_owner_hwnd: isize,
    pid: u32,
    class_name: String,
    is_main_child: bool,
}

#[cfg(windows)]
#[derive(Clone, Debug, Eq, PartialEq)]
struct MainForegroundTrace {
    main: Option<NativeWindowTrace>,
    foreground: Option<NativeWindowTrace>,
    ownership: MainForegroundOwnership,
}

#[derive(Default, Debug)]
struct ForegroundCaptureState {
    show_generation: u64,
    capture: Option<ForegroundCapture>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LifecycleError {
    MainThreadDispatchFailed,
    WindowFailed,
    InvocationExhausted,
    SessionHookFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ShowOutcome {
    Shown,
    Ignored,
    Deferred,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ShowRequest {
    target: ShowTarget,
    command_entry: Option<CommandEntry>,
    builtin_entry: Option<(
        crate::settings::ManagedBuiltinFeature,
        crate::screenshot::hotkey::Binding,
    )>,
}

#[path = "launcher_readiness.rs"]
mod launcher_readiness;
type Readiness = launcher_readiness::LauncherReadiness<ShowRequest>;

impl Readiness {
    fn request_command(
        &mut self,
        target: ShowTarget,
        command_entry: Option<CommandEntry>,
    ) -> Option<ShowRequest> {
        let request = ShowRequest {
            target,
            command_entry,
            builtin_entry: None,
        };
        self.request_or_queue(request, false)
    }
    fn request_builtin(
        &mut self,
        feature: crate::settings::ManagedBuiltinFeature,
        binding: crate::screenshot::hotkey::Binding,
    ) -> Option<ShowRequest> {
        let request = ShowRequest {
            target: ShowTarget::Launcher,
            command_entry: None,
            builtin_entry: Some((feature, binding)),
        };
        self.request_or_queue(request, false)
    }
    #[cfg(test)]
    fn request(&mut self, target: ShowTarget) -> Option<ShowTarget> {
        self.request_command(target, None).map(|r| r.target)
    }
    #[cfg(test)]
    fn mark_setup_ready(&mut self) -> Option<ShowTarget> {
        self.setup_completed(Instant::now());
        self.take_request_if_ready().map(|r| r.target)
    }
    #[cfg(test)]
    fn mark_frontend_ready(&mut self) -> Option<ShowTarget> {
        self.accept_frontend(None);
        self.take_request_if_ready().map(|r| r.target)
    }
}

#[derive(Clone, Debug, Default)]
struct RuntimeSettings {
    registered: Vec<Shortcut>,
    installed_hook: Option<DoubleTapModifier>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SettingsSaveError {
    HotkeyConflict,
    Failed,
}

impl From<()> for SettingsSaveError {
    fn from(_: ()) -> Self {
        Self::Failed
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct HotkeyBindingChange {
    persisted: HotkeyKind,
    requested: HotkeyKind,
    autostart: bool,
}

impl RuntimeSettings {
    fn apply_hotkey_binding<R, U, IH, UH, A, C, P>(
        &mut self,
        change: HotkeyBindingChange,
        shortcut_ops: (R, U),
        hook_ops: (IH, UH),
        autostart_ops: (A, C),
        persist: P,
    ) -> Result<(), ()>
    where
        R: FnMut(Shortcut) -> Result<(), ()>,
        U: FnMut(Shortcut) -> Result<(), ()>,
        IH: FnMut(DoubleTapModifier) -> Result<(), ()>,
        UH: FnMut() -> Result<(), ()>,
        A: FnOnce() -> Result<bool, ()>,
        C: FnMut(bool) -> Result<(), ()>,
        P: FnOnce() -> Result<(), ()>,
    {
        let (mut register_shortcut, mut unregister_shortcut) = shortcut_ops;
        let (mut install_hook, mut uninstall_hook) = hook_ops;
        let (read_autostart, mut change_autostart) = autostart_ops;
        let before = self.clone();
        let mut previous_autostart = None;
        let mut changed_autostart = false;
        let result = (|| {
            match change.requested {
                HotkeyKind::DoubleTap(modifier) => {
                    if self.installed_hook != Some(modifier) {
                        if self.installed_hook.is_some() {
                            uninstall_hook()?;
                            self.installed_hook = None;
                        }
                        install_hook(modifier)?;
                        self.installed_hook = Some(modifier);
                    }
                    for shortcut in self.registered.clone() {
                        unregister_shortcut(shortcut)?;
                        self.registered.retain(|registered| *registered != shortcut);
                    }
                }
                HotkeyKind::Chord(requested) => {
                    let persisted = match change.persisted {
                        HotkeyKind::Chord(shortcut) => shortcut,
                        HotkeyKind::DoubleTap(_) => requested,
                    };
                    while self.registered.len() >= 2 && !self.registered.contains(&requested) {
                        let stale = self
                            .registered
                            .iter()
                            .copied()
                            .find(|registered| *registered != persisted)
                            .ok_or(())?;
                        unregister_shortcut(stale)?;
                        self.registered.retain(|registered| *registered != stale);
                    }
                    if !self.registered.contains(&requested) {
                        register_shortcut(requested)?;
                        self.registered.push(requested);
                    }
                    if self.installed_hook.is_some() {
                        uninstall_hook()?;
                        self.installed_hook = None;
                    }
                    for shortcut in self.registered.clone() {
                        if shortcut != requested {
                            unregister_shortcut(shortcut)?;
                            self.registered.retain(|registered| *registered != shortcut);
                        }
                    }
                }
            }

            let actual_autostart = read_autostart()?;
            previous_autostart = Some(actual_autostart);
            if actual_autostart != change.autostart {
                change_autostart(change.autostart)?;
                changed_autostart = true;
            }
            persist()
        })();

        if result.is_ok() {
            return Ok(());
        }

        if changed_autostart {
            let _ = change_autostart(previous_autostart.expect("changed autostart has old value"));
        }
        let _ = self.restore_hotkey_snapshot(
            &before,
            &mut register_shortcut,
            &mut unregister_shortcut,
            &mut install_hook,
            &mut uninstall_hook,
        );
        Err(())
    }

    fn restore_hotkey_snapshot<R, U, IH, UH>(
        &mut self,
        before: &Self,
        register_shortcut: &mut R,
        unregister_shortcut: &mut U,
        install_hook: &mut IH,
        uninstall_hook: &mut UH,
    ) -> Result<(), ()>
    where
        R: FnMut(Shortcut) -> Result<(), ()>,
        U: FnMut(Shortcut) -> Result<(), ()>,
        IH: FnMut(DoubleTapModifier) -> Result<(), ()>,
        UH: FnMut() -> Result<(), ()>,
    {
        let mut failed = false;
        for shortcut in &before.registered {
            while self.registered.len() >= 2 && !self.registered.contains(shortcut) {
                let Some(extra) = self
                    .registered
                    .iter()
                    .copied()
                    .find(|registered| !before.registered.contains(registered))
                else {
                    failed = true;
                    break;
                };
                if unregister_shortcut(extra).is_ok() {
                    self.registered.retain(|registered| *registered != extra);
                } else {
                    failed = true;
                    break;
                }
            }
            if !self.registered.contains(shortcut) {
                if register_shortcut(*shortcut).is_ok() {
                    self.registered.push(*shortcut);
                } else {
                    failed = true;
                }
            }
        }

        if self.installed_hook != before.installed_hook {
            if self.installed_hook.is_some() {
                if uninstall_hook().is_ok() {
                    self.installed_hook = None;
                } else {
                    failed = true;
                }
            }
            if self.installed_hook.is_none() {
                if let Some(modifier) = before.installed_hook {
                    if install_hook(modifier).is_ok() {
                        self.installed_hook = Some(modifier);
                    } else {
                        failed = true;
                    }
                }
            }
        }

        let previous_restored = before
            .registered
            .iter()
            .all(|shortcut| self.registered.contains(shortcut))
            && self.installed_hook == before.installed_hook;
        for shortcut in self.registered.clone() {
            if !before.registered.contains(&shortcut) {
                if unregister_shortcut(shortcut).is_ok() {
                    self.registered.retain(|registered| *registered != shortcut);
                } else {
                    failed = true;
                }
            }
        }

        if !failed && self.registered.len() == before.registered.len() && previous_restored {
            self.registered = before.registered.clone();
            Ok(())
        } else {
            Err(())
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ExitState {
    Running,
    Cleaning,
    Clean,
    SystemEnding,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub(crate) enum FileIndexPhase {
    Running = 0,
    Cleaning = 1,
    Terminal = 2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CleanOwner {
    Tray,
    Update,
    System,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CleanResult {
    Succeeded,
    Failed,
    TimedOut,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CleanAttempt {
    Idle,
    Waiting {
        owner: CleanOwner,
        deadline: Instant,
    },
    Calling {
        owner: CleanOwner,
        deadline: Instant,
    },
    Finished(CleanResult),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CleanDecision {
    Wait { deadline: Instant },
    CallMarker,
    Exit,
    ReturnRunning,
    ObserveOnly,
}

struct TrayCleanStart {
    decision: CleanDecision,
    attempt_epoch: u64,
    attempt_overflowed: bool,
    deadline: Instant,
}

#[derive(Debug)]
struct ExitGate {
    state: ExitState,
    in_flight_critical: usize,
    clean_attempt: CleanAttempt,
}

impl Default for ExitGate {
    fn default() -> Self {
        Self {
            state: ExitState::Running,
            in_flight_critical: 0,
            clean_attempt: CleanAttempt::Idle,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReservationError {
    NotRunning,
    Overflow,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct NativeHotkeyEvent {
    pub(crate) shortcut: Shortcut,
    epoch: u64,
    screenshot_epoch: u64,
    selection_target: Result<
        crate::selection_capture::CaptureTarget,
        crate::selection_capture::SelectionCaptureError,
    >,
}

pub(crate) struct HotkeyOperationGuard<'a> {
    _guard: std::sync::MutexGuard<'a, ()>,
    epoch: &'a AtomicU64,
}
impl Drop for HotkeyOperationGuard<'_> {
    fn drop(&mut self) {
        self.epoch.fetch_add(1, Ordering::Release);
    }
}

#[derive(Debug)]
pub(crate) struct LifecycleCoordinator {
    screenshot_display: Arc<crate::screenshot::display_gate::DisplayGate>,
    next_invocation: AtomicU64,
    lifecycle_phase: AtomicU8,
    lifecycle_attempt_epoch: AtomicU64,
    window_move_active: AtomicBool,
    settings_pinned: AtomicBool,
    transient_focus_suppressions: AtomicUsize,
    main_activation_focus: launcher_readiness::MainActivationFocus,
    #[cfg(windows)]
    prepared_main_show: Mutex<Option<LauncherShown>>,
    readiness: Mutex<Readiness>,
    exit_gate: Mutex<ExitGate>,
    critical_changed: Condvar,
    pending_notice: Mutex<Option<LifecycleNotice>>,
    runtime_settings: Mutex<RuntimeSettings>,
    hotkey_operation: Mutex<()>,
    hotkey_event_epoch: AtomicU64,
    pub(crate) command_hotkeys: CommandHotkeys,
    pub(crate) selection_hotkeys: CommandHotkeys,
    pub(crate) selection_cancel: Mutex<Arc<AtomicBool>>,
    pub(crate) screenshot_hotkeys: crate::screenshot::hotkey::ScreenshotHotkeys,
    quicklinks_hotkeys: crate::screenshot::hotkey::ScreenshotHotkeys,
    web_search_hotkeys: crate::screenshot::hotkey::ScreenshotHotkeys,
    hotkey_recording: AtomicBool,
    hotkey_hook: Mutex<Option<HotkeyHook>>,
    foreground_capture: Mutex<ForegroundCaptureState>,
}

impl Default for LifecycleCoordinator {
    fn default() -> Self {
        Self {
            screenshot_display: Arc::default(),
            next_invocation: AtomicU64::new(0),
            lifecycle_phase: AtomicU8::new(FileIndexPhase::Running as u8),
            lifecycle_attempt_epoch: AtomicU64::new(0),
            window_move_active: AtomicBool::new(false),
            settings_pinned: AtomicBool::new(false),
            transient_focus_suppressions: AtomicUsize::new(0),
            main_activation_focus: Default::default(),
            #[cfg(windows)]
            prepared_main_show: Mutex::default(),
            readiness: Mutex::new(Readiness::default()),
            exit_gate: Mutex::new(ExitGate::default()),
            critical_changed: Condvar::new(),
            pending_notice: Mutex::new(None),
            runtime_settings: Mutex::new(RuntimeSettings::default()),
            hotkey_operation: Mutex::new(()),
            hotkey_event_epoch: AtomicU64::new(0),
            command_hotkeys: CommandHotkeys::default(),
            selection_hotkeys: CommandHotkeys::default(),
            selection_cancel: Mutex::new(Arc::new(AtomicBool::new(false))),
            screenshot_hotkeys: crate::screenshot::hotkey::ScreenshotHotkeys::default(),
            quicklinks_hotkeys: crate::screenshot::hotkey::ScreenshotHotkeys::default(),
            web_search_hotkeys: crate::screenshot::hotkey::ScreenshotHotkeys::default(),
            hotkey_recording: AtomicBool::new(false),
            hotkey_hook: Mutex::new(None),
            foreground_capture: Mutex::new(ForegroundCaptureState::default()),
        }
    }
}

fn position_fits_work_area(
    position: WindowPosition,
    window_size: PhysicalSize<u32>,
    work_area: PhysicalRect<i32, u32>,
) -> bool {
    let left = i64::from(position.x);
    let top = i64::from(position.y);
    let right = left + i64::from(window_size.width);
    let bottom = top + i64::from(window_size.height);
    let area_left = i64::from(work_area.position.x);
    let area_top = i64::from(work_area.position.y);
    let area_right = area_left + i64::from(work_area.size.width);
    let area_bottom = area_top + i64::from(work_area.size.height);
    left >= area_left && top >= area_top && right <= area_right && bottom <= area_bottom
}

fn centered_position(
    window_size: PhysicalSize<u32>,
    work_area: PhysicalRect<i32, u32>,
) -> Option<WindowPosition> {
    let x_offset = work_area.size.width.checked_sub(window_size.width)? / 2;
    let y_offset = work_area.size.height.checked_sub(window_size.height)? / 2;
    Some(WindowPosition {
        x: i32::try_from(i64::from(work_area.position.x) + i64::from(x_offset)).ok()?,
        y: i32::try_from(i64::from(work_area.position.y) + i64::from(y_offset)).ok()?,
    })
}

pub(crate) fn place_main_window(
    window: &WebviewWindow,
    saved: Option<WindowPosition>,
) -> Result<(), ()> {
    let window_size = match window.outer_size() {
        Ok(size) => size,
        Err(_) => return window.center().map_err(|_| ()),
    };
    if let Some(saved) = saved {
        if window.available_monitors().is_ok_and(|monitors| {
            monitors
                .iter()
                .any(|monitor| position_fits_work_area(saved, window_size, *monitor.work_area()))
        }) && window
            .set_position(PhysicalPosition::new(saved.x, saved.y))
            .is_ok()
        {
            return Ok(());
        }
    }
    if let Ok(Some(primary)) = window.primary_monitor() {
        if let Some(position) = centered_position(window_size, *primary.work_area()) {
            if window
                .set_position(PhysicalPosition::new(position.x, position.y))
                .is_ok()
            {
                return Ok(());
            }
        }
    }
    window.center().map_err(|_| ())
}

fn restore_main_window_geometry(window: &WebviewWindow) -> Result<(), ()> {
    let config = window.app_handle().config();
    let configured = config
        .app
        .windows
        .iter()
        .find(|entry| entry.label == "main")
        .ok_or(())?;
    let monitor = window.current_monitor().map_err(|_| ())?.ok_or(())?;
    // Read native DPI: a remote reconnect may leave the toolkit's cached scale stale.
    #[cfg(windows)]
    let scale = {
        let dpi =
            unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(window.hwnd().map_err(|_| ())?) };
        if dpi == 0 {
            return Err(());
        }
        f64::from(dpi) / 96.0
    };
    #[cfg(not(windows))]
    let scale = window.scale_factor().map_err(|_| ())?;
    let inner = window.inner_size().map_err(|_| ())?;
    let outer = window.outer_size().map_err(|_| ())?;
    let area = *monitor.work_area();
    let (width, height) = crate::window_geometry::main_client_size(
        (configured.width, configured.height),
        scale,
        (area.size.width, area.size.height),
        (
            outer.width.saturating_sub(inner.width),
            outer.height.saturating_sub(inner.height),
        ),
    )
    .ok_or(())?;
    let target = PhysicalSize::new(width, height);
    if inner != target {
        window.set_size(target).map_err(|_| ())?;
    }
    // Keep the enlarged window on the current display without changing normal placement.
    let outer = window.outer_size().map_err(|_| ())?;
    let position = window.outer_position().map_err(|_| ())?;
    let saved = WindowPosition {
        x: position.x,
        y: position.y,
    };
    if !position_fits_work_area(saved, outer, area) {
        if let Some(position) = centered_position(outer, area) {
            window
                .set_position(PhysicalPosition::new(position.x, position.y))
                .map_err(|_| ())?;
        }
    }
    Ok(())
}

pub(crate) fn schedule_main_window_geometry_restore(window: &WebviewWindow) {
    let window = window.clone();
    // Queue from a worker so this runs after WM_DPICHANGED's own final resize.
    tauri::async_runtime::spawn(async move {
        let target = window.clone();
        let _ = window.run_on_main_thread(move || {
            if restore_main_window_geometry(&target).is_err() {
                eprintln!("UiPilot: main window DPI resize deferred until next activation");
            }
        });
    });
}

struct ShowMainClosures<'a> {
    place_window: &'a mut dyn FnMut() -> Result<(), ()>,
    always_on_top: &'a mut dyn FnMut() -> Result<(), ()>,
    show: &'a mut dyn FnMut() -> Result<(), ()>,
    focus: &'a mut dyn FnMut() -> Result<(), ()>,
    registry_on_show: &'a mut dyn FnMut(String),
    emit: &'a mut dyn FnMut(&LauncherShown) -> Result<(), ()>,
    clear_and_hide: &'a mut dyn FnMut(),
}

type MainThreadOperation = Box<dyn FnOnce() + Send>;

fn dispatch_and_wait<D, O>(dispatch: D, operation: O) -> Result<(), ()>
where
    D: FnOnce(MainThreadOperation) -> Result<(), ()>,
    O: FnOnce() -> Result<(), ()> + Send + 'static,
{
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    dispatch(Box::new(move || {
        let _ = sender.send(operation());
    }))?;
    receiver.recv().map_err(|_| ())?
}

fn uninstall_slot_with<T, U>(slot: &Mutex<Option<T>>, uninstall: U) -> Result<(), ()>
where
    U: FnOnce(T) -> Result<(), T>,
{
    let mut slot = slot.lock().map_err(|_| ())?;
    let Some(installed) = slot.take() else {
        return Ok(());
    };
    match uninstall(installed) {
        Ok(()) => Ok(()),
        Err(installed) => {
            *slot = Some(installed);
            Err(())
        }
    }
}

#[derive(Debug)]
pub(crate) struct CriticalReservation {
    coordinator: Arc<LifecycleCoordinator>,
    released: bool,
}

#[derive(Debug)]
pub(crate) struct TransientFocusSuppression {
    coordinator: Arc<LifecycleCoordinator>,
}

impl Drop for TransientFocusSuppression {
    fn drop(&mut self) {
        let previous = self
            .coordinator
            .transient_focus_suppressions
            .fetch_sub(1, Ordering::AcqRel);
        assert!(previous > 0, "transient focus suppression count underflow");
    }
}

impl Drop for CriticalReservation {
    fn drop(&mut self) {
        if self.released {
            return;
        }

        {
            let mut gate = self
                .coordinator
                .exit_gate
                .lock()
                .expect("exit gate lock poisoned");
            gate.in_flight_critical = gate
                .in_flight_critical
                .checked_sub(1)
                .expect("critical reservation count underflow");
        }
        self.released = true;
        self.coordinator.critical_changed.notify_all();
    }
}

fn observe_foreground_window() -> ForegroundObservation {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return ForegroundObservation::Missing;
    }
    let mut pid = 0;
    if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) } == 0 || pid == 0 {
        return ForegroundObservation::Missing;
    }
    if pid == unsafe { GetCurrentProcessId() } {
        return ForegroundObservation::UiPilot;
    }
    let class_name = window_class_name(hwnd);
    if matches!(
        class_name.as_str(),
        "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
    ) {
        ForegroundObservation::Shell
    } else {
        ForegroundObservation::External {
            hwnd: hwnd.0 as isize,
            pid,
        }
    }
}

#[cfg(windows)]
fn window_class_name(hwnd: HWND) -> String {
    let mut class_name = [0_u16; 128];
    let length = unsafe { GetClassNameW(hwnd, &mut class_name) };
    usize::try_from(length)
        .ok()
        .and_then(|length| String::from_utf16(&class_name[..length]).ok())
        .unwrap_or_default()
}

fn classify_main_foreground_ownership(
    main_hwnd: isize,
    foreground_hwnd: isize,
    foreground_root_hwnd: isize,
    foreground_root_owner_hwnd: isize,
    foreground_is_main_child: bool,
) -> MainForegroundOwnership {
    if main_hwnd == 0 || foreground_hwnd == 0 {
        return MainForegroundOwnership::Other;
    }
    if foreground_hwnd == main_hwnd {
        return MainForegroundOwnership::MainWindow;
    }
    if foreground_is_main_child
        || foreground_root_hwnd == main_hwnd
        || foreground_root_owner_hwnd == main_hwnd
    {
        return MainForegroundOwnership::MainWindowFamily;
    }
    MainForegroundOwnership::Other
}

#[cfg(windows)]
fn hwnd_value(hwnd: HWND) -> isize {
    hwnd.0 as isize
}

#[cfg(windows)]
fn observe_native_window_trace(hwnd: HWND, main_hwnd: HWND) -> Option<NativeWindowTrace> {
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0;
    if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) } == 0 || pid == 0 {
        return None;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    let root_owner = unsafe { GetAncestor(hwnd, GA_ROOTOWNER) };
    Some(NativeWindowTrace {
        hwnd: hwnd_value(hwnd),
        root_hwnd: hwnd_value(root),
        root_owner_hwnd: hwnd_value(root_owner),
        pid,
        class_name: window_class_name(hwnd),
        is_main_child: hwnd != main_hwnd && unsafe { IsChild(main_hwnd, hwnd).as_bool() },
    })
}

#[cfg(windows)]
fn observe_main_foreground_trace(app: &AppHandle) -> MainForegroundTrace {
    let Some(main) = app.get_webview_window("main") else {
        return MainForegroundTrace {
            main: None,
            foreground: None,
            ownership: MainForegroundOwnership::Other,
        };
    };
    let Ok(main_hwnd) = main.hwnd() else {
        return MainForegroundTrace {
            main: None,
            foreground: None,
            ownership: MainForegroundOwnership::Other,
        };
    };
    let foreground_hwnd = unsafe { GetForegroundWindow() };
    let main = observe_native_window_trace(main_hwnd, main_hwnd);
    let foreground = observe_native_window_trace(foreground_hwnd, main_hwnd);
    let ownership = foreground
        .as_ref()
        .map(|window| {
            classify_main_foreground_ownership(
                hwnd_value(main_hwnd),
                window.hwnd,
                window.root_hwnd,
                window.root_owner_hwnd,
                window.is_main_child,
            )
        })
        .unwrap_or(MainForegroundOwnership::Other);
    MainForegroundTrace {
        main,
        foreground,
        ownership,
    }
}

#[cfg(windows)]
fn format_hwnd(value: isize) -> String {
    if value == 0 {
        "0x0".into()
    } else {
        format!("0x{:x}", value as usize)
    }
}

#[cfg(windows)]
fn format_window_trace(prefix: &str, trace: Option<&NativeWindowTrace>) -> String {
    let Some(trace) = trace else {
        return format!("{prefix}=missing");
    };
    format!(
        "{prefix}={{hwnd={},root={},rootOwner={},pid={},class={:?},isMainChild={}}}",
        format_hwnd(trace.hwnd),
        format_hwnd(trace.root_hwnd),
        format_hwnd(trace.root_owner_hwnd),
        trace.pid,
        trace.class_name,
        trace.is_main_child
    )
}

#[cfg(windows)]
pub(crate) fn main_foreground_trace_summary(app: &AppHandle) -> String {
    let trace = observe_main_foreground_trace(app);
    format!(
        "foregroundOwnership={:?} {} {}",
        trace.ownership,
        format_window_trace("main", trace.main.as_ref()),
        format_window_trace("foreground", trace.foreground.as_ref())
    )
}

fn restore_capture_matches(
    capture: ForegroundCapture,
    is_window: bool,
    observed_pid: u32,
    current_pid: u32,
) -> bool {
    is_window && observed_pid == capture.pid && observed_pid != current_pid
}

fn restore_foreground_capture(capture: ForegroundCapture) -> bool {
    let hwnd = HWND(capture.hwnd as *mut c_void);
    let is_window = unsafe { IsWindow(Some(hwnd)).as_bool() };
    let mut observed_pid = 0;
    if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut observed_pid)) } == 0 {
        return false;
    }
    if !restore_capture_matches(capture, is_window, observed_pid, unsafe {
        GetCurrentProcessId()
    }) {
        return false;
    }
    unsafe { SetForegroundWindow(hwnd).as_bool() }
}

fn clipboard_paste_target_matches(
    target: ClipboardPasteTarget,
    observation: ForegroundObservation,
) -> bool {
    matches!(
        observation,
        ForegroundObservation::External { hwnd, pid }
            if hwnd == target.hwnd && pid == target.pid
    )
}

fn validate_clipboard_paste_target(target: ClipboardPasteTarget) -> bool {
    let hwnd = HWND(target.hwnd as *mut c_void);
    let is_window = unsafe { IsWindow(Some(hwnd)).as_bool() };
    let mut observed_pid = 0;
    if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut observed_pid)) } == 0 {
        return false;
    }
    restore_capture_matches(
        ForegroundCapture {
            show_generation: target.show_generation,
            hwnd: target.hwnd,
            pid: target.pid,
        },
        is_window,
        observed_pid,
        unsafe { GetCurrentProcessId() },
    )
}

impl LifecycleCoordinator {
    fn capture_foreground_for_show_with(
        &self,
        window_was_visible: bool,
        observation: ForegroundObservation,
    ) {
        let Ok(mut state) = self.foreground_capture.lock() else {
            return;
        };
        let Some(show_generation) = state.show_generation.checked_add(1) else {
            state.capture = None;
            return;
        };
        state.show_generation = show_generation;
        match observation {
            ForegroundObservation::External { hwnd, pid } => {
                state.capture = Some(ForegroundCapture {
                    show_generation,
                    hwnd,
                    pid,
                });
            }
            ForegroundObservation::UiPilot if window_was_visible => {}
            ForegroundObservation::UiPilot
            | ForegroundObservation::Shell
            | ForegroundObservation::Missing => state.capture = None,
        }
    }

    fn capture_foreground_for_show(&self, window_was_visible: bool) {
        self.capture_foreground_for_show_with(window_was_visible, observe_foreground_window());
    }

    pub(crate) fn restore_foreground_after_explicit_return(&self) {
        let capture = self
            .foreground_capture
            .lock()
            .ok()
            .and_then(|mut state| state.capture.take());
        if let Some(capture) = capture {
            let _ = restore_foreground_capture(capture);
        }
    }

    fn result_paste_lease_unvalidated(&self) -> Option<ResultPasteLease> {
        let state = self.foreground_capture.lock().ok()?;
        Some(ResultPasteLease {
            state_generation: state.show_generation,
            target: state.capture?.into(),
        })
    }
    pub(crate) fn result_paste_lease(&self) -> Option<ResultPasteLease> {
        let lease = self.result_paste_lease_unvalidated()?;
        validate_clipboard_paste_target(lease.target).then_some(lease)
    }
    pub(crate) fn result_paste_lease_current(&self, lease: ResultPasteLease) -> bool {
        self.result_paste_lease_unvalidated() == Some(lease)
    }
    pub(crate) fn result_paste_generation_current(&self, lease: ResultPasteLease) -> bool {
        self.foreground_capture
            .lock()
            .is_ok_and(|s| s.show_generation == lease.state_generation)
    }
    pub(crate) fn clipboard_paste_target_for_explicit_return(
        &self,
    ) -> Option<ClipboardPasteTarget> {
        let target = self
            .foreground_capture
            .lock()
            .ok()
            .and_then(|state| state.capture)
            .map(ClipboardPasteTarget::from)?;
        validate_clipboard_paste_target(target).then_some(target)
    }

    pub(crate) fn clipboard_paste_target_is_foreground(
        &self,
        target: ClipboardPasteTarget,
    ) -> bool {
        clipboard_paste_target_matches(target, observe_foreground_window())
    }

    #[cfg(test)]
    fn foreground_capture_for_test(&self) -> Option<ForegroundCapture> {
        self.foreground_capture
            .lock()
            .ok()
            .and_then(|state| state.capture)
    }

    pub(crate) fn suppress_transient_focus_loss(
        self: &Arc<Self>,
    ) -> Result<TransientFocusSuppression, ReservationError> {
        self.transient_focus_suppressions
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                count.checked_add(1)
            })
            .map_err(|_| ReservationError::Overflow)?;
        Ok(TransientFocusSuppression {
            coordinator: Arc::clone(self),
        })
    }

    pub(crate) fn transient_focus_loss_suppressed(&self) -> bool {
        self.transient_focus_suppressions.load(Ordering::Acquire) > 0
    }

    pub(crate) fn observe_main_activation_focus(&self, owns_foreground: bool) {
        self.main_activation_focus
            .observe_foreground(owns_foreground);
    }

    pub(crate) fn main_activation_blur_suppressed(&self) -> bool {
        cfg!(windows)
            && (self.transient_focus_loss_suppressed()
                || !self.main_activation_focus.was_foreground())
    }

    pub(crate) fn file_index_phase(&self) -> FileIndexPhase {
        match self.lifecycle_phase.load(Ordering::Acquire) {
            0 => FileIndexPhase::Running,
            1 => FileIndexPhase::Cleaning,
            _ => FileIndexPhase::Terminal,
        }
    }

    pub(crate) fn file_index_attempt_epoch(&self) -> u64 {
        self.lifecycle_attempt_epoch.load(Ordering::Acquire)
    }

    fn store_file_index_phase(&self, phase: FileIndexPhase) {
        self.lifecycle_phase.store(phase as u8, Ordering::Release);
    }

    #[cfg(test)]
    pub(crate) fn set_file_index_mirror_for_test(&self, phase: FileIndexPhase, attempt_epoch: u64) {
        self.lifecycle_attempt_epoch
            .store(attempt_epoch, Ordering::Release);
        self.store_file_index_phase(phase);
    }

    pub(crate) fn lock_hotkey_operation(&self) -> Result<HotkeyOperationGuard<'_>, ()> {
        let guard = self.hotkey_operation.lock().map_err(|_| ())?;
        self.hotkey_event_epoch
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |value| {
                value.checked_add(2).map(|_| value + 1)
            })
            .map_err(|_| ())?;
        Ok(HotkeyOperationGuard {
            _guard: guard,
            epoch: &self.hotkey_event_epoch,
        })
    }

    pub(crate) fn set_hotkey_recording(&self, recording: bool) -> Result<(), ()> {
        let _operation = self.lock_hotkey_operation()?;
        self.hotkey_recording.store(recording, Ordering::Release);
        Ok(())
    }

    pub(crate) fn suppress_screenshot_display(
        &self,
    ) -> Option<crate::screenshot::display_gate::DisplayLease> {
        let lease = self.screenshot_display.acquire()?;
        // Queued readiness work predating selection must not reopen an old command later.
        self.readiness.lock().ok()?.cancel_pending();
        Some(lease)
    }

    // Called under the plugin's own shortcut mutex: copy atomics and a lock-free native foreground identity; never take a host lock.
    pub(crate) fn capture_native_hotkey(&self, shortcut: Shortcut) -> Option<NativeHotkeyEvent> {
        let screenshot_epoch = self.screenshot_display.ticket()?;
        let epoch = self.hotkey_event_epoch.load(Ordering::Acquire);
        (epoch % 2 == 0).then_some(NativeHotkeyEvent {
            shortcut,
            epoch,
            screenshot_epoch,
            selection_target: crate::selection_capture::capture_target(),
        })
    }

    fn lock_native_hotkey_event(
        &self,
        event: &NativeHotkeyEvent,
    ) -> Option<std::sync::MutexGuard<'_, ()>> {
        let guard = self.hotkey_operation.lock().ok()?;
        (event.epoch % 2 == 0
            && self.hotkey_event_epoch.load(Ordering::Acquire) == event.epoch
            && self.screenshot_display.accepts(event.screenshot_epoch))
        .then_some(guard)
    }

    pub(crate) fn dispatch_queued_native_hotkey(
        self: &Arc<Self>,
        app: &AppHandle,
        event: NativeHotkeyEvent,
    ) {
        let Some(_operation) = self.lock_native_hotkey_event(&event) else {
            return;
        };
        if self.observe_exit() != ExitState::Running {
            return;
        }
        self.dispatch_native_hotkey(app, &event.shortcut, event.selection_target);
    }

    pub(crate) fn with_launcher_hotkey_save<S, P>(
        &self,
        kind: HotkeyKind,
        snapshot: S,
        apply: P,
    ) -> Result<(), SettingsSaveError>
    where
        S: FnOnce() -> Settings,
        P: FnOnce(Settings, HotkeyKind) -> Result<(), ()>,
    {
        let _operation = self.lock_hotkey_operation()?;
        let persisted = snapshot();
        if crate::command_hotkeys::launcher_conflicts(&persisted, &kind.canonical()) {
            return Err(SettingsSaveError::HotkeyConflict);
        }
        apply(persisted, kind).map_err(SettingsSaveError::from)
    }

    pub(crate) fn save_settings_transaction(
        self: &Arc<Self>,
        app: &AppHandle,
        settings: &SettingsStore,
        kind: HotkeyKind,
        update: SettingsUpdate,
    ) -> Result<(), SettingsSaveError> {
        self.with_launcher_hotkey_save(
            kind,
            || settings.snapshot(),
            |persisted, kind| {
                let persisted_kind = HotkeyKind::parse(&persisted.hotkey).map_err(|_| ())?;
                self.apply_production_hotkey_transaction(
                    app,
                    HotkeyBindingChange {
                        persisted: persisted_kind,
                        requested: kind,
                        autostart: update.autostart,
                    },
                    || settings.update_user_settings(update).map_err(|_| ()),
                )
            },
        )
    }

    pub(crate) fn save_hotkey_transaction(
        self: &Arc<Self>,
        app: &AppHandle,
        settings: &SettingsStore,
        kind: HotkeyKind,
        hotkey: String,
    ) -> Result<(), SettingsSaveError> {
        self.with_launcher_hotkey_save(
            kind,
            || settings.snapshot(),
            |persisted, kind| {
                let persisted_kind = HotkeyKind::parse(&persisted.hotkey).map_err(|_| ())?;
                self.apply_production_hotkey_transaction(
                    app,
                    HotkeyBindingChange {
                        persisted: persisted_kind,
                        requested: kind,
                        autostart: persisted.autostart,
                    },
                    || settings.update_hotkey(hotkey).map_err(|_| ()),
                )
            },
        )
    }

    fn apply_production_hotkey_transaction<P>(
        self: &Arc<Self>,
        app: &AppHandle,
        change: HotkeyBindingChange,
        persist: P,
    ) -> Result<(), ()>
    where
        P: FnOnce() -> Result<(), ()>,
    {
        let global_shortcut = app.global_shortcut();
        let autostart = app.autolaunch();
        let install_coordinator = Arc::clone(self);
        let uninstall_coordinator = Arc::clone(self);
        let install_app = app.clone();
        let uninstall_app = app.clone();
        self.apply_hotkey_settings_transaction(
            change,
            (
                |shortcut| global_shortcut.register(shortcut).map_err(|_| ()),
                |shortcut| global_shortcut.unregister(shortcut).map_err(|_| ()),
            ),
            (
                move |modifier| {
                    install_coordinator.install_production_hook_on_main(&install_app, modifier)
                },
                move || uninstall_coordinator.uninstall_production_hook_on_main(&uninstall_app),
            ),
            (
                || autostart.is_enabled().map_err(|_| ()),
                |enabled| {
                    if enabled {
                        autostart.enable()
                    } else {
                        autostart.disable()
                    }
                    .map_err(|_| ())
                },
            ),
            persist,
        )
    }

    fn install_production_hook_on_main(
        self: &Arc<Self>,
        app: &AppHandle,
        modifier: DoubleTapModifier,
    ) -> Result<(), ()> {
        let dispatcher = app.clone();
        let app = app.clone();
        let coordinator = Arc::clone(self);
        dispatch_and_wait(
            move |operation| dispatcher.run_on_main_thread(operation).map_err(|_| ()),
            move || coordinator.install_production_hook(&app, &coordinator, modifier),
        )
    }

    fn uninstall_production_hook_on_main(self: &Arc<Self>, app: &AppHandle) -> Result<(), ()> {
        let dispatcher = app.clone();
        let coordinator = Arc::clone(self);
        dispatch_and_wait(
            move |operation| dispatcher.run_on_main_thread(operation).map_err(|_| ()),
            move || coordinator.uninstall_production_hook(),
        )
    }

    fn install_production_hook(
        &self,
        app: &AppHandle,
        coordinator: &Arc<LifecycleCoordinator>,
        modifier: DoubleTapModifier,
    ) -> Result<(), ()> {
        self.uninstall_production_hook()?;
        let app_for_callback = app.clone();
        let coordinator = Arc::clone(coordinator);
        let on_match = Arc::new(move || {
            let main_foreground = main_window_owns_native_foreground(&app_for_callback);
            let dispatch = should_dispatch_hotkey_show(main_foreground);
            if dispatch {
                let _ = coordinator.request_show(&app_for_callback, ShowTarget::Launcher);
            } else {
                let _ = app_for_callback.emit_to("main", crate::HOTKEY_RECORDING_CURRENT_EVENT, ());
            }
        });
        let hook = HotkeyHook::install(app, modifier, on_match)?;
        *self.hotkey_hook.lock().map_err(|_| ())? = Some(hook);
        Ok(())
    }

    fn uninstall_production_hook(&self) -> Result<(), ()> {
        uninstall_slot_with(&self.hotkey_hook, HotkeyHook::uninstall)
    }

    pub(crate) fn builtin_hotkeys(
        &self,
        feature: crate::settings::ManagedBuiltinFeature,
    ) -> &crate::screenshot::hotkey::ScreenshotHotkeys {
        use crate::settings::ManagedBuiltinFeature as F;
        match feature {
            F::Screenshot => &self.screenshot_hotkeys,
            F::Quicklinks => &self.quicklinks_hotkeys,
            F::WebSearch => &self.web_search_hotkeys,
        }
    }

    fn builtin_entry_current(
        &self,
        app: &AppHandle,
        feature: crate::settings::ManagedBuiltinFeature,
        binding: crate::screenshot::hotkey::Binding,
    ) -> bool {
        let saved = app.state::<SettingsStore>().snapshot();
        !self.hotkey_recording.load(Ordering::Acquire)
            && saved.builtin_feature_enabled(feature)
            && saved
                .builtin_hotkey(feature)
                .and_then(|s| crate::hotkey::command_chord(s).ok())
                == Some(binding.shortcut)
            && self
                .builtin_hotkeys(feature)
                .candidate(binding.shortcut.id())
                == Some(binding)
    }

    pub(crate) fn unregister_command_hotkeys_for_exit(&self, app: &AppHandle) {
        // Exit must never wait behind a worker that needs the main thread.
        let Ok(_operation) = self.hotkey_operation.try_lock() else {
            return;
        };
        self.cancel_selection_capture();
        for binding in self
            .command_hotkeys
            .entries()
            .into_iter()
            .chain(self.selection_hotkeys.entries())
        {
            let _ = app.global_shortcut().unregister(binding.shortcut);
        }
        for feature in crate::settings::ManagedBuiltinFeature::ALL {
            for shortcut in self.builtin_hotkeys(feature).registrations() {
                let _ = app.global_shortcut().unregister(shortcut);
            }
        }
    }

    pub(crate) fn uninstall_hook_for_exit(&self) {
        let _ = self.uninstall_production_hook();
    }

    fn apply_hotkey_settings_transaction<R, U, IH, UH, A, C, P>(
        &self,
        change: HotkeyBindingChange,
        shortcut_ops: (R, U),
        hook_ops: (IH, UH),
        autostart_ops: (A, C),
        persist: P,
    ) -> Result<(), ()>
    where
        R: FnMut(Shortcut) -> Result<(), ()>,
        U: FnMut(Shortcut) -> Result<(), ()>,
        IH: FnMut(DoubleTapModifier) -> Result<(), ()>,
        UH: FnMut() -> Result<(), ()>,
        A: FnOnce() -> Result<bool, ()>,
        C: FnMut(bool) -> Result<(), ()>,
        P: FnOnce() -> Result<(), ()>,
    {
        let mut runtime = self
            .runtime_settings
            .lock()
            .expect("runtime settings lock poisoned");
        runtime.apply_hotkey_binding(change, shortcut_ops, hook_ops, autostart_ops, persist)
    }

    pub(crate) fn reconcile_runtime_settings(
        self: &Arc<Self>,
        app: &AppHandle,
        settings: &Settings,
    ) -> Result<(), ()> {
        let _operation = self.lock_hotkey_operation()?;
        let global_shortcut = app.global_shortcut();
        let autostart = app.autolaunch();
        let coordinator = Arc::clone(self);
        self.reconcile_runtime_settings_with(
            &settings.hotkey,
            settings.autostart,
            (
                HotkeyKind::parse,
                |shortcut| global_shortcut.register(shortcut).map_err(|_| ()),
                move |modifier| self.install_production_hook(app, &coordinator, modifier),
            ),
            (
                || autostart.is_enabled().map_err(|_| ()),
                |enabled| {
                    if enabled {
                        autostart.enable()
                    } else {
                        autostart.disable()
                    }
                    .map_err(|_| ())
                },
            ),
        )
    }

    pub(crate) fn reconcile_runtime_settings_with<P, R, IH, A, C>(
        &self,
        hotkey: &str,
        expected_autostart: bool,
        hotkey_ops: (P, R, IH),
        autostart_ops: (A, C),
    ) -> Result<(), ()>
    where
        P: FnOnce(&str) -> Result<HotkeyKind, ()>,
        R: FnOnce(Shortcut) -> Result<(), ()>,
        IH: FnOnce(DoubleTapModifier) -> Result<(), ()>,
        A: FnOnce() -> Result<bool, ()>,
        C: FnOnce(bool) -> Result<(), ()>,
    {
        let (parse, register_shortcut, install_hook) = hotkey_ops;
        let (read_autostart, change_autostart) = autostart_ops;
        let result = (|| {
            let kind = parse(hotkey)?;
            match kind {
                HotkeyKind::DoubleTap(modifier) => {
                    install_hook(modifier)?;
                    self.runtime_settings
                        .lock()
                        .expect("runtime settings lock poisoned")
                        .installed_hook = Some(modifier);
                }
                HotkeyKind::Chord(shortcut) => {
                    register_shortcut(shortcut)?;
                    self.runtime_settings
                        .lock()
                        .expect("runtime settings lock poisoned")
                        .registered
                        .push(shortcut);
                }
            }
            let actual_autostart = read_autostart()?;
            if actual_autostart != expected_autostart {
                change_autostart(expected_autostart)?;
            }
            Ok(())
        })();
        if result.is_err() {
            self.set_notice_once(LifecycleNotice::SettingsFailed);
        }
        result
    }

    pub(crate) fn command_entry_current(&self, app: &AppHandle, entry: &CommandEntry) -> bool {
        if self.selection_entry_current(app, entry) {
            return true;
        }
        if !self.command_hotkeys.matches(entry) {
            return false;
        }
        if !crate::command_hotkeys::saved_matches(&app.state::<SettingsStore>().snapshot(), entry) {
            return false;
        }
        app.state::<Arc<PublicPluginService>>()
            .manager()
            .ok()
            .and_then(|m| {
                m.route_by_id(&entry.plugin_id, &entry.command_id, "")
                    .ok()
                    .flatten()
            })
            .is_some()
    }

    pub(crate) fn dispatch_native_hotkey(
        self: &Arc<Self>,
        app: &AppHandle,
        shortcut: &Shortcut,
        selection_target: Result<
            crate::selection_capture::CaptureTarget,
            crate::selection_capture::SelectionCaptureError,
        >,
    ) {
        let Some(screenshot_epoch) = self.screenshot_display.ticket() else {
            return;
        };
        if self.hotkey_recording.load(Ordering::Acquire) {
            let _ = app.emit_to(
                "main",
                crate::HOTKEY_RECORDING_CURRENT_EVENT,
                shortcut.to_string(),
            );
            return;
        }
        if self.dispatch_selection_hotkey(app, shortcut, selection_target) {
            return;
        }
        self.cancel_selection_capture();
        if self.screenshot_hotkeys.candidate(shortcut.id()).is_some() {
            let saved = app.state::<SettingsStore>().snapshot().screenshot_hotkey;
            if saved
                .as_deref()
                .and_then(|s| crate::hotkey::command_chord(s).ok())
                == Some(*shortcut)
            {
                let _ = app
                    .state::<Arc<crate::screenshot::window::ScreenshotHost>>()
                    .start(
                        app,
                        crate::screenshot::model::ScreenshotMode::Region,
                        crate::screenshot::service::Origin::Hotkey,
                    );
            }
            return;
        }
        for feature in [
            crate::settings::ManagedBuiltinFeature::Quicklinks,
            crate::settings::ManagedBuiltinFeature::WebSearch,
        ] {
            if let Some(binding) = self.builtin_hotkeys(feature).candidate(shortcut.id()) {
                if !self.builtin_entry_current(app, feature, binding) {
                    return;
                }
                let dispatcher = app.clone();
                let show_app = app.clone();
                let coordinator = Arc::clone(self);
                let _ = dispatcher.run_on_main_thread(move || {
                    if !coordinator.screenshot_display.accepts(screenshot_epoch)
                        || !coordinator.builtin_entry_current(&show_app, feature, binding)
                    {
                        return;
                    }
                    let request = coordinator
                        .readiness
                        .lock()
                        .unwrap()
                        .request_builtin(feature, binding);
                    if let Some(request) = request {
                        let _ = coordinator.show_main_entry(
                            &show_app,
                            request.target,
                            request.command_entry,
                            request.builtin_entry,
                        );
                    }
                });
                return;
            }
        }
        if let Some(entry) = self.command_hotkeys.candidate(shortcut.id()) {
            if !self.command_entry_current(app, &entry) {
                return;
            }
            if main_window_owns_native_foreground(app) {
                let _ = app.emit_to("main", "command-hotkey://entry", entry);
            } else {
                let dispatcher = app.clone();
                let show_app = app.clone();
                let coordinator = Arc::clone(self);
                let _ = dispatcher.run_on_main_thread(move || {
                    if !coordinator.screenshot_display.accepts(screenshot_epoch) {
                        return;
                    }
                    if !coordinator.command_entry_current(&show_app, &entry) {
                        return;
                    }
                    let request = coordinator
                        .readiness
                        .lock()
                        .unwrap()
                        .request_command(ShowTarget::Launcher, Some(entry));
                    if let Some(request) = request {
                        let _ = coordinator.show_main_entry(
                            &show_app,
                            request.target,
                            request.command_entry,
                            request.builtin_entry,
                        );
                    }
                });
            }
            return;
        }
        let launcher = self
            .runtime_settings
            .lock()
            .unwrap()
            .registered
            .iter()
            .any(|s| s.id() == shortcut.id());
        if !launcher {
            return;
        }
        if should_dispatch_hotkey_show(main_window_owns_native_foreground(app)) {
            let _ = self.request_show(app, ShowTarget::Launcher);
        } else {
            let _ = app.emit_to(
                "main",
                crate::HOTKEY_RECORDING_CURRENT_EVENT,
                shortcut.to_string(),
            );
        }
    }

    pub(crate) fn reconcile_command_hotkeys(self: &Arc<Self>, app: &AppHandle) -> Result<(), ()> {
        let selection_failed = self.reconcile_selection_hotkey(app).is_err();
        let _critical = self.reserve_critical().map_err(|_| ())?;
        let _operation = self.lock_hotkey_operation()?;
        let service = app.state::<Arc<PublicPluginService>>();
        let manager = service.manager().map_err(|_| ())?;
        let settings = app.state::<SettingsStore>();
        let snapshot = settings.snapshot();
        let inventory = manager.inventory().map_err(|_| ())?;
        let mut targets = std::collections::BTreeSet::new();
        for b in self.command_hotkeys.entries() {
            targets.insert((b.entry.plugin_id, b.entry.command_id));
        }
        for (plugin, commands) in &snapshot.public_plugin_command_hotkeys {
            for command in commands.keys() {
                targets.insert((plugin.clone(), command.clone()));
            }
        }
        let native = app.global_shortcut();
        let mut failed = selection_failed;
        let mut builtin_shortcut_changed = false;
        for (plugin, command) in targets {
            let eligible = inventory
                .items
                .iter()
                .find(|p| p.plugin_id == plugin)
                .is_some_and(|p| {
                    p.enabled
                        && p.fault.is_none()
                        && p.commands.iter().any(|c| c.command_id == command)
                });
            let chord = snapshot
                .public_plugin_command_hotkeys
                .get(&plugin)
                .and_then(|m| m.get(&command));
            let replacement = chord
                .and_then(|c| crate::hotkey::command_chord(c).ok())
                .filter(|_| eligible);
            let tracked = self
                .command_hotkeys
                .entries()
                .into_iter()
                .filter(|b| b.entry.plugin_id == plugin && b.entry.command_id == command)
                .collect::<Vec<_>>();
            if (tracked.is_empty() && replacement.is_none())
                || (tracked.len() == 1
                    && tracked[0].confirmed
                    && replacement == Some(tracked[0].shortcut))
            {
                continue;
            }
            let result = self.command_hotkeys.edit(
                &plugin,
                &command,
                replacement,
                eligible,
                &mut |s| native.register(s).map_err(|_| ()),
                &mut |s| native.unregister(s).map_err(|_| ()),
                || {
                    let current = settings.snapshot();
                    if current
                        .public_plugin_command_hotkeys
                        .get(&plugin)
                        .and_then(|m| m.get(&command))
                        != chord
                    {
                        return Err(());
                    }
                    if replacement.is_some()
                        && manager
                            .route_by_id(&plugin, &command, "")
                            .map_err(|_| ())?
                            .is_none()
                    {
                        return Err(());
                    }
                    Ok(())
                },
            );
            builtin_shortcut_changed |= manager.is_builtin(&plugin) && command == "default";
            failed |= result.is_err();
        }
        if builtin_shortcut_changed {
            let _ = app.emit_to("main", "builtin-features://changed", ());
        }
        if failed {
            Err(())
        } else {
            Ok(())
        }
    }

    pub(crate) fn reconcile_screenshot_hotkey(self: &Arc<Self>, app: &AppHandle) -> Result<(), ()> {
        let _critical = self.reserve_critical().map_err(|_| ())?;
        let _operation = self.lock_hotkey_operation()?;
        let saved = app.state::<SettingsStore>().snapshot();
        let replacement = saved
            .screenshot_hotkey
            .as_deref()
            .filter(|_| {
                saved.builtin_feature_enabled(crate::settings::ManagedBuiltinFeature::Screenshot)
            })
            .map(crate::hotkey::command_chord)
            .transpose()?;
        if replacement.is_some_and(|s| crate::screenshot::hotkey::conflicts(&saved, &s.to_string()))
        {
            return Err(());
        }
        let native = app.global_shortcut();
        self.screenshot_hotkeys.edit(
            replacement,
            &mut |s| native.register(s).map_err(|_| ()),
            &mut |s| native.unregister(s).map_err(|_| ()),
            || Ok(()),
        )
    }

    pub(crate) fn reconcile_builtin_hotkeys(self: &Arc<Self>, app: &AppHandle) -> Result<(), ()> {
        let _critical = self.reserve_critical().map_err(|_| ())?;
        let _operation = self.lock_hotkey_operation()?;
        let saved = app.state::<SettingsStore>().snapshot();
        let native = app.global_shortcut();
        let mut failed = false;
        for feature in [
            crate::settings::ManagedBuiltinFeature::Quicklinks,
            crate::settings::ManagedBuiltinFeature::WebSearch,
        ] {
            let desired = saved
                .builtin_hotkey(feature)
                .filter(|_| saved.builtin_feature_enabled(feature));
            let replacement = match desired.map(crate::hotkey::command_chord).transpose() {
                Ok(value) => value,
                Err(()) => {
                    failed = true;
                    continue;
                }
            };
            if replacement.is_some_and(|s| {
                crate::screenshot::hotkey::builtin_conflicts(&saved, feature, &s.to_string())
            }) {
                failed = true;
                continue;
            }
            if self
                .builtin_hotkeys(feature)
                .edit(
                    replacement,
                    &mut |s| native.register(s).map_err(|_| ()),
                    &mut |s| native.unregister(s).map_err(|_| ()),
                    || Ok(()),
                )
                .is_err()
            {
                failed = true;
            }
        }
        if failed {
            Err(())
        } else {
            Ok(())
        }
    }

    pub(crate) fn request_show(
        self: &Arc<Self>,
        app: &AppHandle,
        target: ShowTarget,
    ) -> Result<(), LifecycleError> {
        self.dispatch_show(app, target, false)
    }

    pub(crate) fn request_tray_show(
        self: &Arc<Self>,
        app: &AppHandle,
        target: ShowTarget,
    ) -> Result<(), LifecycleError> {
        crate::dev_startup::note(&format!("tray: request {target:?}"));
        let result = self.dispatch_show(app, target, true);
        if result.is_err() {
            crate::dev_startup::note("tray: could not dispatch show to the main thread");
        }
        result
    }

    fn dispatch_show(
        self: &Arc<Self>,
        app: &AppHandle,
        target: ShowTarget,
        from_tray: bool,
    ) -> Result<(), LifecycleError> {
        self.cancel_selection_capture();
        let Some(screenshot_epoch) = self.screenshot_display.ticket() else {
            return Ok(());
        };
        let dispatcher = app.clone();
        let app_for_show = app.clone();
        self.request_show_with(target, move |coordinator, target| {
            dispatcher
                .run_on_main_thread(move || {
                    if !coordinator.screenshot_display.accepts(screenshot_epoch) {
                        return;
                    }
                    coordinator.handle_request_main(&app_for_show, target, from_tray);
                })
                .map_err(|_| ())
        })
    }

    pub(crate) fn mark_setup_ready(
        self: &Arc<Self>,
        app: &AppHandle,
    ) -> Result<(), LifecycleError> {
        let request = {
            let mut readiness = self.readiness.lock().unwrap();
            readiness.setup_completed(Instant::now());
            readiness.take_request_if_ready()
        };
        if let Some(request) = request {
            self.replay_ready_request(app, request);
        }
        self.schedule_tray_recovery(app);
        Ok(())
    }

    pub(crate) fn mark_frontend_ready(
        self: &Arc<Self>,
        app: &AppHandle,
        generation: Option<&str>,
    ) -> Result<(), LifecycleError> {
        let request = {
            let mut readiness = self.readiness.lock().unwrap();
            if !readiness.accept_frontend(generation) {
                crate::dev_startup::note("tray: ignored readiness from a retired main document");
                return Err(LifecycleError::WindowFailed);
            }
            readiness.take_request_if_ready()
        };
        if let Some(request) = request {
            self.replay_ready_request(app, request);
        }
        Ok(())
    }

    // Window activation can fail independently of a successful frontend handshake.
    // Keep the listener and settings available for the next explicit activation.
    fn replay_ready_request(self: &Arc<Self>, app: &AppHandle, request: ShowRequest) {
        let target = request.target;
        let outcome = if request.command_entry.is_none() && request.builtin_entry.is_none() {
            self.show_main(app, target)
        } else {
            self.show_main_entry(app, target, request.command_entry, request.builtin_entry)
        };
        crate::dev_startup::note(&format!("startup: replay queued {target:?}: {outcome:?}"));
    }

    fn request_show_with<D>(
        self: &Arc<Self>,
        target: ShowTarget,
        dispatch: D,
    ) -> Result<(), LifecycleError>
    where
        D: FnOnce(Arc<Self>, ShowTarget) -> Result<(), ()>,
    {
        if self.screenshot_display.ticket().is_none() {
            return Ok(());
        }
        dispatch(Arc::clone(self), target).map_err(|_| LifecycleError::MainThreadDispatchFailed)
    }

    fn handle_request_main(self: &Arc<Self>, app: &AppHandle, target: ShowTarget, from_tray: bool) {
        if self.screenshot_display.ticket().is_none() {
            return;
        }
        let request = ShowRequest {
            target,
            command_entry: None,
            builtin_entry: None,
        };
        let request = self
            .readiness
            .lock()
            .unwrap()
            .request_or_queue(request, from_tray);
        if let Some(request) = request {
            let result = self.show_main_entry(
                app,
                request.target,
                request.command_entry,
                request.builtin_entry,
            );
            if from_tray {
                crate::dev_startup::note(&format!("tray: show {target:?}: {result:?}"));
            }
        } else if from_tray {
            crate::dev_startup::note("tray: queued latest target until main is ready");
            self.schedule_tray_recovery(app);
        }
    }

    fn schedule_tray_recovery(self: &Arc<Self>, app: &AppHandle) {
        let deadline = self
            .readiness
            .lock()
            .unwrap()
            .schedule_tray_retry(Instant::now());
        let Some(deadline) = deadline else { return };
        let owner = Arc::clone(self);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep_until(deadline.into()).await;
            let main_app = app.clone();
            let main_owner = Arc::clone(&owner);
            if app
                .run_on_main_thread(move || main_owner.recover_pending_tray(&main_app, deadline))
                .is_err()
            {
                owner.readiness.lock().unwrap().cancel_retry(deadline);
                crate::dev_startup::note("tray: could not dispatch startup recovery");
            }
        });
    }

    fn recover_pending_tray(&self, app: &AppHandle, deadline: Instant) {
        if self.observe_exit() != ExitState::Running || self.screenshot_display.ticket().is_none() {
            self.readiness.lock().unwrap().cancel_retry(deadline);
            return;
        }
        let Some(mut page) = crate::host_capabilities::launcher_origin(app.config()) else {
            self.readiness.lock().unwrap().cancel_retry(deadline);
            crate::dev_startup::note("tray: no configured launcher origin for startup recovery");
            return;
        };
        let generation = self
            .readiness
            .lock()
            .unwrap()
            .claim_tray_retry(deadline, Instant::now());
        let Some(generation) = generation else { return };
        page.query_pairs_mut()
            .append_pair("uipilotTrayRecovery", &generation.to_string());
        let navigation = app
            .get_webview_window("main")
            .and_then(|window| window.navigate(page).ok());
        crate::dev_startup::note(if navigation.is_some() {
            "tray: restarted unready main document; waiting for its listeners"
        } else {
            "tray: main document recovery navigation failed"
        });
    }

    #[cfg(test)]
    fn mark_setup_ready_with<S>(&self, show: S) -> Result<(), LifecycleError>
    where
        S: FnOnce(ShowTarget) -> Result<ShowOutcome, LifecycleError>,
    {
        let target = self
            .readiness
            .lock()
            .expect("readiness lock poisoned")
            .mark_setup_ready();
        if let Some(target) = target {
            show(target)?;
        }
        Ok(())
    }

    #[cfg(test)]
    fn mark_frontend_ready_with<S>(&self, show: S) -> Result<(), LifecycleError>
    where
        S: FnOnce(ShowTarget) -> Result<ShowOutcome, LifecycleError>,
    {
        let target = self
            .readiness
            .lock()
            .expect("readiness lock poisoned")
            .mark_frontend_ready();
        if let Some(target) = target {
            show(target)?;
        }
        Ok(())
    }

    pub(crate) fn set_settings_pinned(&self, pinned: bool) {
        self.settings_pinned.store(pinned, Ordering::Release);
    }

    pub(crate) fn settings_pinned(&self) -> bool {
        self.settings_pinned.load(Ordering::Acquire)
    }

    pub(crate) fn handle_focus_event_with<H>(
        &self,
        focused: bool,
        mut clear_and_hide: H,
    ) -> Result<(), LifecycleError>
    where
        H: FnMut() -> Result<(), ()>,
    {
        if !focused
            && (self.window_move_active.load(Ordering::Acquire)
                || self.settings_pinned.load(Ordering::Acquire)
                || self.transient_focus_loss_suppressed())
        {
            return Ok(());
        }
        if focused {
            return Ok(());
        }
        clear_and_hide().map_err(|_| LifecycleError::WindowFailed)
    }

    fn observe_window_move_message(&self, message: u32) {
        match message {
            WM_ENTERSIZEMOVE => self.window_move_active.store(true, Ordering::Release),
            WM_EXITSIZEMOVE => self.window_move_active.store(false, Ordering::Release),
            _ => {}
        }
    }

    fn show_main(
        self: &Arc<Self>,
        app: &AppHandle,
        target: ShowTarget,
    ) -> Result<ShowOutcome, LifecycleError> {
        self.show_main_entry(app, target, None, None)
    }

    fn show_main_entry(
        self: &Arc<Self>,
        app: &AppHandle,
        target: ShowTarget,
        command_entry: Option<CommandEntry>,
        builtin_entry: Option<(
            crate::settings::ManagedBuiltinFeature,
            crate::screenshot::hotkey::Binding,
        )>,
    ) -> Result<ShowOutcome, LifecycleError> {
        self.cancel_selection_capture();
        self.show_main_selection_entry(app, target, command_entry, None, builtin_entry)
    }

    pub(crate) fn show_main_selection_entry(
        self: &Arc<Self>,
        app: &AppHandle,
        target: ShowTarget,
        command_entry: Option<CommandEntry>,
        selection_translation: Option<crate::selection_translation::SelectionTranslation>,
        builtin_entry: Option<(
            crate::settings::ManagedBuiltinFeature,
            crate::screenshot::hotkey::Binding,
        )>,
    ) -> Result<ShowOutcome, LifecycleError> {
        self.show_main_activation(app, target, command_entry, selection_translation, builtin_entry, None)
    }

    fn show_main_activation(
        self: &Arc<Self>,
        app: &AppHandle,
        target: ShowTarget,
        command_entry: Option<CommandEntry>,
        selection_translation: Option<crate::selection_translation::SelectionTranslation>,
        builtin_entry: Option<(
            crate::settings::ManagedBuiltinFeature,
            crate::screenshot::hotkey::Binding,
        )>,
        prepared: Option<LauncherShown>,
    ) -> Result<ShowOutcome, LifecycleError> {
        if builtin_entry
            .is_some_and(|(feature, binding)| !self.builtin_entry_current(app, feature, binding))
        {
            return Ok(ShowOutcome::Ignored);
        }
        if self.screenshot_display.ticket().is_none() {
            return Ok(ShowOutcome::Ignored);
        }
        let Some((window, registry)) = self.show_main_with_resolver(
            || self.observe_exit(),
            || {
                let window = app
                    .get_webview_window("main")
                    .ok_or(LifecycleError::WindowFailed)?;
                let registry = app.state::<ResultRegistries>().main().clone();
                Ok((window, registry))
            },
        )?
        else {
            return Ok(ShowOutcome::Ignored);
        };

        let mut registry_on_show = |invocation_id| {
            registry.on_show(invocation_id);
            if let Some(public) = app.try_state::<Arc<crate::public_plugins::PublicPluginService>>() {
                public.cleanup_retired_result_actions(&registry);
            }
        };
        if prepared.is_none() {
            self.cancel_prepared_main_show();
            if command_entry.is_none()
                && selection_translation.is_none()
                && builtin_entry.is_none()
                && !window.is_visible().unwrap_or(true)
            {
                let payload = self.next_launcher_shown(target)?;
                *self.prepared_main_show.lock().unwrap() = Some(payload.clone());
                registry_on_show(payload.invocation_id.clone());
                if window.emit("launcher://prepare", payload).is_err() {
                    self.cancel_prepared_main_show();
                    let _ = clear_and_hide(&registry, &window);
                    return Err(LifecycleError::WindowFailed);
                }
                return Ok(ShowOutcome::Deferred);
            }
        }

        // Ignore reentrant focus loss from the native show/resize sequence. The
        // following Focused event can finish activation if Windows defers it.
        let _activation = self
            .suppress_transient_focus_loss()
            .map_err(|_| LifecycleError::WindowFailed)?;
        self.main_activation_focus.begin();
        self.capture_foreground_for_show(window.is_visible().unwrap_or(false));
        let saved_position = app.state::<SettingsStore>().window_position();
        let panel_controller = Arc::clone(app.state::<Arc<PluginPanelController>>().inner());
        let mut place_window = || {
            // Windows preserves the minimized state across hide/show. Restore before
            // querying geometry, otherwise Tao also declines the subsequent focus.
            if window.is_minimized().unwrap_or(false) {
                window.unminimize().map_err(|_| ())?;
            }
            place_main_window(&window, saved_position)?;
            // Display/session changes can occur while the launcher is hidden.
            // Correct before showing it; a transient display query failure must not block launch.
            if restore_main_window_geometry(&window).is_err() {
                eprintln!("UiPilot: could not reconcile main window DPI on activation");
            }
            Ok(())
        };
        let mut always_on_top = || window.set_always_on_top(true).map_err(|_| ());
        let mut show = || window.show().map_err(|_| ());
        let mut focus = || {
            let show_generation = panel_controller.host_shown().ok_or(())?;
            window.set_focus().map_err(|_| ())?;
            window.as_ref().set_focus().map_err(|_| ())?;
            crate::plugin_panel::trace_panel_focus(
                app,
                panel_controller.as_ref(),
                "host-shown",
                || format!("target={target:?} showGeneration={show_generation}"),
            );
            let owns_foreground = main_window_owns_native_foreground(app);
            if cfg!(windows) && !owns_foreground {
                return Ok(());
            }
            panel_controller
                .main_content_got_focus_for_show(show_generation)
                .then_some(())
                .ok_or(())?;
            crate::plugin_panel::trace_panel_focus(
                app,
                panel_controller.as_ref(),
                "host-shown-focus-owned",
                || format!("target={target:?} showGeneration={show_generation}"),
            );
            Ok(())
        };
        let mut emit = |payload: &LauncherShown| {
            let mut payload = payload.clone();
            payload.command_entry = command_entry.clone();
            payload.selection_translation = selection_translation.clone();
            payload.builtin_entry = builtin_entry.map(|(feature, _)| feature);
            window.emit("launcher://shown", payload).map_err(|_| ())
        };
        let mut clear_window = || {
            let _ = clear_and_hide(&registry, &window);
        };
        let mut operations = ShowMainClosures {
            place_window: &mut place_window,
            always_on_top: &mut always_on_top,
            show: &mut show,
            focus: &mut focus,
            registry_on_show: &mut registry_on_show,
            emit: &mut emit,
            clear_and_hide: &mut clear_window,
        };
        let outcome = if let Some(payload) = prepared {
            Self::reveal_main_window(&mut operations).map(|()| {
                self.consume_notice(payload.notice);
                ShowOutcome::Shown
            })
        } else {
            self.show_main_core(target, &mut operations)
        };
        if outcome == Ok(ShowOutcome::Shown) {
            self.main_activation_focus
                .finish(main_window_owns_native_foreground(app));
            crate::dev_startup::note(if self.main_activation_focus.was_foreground() {
                "launcher: visible; foreground confirmed"
            } else {
                "launcher: visible; waiting for native foreground"
            });
        }
        outcome
    }

    #[cfg(windows)]
    pub(crate) fn cancel_prepared_main_show(&self) {
        self.prepared_main_show.lock().unwrap().take();
    }

    #[cfg(windows)]
    pub(crate) fn reveal_prepared_main_show(
        self: &Arc<Self>,
        app: &AppHandle,
        invocation_id: String,
    ) -> tauri::Result<()> {
        let owner = Arc::clone(self);
        let main_app = app.clone();
        app.run_on_main_thread(move || {
            let Some(payload) = take_prepared_show(&mut owner.prepared_main_show.lock().unwrap(), &invocation_id) else {
                return;
            };
            if let Err(error) = owner.show_main_activation(
                &main_app, payload.target, None, None, None, Some(payload),
            ) {
                crate::dev_startup::note(&format!("launcher: prepared activation failed: {error:?}"));
            }
        })
    }

    fn show_main_with_resolver<T, O, R>(
        &self,
        observe_exit: O,
        resolve: R,
    ) -> Result<Option<T>, LifecycleError>
    where
        O: FnOnce() -> ExitState,
        R: FnOnce() -> Result<T, LifecycleError>,
    {
        if observe_exit() != ExitState::Running {
            return Ok(None);
        }
        resolve().map(Some)
    }

    fn show_main_core(
        self: &Arc<Self>,
        target: ShowTarget,
        operations: &mut ShowMainClosures<'_>,
    ) -> Result<ShowOutcome, LifecycleError> {
        let payload = self.next_launcher_shown(target)?;
        Self::reveal_main_window(operations)?;
        (operations.registry_on_show)(payload.invocation_id.clone());
        if (operations.emit)(&payload).is_err() {
            crate::dev_startup::note("launcher: shown event delivery failed");
            (operations.clear_and_hide)();
            return Err(LifecycleError::WindowFailed);
        }
        self.consume_notice(payload.notice);
        Ok(ShowOutcome::Shown)
    }

    fn next_launcher_shown(&self, target: ShowTarget) -> Result<LauncherShown, LifecycleError> {
        let previous = self
            .next_invocation
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map_err(|_| LifecycleError::InvocationExhausted)?;
        Ok(LauncherShown {
            invocation_id: format!("invocation-{}", previous + 1),
            target,
            notice: *self.pending_notice.lock().expect("pending notice lock poisoned"),
            selection_translation: None,
            command_entry: None,
            builtin_entry: None,
        })
    }

    fn reveal_main_window(operations: &mut ShowMainClosures<'_>) -> Result<(), LifecycleError> {
        let _ = (operations.place_window)();
        for (stage, operation) in [
            ("always-on-top", &mut operations.always_on_top),
            ("show", &mut operations.show),
            ("focus", &mut operations.focus),
        ] {
            if operation().is_err() {
                crate::dev_startup::note(&format!("launcher: activation failed at {stage}"));
                (operations.clear_and_hide)();
                return Err(LifecycleError::WindowFailed);
            }
        }

        Ok(())
    }

    fn set_notice_once(&self, notice: LifecycleNotice) {
        let mut pending = self
            .pending_notice
            .lock()
            .expect("pending notice lock poisoned");
        if pending.is_none() {
            *pending = Some(notice);
        }
    }

    fn consume_notice(&self, notice: Option<LifecycleNotice>) {
        let Some(notice) = notice else {
            return;
        };
        let mut pending = self
            .pending_notice
            .lock()
            .expect("pending notice lock poisoned");
        if *pending == Some(notice) {
            *pending = None;
        }
    }

    pub(crate) fn reserve_critical(
        self: &Arc<Self>,
    ) -> Result<CriticalReservation, ReservationError> {
        let mut gate = self.exit_gate.lock().expect("exit gate lock poisoned");
        if gate.state != ExitState::Running {
            return Err(ReservationError::NotRunning);
        }
        gate.in_flight_critical = gate
            .in_flight_critical
            .checked_add(1)
            .ok_or(ReservationError::Overflow)?;

        Ok(CriticalReservation {
            coordinator: Arc::clone(self),
            released: false,
        })
    }

    fn begin_tray_clean_start(&self, deadline: Instant) -> TrayCleanStart {
        self.begin_user_clean(CleanOwner::Tray, deadline)
    }

    fn begin_update_clean(&self) -> TrayCleanStart {
        self.begin_user_clean(CleanOwner::Update, Instant::now() + Duration::from_secs(5))
    }

    fn begin_user_clean(&self, owner: CleanOwner, deadline: Instant) -> TrayCleanStart {
        let mut gate = self.exit_gate.lock().expect("exit gate lock poisoned");
        if gate.state != ExitState::Running || !matches!(gate.clean_attempt, CleanAttempt::Idle) {
            return TrayCleanStart {
                decision: CleanDecision::ObserveOnly,
                attempt_epoch: self.lifecycle_attempt_epoch.load(Ordering::Relaxed),
                attempt_overflowed: false,
                deadline,
            };
        }

        let previous = self.lifecycle_attempt_epoch.load(Ordering::Relaxed);
        let (attempt, attempt_overflowed) = match previous.checked_add(1) {
            Some(attempt) => (attempt, false),
            None => (previous, true),
        };
        self.lifecycle_attempt_epoch
            .store(attempt, Ordering::Release);
        gate.state = ExitState::Cleaning;
        self.store_file_index_phase(FileIndexPhase::Cleaning);
        TrayCleanStart {
            decision: Self::start_waiting(&mut gate, owner, deadline),
            attempt_epoch: attempt,
            attempt_overflowed,
            deadline,
        }
    }

    #[cfg(test)]
    fn begin_tray_clean(&self, deadline: Instant) -> CleanDecision {
        self.begin_tray_clean_start(deadline).decision
    }

    fn begin_system_end_nonblocking(&self, now: Instant) -> CleanDecision {
        let mut gate = self.exit_gate.lock().expect("exit gate lock poisoned");
        gate.state = ExitState::SystemEnding;
        self.store_file_index_phase(FileIndexPhase::Terminal);

        match gate.clean_attempt {
            CleanAttempt::Idle | CleanAttempt::Waiting { .. } if gate.in_flight_critical == 0 => {
                gate.clean_attempt = CleanAttempt::Calling {
                    owner: CleanOwner::System,
                    deadline: now,
                };
                CleanDecision::CallMarker
            }
            CleanAttempt::Idle | CleanAttempt::Waiting { .. } => {
                gate.clean_attempt = CleanAttempt::Finished(CleanResult::TimedOut);
                drop(gate);
                self.critical_changed.notify_all();
                CleanDecision::ObserveOnly
            }
            CleanAttempt::Calling { .. } | CleanAttempt::Finished(_) => CleanDecision::ObserveOnly,
        }
    }

    fn advance_clean(&self, now: Instant) -> CleanDecision {
        let mut gate = self.exit_gate.lock().expect("exit gate lock poisoned");
        match gate.clean_attempt {
            CleanAttempt::Waiting { owner, deadline } if now >= deadline => {
                let decision = if owner != CleanOwner::System && gate.state == ExitState::Cleaning {
                    gate.state = ExitState::Running;
                    gate.clean_attempt = CleanAttempt::Idle;
                    self.store_file_index_phase(FileIndexPhase::Running);
                    CleanDecision::ReturnRunning
                } else {
                    gate.clean_attempt = CleanAttempt::Finished(CleanResult::TimedOut);
                    CleanDecision::ObserveOnly
                };
                drop(gate);
                self.critical_changed.notify_all();
                decision
            }
            CleanAttempt::Waiting { owner, deadline } if gate.in_flight_critical == 0 => {
                gate.clean_attempt = CleanAttempt::Calling { owner, deadline };
                CleanDecision::CallMarker
            }
            CleanAttempt::Waiting { deadline, .. } => CleanDecision::Wait { deadline },
            CleanAttempt::Calling { deadline, .. } if now < deadline => {
                CleanDecision::Wait { deadline }
            }
            CleanAttempt::Calling { .. } | CleanAttempt::Idle | CleanAttempt::Finished(_) => {
                CleanDecision::ObserveOnly
            }
        }
    }

    fn complete_clean(&self, result: CleanResult) -> CleanDecision {
        let mut gate = self.exit_gate.lock().expect("exit gate lock poisoned");
        let CleanAttempt::Calling { owner, .. } = gate.clean_attempt else {
            return CleanDecision::ObserveOnly;
        };

        let decision = if gate.state == ExitState::SystemEnding {
            gate.clean_attempt = CleanAttempt::Finished(result);
            CleanDecision::ObserveOnly
        } else if gate.state == ExitState::Cleaning && owner != CleanOwner::System {
            match result {
                CleanResult::Succeeded => {
                    gate.state = ExitState::Clean;
                    gate.clean_attempt = CleanAttempt::Finished(result);
                    self.store_file_index_phase(FileIndexPhase::Terminal);
                    CleanDecision::Exit
                }
                CleanResult::Failed | CleanResult::TimedOut => {
                    gate.state = ExitState::Running;
                    gate.clean_attempt = CleanAttempt::Idle;
                    self.store_file_index_phase(FileIndexPhase::Running);
                    CleanDecision::ReturnRunning
                }
            }
        } else {
            CleanDecision::ObserveOnly
        };

        drop(gate);
        self.critical_changed.notify_all();
        decision
    }

    fn run_clean_attempt_with<W, M>(
        &self,
        mut decision: CleanDecision,
        mut wait: W,
        marker: M,
    ) -> CleanDecision
    where
        W: FnMut(Instant) -> Instant,
        M: FnOnce() -> CleanResult,
    {
        let mut marker = Some(marker);
        loop {
            decision = match decision {
                CleanDecision::Wait { deadline } => self.advance_clean(wait(deadline)),
                CleanDecision::CallMarker => {
                    return self.complete_clean(marker.take().expect("marker called once")());
                }
                decision => return decision,
            };
        }
    }

    fn run_update_with(
        &self,
        mut decision: CleanDecision,
        save: impl FnOnce() -> bool,
        launch: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        while let CleanDecision::Wait { deadline } = decision {
            decision = self.advance_clean(self.wait_for_clean_change(deadline));
        }
        if decision != CleanDecision::CallMarker {
            return Err("程序正在退出或保存超时，请稍后重试".into());
        }
        // Keep the attempt in Calling until the installer takes ownership.
        // The Windows updater exits directly on success. Any return (including
        // a UAC cancellation) must leave the old process able to serve again.
        let result = if !save() {
            Err("保存程序状态失败，未启动更新".into())
        } else if self.observe_exit() != ExitState::Cleaning {
            Err("系统正在退出，未启动更新".into())
        } else {
            launch()
        };
        self.complete_clean(CleanResult::Failed);
        result
    }

    pub(crate) fn install_update(
        &self,
        app: &AppHandle,
        launch: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        let start = self.begin_update_clean();
        if start.decision == CleanDecision::ObserveOnly {
            return Err("程序正在退出，无法安装更新".into());
        }
        let index = app.state::<Arc<FileIndex>>();
        let paused = !start.attempt_overflowed
            && index.start_cleaning_until(start.attempt_epoch, start.deadline);
        let result = self.run_update_with(
            start.decision,
            || paused && index.mark_clean_close(start.attempt_epoch),
            launch,
        );
        if self.observe_exit() == ExitState::Running {
            let _ = index.return_running(start.attempt_epoch);
            app.state::<Arc<EverythingRuntimeSupervisor>>().resume_after_update();
        }
        result
    }

    fn run_tray_quit_with<W, M, E, S>(
        &self,
        decision: CleanDecision,
        wait: W,
        marker: M,
        exit: E,
        show: S,
    ) -> CleanDecision
    where
        W: FnMut(Instant) -> Instant,
        M: FnOnce() -> CleanResult,
        E: FnOnce(),
        S: FnOnce(ShowTarget),
    {
        let decision = self.run_clean_attempt_with(decision, wait, marker);
        match decision {
            CleanDecision::Exit => exit(),
            CleanDecision::ReturnRunning => {
                show(ShowTarget::Settings);
            }
            _ => {}
        }
        decision
    }

    fn run_system_end_nonblocking_with<M, T>(
        &self,
        now: Instant,
        marker: M,
        terminal: T,
    ) -> CleanDecision
    where
        M: FnOnce() -> CleanResult,
        T: FnOnce(),
    {
        let decision = self.begin_system_end_nonblocking(now);
        terminal();
        match decision {
            CleanDecision::CallMarker => self.complete_clean(marker()),
            decision => decision,
        }
    }

    fn wait_for_clean_change(&self, deadline: Instant) -> Instant {
        let gate = self.exit_gate.lock().expect("exit gate lock poisoned");
        let now = Instant::now();
        if now >= deadline {
            return now;
        }
        let _ = self
            .critical_changed
            .wait_timeout_while(
                gate,
                deadline.saturating_duration_since(now),
                |gate| match gate.clean_attempt {
                    CleanAttempt::Waiting { .. } => gate.in_flight_critical != 0,
                    CleanAttempt::Calling { .. } => true,
                    CleanAttempt::Idle | CleanAttempt::Finished(_) => false,
                },
            )
            .expect("exit gate lock poisoned");
        Instant::now()
    }

    pub(crate) fn request_tray_quit(self: &Arc<Self>, app: &AppHandle) {
        if matches!(
            self.observe_exit(),
            ExitState::Clean | ExitState::SystemEnding
        ) {
            let coordinator = Arc::clone(self);
            let dispatcher = app.clone();
            let exit_app = app.clone();
            let _ = dispatcher.run_on_main_thread(move || {
                prepare_application_shutdown(&exit_app);
                coordinator.unregister_command_hotkeys_for_exit(&exit_app);
                coordinator.uninstall_hook_for_exit();
                exit_app.exit(0);
            });
            return;
        }

        let start = self.begin_tray_clean_start(Instant::now() + Duration::from_secs(5));
        if start.decision == CleanDecision::ObserveOnly {
            return;
        }
        let file_index = Arc::clone(app.state::<Arc<FileIndex>>().inner());
        if start.attempt_overflowed {
            file_index.fail_closed_exhaustion();
        } else {
            let _ = file_index.start_cleaning_until(start.attempt_epoch, start.deadline);
        }

        let coordinator = Arc::clone(self);
        let app = app.clone();
        drop(tauri::async_runtime::spawn_blocking(move || {
            let marker_index = Arc::clone(&file_index);
            let exit_dispatcher = app.clone();
            let exit_app = app.clone();
            let exit_coordinator = Arc::clone(&coordinator);
            let exit_index = Arc::clone(&file_index);
            let show_app = app.clone();
            let show_coordinator = Arc::clone(&coordinator);
            let show_index = Arc::clone(&file_index);
            coordinator.run_tray_quit_with(
                start.decision,
                |deadline| coordinator.wait_for_clean_change(deadline),
                || {
                    if marker_index.mark_clean_close(start.attempt_epoch) {
                        CleanResult::Succeeded
                    } else {
                        CleanResult::Failed
                    }
                },
                move || {
                    exit_index.enter_terminal();
                    prepare_application_shutdown(&exit_app);
                    exit_coordinator.unregister_command_hotkeys_for_exit(&exit_app);
                    exit_coordinator.uninstall_hook_for_exit();
                    let app = exit_app.clone();
                    let _ = exit_dispatcher.run_on_main_thread(move || app.exit(0));
                },
                move |target| {
                    let _ = show_index.return_running(start.attempt_epoch);
                    let _ = show_coordinator.request_show(&show_app, target);
                },
            );
        }));
    }

    fn run_system_end(&self, app: &AppHandle) {
        let terminal_index = Arc::clone(app.state::<Arc<FileIndex>>().inner());
        let runtime = Arc::clone(app.state::<Arc<EverythingRuntimeSupervisor>>().inner());
        let _ = self.run_system_end_nonblocking_with(
            Instant::now(),
            || CleanResult::Succeeded,
            move || {
                runtime.shutdown();
                terminal_index.enter_terminal();
            },
        );
    }

    pub(crate) fn should_prevent_exit(&self) -> bool {
        matches!(
            self.observe_exit(),
            ExitState::Running | ExitState::Cleaning
        )
    }

    pub(crate) fn should_prevent_close(&self) -> bool {
        self.should_prevent_exit()
    }

    pub(crate) fn observe_run_exit(&self) {
        let _ = self.observe_exit();
    }

    fn observe_exit(&self) -> ExitState {
        self.exit_gate
            .lock()
            .expect("exit gate lock poisoned")
            .state
    }

    fn start_waiting(gate: &mut ExitGate, owner: CleanOwner, deadline: Instant) -> CleanDecision {
        if gate.in_flight_critical == 0 {
            gate.clean_attempt = CleanAttempt::Calling { owner, deadline };
            CleanDecision::CallMarker
        } else {
            gate.clean_attempt = CleanAttempt::Waiting { owner, deadline };
            CleanDecision::Wait { deadline }
        }
    }
}

fn prepare_application_shutdown(app: &AppHandle) {
    if let Some(runtime) = app.try_state::<Arc<EverythingRuntimeSupervisor>>() {
        runtime.shutdown();
    }
    if let Some(controller) = app.try_state::<Arc<PluginWindowController>>() {
        plugin_window::destroy_all_for_exit(app, controller.inner().as_ref());
    }
    if let Some(find) = app.get_webview_window("find") {
        let _ = find.destroy();
    }
    app.state::<Arc<MessageCenterService>>().shutdown();
    app.state::<Arc<FindWindowController>>().shutdown();
    if let Some(service) = app.try_state::<Arc<PublicPluginService>>() {
        service.shutdown();
    }
}

fn handle_session_message_with<D, C, R>(
    message: u32,
    wparam: usize,
    mut default: D,
    clean: C,
    destroy: R,
) -> isize
where
    D: FnMut() -> isize,
    C: FnOnce(),
    R: FnOnce(),
{
    match message {
        WM_QUERYENDSESSION => default(),
        WM_ENDSESSION => {
            if wparam != 0 {
                clean();
            }
            let _ = default();
            0
        }
        WM_NCDESTROY => {
            destroy();
            default()
        }
        _ => default(),
    }
}

fn install_subclass_context_with<T, I>(context: T, install: I) -> Result<usize, ()>
where
    I: FnOnce(usize) -> bool,
{
    let raw = Box::into_raw(Box::new(context)) as usize;
    if install(raw) {
        Ok(raw)
    } else {
        unsafe { reclaim_subclass_context::<T>(raw) };
        Err(())
    }
}

unsafe fn reclaim_subclass_context<T>(raw: usize) {
    drop(unsafe { Box::from_raw(raw as *mut T) });
}

unsafe fn remove_subclass_context_with<T, R>(raw: usize, remove: R) -> bool
where
    R: FnOnce() -> bool,
{
    let removed = remove();
    if removed {
        unsafe { reclaim_subclass_context::<T>(raw) };
    }
    removed
}

unsafe extern "system" fn session_subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass_id: usize,
    context: usize,
) -> LRESULT {
    let app = unsafe { (&*(context as *const AppHandle)).clone() };
    app.state::<Arc<LifecycleCoordinator>>()
        .observe_window_move_message(message);
    if message == WM_EXITSIZEMOVE {
        let _ = save_window_position(&app);
    }
    LRESULT(handle_session_message_with(
        message,
        wparam.0,
        || unsafe { DefSubclassProc(hwnd, message, wparam, lparam).0 },
        || {
            app.state::<Arc<LifecycleCoordinator>>()
                .run_system_end(&app);
        },
        || {
            app.state::<Arc<FileIndex>>()
                .clear_main_window_hwnd(hwnd.0 as isize);
            let _ = unsafe {
                remove_subclass_context_with::<AppHandle, _>(context, || {
                    RemoveWindowSubclass(hwnd, Some(session_subclass_proc), SESSION_SUBCLASS_ID)
                        .as_bool()
                })
            };
        },
    ))
}

fn save_window_position(app: &AppHandle) -> Result<(), ()> {
    let position = app
        .get_webview_window("main")
        .ok_or(())?
        .outer_position()
        .map_err(|_| ())?;
    app.state::<SettingsStore>()
        .set_window_position(WindowPosition {
            x: position.x,
            y: position.y,
        })
        .map_err(|_| ())
}

fn save_find_window_position(app: &AppHandle) -> Result<(), ()> {
    let position = app
        .get_webview_window("find")
        .ok_or(())?
        .outer_position()
        .map_err(|_| ())?;
    app.state::<SettingsStore>()
        .set_find_window_position(WindowPosition {
            x: position.x,
            y: position.y,
        })
        .map_err(|_| ())
}

unsafe extern "system" fn find_position_subclass_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass_id: usize,
    context: usize,
) -> LRESULT {
    let app = unsafe { (&*(context as *const AppHandle)).clone() };
    match message {
        WM_ENTERSIZEMOVE => {
            app.state::<Arc<FindWindowController>>().begin_native_move();
        }
        WM_EXITSIZEMOVE => {
            let _ = save_find_window_position(&app);
            let focused = app
                .get_webview_window("find")
                .and_then(|window| window.is_focused().ok())
                .unwrap_or(true);
            let registries = app.state::<ResultRegistries>();
            let controller = app.state::<Arc<FindWindowController>>();
            let effect = controller.finish_native_move(focused);
            let _ =
                handle_find_focus_effect(&app, controller.inner().as_ref(), &registries, effect);
        }
        WM_NCDESTROY => {
            let _ = unsafe {
                remove_subclass_context_with::<AppHandle, _>(context, || {
                    RemoveWindowSubclass(
                        hwnd,
                        Some(find_position_subclass_proc),
                        FIND_POSITION_SUBCLASS_ID,
                    )
                    .as_bool()
                })
            };
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

fn normalize_native_focus_snapshot(
    main_focused: bool,
    find_focused: bool,
    foreground: ForegroundWindow,
) -> NativeFocusSnapshot {
    match foreground {
        ForegroundWindow::Main => NativeFocusSnapshot {
            main_focused: true,
            find_focused: false,
            foreground,
        },
        ForegroundWindow::Find => NativeFocusSnapshot {
            main_focused: false,
            find_focused: true,
            foreground,
        },
        ForegroundWindow::Other => NativeFocusSnapshot {
            main_focused,
            find_focused,
            foreground,
        },
    }
}

pub(crate) fn should_ignore_main_focus_loss(
    focused: bool,
    expected_transfer_blur: bool,
    main_owns_native_foreground: bool,
) -> bool {
    !focused && !expected_transfer_blur && main_owns_native_foreground
}

pub(crate) fn should_dispatch_hotkey_show(main_owns_native_foreground: bool) -> bool {
    !main_owns_native_foreground
}

#[cfg(windows)]
pub(crate) fn main_window_owns_native_foreground(app: &AppHandle) -> bool {
    matches!(
        observe_main_foreground_trace(app).ownership,
        MainForegroundOwnership::MainWindow | MainForegroundOwnership::MainWindowFamily
    )
}

#[cfg(not(windows))]
pub(crate) fn main_window_owns_native_foreground(_app: &AppHandle) -> bool {
    false
}

fn find_native_snapshot(app: &AppHandle) -> Result<NativeFocusSnapshot, LifecycleError> {
    let main = app
        .get_webview_window("main")
        .ok_or(LifecycleError::WindowFailed)?;
    let find = app
        .get_webview_window("find")
        .ok_or(LifecycleError::WindowFailed)?;
    let main_focused = main
        .is_focused()
        .map_err(|_| LifecycleError::WindowFailed)?;
    let find_focused = find
        .is_focused()
        .map_err(|_| LifecycleError::WindowFailed)?;
    let main_hwnd = main.hwnd().map_err(|_| LifecycleError::WindowFailed)?;
    let find_hwnd = find.hwnd().map_err(|_| LifecycleError::WindowFailed)?;
    let foreground_hwnd = unsafe { GetForegroundWindow() };
    let foreground = if foreground_hwnd == main_hwnd {
        ForegroundWindow::Main
    } else if foreground_hwnd == find_hwnd {
        ForegroundWindow::Find
    } else {
        ForegroundWindow::Other
    };
    Ok(normalize_native_focus_snapshot(
        main_focused,
        find_focused,
        foreground,
    ))
}

pub(crate) fn start_find_transfer(
    app: &AppHandle,
    controller: &FindWindowController,
    registries: &ResultRegistries,
) -> Result<(), LifecycleError> {
    let initial = find_native_snapshot(app)?;
    let Some(plan) = controller.admit_queued_transfer(initial, Instant::now()) else {
        return Ok(());
    };
    let main = app
        .get_webview_window("main")
        .ok_or(LifecycleError::WindowFailed)?;
    let find = app
        .get_webview_window("find")
        .ok_or(LifecycleError::WindowFailed)?;
    let main_visible = main
        .is_visible()
        .map_err(|_| LifecycleError::WindowFailed)?;
    let find_visible = find
        .is_visible()
        .map_err(|_| LifecycleError::WindowFailed)?;
    let main_topmost = main
        .is_always_on_top()
        .map_err(|_| LifecycleError::WindowFailed)?;
    let transfer_target = TransferTarget::Find {
        transfer_id: plan.transfer_id,
    };
    let transfers = app.state::<Arc<MainWindowTransferCoordinator>>();
    let lease = transfers
        .begin(
            transfer_target,
            MainWindowSnapshot {
                visible: main_visible,
                focused: initial.main_focused,
                always_on_top: main_topmost,
            },
        )
        .ok_or(LifecycleError::WindowFailed)?;

    if !find_visible {
        let saved_position = app.state::<SettingsStore>().find_window_position();
        let _ = place_main_window(&find, saved_position);
    }

    let native_result = main
        .set_always_on_top(false)
        .and_then(|()| find.show())
        .and_then(|()| find.set_focus())
        .and_then(|()| find.as_ref().set_focus())
        .and_then(|()| main.hide());
    if native_result.is_ok() {
        if let Some(public) = app.try_state::<Arc<crate::public_plugins::PublicPluginService>>() {
            if let Ok(manager) = public.manager() {
                manager.retire_launcher_images(true);
            }
        }
    }
    if native_result.is_err() {
        if let Some(snapshot) = transfers.rollback(&lease) {
            let _ = main.set_always_on_top(snapshot.always_on_top);
            let _ = if snapshot.visible {
                main.show()
            } else {
                main.hide()
            };
            if find_visible {
                let _ = find.show();
            } else {
                let _ = find.hide();
            }
            if snapshot.focused {
                let _ = main.set_focus();
            } else if initial.find_focused {
                let _ = find.set_focus();
            }
        }
        controller.fail_transfer_before_ownership(plan.transfer_id);
        return Err(LifecycleError::WindowFailed);
    }
    advance_find_transfer(app, controller, registries, plan.transfer_id)
}

pub(crate) fn advance_find_transfer(
    app: &AppHandle,
    controller: &FindWindowController,
    registries: &ResultRegistries,
    transfer_id: u64,
) -> Result<(), LifecycleError> {
    let transfers = app.state::<Arc<MainWindowTransferCoordinator>>();
    let target = TransferTarget::Find { transfer_id };
    let Some(lease) = transfers.current_lease(&target) else {
        return Ok(());
    };
    let snapshot = find_native_snapshot(app)?;
    let focus_result = controller.confirm_transfer_focus(transfer_id, snapshot);
    if focus_result != TransferFocusResult::CommitFindScope {
        return Ok(());
    }
    let payload = controller
        .commit_find_scope(transfer_id, registries)
        .map_err(|_| LifecycleError::InvocationExhausted)?;
    let find = app
        .get_webview_window("find")
        .ok_or(LifecycleError::WindowFailed)?;
    let emitted = find.emit("find://forwarded", &payload).is_ok();
    let finish = controller.finish_forward_emit(transfer_id, emitted, registries);
    if !emitted {
        let _ = find.hide();
        if let Some(snapshot) = transfers.rollback(&lease) {
            if let Some(main) = app.get_webview_window("main") {
                let _ = main.set_always_on_top(snapshot.always_on_top);
                let _ = if snapshot.visible {
                    main.show()
                } else {
                    main.hide()
                };
                if snapshot.focused {
                    let _ = main.set_focus();
                }
            }
        }
        return Err(LifecycleError::WindowFailed);
    }
    if !transfers.commit(&lease) {
        return Ok(());
    }
    if matches!(
        finish,
        ForwardFinish::Visible {
            snapshot_required: true
        }
    ) {
        start_find_transfer(app, controller, registries)?;
    }
    Ok(())
}

pub(crate) fn handle_find_focus_effect(
    app: &AppHandle,
    controller: &FindWindowController,
    registries: &ResultRegistries,
    effect: FocusEffect,
) -> Result<(), LifecycleError> {
    match effect {
        FocusEffect::RecheckNativeSnapshot(transfer_id) => {
            advance_find_transfer(app, controller, registries, transfer_id)
        }
        FocusEffect::RestoreMainTopmost => app
            .get_webview_window("main")
            .ok_or(LifecycleError::WindowFailed)?
            .set_always_on_top(true)
            .map_err(|_| LifecycleError::WindowFailed),
        FocusEffect::HideFind => {
            let Some(invocation_id) = controller.current_invocation() else {
                return Ok(());
            };
            let find = app
                .get_webview_window("find")
                .ok_or(LifecycleError::WindowFailed)?;
            let hidden = find.hide().is_ok();
            controller.finish_explicit_hide(&invocation_id, hidden, registries);
            hidden.then_some(()).ok_or(LifecycleError::WindowFailed)
        }
        FocusEffect::None | FocusEffect::ExpectedHideConsumed | FocusEffect::ClearAndHideMain => {
            Ok(())
        }
    }
}

pub(crate) fn install_session_end_hook(
    app: &AppHandle,
    window: &tauri::WebviewWindow,
) -> Result<(), LifecycleError> {
    let hwnd = window
        .hwnd()
        .map_err(|_| LifecycleError::SessionHookFailed)?;
    install_subclass_context_with(app.clone(), |context| unsafe {
        SetWindowSubclass(
            hwnd,
            Some(session_subclass_proc),
            SESSION_SUBCLASS_ID,
            context,
        )
        .as_bool()
    })
    .map(|_| ())
    .map_err(|_| LifecycleError::SessionHookFailed)
}

pub(crate) fn install_find_position_hook(
    app: &AppHandle,
    window: &tauri::WebviewWindow,
) -> Result<(), LifecycleError> {
    let hwnd = window
        .hwnd()
        .map_err(|_| LifecycleError::SessionHookFailed)?;
    install_subclass_context_with(app.clone(), |context| unsafe {
        SetWindowSubclass(
            hwnd,
            Some(find_position_subclass_proc),
            FIND_POSITION_SUBCLASS_ID,
            context,
        )
        .as_bool()
    })
    .map(|_| ())
    .map_err(|_| LifecycleError::SessionHookFailed)
}

#[cfg(test)]
mod tests {
    #[test]
    fn screenshot_recording_invalidates_queued_events_before_and_during_recording() {
        let coordinator = LifecycleCoordinator::default();
        let chord = crate::hotkey::command_chord("Ctrl+P").unwrap();
        let before = coordinator.capture_native_hotkey(chord).unwrap();
        coordinator.set_hotkey_recording(true).unwrap();
        assert!(coordinator.lock_native_hotkey_event(&before).is_none());
        let during = coordinator.capture_native_hotkey(chord).unwrap();
        assert!(coordinator.hotkey_recording.load(Ordering::Acquire));
        coordinator.set_hotkey_recording(false).unwrap();
        assert!(coordinator.lock_native_hotkey_event(&during).is_none());
        let after = coordinator.capture_native_hotkey(chord).unwrap();
        assert!(coordinator.lock_native_hotkey_event(&after).is_some());
    }

    #[test]
    fn screenshot_shared_gate_allows_only_one_competing_saved_chord() {
        for screenshot_first in [true, false] {
            let coordinator = Arc::new(LifecycleCoordinator::default());
            let settings = Arc::new(Mutex::new(Settings::default()));
            let chord = crate::hotkey::command_chord("Ctrl+P").unwrap().to_string();
            let wins = Arc::new(AtomicUsize::new(0));
            let mut workers = Vec::new();
            for screenshot in [screenshot_first, !screenshot_first] {
                let coordinator = Arc::clone(&coordinator);
                let settings = Arc::clone(&settings);
                let chord = chord.clone();
                let wins = Arc::clone(&wins);
                workers.push(std::thread::spawn(move || {
                    let _operation = coordinator.lock_hotkey_operation().unwrap();
                    let mut settings = settings.lock().unwrap();
                    let conflicts = if screenshot {
                        crate::screenshot::hotkey::conflicts(&settings, &chord)
                    } else {
                        crate::command_hotkeys::conflicts(
                            &settings,
                            "com.example.plugin",
                            "default",
                            &chord,
                        )
                    };
                    if conflicts {
                        return;
                    }
                    if screenshot {
                        settings.screenshot_hotkey = Some(chord);
                    } else {
                        settings.public_plugin_command_hotkeys.insert(
                            "com.example.plugin".into(),
                            std::collections::BTreeMap::from([("default".into(), chord)]),
                        );
                    }
                    wins.fetch_add(1, Ordering::Relaxed);
                }));
            }
            for worker in workers {
                worker.join().unwrap();
            }
            assert_eq!(wins.load(Ordering::Relaxed), 1);
        }
    }
    #[test]
    fn screenshot_gate_retires_queued_hotkeys_and_does_not_dispatch_shows() {
        let coordinator = std::sync::Arc::new(super::LifecycleCoordinator::default());
        let shortcut = "Ctrl+Shift+F9".parse().unwrap();
        let old = coordinator.capture_native_hotkey(shortcut).unwrap();
        let guard = coordinator.suppress_screenshot_display().unwrap();
        assert!(coordinator.capture_native_hotkey(shortcut).is_none());
        coordinator
            .request_show_with(super::ShowTarget::Launcher, |_, _| {
                panic!("selection must not dispatch queued launcher work")
            })
            .unwrap();
        drop(guard);
        assert!(coordinator.lock_native_hotkey_event(&old).is_none());
        let current = coordinator.capture_native_hotkey(shortcut).unwrap();
        assert!(coordinator.lock_native_hotkey_event(&current).is_some());
    }

    #[test]
    fn screenshot_gate_drops_pending_readiness_command() {
        let coordinator = super::LifecycleCoordinator::default();
        coordinator
            .readiness
            .lock()
            .unwrap()
            .request(super::ShowTarget::Launcher);
        let guard = coordinator.suppress_screenshot_display().unwrap();
        drop(guard);
        assert!(coordinator
            .readiness
            .lock()
            .unwrap()
            .pending_target
            .is_none());
    }
    use std::{
        cell::{Cell, RefCell},
        panic::{catch_unwind, AssertUnwindSafe},
        sync::{
            atomic::{AtomicUsize, Ordering},
            Arc, Barrier,
        },
        thread,
        time::{Duration, Instant},
    };

    use super::*;
    use crate::{
        commands::save_settings_worker_with,
        hotkey::{DoubleTapModifier, HotkeyKind, DOUBLE_ALT, DOUBLE_CTRL},
        result_registry::{QueryDomain, ResultRegistry},
    };
    use tauri_plugin_global_shortcut::Shortcut;

    const _: fn(&Arc<LifecycleCoordinator>, &AppHandle, ShowTarget) -> Result<(), LifecycleError> =
        LifecycleCoordinator::request_show;
    const _: fn(&Arc<LifecycleCoordinator>, &AppHandle) -> Result<(), LifecycleError> =
        LifecycleCoordinator::mark_setup_ready;
    const _: fn(&Arc<LifecycleCoordinator>, &AppHandle) = LifecycleCoordinator::request_tray_quit;
    const _: fn(&Arc<LifecycleCoordinator>, &AppHandle, &Settings) -> Result<(), ()> =
        LifecycleCoordinator::reconcile_runtime_settings;

    #[derive(Clone, Copy)]
    enum ReadyOrder {
        SetupFirst,
        FrontendFirst,
    }

    fn apply_ready_order(state: &mut Readiness, order: ReadyOrder) -> Vec<ShowTarget> {
        let results = match order {
            ReadyOrder::SetupFirst => [state.mark_setup_ready(), state.mark_frontend_ready()],
            ReadyOrder::FrontendFirst => [state.mark_frontend_ready(), state.mark_setup_ready()],
        };
        results.into_iter().flatten().collect()
    }

    #[test]
    fn launcher_hotkey_save_classifies_conflict_under_gate_before_effects() {
        for conflict in [true, false] {
            let coordinator = LifecycleCoordinator::default();
            let effects = Cell::new(0);
            let result = coordinator.with_launcher_hotkey_save(
                HotkeyKind::parse("Control+N").unwrap(),
                || {
                    assert!(coordinator.hotkey_operation.try_lock().is_err());
                    let mut settings = Settings::default();
                    if conflict {
                        settings.public_plugin_command_hotkeys.insert(
                            "com.example.notes".into(),
                            [("default".into(), "Ctrl+N".into())].into(),
                        );
                    }
                    settings
                },
                |_, _| {
                    assert!(coordinator.hotkey_operation.try_lock().is_err());
                    effects.set(effects.get() + 1);
                    Err(())
                },
            );
            assert_eq!(
                result,
                Err(if conflict {
                    SettingsSaveError::HotkeyConflict
                } else {
                    SettingsSaveError::Failed
                })
            );
            assert_eq!(effects.get(), usize::from(!conflict));
            assert!(coordinator.hotkey_operation.try_lock().is_ok());
        }
    }

    #[test]
    fn command_hotkey_native_queue_preserves_order_and_rejects_reassigned_binding_events() {
        let coordinator = LifecycleCoordinator::default();
        let chord = crate::hotkey::command_chord("Ctrl+K").unwrap();
        let second = crate::hotkey::command_chord("Ctrl+M").unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        sender
            .send(coordinator.capture_native_hotkey(chord).unwrap())
            .unwrap();
        sender
            .send(coordinator.capture_native_hotkey(second).unwrap())
            .unwrap();
        let first = receiver.recv().unwrap();
        let next = receiver.recv().unwrap();
        assert_eq!(first.shortcut.id(), chord.id());
        assert_eq!(next.shortcut.id(), second.id());
        assert!(coordinator.lock_native_hotkey_event(&first).is_some());
        {
            let _edit = coordinator.lock_hotkey_operation().unwrap();
            assert!(
                coordinator.capture_native_hotkey(chord).is_none(),
                "busy native presses cannot acquire a future binding"
            );
            coordinator
                .command_hotkeys
                .edit(
                    "com.example.reassigned",
                    "default",
                    Some(chord),
                    true,
                    &mut |_| Ok(()),
                    &mut |_| Ok(()),
                    || Ok(()),
                )
                .unwrap();
        }
        assert!(
            coordinator.lock_native_hotkey_event(&first).is_none(),
            "old queued press must not activate reassigned target"
        );
        let fresh = coordinator.capture_native_hotkey(chord).unwrap();
        assert!(coordinator.lock_native_hotkey_event(&fresh).is_some());
        let source = include_str!("lib.rs");
        let handler = source
            .split(".with_handler(move |app, shortcut, event|")
            .nth(1)
            .unwrap()
            .split(".build()")
            .next()
            .unwrap();
        assert!(handler.contains("capture_native_hotkey(*shortcut)"));
        assert!(handler.contains("shortcut_sender.send"));
        assert!(!handler.contains("dispatch_native_hotkey"));
        assert!(!handler.contains(".lock("));
    }

    #[test]
    fn command_hotkey_shared_gate_linearizes_competing_launcher_and_command_edits() {
        use std::collections::BTreeSet;
        fn edit(
            coordinator: &Arc<LifecycleCoordinator>,
            settings: &SettingsStore,
            native: &Mutex<BTreeSet<u32>>,
            launcher: bool,
        ) -> Result<(), ()> {
            let shortcut = crate::hotkey::command_chord("Ctrl+K").unwrap();
            let snapshot = settings.snapshot();
            let mut register = |s: Shortcut| {
                if native.lock().unwrap().insert(s.id()) {
                    Ok(())
                } else {
                    Err(())
                }
            };
            let mut unregister = |s: Shortcut| {
                if native.lock().unwrap().remove(&s.id()) {
                    Ok(())
                } else {
                    Err(())
                }
            };
            if launcher {
                if crate::command_hotkeys::launcher_conflicts(&snapshot, &shortcut.to_string()) {
                    return Err(());
                }
                coordinator.apply_hotkey_settings_transaction(
                    HotkeyBindingChange {
                        persisted: HotkeyKind::parse(&snapshot.hotkey)?,
                        requested: HotkeyKind::Chord(shortcut),
                        autostart: false,
                    },
                    (&mut register, &mut unregister),
                    (|_| Ok(()), || Ok(())),
                    (|| Ok(false), |_| Ok(())),
                    || settings.update_hotkey(shortcut.to_string()).map_err(|_| ()),
                )
            } else {
                if crate::command_hotkeys::conflicts(
                    &snapshot,
                    "com.example.notes",
                    "default",
                    &shortcut.to_string(),
                ) {
                    return Err(());
                }
                coordinator.command_hotkeys.edit(
                    "com.example.notes",
                    "default",
                    Some(shortcut),
                    true,
                    &mut register,
                    &mut unregister,
                    || {
                        settings
                            .set_command_hotkey(
                                "com.example.notes",
                                "default",
                                Some(shortcut.to_string()),
                            )
                            .map_err(|_| ())
                    },
                )
            }
        }
        for launcher_first in [true, false] {
            let directory = std::env::temp_dir().join(format!(
                "uipilot-command-hotkey-gate-{}-{launcher_first}",
                std::process::id()
            ));
            let settings = SettingsStore::load(&directory).unwrap();
            let coordinator = Arc::new(LifecycleCoordinator::default());
            let native = Arc::new(Mutex::new(BTreeSet::new()));
            let (acquired_tx, acquired_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let first = {
                let coordinator = Arc::clone(&coordinator);
                let settings = settings.clone();
                let native = Arc::clone(&native);
                std::thread::spawn(move || {
                    let _gate = coordinator.lock_hotkey_operation().unwrap();
                    acquired_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    edit(&coordinator, &settings, &native, launcher_first)
                })
            };
            acquired_rx.recv().unwrap();
            let second = {
                let coordinator = Arc::clone(&coordinator);
                let settings = settings.clone();
                let native = Arc::clone(&native);
                std::thread::spawn(move || {
                    let _gate = coordinator.lock_hotkey_operation().unwrap();
                    edit(&coordinator, &settings, &native, !launcher_first)
                })
            };
            release_tx.send(()).unwrap();
            assert!(first.join().unwrap().is_ok());
            assert!(second.join().unwrap().is_err());
            assert_eq!(native.lock().unwrap().len(), 1);
            assert_eq!(
                coordinator.command_hotkeys.entries().len(),
                usize::from(!launcher_first)
            );
            assert_eq!(
                coordinator
                    .runtime_settings
                    .lock()
                    .unwrap()
                    .registered
                    .len(),
                usize::from(launcher_first)
            );
            let saved = settings.snapshot();
            assert_eq!(
                saved.public_plugin_command_hotkeys.is_empty(),
                launcher_first
            );
            assert_eq!(saved.hotkey == Settings::default().hotkey, !launcher_first);
            assert!(directory.starts_with(std::env::temp_dir()));
            std::fs::remove_dir_all(directory).unwrap();
        }
    }

    #[test]
    fn command_hotkey_readiness_keeps_identity_in_last_request_slot() {
        let mut state = Readiness::default();
        let entry = |command: &str| crate::command_hotkeys::CommandEntry {
            plugin_id: "com.example.notes".into(),
            command_id: command.into(),
            hotkey: "control+KeyN".into(),
            binding_revision: "1".into(),
        };
        state.request_command(ShowTarget::Launcher, Some(entry("a")));
        state.request_command(ShowTarget::Launcher, Some(entry("b")));
        state.setup_ready = true;
        state.frontend_ready = true;
        assert_eq!(
            state.take_request_if_ready().unwrap().command_entry,
            Some(entry("b"))
        );
        state.frontend_ready = false;
        state.request_command(ShowTarget::Launcher, Some(entry("a")));
        state.request_command(ShowTarget::Settings, None);
        state.frontend_ready = true;
        assert_eq!(
            state.take_request_if_ready(),
            Some(ShowRequest {
                target: ShowTarget::Settings,
                command_entry: None,
                builtin_entry: None
            })
        );
    }

    #[test]
    fn builtin_hotkey_readiness_preserves_identity_and_serializes_atomic_show() {
        use crate::settings::ManagedBuiltinFeature as F;
        let shortcut = crate::hotkey::command_chord("Ctrl+Q").unwrap();
        let binding = crate::screenshot::hotkey::Binding {
            shortcut,
            revision: 1,
        };
        let mut state = Readiness::default();
        assert!(state.request_builtin(F::Quicklinks, binding).is_none());
        state.setup_ready = true;
        state.frontend_ready = true;
        let request = state.take_request_if_ready().unwrap();
        assert_eq!(request.builtin_entry, Some((F::Quicklinks, binding)));
        let payload = LauncherShown {
            invocation_id: "1".into(),
            target: request.target,
            notice: None,
            selection_translation: None,
            command_entry: None,
            builtin_entry: request.builtin_entry.map(|(feature, _)| feature),
        };
        let json = serde_json::to_value(payload).unwrap();
        assert_eq!(json["builtinEntry"], "quicklinks");
        assert!(json.get("commandEntry").is_none());
    }

    #[test]
    fn native_foreground_main_suppresses_hotkey_show_dispatch() {
        assert!(!should_dispatch_hotkey_show(true));
        assert!(should_dispatch_hotkey_show(false));
    }

    #[test]
    fn main_foreground_ownership_accepts_only_main_window_family() {
        assert_eq!(
            classify_main_foreground_ownership(10, 10, 10, 10, false),
            MainForegroundOwnership::MainWindow
        );
        assert_eq!(
            classify_main_foreground_ownership(10, 20, 10, 10, true),
            MainForegroundOwnership::MainWindowFamily
        );
        assert_eq!(
            classify_main_foreground_ownership(10, 30, 30, 10, false),
            MainForegroundOwnership::MainWindowFamily
        );
        assert_eq!(
            classify_main_foreground_ownership(10, 40, 40, 40, false),
            MainForegroundOwnership::Other
        );
        assert_eq!(
            classify_main_foreground_ownership(0, 10, 10, 10, true),
            MainForegroundOwnership::Other
        );
    }

    #[test]
    fn foreground_window_normalizes_webview_child_focus_false_negatives() {
        for (main_focused, find_focused, foreground, expected) in [
            (
                false,
                false,
                ForegroundWindow::Main,
                NativeFocusSnapshot {
                    main_focused: true,
                    find_focused: false,
                    foreground: ForegroundWindow::Main,
                },
            ),
            (
                false,
                false,
                ForegroundWindow::Find,
                NativeFocusSnapshot {
                    main_focused: false,
                    find_focused: true,
                    foreground: ForegroundWindow::Find,
                },
            ),
            (
                true,
                true,
                ForegroundWindow::Main,
                NativeFocusSnapshot {
                    main_focused: true,
                    find_focused: false,
                    foreground: ForegroundWindow::Main,
                },
            ),
        ] {
            assert_eq!(
                normalize_native_focus_snapshot(main_focused, find_focused, foreground),
                expected
            );
        }
    }

    #[test]
    fn dispatch_and_wait_returns_operation_result_from_dispatch_thread() {
        let caller = thread::current().id();
        let observed = Arc::new(Mutex::new(None));
        let observed_for_operation = Arc::clone(&observed);

        assert_eq!(
            dispatch_and_wait(
                |operation| {
                    thread::spawn(operation).join().map_err(|_| ())?;
                    Ok(())
                },
                move || {
                    *observed_for_operation.lock().unwrap() = Some(thread::current().id());
                    Ok(())
                },
            ),
            Ok(())
        );
        assert_ne!(*observed.lock().unwrap(), Some(caller));
    }

    #[test]
    fn dispatch_and_wait_propagates_operation_failure() {
        assert_eq!(
            dispatch_and_wait(
                |operation| {
                    operation();
                    Ok(())
                },
                || Err(()),
            ),
            Err(())
        );
    }

    #[test]
    fn dispatch_and_wait_stops_on_dispatch_rejection() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_operation = Arc::clone(&calls);

        assert_eq!(
            dispatch_and_wait(
                |_| Err(()),
                move || {
                    calls_for_operation.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                },
            ),
            Err(())
        );
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn dispatch_and_wait_maps_dropped_operation_to_error() {
        assert_eq!(
            dispatch_and_wait(
                |operation| {
                    drop(operation);
                    Ok(())
                },
                || Ok(()),
            ),
            Err(())
        );
    }

    #[test]
    fn uninstall_slot_reinserts_failed_handle_and_retries() {
        let slot = Mutex::new(Some("handle"));

        assert_eq!(uninstall_slot_with(&slot, Err), Err(()));
        assert_eq!(*slot.lock().unwrap(), Some("handle"));

        assert_eq!(uninstall_slot_with(&slot, |_| Ok(())), Ok(()));
        assert_eq!(*slot.lock().unwrap(), None);
    }

    #[test]
    fn system_end_returns_while_save_waits_for_main_thread() {
        let coordinator = coordinator_for_test();
        let worker_coordinator = Arc::clone(&coordinator);
        let (operation_sender, operation_receiver) = std::sync::mpsc::sync_channel(1);
        let worker = thread::spawn(move || {
            let _reservation = worker_coordinator.reserve_critical().unwrap();
            let _runtime = worker_coordinator.runtime_settings.lock().unwrap();
            dispatch_and_wait(
                move |operation| operation_sender.send(operation).map_err(|_| ()),
                || Ok(()),
            )
        });
        let operation = operation_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("save worker must reach the main-thread wait");

        let system_coordinator = Arc::clone(&coordinator);
        let marker_calls = Arc::new(AtomicUsize::new(0));
        let system_marker_calls = Arc::clone(&marker_calls);
        let (decision_sender, decision_receiver) = std::sync::mpsc::sync_channel(1);
        let system = thread::spawn(move || {
            let decision = system_coordinator.run_system_end_nonblocking_with(
                Instant::now(),
                || {
                    system_marker_calls.fetch_add(1, Ordering::Relaxed);
                    CleanResult::Succeeded
                },
                || {},
            );
            decision_sender.send(decision).unwrap();
        });

        let decision_before_operation = decision_receiver.recv_timeout(Duration::from_secs(1));
        operation();
        assert_eq!(worker.join().unwrap(), Ok(()));
        let decision = decision_before_operation
            .or_else(|_| decision_receiver.recv_timeout(Duration::from_secs(1)));
        system.join().unwrap();

        assert_eq!(
            decision.expect("system end must return before the main-thread operation runs"),
            CleanDecision::ObserveOnly
        );
        assert_eq!(marker_calls.load(Ordering::Relaxed), 0);
        assert_eq!(
            exit_snapshot(&coordinator),
            (
                ExitState::SystemEnding,
                0,
                CleanAttempt::Finished(CleanResult::TimedOut)
            )
        );
    }

    #[test]
    fn exit_uninstall_does_not_wait_for_runtime_settings_lock() {
        let coordinator = coordinator_for_test();
        let holder_coordinator = Arc::clone(&coordinator);
        let (held_sender, held_receiver) = std::sync::mpsc::sync_channel(1);
        let (release_sender, release_receiver) = std::sync::mpsc::sync_channel(1);
        let holder = thread::spawn(move || {
            let _runtime = holder_coordinator.runtime_settings.lock().unwrap();
            held_sender.send(()).unwrap();
            release_receiver.recv().unwrap();
        });
        held_receiver
            .recv_timeout(Duration::from_secs(1))
            .expect("runtime settings lock must be held");

        let exit_coordinator = Arc::clone(&coordinator);
        let (done_sender, done_receiver) = std::sync::mpsc::sync_channel(1);
        let uninstaller = thread::spawn(move || {
            exit_coordinator.uninstall_hook_for_exit();
            done_sender.send(()).unwrap();
        });

        let completed_while_locked = done_receiver.recv_timeout(Duration::from_secs(1));
        release_sender.send(()).unwrap();
        holder.join().unwrap();
        uninstaller.join().unwrap();
        assert!(
            completed_while_locked.is_ok(),
            "exit uninstall must not acquire runtime_settings"
        );
    }

    #[test]
    fn file_index_handlers_run_after_exit_lock_release() {
        let source = include_str!("lifecycle.rs").replace("\r\n", "\n");
        let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();

        let tray = production
            .split("pub(crate) fn request_tray_quit")
            .nth(1)
            .and_then(|tail| tail.split("fn run_system_end(").next())
            .expect("tray quit source markers are missing");
        let start = tray
            .find("let start = self.begin_tray_clean_start")
            .unwrap();
        let file_index = tray.find("let file_index = Arc::clone").unwrap();
        let cleaning = tray.find("file_index.start_cleaning_until(").unwrap();
        let spawn = tray.find("spawn_blocking").unwrap();
        assert!(start < file_index && file_index < cleaning && cleaning < spawn);
        assert!(tray.contains("show_index.return_running(start.attempt_epoch);"));
        assert!(tray.contains("exit_index.enter_terminal();"));

        let system_end = production
            .split("fn run_system_end(")
            .nth(1)
            .and_then(|tail| tail.split("pub(crate) fn should_prevent_exit").next())
            .expect("system end source markers are missing");
        assert!(system_end.contains("run_system_end_nonblocking_with"));
        assert!(system_end.contains("terminal_index.enter_terminal()"));
        assert!(!system_end.contains("wait_for_clean_change"));
    }

    #[test]
    fn production_show_main_resolves_the_managed_main_scope() {
        let source = include_str!("lifecycle.rs").replace("\r\n", "\n");
        let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let show_main = production
            .split("    fn show_main(\n")
            .nth(1)
            .and_then(|tail| tail.split("    fn show_main_with_resolver").next())
            .expect("show_main source markers are missing");
        assert!(show_main.contains("app.state::<ResultRegistries>().main().clone()"));
        assert!(!show_main.contains("app.state::<ResultRegistry>()"));
    }

    #[test]
    fn production_find_transfer_focuses_window_then_webview_before_confirmation() {
        let source = include_str!("lifecycle.rs").replace("\r\n", "\n");
        let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let transfer = production
            .split("pub(crate) fn start_find_transfer(\n")
            .nth(1)
            .and_then(|tail| tail.split("pub(crate) fn advance_find_transfer(").next())
            .expect("find transfer source markers are missing");
        let show = transfer
            .find(".and_then(|()| find.show())")
            .expect("find show is missing");
        let window_focus = transfer
            .find(".and_then(|()| find.set_focus())")
            .expect("find native window focus is missing");
        let webview_focus = transfer
            .find(".and_then(|()| find.as_ref().set_focus())")
            .expect("find webview focus is missing");
        let hide_main = transfer
            .find(".and_then(|()| main.hide())")
            .expect("main hide is missing from the successful find transfer");
        let confirmation = transfer
            .rfind("advance_find_transfer(app, controller, registries, plan.transfer_id)")
            .expect("find transfer confirmation is missing");
        assert!(show < window_focus && window_focus < webview_focus);
        assert!(webview_focus < hide_main && hide_main < confirmation);
    }

    #[test]
    fn production_show_main_focuses_the_window_then_its_webview() {
        let source = include_str!("lifecycle.rs").replace("\r\n", "\n");
        let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let show_main = production
            .split("    fn show_main(\n")
            .nth(1)
            .and_then(|tail| tail.split("    fn show_main_with_resolver").next())
            .expect("show_main source markers are missing");
        let window_focus = show_main
            .find("window.set_focus()")
            .expect("main native window focus is missing");
        let webview_focus = show_main
            .find("window.as_ref().set_focus()")
            .expect("main webview focus is missing");
        let show_generation = show_main
            .find(".host_shown()")
            .expect("main show generation marker is missing");
        let focus_ownership = show_main
            .find(".main_content_got_focus_for_show(show_generation)")
            .expect("main content focus ownership confirmation is missing");
        let native_ownership = show_main
            .find("let owns_foreground = main_window_owns_native_foreground(app)")
            .expect("main focus ownership must be confirmed by Windows");
        assert!(
            show_generation < window_focus
                && window_focus < webview_focus
                && webview_focus < native_ownership
                && native_ownership < focus_ownership
        );
    }

    #[test]
    fn stale_main_blur_is_ignored_while_main_still_owns_native_foreground() {
        assert!(should_ignore_main_focus_loss(false, false, true));
        assert!(!should_ignore_main_focus_loss(false, false, false));
        assert!(!should_ignore_main_focus_loss(true, false, true));
        assert!(!should_ignore_main_focus_loss(false, true, true));
    }

    #[test]
    fn find_forward_event_name_matches_the_frontend_listener() {
        let lifecycle = include_str!("lifecycle.rs");
        let frontend = include_str!("../../src/main.ts");
        assert!(lifecycle.contains("find.emit(\"find://forwarded\", &payload)"));
        assert!(frontend.contains("listen('find://forwarded'"));
        assert!(!lifecycle.contains("find.emit(\"find://forward\", &payload)"));
    }

    #[test]
    fn production_wiring_uses_main_wrappers_only_for_dynamic_save() {
        let source = include_str!("lifecycle.rs").replace("\r\n", "\n");
        let production = source.split("#[cfg(test)]\nmod tests").next().unwrap();
        let save = production
            .split("pub(crate) fn save_settings_transaction")
            .nth(1)
            .and_then(|tail| tail.split("fn install_production_hook(").next())
            .expect("save transaction source markers are missing");
        assert!(save.contains("install_production_hook_on_main"));
        assert!(save.contains("uninstall_production_hook_on_main"));

        let reconcile = production
            .split("pub(crate) fn reconcile_runtime_settings(")
            .nth(1)
            .and_then(|tail| {
                tail.split("pub(crate) fn reconcile_runtime_settings_with")
                    .next()
            })
            .expect("reconcile source markers are missing");
        assert!(reconcile.contains("install_production_hook("));
        assert!(!reconcile.contains("install_production_hook_on_main"));

        let tray = production
            .split("pub(crate) fn request_tray_quit")
            .nth(1)
            .and_then(|tail| tail.split("fn run_system_end(").next())
            .expect("tray quit source markers are missing");
        let quit_worker = tray
            .split("coordinator.run_tray_quit_with(")
            .nth(1)
            .expect("tray quit worker source markers are missing");
        let marker = quit_worker.find("mark_clean_close").unwrap();
        let uninstall = quit_worker.find("uninstall_hook_for_exit").unwrap();
        assert!(marker < uninstall);
        assert_eq!(tray.matches("uninstall_hook_for_exit").count(), 2);

        let system_end = production
            .split("fn run_system_end(")
            .nth(1)
            .and_then(|tail| tail.split("pub(crate) fn should_prevent_exit").next())
            .expect("system end source markers are missing");
        assert!(system_end.contains("run_system_end_nonblocking_with"));
        assert!(!system_end.contains("wait_for_clean_change"));
        assert!(!system_end.contains("uninstall_hook_for_exit"));

        let session_callback = production
            .split("unsafe extern \"system\" fn session_subclass_proc")
            .nth(1)
            .and_then(|tail| tail.split("pub(crate) fn install_session_end_hook").next())
            .expect("session callback source markers are missing");
        assert!(session_callback.contains("run_system_end(&app)"));
        assert!(session_callback.contains("clear_main_window_hwnd(hwnd.0 as isize)"));
        assert!(!session_callback.contains("uninstall_hook_for_exit"));
        assert!(!session_callback.contains("wait_for_clean_change"));
    }

    #[test]
    fn readiness_does_not_synthesize_a_startup_show() {
        for order in [ReadyOrder::SetupFirst, ReadyOrder::FrontendFirst] {
            let mut state = Readiness::default();
            assert_eq!(
                apply_ready_order(&mut state, order),
                Vec::<ShowTarget>::new()
            );
            assert_eq!(state.pending_target, None);
        }
    }

    #[test]
    fn readiness_drains_only_the_last_early_explicit_target_once() {
        for (target, order) in [
            (ShowTarget::Launcher, ReadyOrder::SetupFirst),
            (ShowTarget::Settings, ReadyOrder::FrontendFirst),
            (ShowTarget::Messages, ReadyOrder::SetupFirst),
        ] {
            let mut state = Readiness::default();
            assert_eq!(state.request(target), None);
            assert_eq!(apply_ready_order(&mut state, order), vec![target]);
            assert_eq!(state.mark_setup_ready(), None);
            assert_eq!(state.mark_frontend_ready(), None);
        }

        let mut state = Readiness::default();
        assert_eq!(state.request(ShowTarget::Launcher), None);
        assert_eq!(state.request(ShowTarget::Settings), None);
        assert_eq!(state.mark_setup_ready(), None);
        assert_eq!(state.mark_frontend_ready(), Some(ShowTarget::Settings));
        assert_eq!(state.mark_frontend_ready(), None);
    }

    #[test]
    fn readiness_returns_each_request_after_both_ready() {
        let mut state = Readiness::default();
        assert!(apply_ready_order(&mut state, ReadyOrder::SetupFirst).is_empty());

        for target in [
            ShowTarget::Launcher,
            ShowTarget::Settings,
            ShowTarget::Messages,
        ] {
            assert_eq!(state.request(target), Some(target));
            assert_eq!(state.pending_target, None);
        }
    }

    #[test]
    fn readiness_marks_are_idempotent() {
        let mut state = Readiness::default();
        assert_eq!(state.mark_setup_ready(), None);
        assert_eq!(state.mark_setup_ready(), None);
        assert_eq!(state.request(ShowTarget::Launcher), None);
        assert_eq!(state.mark_setup_ready(), None);
        assert_eq!(state.mark_frontend_ready(), Some(ShowTarget::Launcher));
        assert_eq!(state.mark_frontend_ready(), None);
    }

    #[test]
    fn saved_window_position_must_fit_one_complete_work_area() {
        let size = tauri::PhysicalSize::new(720, 420);
        let left = tauri::PhysicalRect {
            position: tauri::PhysicalPosition::new(-1920, 0),
            size: tauri::PhysicalSize::new(1920, 1040),
        };

        assert!(position_fits_work_area(
            crate::settings::WindowPosition { x: -1920, y: 0 },
            size,
            left,
        ));
        assert!(position_fits_work_area(
            crate::settings::WindowPosition { x: -720, y: 620 },
            size,
            left,
        ));
        assert!(!position_fits_work_area(
            crate::settings::WindowPosition { x: -719, y: 620 },
            size,
            left,
        ));
        assert!(!position_fits_work_area(
            crate::settings::WindowPosition { x: -1920, y: 621 },
            size,
            left,
        ));
    }

    #[test]
    fn invalid_position_falls_back_to_primary_work_area_center() {
        let primary = tauri::PhysicalRect {
            position: tauri::PhysicalPosition::new(100, 40),
            size: tauri::PhysicalSize::new(1920, 1040),
        };
        assert_eq!(
            centered_position(tauri::PhysicalSize::new(720, 420), primary),
            Some(crate::settings::WindowPosition { x: 700, y: 350 })
        );
        assert_eq!(
            centered_position(tauri::PhysicalSize::new(2000, 420), primary),
            None
        );
    }

    #[derive(Clone, Copy, Eq, PartialEq)]
    enum ShowFailure {
        None,
        Placement,
        AlwaysOnTop,
        Show,
        Focus,
        Emit,
    }

    #[derive(Default)]
    struct ShowProbe {
        trace: RefCell<Vec<String>>,
        payloads: RefCell<Vec<LauncherShown>>,
        clears: Cell<usize>,
    }

    fn run_show_case(
        coordinator: &Arc<LifecycleCoordinator>,
        target: ShowTarget,
        index: u64,
        failure: ShowFailure,
        probe: &ShowProbe,
    ) -> Result<ShowOutcome, LifecycleError> {
        let mut place_window = || {
            probe.trace.borrow_mut().push(format!("invocation-{index}"));
            probe.trace.borrow_mut().push(format!("place-{index}"));
            (failure != ShowFailure::Placement).then_some(()).ok_or(())
        };
        let mut always_on_top = || {
            probe
                .trace
                .borrow_mut()
                .push(format!("always-on-top-{index}"));
            (failure != ShowFailure::AlwaysOnTop)
                .then_some(())
                .ok_or(())
        };
        let mut show = || {
            probe.trace.borrow_mut().push(format!("show-{index}"));
            (failure != ShowFailure::Show).then_some(()).ok_or(())
        };
        let mut focus = || {
            probe.trace.borrow_mut().push(format!("focus-{index}"));
            (failure != ShowFailure::Focus).then_some(()).ok_or(())
        };
        let mut registry_on_show = |invocation_id: String| {
            assert_eq!(invocation_id, format!("invocation-{index}"));
            probe
                .trace
                .borrow_mut()
                .push(format!("registry-on-show-{index}"));
        };
        let mut emit = |payload: &LauncherShown| {
            probe.trace.borrow_mut().push(format!("emit-{index}"));
            probe.payloads.borrow_mut().push(payload.clone());
            (failure != ShowFailure::Emit).then_some(()).ok_or(())
        };
        let mut clear_and_hide = || {
            probe.clears.set(probe.clears.get() + 1);
            probe.trace.borrow_mut().push(format!("clear-{index}"));
        };
        let mut operations = ShowMainClosures {
            place_window: &mut place_window,
            always_on_top: &mut always_on_top,
            show: &mut show,
            focus: &mut focus,
            registry_on_show: &mut registry_on_show,
            emit: &mut emit,
            clear_and_hide: &mut clear_and_hide,
        };
        coordinator.show_main_core(target, &mut operations)
    }

    #[test]
    fn show_serializes_two_ready_requests_in_registry_event_order() {
        let coordinator = coordinator_for_test();
        coordinator
            .mark_setup_ready_with(|_| panic!("setup ready must not synthesize show"))
            .unwrap();
        coordinator
            .mark_frontend_ready_with(|_| panic!("frontend ready must not synthesize show"))
            .unwrap();
        let probe = ShowProbe::default();

        for index in 1..=2 {
            coordinator
                .request_show_with(ShowTarget::Launcher, |coordinator, target| {
                    probe.trace.borrow_mut().push(format!("dispatch-{index}"));
                    let target = coordinator
                        .readiness
                        .lock()
                        .expect("readiness lock poisoned")
                        .request(target);
                    if let Some(target) = target {
                        run_show_case(&coordinator, target, index, ShowFailure::None, &probe)
                            .map_err(|_| ())?;
                    }
                    Ok(())
                })
                .unwrap();
        }

        assert_eq!(
            *probe.trace.borrow(),
            [
                "dispatch-1",
                "invocation-1",
                "place-1",
                "always-on-top-1",
                "show-1",
                "focus-1",
                "registry-on-show-1",
                "emit-1",
                "dispatch-2",
                "invocation-2",
                "place-2",
                "always-on-top-2",
                "show-2",
                "focus-2",
                "registry-on-show-2",
                "emit-2",
            ]
        );
        assert_eq!(probe.clears.get(), 0);
        assert_eq!(probe.payloads.borrow().len(), 2);
        assert_eq!(exit_snapshot(&coordinator).1, 0);
    }

    #[test]
    fn show_dispatch_failure_has_zero_side_effects() {
        let coordinator = coordinator_for_test();
        let dispatched = Cell::new(0);
        assert_eq!(
            coordinator.request_show_with(ShowTarget::Launcher, |_, _| {
                dispatched.set(dispatched.get() + 1);
                Err(())
            }),
            Err(LifecycleError::MainThreadDispatchFailed)
        );
        assert_eq!(dispatched.get(), 1);
        assert_eq!(coordinator.next_invocation.load(Ordering::Relaxed), 0);
        assert_eq!(
            coordinator
                .readiness
                .lock()
                .expect("readiness lock poisoned")
                .pending_target,
            None
        );
        assert_eq!(exit_snapshot(&coordinator).1, 0);
    }

    #[test]
    fn show_window_and_emit_failures_clear_once_while_placement_continues() {
        for failure in [
            ShowFailure::AlwaysOnTop,
            ShowFailure::Show,
            ShowFailure::Focus,
            ShowFailure::Emit,
        ] {
            let coordinator = coordinator_for_test();
            let probe = ShowProbe::default();
            assert_eq!(
                run_show_case(&coordinator, ShowTarget::Launcher, 1, failure, &probe,),
                Err(LifecycleError::WindowFailed)
            );
            assert_eq!(probe.clears.get(), 1);
            assert_eq!(exit_snapshot(&coordinator).1, 0);
        }

        let coordinator = coordinator_for_test();
        let probe = ShowProbe::default();
        assert_eq!(
            run_show_case(
                &coordinator,
                ShowTarget::Launcher,
                1,
                ShowFailure::Placement,
                &probe,
            ),
            Ok(ShowOutcome::Shown)
        );
        assert_eq!(probe.clears.get(), 0);

        let registry = ResultRegistry::default();
        registry.on_show("old".into());
        assert!(registry
            .begin_query(QueryDomain::Application, "old", 1)
            .is_some());
        let hides = Cell::new(0);
        let mut place_window = || Ok(());
        let mut always_on_top = || Ok(());
        let mut show = || Ok(());
        let mut focus = || Err(());
        let mut registry_on_show = |id| registry.on_show(id);
        let mut emit = |_: &LauncherShown| Ok(());
        let mut clear_and_hide = || {
            registry.hide_and_clear();
            hides.set(hides.get() + 1);
        };
        let mut operations = ShowMainClosures {
            place_window: &mut place_window,
            always_on_top: &mut always_on_top,
            show: &mut show,
            focus: &mut focus,
            registry_on_show: &mut registry_on_show,
            emit: &mut emit,
            clear_and_hide: &mut clear_and_hide,
        };
        assert_eq!(
            coordinator_for_test().show_main_core(ShowTarget::Launcher, &mut operations),
            Err(LifecycleError::WindowFailed)
        );
        assert_eq!(hides.get(), 1);
        assert!(registry
            .begin_query(QueryDomain::Application, "old", 2)
            .is_none());
    }

    #[test]
    fn show_non_running_state_is_ignored_before_invocation() {
        for state in [
            ExitState::Cleaning,
            ExitState::Clean,
            ExitState::SystemEnding,
        ] {
            let coordinator = coordinator_for_test();
            coordinator
                .exit_gate
                .lock()
                .expect("exit gate lock poisoned")
                .state = state;
            let probe = ShowProbe::default();
            let resolutions = Cell::new(0);
            let observations = Cell::new(0);
            assert_eq!(
                coordinator.show_main_with_resolver(
                    || {
                        observations.set(observations.get() + 1);
                        coordinator.observe_exit()
                    },
                    || {
                        resolutions.set(resolutions.get() + 1);
                        run_show_case(
                            &coordinator,
                            ShowTarget::Launcher,
                            1,
                            ShowFailure::None,
                            &probe,
                        )
                    },
                ),
                Ok(None)
            );
            assert_eq!(observations.get(), 1);
            assert_eq!(resolutions.get(), 0);
            assert!(probe.trace.borrow().is_empty());
            assert_eq!(coordinator.next_invocation.load(Ordering::Relaxed), 0);
        }

        let coordinator = coordinator_for_test();
        let probe = ShowProbe::default();
        let observations = Cell::new(0);
        let resolutions = Cell::new(0);
        assert_eq!(
            coordinator.show_main_with_resolver(
                || {
                    observations.set(observations.get() + 1);
                    coordinator.observe_exit()
                },
                || {
                    resolutions.set(resolutions.get() + 1);
                    coordinator
                        .exit_gate
                        .lock()
                        .expect("exit gate lock poisoned")
                        .state = ExitState::Cleaning;
                    run_show_case(
                        &coordinator,
                        ShowTarget::Launcher,
                        1,
                        ShowFailure::None,
                        &probe,
                    )
                },
            ),
            Ok(Some(ShowOutcome::Shown))
        );
        assert_eq!(observations.get(), 1);
        assert_eq!(resolutions.get(), 1);
    }

    #[test]
    fn show_target_notice_keeps_first_pending_notice() {
        let coordinator = coordinator_for_test();
        coordinator.set_notice_once(LifecycleNotice::SettingsFailed);
        let probe = ShowProbe::default();
        assert_eq!(
            run_show_case(
                &coordinator,
                ShowTarget::Settings,
                1,
                ShowFailure::None,
                &probe,
            ),
            Ok(ShowOutcome::Shown)
        );
        assert_eq!(
            probe.payloads.borrow()[0].notice,
            Some(LifecycleNotice::SettingsFailed)
        );
        assert_eq!(*coordinator.pending_notice.lock().unwrap(), None);

        coordinator.set_notice_once(LifecycleNotice::SettingsFailed);
        assert_eq!(
            run_show_case(
                &coordinator,
                ShowTarget::Settings,
                2,
                ShowFailure::Emit,
                &probe,
            ),
            Err(LifecycleError::WindowFailed)
        );
        coordinator.set_notice_once(LifecycleNotice::SettingsFailed);
        assert_eq!(
            *coordinator.pending_notice.lock().unwrap(),
            Some(LifecycleNotice::SettingsFailed)
        );
    }

    #[test]
    fn show_invocation_overflow_and_payload_serialization_are_fixed() {
        let coordinator = coordinator_for_test();
        coordinator
            .next_invocation
            .store(u64::MAX, Ordering::Relaxed);
        let probe = ShowProbe::default();
        assert_eq!(
            run_show_case(
                &coordinator,
                ShowTarget::Launcher,
                1,
                ShowFailure::None,
                &probe,
            ),
            Err(LifecycleError::InvocationExhausted)
        );
        assert!(probe.trace.borrow().is_empty());
        assert_eq!(exit_snapshot(&coordinator).1, 0);

        for (target, expected) in [
            (ShowTarget::Launcher, "launcher"),
            (ShowTarget::Settings, "settings"),
            (ShowTarget::Messages, "messages"),
        ] {
            let value = serde_json::to_value(LauncherShown {
                selection_translation: None,
                command_entry: None,
                builtin_entry: None,
                invocation_id: "invocation-1".into(),
                target,
                notice: Some(LifecycleNotice::SettingsFailed),
            })
            .unwrap();
            assert_eq!(value["target"], expected);
            assert_eq!(value["notice"], "settingsFailed");
        }
    }

    fn coordinator_for_test() -> Arc<LifecycleCoordinator> {
        Arc::new(LifecycleCoordinator::default())
    }

    #[test]
    fn result_paste_lease_tracks_state_generation_separately_from_capture() {
        let coordinator = LifecycleCoordinator::default();
        coordinator.capture_foreground_for_show_with(
            false,
            ForegroundObservation::External { hwnd: 42, pid: 99 },
        );
        let old = coordinator.result_paste_lease_unvalidated().unwrap();
        let mut observations = 0;
        crate::result_paste::wait_for_keys_with(
            || {
                observations += 1;
                if observations == 2 {
                    coordinator
                        .capture_foreground_for_show_with(true, ForegroundObservation::UiPilot);
                }
                observations == 2
            },
            || {},
        )
        .unwrap();
        let current = coordinator.result_paste_lease_unvalidated().unwrap();
        assert_eq!(old.target, current.target);
        assert!(!coordinator.result_paste_lease_current(old));
        assert!(coordinator.result_paste_lease_current(current));
        coordinator
            .foreground_capture
            .lock()
            .unwrap()
            .capture
            .take();
        assert!(!coordinator.result_paste_lease_current(current));
        assert!(coordinator.result_paste_generation_current(current));
    }
    #[test]
    fn foreground_capture_policy_replaces_clears_and_keeps_only_visible_uipilot_repeat() {
        let coordinator = coordinator_for_test();
        coordinator.capture_foreground_for_show_with(
            false,
            ForegroundObservation::External { hwnd: 11, pid: 101 },
        );
        let captured = coordinator.foreground_capture_for_test().unwrap();
        assert_eq!((captured.hwnd, captured.pid), (11, 101));

        coordinator.capture_foreground_for_show_with(true, ForegroundObservation::UiPilot);
        assert_eq!(coordinator.foreground_capture_for_test(), Some(captured));

        coordinator.capture_foreground_for_show_with(true, ForegroundObservation::Shell);
        assert_eq!(coordinator.foreground_capture_for_test(), None);

        coordinator.capture_foreground_for_show_with(
            true,
            ForegroundObservation::External { hwnd: 22, pid: 202 },
        );
        assert_eq!(
            coordinator
                .foreground_capture_for_test()
                .map(|value| (value.hwnd, value.pid)),
            Some((22, 202)),
        );
        coordinator.capture_foreground_for_show_with(false, ForegroundObservation::UiPilot);
        assert_eq!(coordinator.foreground_capture_for_test(), None);
    }

    #[test]
    fn foreground_restore_requires_live_matching_hwnd_pid_and_non_uipilot_owner() {
        let capture = ForegroundCapture {
            show_generation: 1,
            hwnd: 44,
            pid: 404,
        };
        assert!(restore_capture_matches(capture, true, 404, 505));
        assert!(!restore_capture_matches(capture, false, 404, 505));
        assert!(!restore_capture_matches(capture, true, 405, 505));
        assert!(!restore_capture_matches(capture, true, 404, 404));
    }

    #[test]
    fn clipboard_paste_target_requires_matching_external_foreground_after_restore() {
        let target = ClipboardPasteTarget {
            show_generation: 1,
            hwnd: 44,
            pid: 404,
        };
        assert!(clipboard_paste_target_matches(
            target,
            ForegroundObservation::External { hwnd: 44, pid: 404 }
        ));
        assert!(!clipboard_paste_target_matches(
            target,
            ForegroundObservation::External { hwnd: 45, pid: 404 }
        ));
        assert!(!clipboard_paste_target_matches(
            target,
            ForegroundObservation::External { hwnd: 44, pid: 405 }
        ));
        assert!(!clipboard_paste_target_matches(
            target,
            ForegroundObservation::UiPilot
        ));
        assert!(!clipboard_paste_target_matches(
            target,
            ForegroundObservation::Shell
        ));
        assert!(!clipboard_paste_target_matches(
            target,
            ForegroundObservation::Missing
        ));
    }

    fn exit_snapshot(coordinator: &LifecycleCoordinator) -> (ExitState, usize, CleanAttempt) {
        let gate = coordinator
            .exit_gate
            .lock()
            .expect("exit gate lock poisoned");
        (gate.state, gate.in_flight_critical, gate.clean_attempt)
    }

    #[test]
    fn update_install_rejection_restores_running_and_allows_retry() {
        let coordinator = Arc::new(LifecycleCoordinator::default());
        for reason in ["取消授权", "安装器启动失败"] {
            let start = coordinator.begin_update_clean();
            let result = coordinator.run_update_with(
                start.decision,
                || true,
                || {
                    assert!(coordinator.reserve_critical().is_err());
                    assert_eq!(
                        coordinator.begin_update_clean().decision,
                        CleanDecision::ObserveOnly
                    );
                    assert_eq!(
                        coordinator.begin_tray_clean(Instant::now()),
                        CleanDecision::ObserveOnly
                    );
                    Err(reason.to_owned())
                },
            );
            assert_eq!(result.unwrap_err(), reason);
            assert!(coordinator.reserve_critical().is_ok());
            assert_eq!(coordinator.file_index_phase(), FileIndexPhase::Running);
        }
    }

    #[test]
    fn update_install_does_not_launch_if_saving_fails_or_system_end_wins() {
        for system_end in [false, true] {
            let coordinator = LifecycleCoordinator::default();
            let start = coordinator.begin_update_clean();
            let result = coordinator.run_update_with(
                start.decision,
                || {
                    if system_end {
                        coordinator.begin_system_end_nonblocking(Instant::now());
                    }
                    system_end
                },
                || panic!("installation must not run"),
            );
            assert!(result.is_err());
            let expected = if system_end {
                ExitState::SystemEnding
            } else {
                ExitState::Running
            };
            assert_eq!(coordinator.observe_exit(), expected);
        }
    }

    #[test]
    fn update_install_wait_expiration_returns_running_without_touching_installer() {
        let coordinator = Arc::new(LifecycleCoordinator::default());
        let _in_flight = coordinator.reserve_critical().unwrap();
        let start = coordinator.begin_user_clean(CleanOwner::Update, Instant::now());
        let result = coordinator.run_update_with(
            start.decision,
            || panic!("cannot save before critical work drains"),
            || panic!("cannot launch before critical work drains"),
        );
        assert!(result.is_err());
        assert_eq!(coordinator.observe_exit(), ExitState::Running);
    }

    fn complete_requested_clean<F>(
        coordinator: &LifecycleCoordinator,
        decision: CleanDecision,
        marker: F,
    ) -> CleanDecision
    where
        F: FnOnce() -> CleanResult,
    {
        assert_eq!(decision, CleanDecision::CallMarker);
        coordinator.complete_clean(marker())
    }

    #[derive(Default)]
    struct AttemptTrace {
        next: u64,
        active: Option<u64>,
    }

    impl AttemptTrace {
        fn begin<F>(&mut self, coordinator: &LifecycleCoordinator, begin: F) -> (u64, CleanDecision)
        where
            F: FnOnce() -> CleanDecision,
        {
            let was_idle = matches!(exit_snapshot(coordinator).2, CleanAttempt::Idle);
            let decision = begin();
            let is_idle = matches!(exit_snapshot(coordinator).2, CleanAttempt::Idle);
            if was_idle && !is_idle {
                self.next += 1;
                self.active = Some(self.next);
            }
            (self.active.expect("attempt trace must be active"), decision)
        }

        fn observe(&self) -> u64 {
            self.active.expect("attempt trace must be active")
        }

        fn clear_if_idle(&mut self, coordinator: &LifecycleCoordinator) {
            if matches!(exit_snapshot(coordinator).2, CleanAttempt::Idle) {
                self.active = None;
            }
        }
    }

    #[test]
    fn critical_reservation_releases_once_on_drop() {
        let coordinator = coordinator_for_test();
        let reservation = coordinator.reserve_critical().unwrap();
        assert_eq!(exit_snapshot(&coordinator).1, 1);

        let waiting = Arc::clone(&coordinator);
        let barrier = Arc::new(Barrier::new(2));
        let waiting_barrier = Arc::clone(&barrier);
        let waiter = thread::spawn(move || {
            let gate = waiting.exit_gate.lock().expect("exit gate lock poisoned");
            waiting_barrier.wait();
            let (gate, timeout) = waiting
                .critical_changed
                .wait_timeout_while(gate, Duration::from_secs(1), |gate| {
                    gate.in_flight_critical != 0
                })
                .expect("exit gate lock poisoned");
            assert!(!timeout.timed_out());
            assert_eq!(gate.in_flight_critical, 0);
        });

        barrier.wait();
        drop(reservation);
        waiter.join().unwrap();
        assert_eq!(exit_snapshot(&coordinator).1, 0);
    }

    #[test]
    fn critical_reservation_rejects_non_running_states_and_overflow() {
        let coordinator = coordinator_for_test();
        for state in [
            ExitState::Cleaning,
            ExitState::Clean,
            ExitState::SystemEnding,
        ] {
            coordinator
                .exit_gate
                .lock()
                .expect("exit gate lock poisoned")
                .state = state;
            assert_eq!(
                coordinator.reserve_critical().unwrap_err(),
                ReservationError::NotRunning
            );
        }

        let mut gate = coordinator
            .exit_gate
            .lock()
            .expect("exit gate lock poisoned");
        gate.state = ExitState::Running;
        gate.in_flight_critical = usize::MAX;
        drop(gate);
        assert_eq!(
            coordinator.reserve_critical().unwrap_err(),
            ReservationError::Overflow
        );
        assert_eq!(exit_snapshot(&coordinator).1, usize::MAX);
    }

    #[test]
    fn critical_reservation_releases_on_error_and_panic() {
        fn fail_after_reserving(
            coordinator: &Arc<LifecycleCoordinator>,
        ) -> Result<(), &'static str> {
            let _reservation = coordinator.reserve_critical().unwrap();
            Err("sentinel")
        }

        let coordinator = coordinator_for_test();
        assert_eq!(fail_after_reserving(&coordinator), Err("sentinel"));
        assert_eq!(exit_snapshot(&coordinator).1, 0);

        let panicking = Arc::clone(&coordinator);
        let result = catch_unwind(AssertUnwindSafe(move || {
            let _reservation = panicking.reserve_critical().unwrap();
            panic!("reservation panic sentinel");
        }));
        assert!(result.is_err());
        assert_eq!(exit_snapshot(&coordinator).1, 0);
    }

    #[test]
    fn critical_plain_show_state_does_not_reserve() {
        let coordinator = coordinator_for_test();
        {
            let mut readiness = coordinator
                .readiness
                .lock()
                .expect("readiness lock poisoned");
            assert_eq!(readiness.request(ShowTarget::Launcher), None);
            assert_eq!(readiness.mark_setup_ready(), None);
            assert_eq!(readiness.mark_frontend_ready(), Some(ShowTarget::Launcher));
        }
        assert_eq!(exit_snapshot(&coordinator).1, 0);
    }

    #[test]
    fn system_end_times_out_waiting_tray_without_waiting() {
        let coordinator = coordinator_for_test();
        let reservation = coordinator.reserve_critical().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        assert_eq!(
            coordinator.begin_tray_clean(deadline),
            CleanDecision::Wait { deadline }
        );
        assert_eq!(
            coordinator.begin_system_end_nonblocking(Instant::now()),
            CleanDecision::ObserveOnly
        );
        assert_eq!(
            exit_snapshot(&coordinator),
            (
                ExitState::SystemEnding,
                1,
                CleanAttempt::Finished(CleanResult::TimedOut)
            )
        );
        drop(reservation);
        assert_eq!(
            coordinator.advance_clean(Instant::now()),
            CleanDecision::ObserveOnly
        );
    }

    #[test]
    fn clean_attempt_tray_completion_cannot_revert_system_ending() {
        for result in [CleanResult::Succeeded, CleanResult::Failed] {
            let coordinator = coordinator_for_test();
            let deadline = Instant::now() + Duration::from_secs(5);
            assert_eq!(
                coordinator.begin_tray_clean(deadline),
                CleanDecision::CallMarker
            );
            assert_eq!(
                coordinator.begin_system_end_nonblocking(Instant::now()),
                CleanDecision::ObserveOnly
            );
            assert_eq!(
                coordinator.complete_clean(result),
                CleanDecision::ObserveOnly
            );
            assert_eq!(
                exit_snapshot(&coordinator),
                (ExitState::SystemEnding, 0, CleanAttempt::Finished(result))
            );
        }
    }

    #[test]
    fn clean_attempt_later_system_work_uses_a_fresh_trace_after_failure_or_timeout() {
        let marker_calls = Cell::new(0);

        let succeeded = coordinator_for_test();
        let success_deadline = Instant::now() + Duration::from_secs(5);
        let mut success_trace = AttemptTrace::default();
        let (tray_trace, tray) =
            success_trace.begin(&succeeded, || succeeded.begin_tray_clean(success_deadline));
        assert_eq!(
            complete_requested_clean(&succeeded, tray, || {
                marker_calls.set(marker_calls.get() + 1);
                CleanResult::Succeeded
            }),
            CleanDecision::Exit
        );
        assert_eq!(
            succeeded.begin_system_end_nonblocking(Instant::now()),
            CleanDecision::ObserveOnly
        );
        assert_eq!(success_trace.observe(), tray_trace);
        assert_eq!(marker_calls.get(), 1);

        marker_calls.set(0);
        let failed = coordinator_for_test();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut failed_trace = AttemptTrace::default();
        let (tray_trace, tray) = failed_trace.begin(&failed, || failed.begin_tray_clean(deadline));
        assert_eq!(
            complete_requested_clean(&failed, tray, || {
                marker_calls.set(marker_calls.get() + 1);
                CleanResult::Failed
            }),
            CleanDecision::ReturnRunning
        );
        failed_trace.clear_if_idle(&failed);
        let (system_trace, system) = failed_trace.begin(&failed, || {
            failed.begin_system_end_nonblocking(Instant::now())
        });
        assert_ne!(tray_trace, system_trace);
        assert_eq!(
            complete_requested_clean(&failed, system, || {
                marker_calls.set(marker_calls.get() + 1);
                CleanResult::Succeeded
            }),
            CleanDecision::ObserveOnly
        );
        assert_eq!(marker_calls.get(), 2);

        marker_calls.set(0);
        let timed_out = coordinator_for_test();
        let reservation = timed_out.reserve_critical().unwrap();
        let timeout_deadline = Instant::now() + Duration::from_secs(1);
        let mut timeout_trace = AttemptTrace::default();
        let (tray_trace, tray) =
            timeout_trace.begin(&timed_out, || timed_out.begin_tray_clean(timeout_deadline));
        assert_eq!(
            tray,
            CleanDecision::Wait {
                deadline: timeout_deadline
            }
        );
        assert_eq!(
            timed_out.advance_clean(timeout_deadline),
            CleanDecision::ReturnRunning
        );
        timeout_trace.clear_if_idle(&timed_out);
        drop(reservation);
        let (system_trace, system) = timeout_trace.begin(&timed_out, || {
            timed_out.begin_system_end_nonblocking(Instant::now())
        });
        assert_ne!(tray_trace, system_trace);
        assert_eq!(
            complete_requested_clean(&timed_out, system, || {
                marker_calls.set(marker_calls.get() + 1);
                CleanResult::Succeeded
            }),
            CleanDecision::ObserveOnly
        );
        assert_eq!(marker_calls.get(), 1);
    }

    #[test]
    fn clean_attempt_timeouts_and_exit_observer_are_fail_closed() {
        let tray = coordinator_for_test();
        let tray_reservation = tray.reserve_critical().unwrap();
        let tray_deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(
            tray.begin_tray_clean(tray_deadline),
            CleanDecision::Wait {
                deadline: tray_deadline
            }
        );
        assert_eq!(
            tray.advance_clean(tray_deadline),
            CleanDecision::ReturnRunning
        );
        assert_eq!(
            exit_snapshot(&tray),
            (ExitState::Running, 1, CleanAttempt::Idle)
        );
        drop(tray_reservation);

        let late_marker_calls = Cell::new(0);
        let released_tray = coordinator_for_test();
        let released_tray_reservation = released_tray.reserve_critical().unwrap();
        let released_tray_deadline = Instant::now();
        assert_eq!(
            released_tray.begin_tray_clean(released_tray_deadline),
            CleanDecision::Wait {
                deadline: released_tray_deadline
            }
        );
        drop(released_tray_reservation);
        let released_tray_decision = released_tray.advance_clean(released_tray_deadline);
        if released_tray_decision == CleanDecision::CallMarker {
            late_marker_calls.set(late_marker_calls.get() + 1);
        }
        assert_eq!(released_tray_decision, CleanDecision::ReturnRunning);
        assert_eq!(late_marker_calls.get(), 0);
        assert_eq!(
            exit_snapshot(&released_tray),
            (ExitState::Running, 0, CleanAttempt::Idle)
        );

        let shared = coordinator_for_test();
        let shared_reservation = shared.reserve_critical().unwrap();
        let shared_deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(
            shared.begin_tray_clean(shared_deadline),
            CleanDecision::Wait {
                deadline: shared_deadline
            }
        );
        assert_eq!(
            shared.begin_system_end_nonblocking(Instant::now()),
            CleanDecision::ObserveOnly
        );
        assert_eq!(
            exit_snapshot(&shared),
            (
                ExitState::SystemEnding,
                1,
                CleanAttempt::Finished(CleanResult::TimedOut)
            )
        );
        drop(shared_reservation);

        let released_shared = coordinator_for_test();
        let released_shared_reservation = released_shared.reserve_critical().unwrap();
        let released_shared_deadline = Instant::now();
        assert_eq!(
            released_shared.begin_tray_clean(released_shared_deadline),
            CleanDecision::Wait {
                deadline: released_shared_deadline
            }
        );
        assert_eq!(
            released_shared.begin_system_end_nonblocking(Instant::now()),
            CleanDecision::ObserveOnly
        );
        drop(released_shared_reservation);
        let released_shared_decision = released_shared.advance_clean(released_shared_deadline);
        if released_shared_decision == CleanDecision::CallMarker {
            late_marker_calls.set(late_marker_calls.get() + 1);
        }
        assert_eq!(released_shared_decision, CleanDecision::ObserveOnly);
        assert_eq!(late_marker_calls.get(), 0);
        assert_eq!(
            exit_snapshot(&released_shared),
            (
                ExitState::SystemEnding,
                0,
                CleanAttempt::Finished(CleanResult::TimedOut)
            )
        );

        let system = coordinator_for_test();
        let system_reservation = system.reserve_critical().unwrap();
        let system_deadline = Instant::now() + Duration::from_secs(1);
        assert_eq!(
            system.begin_system_end_nonblocking(system_deadline),
            CleanDecision::ObserveOnly
        );
        assert_eq!(
            exit_snapshot(&system),
            (
                ExitState::SystemEnding,
                1,
                CleanAttempt::Finished(CleanResult::TimedOut)
            )
        );
        drop(system_reservation);
        assert_eq!(
            system.advance_clean(Instant::now()),
            CleanDecision::ObserveOnly
        );
        assert_eq!(
            system.begin_tray_clean(Instant::now()),
            CleanDecision::ObserveOnly
        );
        assert_eq!(system.observe_exit(), ExitState::SystemEnding);
    }

    #[test]
    fn runtime_settings_startup_reconciles_persisted_values_or_sets_first_notice() {
        let coordinator = coordinator_for_test();
        let shortcut: Shortcut = "Alt+Space".parse().unwrap();
        let trace = RefCell::new(Vec::new());
        coordinator
            .reconcile_runtime_settings_with(
                "Alt+Space",
                true,
                (
                    HotkeyKind::parse,
                    |registered| {
                        assert_eq!(registered, shortcut);
                        trace.borrow_mut().push("register");
                        Ok(())
                    },
                    |_| Ok(()),
                ),
                (
                    || {
                        trace.borrow_mut().push("read-autostart");
                        Ok(false)
                    },
                    |enabled| {
                        assert!(enabled);
                        trace.borrow_mut().push("autostart-true");
                        Ok(())
                    },
                ),
            )
            .unwrap();
        assert_eq!(
            coordinator
                .runtime_settings
                .lock()
                .expect("runtime settings lock poisoned")
                .registered,
            [shortcut]
        );
        assert_eq!(
            *trace.borrow(),
            ["register", "read-autostart", "autostart-true"]
        );
        assert_eq!(*coordinator.pending_notice.lock().unwrap(), None);

        let matching = coordinator_for_test();
        let matching_registers = Cell::new(0);
        let matching_reads = Cell::new(0);
        let matching_changes = Cell::new(0);
        matching
            .reconcile_runtime_settings_with(
                "Alt+Space",
                false,
                (
                    HotkeyKind::parse,
                    |registered| {
                        assert_eq!(registered, shortcut);
                        matching_registers.set(matching_registers.get() + 1);
                        Ok(())
                    },
                    |_| Ok(()),
                ),
                (
                    || {
                        matching_reads.set(matching_reads.get() + 1);
                        Ok(false)
                    },
                    |_| {
                        matching_changes.set(matching_changes.get() + 1);
                        Ok(())
                    },
                ),
            )
            .unwrap();
        assert_eq!(matching_registers.get(), 1);
        assert_eq!(matching_reads.get(), 1);
        assert_eq!(matching_changes.get(), 0);
        assert_eq!(
            matching
                .runtime_settings
                .lock()
                .expect("runtime settings lock poisoned")
                .registered,
            [shortcut]
        );

        for register_fails in [false, true] {
            let coordinator = coordinator_for_test();
            let result = coordinator.reconcile_runtime_settings_with(
                if register_fails {
                    "Alt+Space"
                } else {
                    "not a shortcut"
                },
                false,
                (
                    HotkeyKind::parse,
                    |_| if register_fails { Err(()) } else { Ok(()) },
                    |_| Ok(()),
                ),
                (
                    || panic!("failed shortcut setup must skip autostart read"),
                    |_| panic!("failed shortcut setup must skip autostart change"),
                ),
            );
            assert_eq!(result, Err(()));
            assert!(coordinator
                .runtime_settings
                .lock()
                .expect("runtime settings lock poisoned")
                .registered
                .is_empty());
            assert_eq!(
                *coordinator.pending_notice.lock().unwrap(),
                Some(LifecycleNotice::SettingsFailed)
            );
        }

        let read_failure = coordinator_for_test();
        let read_failure_registers = Cell::new(0);
        let read_failure_changes = Cell::new(0);
        assert_eq!(
            read_failure.reconcile_runtime_settings_with(
                "Alt+Space",
                false,
                (
                    HotkeyKind::parse,
                    |registered| {
                        assert_eq!(registered, shortcut);
                        read_failure_registers.set(read_failure_registers.get() + 1);
                        Ok(())
                    },
                    |_| Ok(()),
                ),
                (
                    || Err(()),
                    |_| {
                        read_failure_changes.set(read_failure_changes.get() + 1);
                        Ok(())
                    },
                ),
            ),
            Err(())
        );
        assert_eq!(read_failure_registers.get(), 1);
        assert_eq!(read_failure_changes.get(), 0);
        assert_eq!(
            read_failure
                .runtime_settings
                .lock()
                .expect("runtime settings lock poisoned")
                .registered,
            [shortcut]
        );
        assert_eq!(
            *read_failure.pending_notice.lock().unwrap(),
            Some(LifecycleNotice::SettingsFailed)
        );

        let change_failure = coordinator_for_test();
        let change_failure_registers = Cell::new(0);
        let change_calls = Cell::new(0);
        assert_eq!(
            change_failure.reconcile_runtime_settings_with(
                "Alt+Space",
                true,
                (
                    HotkeyKind::parse,
                    |registered| {
                        assert_eq!(registered, shortcut);
                        change_failure_registers.set(change_failure_registers.get() + 1);
                        Ok(())
                    },
                    |_| Ok(()),
                ),
                (
                    || Ok(false),
                    |_| {
                        change_calls.set(change_calls.get() + 1);
                        Err(())
                    },
                ),
            ),
            Err(())
        );
        assert_eq!(change_failure_registers.get(), 1);
        assert_eq!(change_calls.get(), 1);
        assert_eq!(
            change_failure
                .runtime_settings
                .lock()
                .expect("runtime settings lock poisoned")
                .registered,
            [shortcut]
        );
        assert_eq!(
            *change_failure.pending_notice.lock().unwrap(),
            Some(LifecycleNotice::SettingsFailed)
        );
    }

    #[test]
    fn save_blocks_clean_at_every_runtime_transaction_phase() {
        #[derive(Default)]
        struct RejectedSaveCounts {
            dispatch: AtomicUsize,
            register: AtomicUsize,
            unregister: AtomicUsize,
            autostart: AtomicUsize,
            persist: AtomicUsize,
            store: AtomicUsize,
        }

        impl RejectedSaveCounts {
            fn assert_zero(&self) {
                assert_eq!(self.dispatch.load(Ordering::Relaxed), 0);
                assert_eq!(self.register.load(Ordering::Relaxed), 0);
                assert_eq!(self.unregister.load(Ordering::Relaxed), 0);
                assert_eq!(self.autostart.load(Ordering::Relaxed), 0);
                assert_eq!(self.persist.load(Ordering::Relaxed), 0);
                assert_eq!(self.store.load(Ordering::Relaxed), 0);
            }
        }

        fn assert_clean_blocked(coordinator: &LifecycleCoordinator) {
            assert_eq!(exit_snapshot(coordinator).1, 1);
            let deadline = Instant::now();
            assert_eq!(
                coordinator.begin_tray_clean(deadline),
                CleanDecision::Wait { deadline }
            );
            assert_eq!(
                coordinator.begin_system_end_nonblocking(Instant::now()),
                CleanDecision::ObserveOnly
            );
            assert!(matches!(
                exit_snapshot(coordinator),
                (
                    ExitState::SystemEnding,
                    1,
                    CleanAttempt::Finished(CleanResult::TimedOut)
                )
            ));
        }

        for phase in [
            "stale-cleanup",
            "register",
            "unregister",
            "autostart",
            "persist",
            "autostart-rollback",
            "rollback-unregister",
        ] {
            let coordinator = coordinator_for_test();
            let reserve_coordinator = Arc::clone(&coordinator);
            let worker_coordinator = Arc::clone(&coordinator);
            let stale: Shortcut = "Shift+Space".parse().unwrap();
            let old: Shortcut = "Alt+Space".parse().unwrap();
            let requested: Shortcut = "Ctrl+Space".parse().unwrap();
            let mut state = RuntimeSettings {
                registered: if phase == "stale-cleanup" {
                    vec![stale, old]
                } else {
                    vec![old]
                },
                installed_hook: None,
            };
            let autostart_calls = Cell::new(0);
            let persist_fails = matches!(phase, "autostart-rollback" | "rollback-unregister");
            let result = tauri::async_runtime::block_on(save_settings_worker_with(
                move || reserve_coordinator.reserve_critical().map_err(|_| ()),
                move |reservation| {
                    let _reservation = reservation;
                    let result = state.apply_hotkey_binding(
                        HotkeyBindingChange {
                            persisted: HotkeyKind::Chord(old),
                            requested: HotkeyKind::Chord(requested),
                            autostart: true,
                        },
                        (
                            |_| {
                                if phase == "register" {
                                    assert_clean_blocked(&worker_coordinator);
                                }
                                Ok(())
                            },
                            |shortcut| {
                                if (phase == "stale-cleanup" && shortcut == stale)
                                    || (phase == "unregister" && shortcut == old)
                                    || (phase == "rollback-unregister" && shortcut == requested)
                                {
                                    assert_clean_blocked(&worker_coordinator);
                                }
                                Ok(())
                            },
                        ),
                        (
                            |_| panic!("chord transaction must not install a hook"),
                            || panic!("chord transaction must not uninstall a hook"),
                        ),
                        (
                            || Ok(false),
                            |_| {
                                let call = autostart_calls.get() + 1;
                                autostart_calls.set(call);
                                if (phase == "autostart" && call == 1)
                                    || (phase == "autostart-rollback" && call == 2)
                                {
                                    assert_clean_blocked(&worker_coordinator);
                                }
                                Ok(())
                            },
                        ),
                        || {
                            if phase == "persist" {
                                assert_clean_blocked(&worker_coordinator);
                            }
                            if persist_fails {
                                Err(())
                            } else {
                                Ok(())
                            }
                        },
                    );
                    result.map_err(SettingsSaveError::from)
                },
            ));
            assert_eq!(result.is_err(), persist_fails);
        }

        for state in [ExitState::Cleaning, ExitState::SystemEnding] {
            let coordinator = coordinator_for_test();
            coordinator
                .exit_gate
                .lock()
                .expect("exit gate lock poisoned")
                .state = state;
            let reserve_coordinator = Arc::clone(&coordinator);
            let counts = Arc::new(RejectedSaveCounts::default());
            let worker_counts = Arc::clone(&counts);
            let result = tauri::async_runtime::block_on(save_settings_worker_with(
                move || reserve_coordinator.reserve_critical().map_err(|_| ()),
                move |_reservation| {
                    worker_counts.dispatch.fetch_add(1, Ordering::Relaxed);
                    worker_counts.register.fetch_add(1, Ordering::Relaxed);
                    worker_counts.unregister.fetch_add(1, Ordering::Relaxed);
                    worker_counts.autostart.fetch_add(1, Ordering::Relaxed);
                    worker_counts.persist.fetch_add(1, Ordering::Relaxed);
                    worker_counts.store.fetch_add(1, Ordering::Relaxed);
                    Ok(())
                },
            ));
            assert!(result.is_err());
            counts.assert_zero();
            assert_eq!(exit_snapshot(&coordinator).1, 0);
        }
    }

    #[test]
    fn production_focus_callback_hides_without_coordinator_locks() {
        let coordinator = coordinator_for_test();
        let clear_calls = Cell::new(0);
        coordinator
            .handle_focus_event_with(false, || {
                assert!(coordinator.exit_gate.try_lock().is_ok());
                clear_calls.set(clear_calls.get() + 1);
                Ok(())
            })
            .unwrap();
        assert_eq!(clear_calls.get(), 1);
    }

    #[test]
    fn native_window_move_suppresses_only_its_focus_loss() {
        use windows::Win32::UI::WindowsAndMessaging::{WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE};

        let coordinator = coordinator_for_test();
        coordinator.observe_window_move_message(WM_ENTERSIZEMOVE);
        coordinator
            .handle_focus_event_with(false, || panic!("native move focus loss must not hide"))
            .unwrap();

        coordinator.observe_window_move_message(WM_EXITSIZEMOVE);
        let hides = Cell::new(0);
        coordinator
            .handle_focus_event_with(false, || {
                hides.set(hides.get() + 1);
                Ok(())
            })
            .unwrap();
        assert_eq!(hides.get(), 1);
    }

    #[test]
    fn settings_pin_suppresses_focus_loss_until_released() {
        let coordinator = coordinator_for_test();
        coordinator.set_settings_pinned(true);
        coordinator
            .handle_focus_event_with(false, || panic!("pinned settings must stay visible"))
            .unwrap();
        coordinator.set_settings_pinned(false);
        let hides = Cell::new(0);
        coordinator
            .handle_focus_event_with(false, || {
                hides.set(hides.get() + 1);
                Ok(())
            })
            .unwrap();
        assert_eq!(hides.get(), 1);
    }

    #[test]
    fn scoped_plugin_management_suppresses_only_focus_loss_until_drop() {
        let coordinator = coordinator_for_test();
        let hides = Cell::new(0);
        let guard = coordinator.suppress_transient_focus_loss().unwrap();
        assert!(coordinator.transient_focus_loss_suppressed());

        coordinator
            .handle_focus_event_with(false, || {
                hides.set(hides.get() + 1);
                Ok(())
            })
            .unwrap();
        coordinator
            .handle_focus_event_with(true, || panic!("focus gain must never hide"))
            .unwrap();
        assert_eq!(hides.get(), 0);

        drop(guard);
        assert!(!coordinator.transient_focus_loss_suppressed());
        coordinator
            .handle_focus_event_with(false, || {
                hides.set(hides.get() + 1);
                Ok(())
            })
            .unwrap();
        assert_eq!(hides.get(), 1);
    }

    #[test]
    fn tray_accepts_only_exact_namespaced_ids() {
        assert_eq!(
            tray_action(TRAY_OPEN_LAUNCHER),
            Some(TrayAction::Show(ShowTarget::Launcher))
        );
        assert_eq!(
            tray_action(TRAY_OPEN_SETTINGS),
            Some(TrayAction::Show(ShowTarget::Settings))
        );
        assert_eq!(tray_action(TRAY_QUIT), Some(TrayAction::Quit));
        for rejected in [
            "open-settings",
            "open-launcher",
            "quit",
            "uipilot.tray.open",
            "UIPILOT.TRAY.QUIT",
            "uipilot.tray.quit ",
            "uipilot.tray.open-launcher ",
            "",
        ] {
            assert_eq!(tray_action(rejected), None);
        }
    }

    #[test]
    fn tray_quit_starts_one_attempt_and_exits_only_after_marker_success() {
        let coordinator = coordinator_for_test();
        let deadline = Instant::now() + Duration::from_secs(1);
        let first = coordinator.begin_tray_clean(deadline);
        assert_eq!(first, CleanDecision::CallMarker);
        let repeated = coordinator.begin_tray_clean(deadline);
        assert_eq!(repeated, CleanDecision::ObserveOnly);

        let marker_calls = Cell::new(0);
        let exit_calls = Cell::new(0);
        let show_calls = Cell::new(0);
        assert_eq!(
            coordinator.run_tray_quit_with(
                repeated,
                |_| panic!("repeated quit must not wait"),
                || {
                    marker_calls.set(marker_calls.get() + 1);
                    CleanResult::Succeeded
                },
                || exit_calls.set(exit_calls.get() + 1),
                |_| show_calls.set(show_calls.get() + 1),
            ),
            CleanDecision::ObserveOnly
        );
        assert_eq!(marker_calls.get(), 0);

        assert_eq!(
            coordinator.run_tray_quit_with(
                first,
                |_| panic!("immediate marker call must not wait"),
                || {
                    marker_calls.set(marker_calls.get() + 1);
                    CleanResult::Succeeded
                },
                || {
                    assert_eq!(exit_snapshot(&coordinator).0, ExitState::Clean);
                    exit_calls.set(exit_calls.get() + 1);
                },
                |_| show_calls.set(show_calls.get() + 1),
            ),
            CleanDecision::Exit
        );
        assert_eq!(marker_calls.get(), 1);
        assert_eq!(exit_calls.get(), 1);
        assert_eq!(show_calls.get(), 0);
        assert_eq!(exit_snapshot(&coordinator).0, ExitState::Clean);
    }

    #[test]
    fn tray_quit_retries_exit_when_clean_shutdown_was_already_reached() {
        let source = include_str!("lifecycle.rs").replace("\r\n", "\n");
        let tray = source
            .split("pub(crate) fn request_tray_quit")
            .nth(1)
            .and_then(|tail| tail.split("fn run_system_end").next())
            .expect("tray quit source markers are missing");
        assert!(tray.contains("ExitState::Clean | ExitState::SystemEnding"));
        assert!(tray.contains("prepare_application_shutdown(&exit_app)"));
    }

    #[test]
    fn every_application_exit_path_stops_the_owned_everything_runtime() {
        let source = include_str!("lifecycle.rs").replace("\r\n", "\n");
        let prepare = source
            .split("fn prepare_application_shutdown(app: &AppHandle) {")
            .nth(1)
            .and_then(|tail| tail.split("fn handle_session_message_with").next())
            .expect("application shutdown helper is missing");
        assert!(prepare.contains("EverythingRuntimeSupervisor"));
        assert!(prepare.contains("runtime.shutdown();"));

        let system_end = source
            .split("fn run_system_end(&self, app: &AppHandle) {")
            .nth(1)
            .and_then(|tail| tail.split("pub(crate) fn should_prevent_exit").next())
            .expect("system-end path is missing");
        assert!(system_end.contains("runtime.shutdown();"));
        assert!(
            system_end.find("runtime.shutdown();").unwrap()
                < system_end.find("enter_terminal();").unwrap()
        );
    }

    #[test]
    fn tray_worker_handles_timeout_failure_and_system_takeover_without_extra_ui() {
        let timed_out = coordinator_for_test();
        let reservation = timed_out.reserve_critical().unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        let initial = timed_out.begin_tray_clean(deadline);
        let marker_calls = Cell::new(0);
        let exit_calls = Cell::new(0);
        let shown = RefCell::new(Vec::new());
        assert_eq!(
            timed_out.run_tray_quit_with(
                initial,
                |_| deadline,
                || {
                    marker_calls.set(marker_calls.get() + 1);
                    CleanResult::Succeeded
                },
                || exit_calls.set(exit_calls.get() + 1),
                |target| shown.borrow_mut().push(target),
            ),
            CleanDecision::ReturnRunning
        );
        assert_eq!(marker_calls.get(), 0);
        assert_eq!(exit_calls.get(), 0);
        assert_eq!(*shown.borrow(), [ShowTarget::Settings]);
        assert_eq!(*timed_out.pending_notice.lock().unwrap(), None);
        assert_eq!(exit_snapshot(&timed_out).0, ExitState::Running);
        drop(reservation);

        let failed = coordinator_for_test();
        let shown = Cell::new(0);
        assert_eq!(
            failed.run_tray_quit_with(
                failed.begin_tray_clean(deadline),
                |_| panic!("immediate marker call must not wait"),
                || CleanResult::Failed,
                || panic!("failed cleanup must not exit"),
                |_| shown.set(shown.get() + 1),
            ),
            CleanDecision::ReturnRunning
        );
        assert_eq!(shown.get(), 1);
        assert_eq!(exit_snapshot(&failed).0, ExitState::Running);

        let shared = coordinator_for_test();
        let tray = shared.begin_tray_clean(deadline);
        assert_eq!(tray, CleanDecision::CallMarker);
        assert_eq!(
            shared.begin_system_end_nonblocking(Instant::now()),
            CleanDecision::ObserveOnly
        );
        let marker_calls = Cell::new(0);
        assert_eq!(
            shared.run_tray_quit_with(
                tray,
                |_| panic!("tray owns the marker call"),
                || {
                    marker_calls.set(marker_calls.get() + 1);
                    CleanResult::Succeeded
                },
                || panic!("SystemEnding must not request app exit"),
                |_| panic!("SystemEnding must not show UI"),
            ),
            CleanDecision::ObserveOnly
        );
        assert_eq!(marker_calls.get(), 1);
        assert_eq!(exit_snapshot(&shared).0, ExitState::SystemEnding);
    }

    #[test]
    fn session_messages_query_false_and_other_continue_default_chain_once() {
        use windows::Win32::UI::WindowsAndMessaging::{WM_ENDSESSION, WM_QUERYENDSESSION};

        for (message, wparam, expected) in [
            (WM_QUERYENDSESSION, 1, 71),
            (WM_ENDSESSION, 0, 0),
            (0x0400, 0, 73),
        ] {
            let default_calls = Cell::new(0);
            let clean_calls = Cell::new(0);
            let destroy_calls = Cell::new(0);
            let result = handle_session_message_with(
                message,
                wparam,
                || {
                    default_calls.set(default_calls.get() + 1);
                    if message == WM_QUERYENDSESSION {
                        71
                    } else {
                        73
                    }
                },
                || clean_calls.set(clean_calls.get() + 1),
                || destroy_calls.set(destroy_calls.get() + 1),
            );
            assert_eq!(result, expected);
            assert_eq!(default_calls.get(), 1);
            assert_eq!(clean_calls.get(), 0);
            assert_eq!(destroy_calls.get(), 0);
        }
    }

    #[test]
    fn session_messages_true_runs_one_system_attempt_and_never_repeats_success() {
        use windows::Win32::UI::WindowsAndMessaging::WM_ENDSESSION;

        let coordinator = coordinator_for_test();
        let deadline = Instant::now() + Duration::from_secs(1);
        let marker_calls = Cell::new(0);
        let default_calls = Cell::new(0);
        assert_eq!(
            handle_session_message_with(
                WM_ENDSESSION,
                1,
                || {
                    default_calls.set(default_calls.get() + 1);
                    77
                },
                || {
                    assert_eq!(
                        coordinator.run_system_end_nonblocking_with(
                            deadline,
                            || {
                                marker_calls.set(marker_calls.get() + 1);
                                CleanResult::Succeeded
                            },
                            || {}
                        ),
                        CleanDecision::ObserveOnly
                    );
                },
                || panic!("WM_ENDSESSION must not destroy the subclass"),
            ),
            0
        );
        assert_eq!(marker_calls.get(), 1);
        assert_eq!(default_calls.get(), 1);
        assert!(matches!(
            exit_snapshot(&coordinator),
            (
                ExitState::SystemEnding,
                0,
                CleanAttempt::Finished(CleanResult::Succeeded)
            )
        ));

        assert_eq!(
            coordinator.run_system_end_nonblocking_with(
                deadline,
                || {
                    marker_calls.set(marker_calls.get() + 1);
                    CleanResult::Succeeded
                },
                || {}
            ),
            CleanDecision::ObserveOnly
        );
        assert_eq!(marker_calls.get(), 1);

        for first_result in [CleanResult::Failed, CleanResult::TimedOut] {
            let coordinator = coordinator_for_test();
            let reservation = (first_result == CleanResult::TimedOut)
                .then(|| coordinator.reserve_critical().unwrap());
            let tray = coordinator.begin_tray_clean(deadline);
            let first_marker_calls = Cell::new(0);
            let first = if first_result == CleanResult::TimedOut {
                coordinator.run_tray_quit_with(
                    tray,
                    |_| deadline,
                    || {
                        first_marker_calls.set(first_marker_calls.get() + 1);
                        CleanResult::Succeeded
                    },
                    || panic!("timed out tray attempt must not exit"),
                    |_| {},
                )
            } else {
                complete_requested_clean(&coordinator, tray, || {
                    first_marker_calls.set(first_marker_calls.get() + 1);
                    first_result
                })
            };
            assert_eq!(first, CleanDecision::ReturnRunning);
            drop(reservation);
            let system_marker_calls = Cell::new(0);
            assert_eq!(
                coordinator.run_system_end_nonblocking_with(
                    deadline,
                    || {
                        system_marker_calls.set(system_marker_calls.get() + 1);
                        CleanResult::Succeeded
                    },
                    || {}
                ),
                CleanDecision::ObserveOnly
            );
            assert_eq!(system_marker_calls.get(), 1);
            assert_eq!(
                first_marker_calls.get() + system_marker_calls.get(),
                if first_result == CleanResult::Failed {
                    2
                } else {
                    1
                }
            );
        }
    }

    #[test]
    fn session_messages_exit_and_close_decisions_are_fail_closed() {
        let coordinator = coordinator_for_test();
        for (state, prevent) in [
            (ExitState::Running, true),
            (ExitState::Cleaning, true),
            (ExitState::Clean, false),
            (ExitState::SystemEnding, false),
        ] {
            coordinator.exit_gate.lock().unwrap().state = state;
            assert_eq!(coordinator.should_prevent_exit(), prevent);
            assert_eq!(coordinator.should_prevent_close(), prevent);
            coordinator.observe_run_exit();
        }
    }

    #[test]
    fn subclass_ownership_reclaims_context_once_on_install_failure_and_destroy() {
        use windows::Win32::UI::WindowsAndMessaging::WM_NCDESTROY;

        struct DropProbe(Arc<AtomicUsize>);
        impl Drop for DropProbe {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        let failed_drops = Arc::new(AtomicUsize::new(0));
        assert!(
            install_subclass_context_with(DropProbe(Arc::clone(&failed_drops)), |_| false).is_err()
        );
        assert_eq!(failed_drops.load(Ordering::Relaxed), 1);

        let drops = Arc::new(AtomicUsize::new(0));
        let raw = install_subclass_context_with(DropProbe(Arc::clone(&drops)), |_| true).unwrap();
        let remove_calls = Cell::new(0);
        let default_calls = Cell::new(0);
        assert_eq!(
            handle_session_message_with(
                WM_NCDESTROY,
                0,
                || {
                    default_calls.set(default_calls.get() + 1);
                    79
                },
                || panic!("destroy must not clean the marker"),
                || {
                    remove_calls.set(remove_calls.get() + 1);
                    assert!(unsafe { remove_subclass_context_with::<DropProbe, _>(raw, || true) });
                },
            ),
            79
        );
        assert_eq!(remove_calls.get(), 1);
        assert_eq!(default_calls.get(), 1);
        assert_eq!(drops.load(Ordering::Relaxed), 1);

        let retained_drops = Arc::new(AtomicUsize::new(0));
        let retained_raw =
            install_subclass_context_with(DropProbe(Arc::clone(&retained_drops)), |_| true)
                .unwrap();
        let remove_calls = Cell::new(0);
        let default_calls = Cell::new(0);
        assert_eq!(
            handle_session_message_with(
                WM_NCDESTROY,
                0,
                || {
                    default_calls.set(default_calls.get() + 1);
                    assert_eq!(retained_drops.load(Ordering::Relaxed), 0);
                    83
                },
                || panic!("destroy must not clean the marker"),
                || {
                    remove_calls.set(remove_calls.get() + 1);
                    assert!(!unsafe {
                        remove_subclass_context_with::<DropProbe, _>(retained_raw, || false)
                    });
                },
            ),
            83
        );
        assert_eq!(remove_calls.get(), 1);
        assert_eq!(default_calls.get(), 1);
        assert_eq!(retained_drops.load(Ordering::Relaxed), 0);
        unsafe { reclaim_subclass_context::<DropProbe>(retained_raw) };
        assert_eq!(retained_drops.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn subclass_ownership_uses_generated_windows_abi_and_app_handle_only() {
        use windows::Win32::UI::Shell::SUBCLASSPROC;

        const _: SUBCLASSPROC = Some(session_subclass_proc);
        const _: fn(&AppHandle, &tauri::WebviewWindow) -> Result<(), LifecycleError> =
            install_session_end_hook;

        let source = include_str!("lifecycle.rs").replace("\r\n", "\n");
        let marker = ["#[cfg(", "test", ")]\nmod tests"].concat();
        let production = source.split(&marker).next().unwrap();
        for generated_api in [
            "SetWindowSubclass",
            "RemoveWindowSubclass",
            "DefSubclassProc",
        ] {
            assert!(production.contains(generated_api));
        }
        assert!(production.contains("install_subclass_context_with(app.clone()"));
        assert!(production.contains("observe_window_move_message(message)"));
        let session_callback = production
            .split("unsafe extern \"system\" fn session_subclass_proc")
            .nth(1)
            .and_then(|tail| tail.split("pub(crate) fn install_session_end_hook").next())
            .expect("session callback source markers are missing");
        assert!(session_callback.contains("save_window_position"));

        let find_callback = production
            .split(r#"unsafe extern "system" fn find_position_subclass_proc"#)
            .nth(1)
            .and_then(|tail| {
                tail.split("pub(crate) fn install_find_position_hook")
                    .next()
            })
            .expect("find position callback source markers are missing");
        assert!(find_callback.contains("save_find_window_position"));

        let transfer = production
            .split("pub(crate) fn start_find_transfer")
            .nth(1)
            .and_then(|tail| tail.split("pub(crate) fn advance_find_transfer").next())
            .expect("find transfer source markers are missing");
        let place = transfer
            .find("place_main_window")
            .expect("find placement is missing");
        let show = transfer.find("find.show()").expect("find show is missing");
        assert!(place < show);
        assert!(!production.contains("windows_link::link!"));
        assert!(!production.contains("#[link("));
        assert!(!production.contains("struct SessionHookContext"));
    }

    struct HotkeyBindingProbe {
        trace: RefCell<Vec<String>>,
        autostart: Cell<Result<bool, ()>>,
        failures: Vec<(String, usize)>,
        actual_registered: RefCell<Vec<Shortcut>>,
        actual_hook: Cell<Option<DoubleTapModifier>>,
    }

    impl Default for HotkeyBindingProbe {
        fn default() -> Self {
            Self {
                trace: RefCell::new(Vec::new()),
                autostart: Cell::new(Ok(false)),
                failures: Vec::new(),
                actual_registered: RefCell::new(Vec::new()),
                actual_hook: Cell::new(None),
            }
        }
    }

    impl HotkeyBindingProbe {
        fn from_runtime(runtime: &RuntimeSettings, failures: Vec<(String, usize)>) -> Self {
            Self {
                failures,
                actual_registered: RefCell::new(runtime.registered.clone()),
                actual_hook: Cell::new(runtime.installed_hook),
                ..Self::default()
            }
        }

        fn record(&self, operation: String) -> Result<(), ()> {
            let call = self
                .trace
                .borrow()
                .iter()
                .filter(|recorded| **recorded == operation)
                .count()
                + 1;
            self.trace.borrow_mut().push(operation.clone());
            (!self.failures.contains(&(operation, call)))
                .then_some(())
                .ok_or(())
        }

        fn register(&self, shortcut: Shortcut) -> Result<(), ()> {
            self.record(format!("register-{shortcut}"))?;
            if !self.actual_registered.borrow().contains(&shortcut) {
                self.actual_registered.borrow_mut().push(shortcut);
            }
            Ok(())
        }

        fn unregister(&self, shortcut: Shortcut) -> Result<(), ()> {
            self.record(format!("unregister-{shortcut}"))?;
            self.actual_registered
                .borrow_mut()
                .retain(|registered| *registered != shortcut);
            Ok(())
        }

        fn install(&self, modifier: DoubleTapModifier) -> Result<(), ()> {
            self.record(format!("install-{modifier:?}"))?;
            self.actual_hook.set(Some(modifier));
            Ok(())
        }

        fn uninstall(&self) -> Result<(), ()> {
            self.record("uninstall-hook".into())?;
            self.actual_hook.set(None);
            Ok(())
        }

        fn read_autostart(&self) -> Result<bool, ()> {
            self.record("read-autostart".into())?;
            self.autostart.get()
        }

        fn change_autostart(&self, enabled: bool) -> Result<(), ()> {
            self.record(format!("autostart-{enabled}"))?;
            self.autostart.set(Ok(enabled));
            Ok(())
        }

        fn persist(&self) -> Result<(), ()> {
            self.record("persist".into())
        }

        fn assert_actual_matches(&self, runtime: &RuntimeSettings) {
            assert_eq!(*self.actual_registered.borrow(), runtime.registered);
            assert_eq!(self.actual_hook.get(), runtime.installed_hook);
        }
    }

    fn apply_hotkey_binding_with_probe(
        state: &mut RuntimeSettings,
        change: HotkeyBindingChange,
        probe: &HotkeyBindingProbe,
    ) -> Result<(), ()> {
        state.apply_hotkey_binding(
            change,
            (
                |shortcut| probe.register(shortcut),
                |shortcut| probe.unregister(shortcut),
            ),
            (|modifier| probe.install(modifier), || probe.uninstall()),
            (
                || probe.read_autostart(),
                |enabled| probe.change_autostart(enabled),
            ),
            || probe.persist(),
        )
    }

    fn assert_runtime_matches(actual: &RuntimeSettings, expected: &RuntimeSettings) {
        assert_eq!(actual.registered, expected.registered);
        assert_eq!(actual.installed_hook, expected.installed_hook);
    }

    #[test]
    fn double_tap_install_failure_leaves_existing_shortcut_untouched() {
        let alt_space: Shortcut = "Alt+Space".parse().unwrap();
        let mut runtime = RuntimeSettings {
            registered: vec![alt_space],
            installed_hook: None,
        };
        let probe = HotkeyBindingProbe::from_runtime(&runtime, vec![("install-Ctrl".into(), 1)]);
        let result = apply_hotkey_binding_with_probe(
            &mut runtime,
            HotkeyBindingChange {
                persisted: HotkeyKind::Chord(alt_space),
                requested: HotkeyKind::DoubleTap(DoubleTapModifier::Ctrl),
                autostart: false,
            },
            &probe,
        );
        assert!(result.is_err());
        assert_eq!(*probe.trace.borrow(), ["install-Ctrl"]);
        assert_eq!(runtime.registered, [alt_space]);
        assert_eq!(runtime.installed_hook, None);
    }

    #[test]
    fn switching_chord_to_double_tap_installs_hook_before_unregistering_shortcut() {
        let alt_space: Shortcut = "Alt+Space".parse().unwrap();
        let mut runtime = RuntimeSettings {
            registered: vec![alt_space],
            installed_hook: None,
        };
        let probe = HotkeyBindingProbe::default();
        apply_hotkey_binding_with_probe(
            &mut runtime,
            HotkeyBindingChange {
                persisted: HotkeyKind::Chord(alt_space),
                requested: HotkeyKind::DoubleTap(DoubleTapModifier::Ctrl),
                autostart: false,
            },
            &probe,
        )
        .unwrap();
        assert_eq!(
            *probe.trace.borrow(),
            [
                "install-Ctrl".into(),
                format!("unregister-{alt_space}"),
                "read-autostart".into(),
                "persist".into(),
            ]
        );
        assert!(runtime.registered.is_empty());
        assert_eq!(runtime.installed_hook, Some(DoubleTapModifier::Ctrl));
    }

    #[test]
    fn switching_double_tap_to_chord_registers_shortcut_before_uninstalling_hook() {
        let ctrl_space: Shortcut = "Ctrl+Space".parse().unwrap();
        let mut runtime = RuntimeSettings {
            registered: Vec::new(),
            installed_hook: Some(DoubleTapModifier::Alt),
        };
        let probe = HotkeyBindingProbe::default();
        apply_hotkey_binding_with_probe(
            &mut runtime,
            HotkeyBindingChange {
                persisted: HotkeyKind::DoubleTap(DoubleTapModifier::Alt),
                requested: HotkeyKind::Chord(ctrl_space),
                autostart: false,
            },
            &probe,
        )
        .unwrap();
        assert_eq!(
            *probe.trace.borrow(),
            [
                format!("register-{ctrl_space}"),
                "uninstall-hook".into(),
                "read-autostart".into(),
                "persist".into(),
            ]
        );
        assert_eq!(runtime.registered, [ctrl_space]);
        assert_eq!(runtime.installed_hook, None);
    }

    #[test]
    fn hotkey_transaction_chord_to_double_tap_failures_restore_snapshot() {
        let old: Shortcut = "Alt+Space".parse().unwrap();
        for failures in [
            vec![("install-Ctrl".into(), 1)],
            vec![(format!("unregister-{old}"), 1)],
            vec![("read-autostart".into(), 1)],
            vec![("autostart-true".into(), 1)],
            vec![("persist".into(), 1)],
        ] {
            let before = RuntimeSettings {
                registered: vec![old],
                installed_hook: None,
            };
            let mut runtime = RuntimeSettings {
                registered: before.registered.clone(),
                installed_hook: before.installed_hook,
            };
            let probe = HotkeyBindingProbe::from_runtime(&before, failures);

            assert_eq!(
                apply_hotkey_binding_with_probe(
                    &mut runtime,
                    HotkeyBindingChange {
                        persisted: HotkeyKind::Chord(old),
                        requested: HotkeyKind::DoubleTap(DoubleTapModifier::Ctrl),
                        autostart: true,
                    },
                    &probe,
                ),
                Err(())
            );
            assert_runtime_matches(&runtime, &before);
            probe.assert_actual_matches(&before);
        }
    }

    #[test]
    fn hotkey_transaction_double_tap_to_chord_failures_restore_snapshot() {
        let requested: Shortcut = "Ctrl+Space".parse().unwrap();
        for failures in [
            vec![(format!("register-{requested}"), 1)],
            vec![("uninstall-hook".into(), 1)],
            vec![("read-autostart".into(), 1)],
            vec![("autostart-true".into(), 1)],
            vec![("persist".into(), 1)],
        ] {
            let before = RuntimeSettings {
                registered: Vec::new(),
                installed_hook: Some(DoubleTapModifier::Alt),
            };
            let mut runtime = RuntimeSettings {
                registered: before.registered.clone(),
                installed_hook: before.installed_hook,
            };
            let probe = HotkeyBindingProbe::from_runtime(&before, failures);

            assert_eq!(
                apply_hotkey_binding_with_probe(
                    &mut runtime,
                    HotkeyBindingChange {
                        persisted: HotkeyKind::DoubleTap(DoubleTapModifier::Alt),
                        requested: HotkeyKind::Chord(requested),
                        autostart: true,
                    },
                    &probe,
                ),
                Err(())
            );
            assert_runtime_matches(&runtime, &before);
            probe.assert_actual_matches(&before);
        }
    }

    #[test]
    fn hotkey_transaction_modifier_failures_restore_snapshot() {
        for failures in [
            vec![("uninstall-hook".into(), 1)],
            vec![("install-Alt".into(), 1)],
            vec![("read-autostart".into(), 1)],
            vec![("autostart-true".into(), 1)],
            vec![("persist".into(), 1)],
        ] {
            let before = RuntimeSettings {
                registered: Vec::new(),
                installed_hook: Some(DoubleTapModifier::Ctrl),
            };
            let mut runtime = RuntimeSettings {
                registered: before.registered.clone(),
                installed_hook: before.installed_hook,
            };
            let probe = HotkeyBindingProbe::from_runtime(&before, failures);

            assert_eq!(
                apply_hotkey_binding_with_probe(
                    &mut runtime,
                    HotkeyBindingChange {
                        persisted: HotkeyKind::DoubleTap(DoubleTapModifier::Ctrl),
                        requested: HotkeyKind::DoubleTap(DoubleTapModifier::Alt),
                        autostart: true,
                    },
                    &probe,
                ),
                Err(())
            );
            assert_runtime_matches(&runtime, &before);
            probe.assert_actual_matches(&before);
        }
    }

    #[test]
    fn hotkey_transaction_rollback_failure_keeps_observed_actual_state() {
        let before = RuntimeSettings {
            registered: Vec::new(),
            installed_hook: Some(DoubleTapModifier::Ctrl),
        };
        let mut runtime = RuntimeSettings {
            registered: before.registered.clone(),
            installed_hook: before.installed_hook,
        };
        let probe = HotkeyBindingProbe::from_runtime(
            &before,
            vec![("install-Alt".into(), 1), ("install-Ctrl".into(), 1)],
        );

        assert_eq!(
            apply_hotkey_binding_with_probe(
                &mut runtime,
                HotkeyBindingChange {
                    persisted: HotkeyKind::DoubleTap(DoubleTapModifier::Ctrl),
                    requested: HotkeyKind::DoubleTap(DoubleTapModifier::Alt),
                    autostart: false,
                },
                &probe,
            ),
            Err(())
        );
        probe.assert_actual_matches(&runtime);
        assert!(!probe
            .trace
            .borrow()
            .iter()
            .all(|operation| operation != "install-Ctrl"));
        assert_ne!(runtime.installed_hook, before.installed_hook);
    }

    #[test]
    fn hotkey_transaction_removes_new_chord_when_old_hook_restore_fails() {
        let requested: Shortcut = "Ctrl+Space".parse().unwrap();
        let before = RuntimeSettings {
            registered: Vec::new(),
            installed_hook: Some(DoubleTapModifier::Ctrl),
        };
        let mut runtime = before.clone();
        let probe = HotkeyBindingProbe::from_runtime(
            &before,
            vec![("persist".into(), 1), ("install-Ctrl".into(), 1)],
        );

        assert_eq!(
            apply_hotkey_binding_with_probe(
                &mut runtime,
                HotkeyBindingChange {
                    persisted: HotkeyKind::DoubleTap(DoubleTapModifier::Ctrl),
                    requested: HotkeyKind::Chord(requested),
                    autostart: false,
                },
                &probe,
            ),
            Err(())
        );
        assert_eq!(runtime.registered, []);
        assert_eq!(runtime.installed_hook, None);
        assert_eq!(
            probe.trace.borrow().last().unwrap(),
            &format!("unregister-{requested}")
        );
        probe.assert_actual_matches(&runtime);
    }

    #[test]
    fn hotkey_transaction_removes_new_chord_when_old_chord_restore_fails() {
        let old: Shortcut = "Alt+Space".parse().unwrap();
        let requested: Shortcut = "Ctrl+Space".parse().unwrap();
        let before = RuntimeSettings {
            registered: vec![old],
            installed_hook: None,
        };
        let mut runtime = before.clone();
        let probe = HotkeyBindingProbe::from_runtime(
            &before,
            vec![("persist".into(), 1), (format!("register-{old}"), 1)],
        );

        assert_eq!(
            apply_hotkey_binding_with_probe(
                &mut runtime,
                HotkeyBindingChange {
                    persisted: HotkeyKind::Chord(old),
                    requested: HotkeyKind::Chord(requested),
                    autostart: false,
                },
                &probe,
            ),
            Err(())
        );
        assert_eq!(runtime.registered, []);
        assert_eq!(runtime.installed_hook, None);
        assert_eq!(
            probe.trace.borrow().last().unwrap(),
            &format!("unregister-{requested}")
        );
        probe.assert_actual_matches(&runtime);
    }

    #[test]
    fn hotkey_transaction_persistence_is_last() {
        let old: Shortcut = "Alt+Space".parse().unwrap();
        let requested: Shortcut = "Ctrl+Space".parse().unwrap();
        let before = RuntimeSettings {
            registered: vec![old],
            installed_hook: None,
        };
        let mut runtime = RuntimeSettings {
            registered: before.registered.clone(),
            installed_hook: before.installed_hook,
        };
        let probe = HotkeyBindingProbe::from_runtime(&before, Vec::new());

        apply_hotkey_binding_with_probe(
            &mut runtime,
            HotkeyBindingChange {
                persisted: HotkeyKind::Chord(old),
                requested: HotkeyKind::Chord(requested),
                autostart: false,
            },
            &probe,
        )
        .unwrap();
        assert_eq!(
            probe.trace.borrow().last().map(String::as_str),
            Some("persist")
        );
    }

    #[test]
    fn reconcile_double_alt_installs_hook_without_shortcut_register() {
        let coordinator = coordinator_for_test();
        let register_calls = Cell::new(0);
        let install_calls = Cell::new(0);
        coordinator
            .reconcile_runtime_settings_with(
                DOUBLE_ALT,
                false,
                (
                    HotkeyKind::parse,
                    |_| {
                        register_calls.set(register_calls.get() + 1);
                        Ok(())
                    },
                    |modifier| {
                        assert_eq!(modifier, DoubleTapModifier::Alt);
                        install_calls.set(install_calls.get() + 1);
                        Ok(())
                    },
                ),
                (|| Ok(false), |_| Ok(())),
            )
            .unwrap();
        assert_eq!(register_calls.get(), 0);
        assert_eq!(install_calls.get(), 1);
        assert_eq!(
            coordinator
                .runtime_settings
                .lock()
                .expect("runtime settings lock poisoned")
                .installed_hook,
            Some(DoubleTapModifier::Alt)
        );
        assert!(HotkeyKind::parse(DOUBLE_CTRL).is_ok());
    }

    #[test]
    fn file_index_phase_mirror() {
        let coordinator = coordinator_for_test();
        assert_eq!(coordinator.file_index_phase(), FileIndexPhase::Running);
        assert_eq!(coordinator.file_index_attempt_epoch(), 0);

        let deadline = Instant::now() + Duration::from_secs(1);
        assert_ne!(
            coordinator.begin_tray_clean(deadline),
            CleanDecision::ObserveOnly
        );
        assert_eq!(coordinator.file_index_phase(), FileIndexPhase::Cleaning);
        assert_eq!(coordinator.file_index_attempt_epoch(), 1);

        assert_eq!(
            coordinator.complete_clean(CleanResult::Failed),
            CleanDecision::ReturnRunning
        );
        assert_eq!(coordinator.file_index_phase(), FileIndexPhase::Running);
        assert_eq!(coordinator.file_index_attempt_epoch(), 1);

        let _ = coordinator.begin_system_end_nonblocking(Instant::now());
        assert_eq!(coordinator.file_index_phase(), FileIndexPhase::Terminal);
        assert_eq!(coordinator.file_index_attempt_epoch(), 1);
    }
}
