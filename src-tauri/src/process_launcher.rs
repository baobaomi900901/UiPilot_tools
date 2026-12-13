use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

#[cfg(target_os = "macos")]
use crate::apps::macos_backend::process_icon;
#[cfg(windows)]
use crate::apps::process_icon;

#[cfg(windows)]
#[path = "process_names_windows.rs"]
mod process_names_windows;

use serde::Serialize;
use tauri::{Manager, WebviewWindow};

use crate::{
    model::{LauncherResultActivation, ResultFavorite, ResultIconKind, ResultItem},
    result_registry::{ExecutionTicket, ResultAction, ResultRegistries},
    settings::{BuiltinFeature, Settings, SettingsStore},
};

#[cfg(target_os = "macos")]
type RegisteredResults = std::sync::Arc<ResultRegistries>;
#[cfg(windows)]
type RegisteredResults = ResultRegistries;

pub(crate) fn argument(query: &str) -> Option<&str> {
    match query.strip_prefix("/kill") {
        Some("") => Some(""),
        Some(rest) if rest.starts_with(' ') => Some(rest.trim()),
        _ if !query.is_empty() && "/kill".starts_with(query) => Some(""),
        _ => None,
    }
}

pub(crate) fn entry(query: &str, favorite: bool) -> (ResultItem, Option<ResultAction>) {
    (
        ResultItem {
            result_id: String::new(),
            title: "/kill".into(),
            subtitle: Some("查找并终止进程".into()),
            activation: LauncherResultActivation::OpenProcessControl {
                query: query.into(),
            },
            result_actions: None,
            icon: None,
            plugin_icon_url: None,
            icon_kind: Some(ResultIconKind::Kill),
            detail: None,
            favorite: Some(ResultFavorite::builtin(BuiltinFeature::Kill, favorite)),
            has_default_action: true,
        },
        Some(ResultAction::OpenProcessControl),
    )
}

pub(crate) fn enabled_entry(
    query: &str,
    settings: &Settings,
) -> Option<(ResultItem, Option<ResultAction>)> {
    settings.builtin_feature_enabled(BuiltinFeature::Kill).then(|| {
        entry(query, settings.favorite_builtin_features.contains(&BuiltinFeature::Kill))
    })
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    id: usize,
    pid: u32,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    group_id: Option<usize>,
    #[cfg(windows)]
    category: ProcessCategory,
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum ProcessCategory {
    Application,
    Background,
    Windows,
}

#[cfg(windows)]
fn windows_directory() -> Option<String> {
    use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;

    let mut buffer = [0_u16; 260];
    let len = unsafe { GetWindowsDirectoryW(Some(&mut buffer)) } as usize;
    if len == 0 || len >= buffer.len() {
        return None;
    }
    String::from_utf16(&buffer[..len]).ok()
}

#[cfg(windows)]
fn process_category(has_window: bool, path: Option<&str>, windows_root: Option<&Path>) -> ProcessCategory {
    if has_window {
        return ProcessCategory::Application;
    }
    if let (Some(path), Some(root)) = (path, windows_root) {
        let path = path.to_ascii_lowercase();
        if Path::new(&path).strip_prefix(root).is_ok_and(|relative| {
            relative.parent().is_some_and(|parent| parent.as_os_str().is_empty())
                || relative.starts_with("system32")
                || relative.starts_with("syswow64")
                || relative.starts_with("winsxs")
        }) {
            return ProcessCategory::Windows;
        }
    }
    ProcessCategory::Background
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProcessList {
    revision: String,
    rows: Vec<Row>,
}

#[derive(Serialize)]
pub(crate) struct ProcessIcons {
    images: Vec<String>,
    rows: Vec<(usize, usize)>,
}

struct Catalog {
    revision: u64,
    ticket: ExecutionTicket,
    targets: Vec<Option<native::Target>>,
    icon_sources: Arc<Vec<Vec<PathBuf>>>,
    groups: HashMap<usize, Vec<usize>>,
}

#[derive(Serialize)]
pub(crate) struct GroupStopReport {
    stopped: usize,
    failed: usize,
    remaining: usize,
}

#[derive(Default)]
pub(crate) struct ProcessLauncher {
    state: Mutex<(u64, Option<Catalog>)>,
}

fn require_main(window: &WebviewWindow) -> Result<(), &'static str> {
    #[cfg(target_os = "macos")]
    return crate::host_capabilities::require_main(window);
    #[cfg(windows)]
    {
        let main = window
            .app_handle()
            .get_webview_window("main")
            .ok_or("denied")?;
        if window.label() != "main"
            || window
                .hwnd()
                .ok()
                .zip(main.hwnd().ok())
                .is_none_or(|(a, b)| a != b)
        {
            return Err("denied");
        }
        Ok(())
    }
}

#[tauri::command]
pub(crate) async fn list_launcher_processes(
    window: WebviewWindow,
    request_id: String,
    result_id: String,
) -> Result<ProcessList, &'static str> {
    require_main(&window)?;
    let settings = window.state::<SettingsStore>();
    settings.with_enabled_builtin(BuiltinFeature::Kill, || ()).map_err(|_| "disabled")?;
    let (ResultAction::OpenProcessControl, ticket) = window
        .state::<RegisteredResults>()
        .main()
        .resolve_with_ticket(&request_id, &result_id)
        .map_err(|_| "stale")?
    else {
        return Err("stale");
    };
    let state = window.state::<ProcessLauncher>();
    let revision = {
        let mut slot = state.state.lock().map_err(|_| "unavailable")?;
        slot.0 = slot.0.checked_add(1).ok_or("unavailable")?;
        slot.1 = None;
        slot.0
    };
    let (mut rows, targets, icon_sources) = tauri::async_runtime::spawn_blocking(|| {
        let processes = list_with_display_names()?;
        let icon_sources = Arc::new(process_icon_sources(&processes));
        #[cfg(windows)]
        let windows = crate::apps::visible_application_pids();
        #[cfg(windows)]
        let windows_root = windows_directory().map(|path| PathBuf::from(path.to_ascii_lowercase()));
        let mut rows = Vec::with_capacity(processes.len());
        let mut targets = Vec::with_capacity(processes.len());
        for ((pid, name, path, target), display_name) in processes {
            rows.push(Row {
                id: targets.len(),
                pid,
                name,
                display_name,
                #[cfg(windows)]
                category: process_category(windows.contains(&pid), path.as_deref(), windows_root.as_deref()),
                path,
                group_id: None,
            });
            targets.push(Some(target));
        }
        Ok::<_, &'static str>((rows, targets, icon_sources))
    })
        .await
        .map_err(|_| "unavailable")??;
    let groups = assign_process_groups(&mut rows);
    let mut slot = state.state.lock().map_err(|_| "unavailable")?;
    if slot.0 != revision
        || !window
            .state::<RegisteredResults>()
            .main()
            .is_execution_ticket_current(&ticket)
    {
        return Err("stale");
    }
    settings.with_enabled_builtin(BuiltinFeature::Kill, || {
        slot.1 = Some(Catalog { revision, ticket, targets, icon_sources, groups });
    }).map_err(|_| "disabled")?;
    Ok(ProcessList {
        revision: revision.to_string(),
        rows,
    })
}

#[cfg(windows)]
fn assign_process_groups(rows: &mut [Row]) -> HashMap<usize, Vec<usize>> {
    // Keep image identity tied to its full path. Executables with the same
    // basename, or with no verified path, must not share a termination group.
    let mut images = HashMap::<&str, Vec<usize>>::new();
    for row in rows.iter() {
        if let Some(path) = row.path.as_deref().filter(|p| !p.is_empty()) {
            images.entry(path).or_default().push(row.id);
        }
    }
    let groups: HashMap<_, _> = images
        .into_values()
        .filter(|members| members.len() > 1)
        .map(|members| {
            let representative = members.iter().copied()
                .find(|&member| rows[member].category == ProcessCategory::Application)
                .unwrap_or(members[0]);
            (representative, members)
        })
        .collect();
    for (&id, members) in &groups {
        for &member in members {
            rows[member].group_id = Some(id);
        }
    }
    groups
}

#[cfg(target_os = "macos")]
fn assign_process_groups(_: &mut [Row]) -> HashMap<usize, Vec<usize>> {
    HashMap::new()
}

#[tauri::command]
pub(crate) async fn list_launcher_process_icons(
    window: WebviewWindow,
    revision: String,
) -> Result<ProcessIcons, &'static str> {
    require_main(&window)?;
    let settings = window.state::<SettingsStore>();
    settings.with_enabled_builtin(BuiltinFeature::Kill, || ()).map_err(|_| "disabled")?;
    let state = window.state::<ProcessLauncher>();
    let registry = window.state::<RegisteredResults>();
    let (ticket, sources) = {
        let slot = state.state.lock().map_err(|_| "unavailable")?;
        let catalog = slot.1.as_ref().filter(|catalog| catalog.revision.to_string() == revision).ok_or("stale")?;
        (catalog.ticket.clone(), Arc::clone(&catalog.icon_sources))
    };
    if !registry.main().is_execution_ticket_current(&ticket) {
        return Err("stale");
    }
    let icons = tauri::async_runtime::spawn_blocking(move || resolve_icons(&sources, process_icon))
        .await
        .map_err(|_| "unavailable")?;
    let slot = state.state.lock().map_err(|_| "unavailable")?;
    if slot.1.as_ref().is_none_or(|catalog| catalog.revision.to_string() != revision)
        || !registry.main().is_execution_ticket_current(&ticket)
    {
        return Err("stale");
    }
    settings.with_enabled_builtin(BuiltinFeature::Kill, || icons).map_err(|_| "disabled")
}

fn resolve_icons(sources: &[Vec<PathBuf>], read_icon: impl Fn(&Path) -> Option<String>) -> ProcessIcons {
    let mut images = Vec::new();
    let mut cached = HashMap::new();
    let rows = sources.iter().enumerate().filter_map(|(id, paths)| {
        let image = paths.iter().find_map(|path| {
            *cached.entry(path).or_insert_with(|| {
                let icon = read_icon(path)?;
                let index = images.len();
                images.push(icon);
                Some(index)
            })
        })?;
        Some((id, image))
    }).collect();
    ProcessIcons { images, rows }
}

#[cfg(test)]
mod icon_tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn independent_icons_win_and_helpers_share_their_owner_icon() {
        let sources = [
            vec!["owner".into()],
            vec!["missing".into(), "owner".into()],
            vec!["helper".into(), "owner".into()],
            vec!["missing".into(), "owner".into()],
            vec!["unavailable".into()],
        ];
        let reads = RefCell::new(Vec::new());
        let icons = resolve_icons(&sources, |path| {
            reads.borrow_mut().push(path.to_path_buf());
            matches!(path.to_str(), Some("owner" | "helper")).then(|| path.to_string_lossy().into_owned())
        });
        assert_eq!(icons.images, ["owner", "helper"]);
        assert_eq!(icons.rows, [(0, 0), (1, 0), (2, 1), (3, 0)]);
        assert_eq!(reads.into_inner(), ["owner", "missing", "helper", "unavailable"].map(PathBuf::from));
    }
}

#[tauri::command]
pub(crate) async fn stop_launcher_process(
    window: WebviewWindow,
    revision: String,
    id: usize,
    force: bool,
    group: Option<bool>,
) -> Result<Option<GroupStopReport>, &'static str> {
    require_main(&window)?;
    window.state::<SettingsStore>()
        .with_enabled_builtin(BuiltinFeature::Kill, || ())
        .map_err(|_| "disabled")?;
    let group = group.unwrap_or(false);
    let (ticket, targets) = {
        let state = window.state::<ProcessLauncher>();
        let mut slot = state.state.lock().map_err(|_| "unavailable")?;
        let catalog = slot
            .1
            .as_mut()
            .filter(|c| c.revision.to_string() == revision)
            .ok_or("stale")?;
        let single = [id];
        let members = if group {
            catalog.groups.get(&id).ok_or("stale")?.as_slice()
        } else {
            &single
        };
        // Claim the full reviewed membership in one operation even when
        // another request attempts to consume a member at the same time.
        if members.iter().any(|&member| catalog.targets.get(member).is_none_or(Option::is_none)) {
            return Err("stale");
        }
        let targets = members.iter().map(|&member| catalog.targets[member].take().unwrap()).collect::<Vec<_>>();
        (catalog.ticket.clone(), targets)
    };
    tauri::async_runtime::spawn_blocking(move || {
        let current = || {
            window.state::<ProcessLauncher>().state.lock().ok().is_some_and(|slot| {
                slot.1.as_ref().is_some_and(|catalog| catalog.revision.to_string() == revision)
            }) && window.state::<SettingsStore>().with_enabled_builtin(BuiltinFeature::Kill, || ()).is_ok()
                && window.state::<RegisteredResults>().main().is_execution_ticket_current(&ticket)
        };
        if !group {
            return native::stop(targets.into_iter().next().ok_or("stale")?, force, current)
                .map(|()| None);
        }
        let started = std::time::Instant::now();
        let mut report = GroupStopReport { stopped: 0, failed: 0, remaining: targets.len() };
        for target in targets {
            if !current() || started.elapsed() >= std::time::Duration::from_secs(25) {
                break;
            }
            match native::stop(target, force, current) {
                Ok(()) => report.stopped += 1,
                Err("stale") => break,
                Err(_) => report.failed += 1,
            }
            report.remaining -= 1;
        }
        Ok(Some(report))
    })
    .await
    .map_err(|_| "unavailable")?
}

#[path = "plugin_process.rs"]
pub(crate) mod plugin;

type Process = (u32, String, Option<String>, native::Target);

#[cfg(target_os = "macos")]
fn process_icon_sources(processes: &[(Process, Option<String>)]) -> Vec<Vec<PathBuf>> {
    processes.iter().map(|((_, _, path, _), _)| {
        path.iter().flat_map(|path| Path::new(path).ancestors().skip(1))
            .filter(|path| path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app")))
            .map(Path::to_path_buf)
            .collect()
    }).collect()
}

#[cfg(windows)]
fn process_icon_sources(processes: &[(Process, Option<String>)]) -> Vec<Vec<PathBuf>> {
    let by_pid: HashMap<_, _> = processes.iter().map(|(process, _)| (process.0, process)).collect();
    processes.iter().map(|((_, _, path, target), _)| {
        let Some(path) = path else { return Vec::new(); };
        let owner_path = native::parent_pid(target)
            .and_then(|pid| by_pid.get(&pid))
            .filter(|owner| native::birth(&owner.3) < native::birth(target))
            .and_then(|owner| owner.2.as_deref())
            .filter(|owner| {
                let owner = owner.to_ascii_lowercase();
                let path = path.to_ascii_lowercase();
                Path::new(&owner).parent().is_some_and(|directory| {
                    directory.components().count() >= 3 && Path::new(&path).starts_with(directory)
                })
            });
        std::iter::once(path.as_str()).chain(owner_path).map(PathBuf::from).collect()
    }).collect()
}

fn list_with_display_names() -> Result<Vec<(Process, Option<String>)>, &'static str> {
    #[cfg(target_os = "macos")]
    use crate::apps::macos_backend::process_chinese_name;
    #[cfg(windows)]
    use process_names_windows::process_chinese_name;

    // Multiple instances of one executable share its display metadata for this snapshot.
    let mut names = HashMap::new();
    Ok(native::list()?
        .into_iter()
        .map(|process| {
            let display_name = process
                .2
                .as_ref()
                .and_then(|path| {
                    names
                        .entry(path.clone())
                        .or_insert_with(|| process_chinese_name(Path::new(path)))
                        .clone()
                })
                .filter(|name| name != &process.1);
            (process, display_name)
        })
        .collect())
}

#[cfg(windows)]
mod native {
    use super::Process;
    use crate::process_control::{
        ProcessAuthority, ProcessError, ProcessIntent, ProcessOperationError, ProcessTarget,
    };
    use std::sync::{Arc, OnceLock};

    pub(super) struct Target(Arc<ProcessAuthority>, ProcessTarget, Option<u32>);

    pub(super) fn birth(target: &Target) -> [u64; 2] {
        [target.1.creation_time(), 0]
    }

    pub(super) fn parent_pid(target: &Target) -> Option<u32> {
        target.2
    }

    pub(super) fn list() -> Result<Vec<Process>, &'static str> {
        static AUTHORITY: OnceLock<Arc<ProcessAuthority>> = OnceLock::new();
        let authority = match AUTHORITY.get() {
            Some(current) => current,
            None => {
                let current = Arc::new(ProcessAuthority::new().map_err(|_| "unavailable")?);
                AUTHORITY.get_or_init(|| current)
            }
        };
        let snapshot = authority.snapshot().map_err(|_| "unavailable")?;
        Ok(snapshot
            .processes()
            .iter()
            .filter(|row| row.pid() > 4 && row.pid() != std::process::id())
            .map(|row| {
                (
                    row.pid(),
                    row.name().into(),
                    row.executable_path().and_then(|p| p.to_str()).map(str::to_owned),
                    Target(Arc::clone(authority), row.target().clone(), row.observed_parent_pid()),
                )
            })
            .collect())
    }

    pub(super) fn stop(
        Target(authority, target, _): Target,
        force: bool,
        current: impl FnOnce() -> bool,
    ) -> Result<(), &'static str> {
        let intent = if force {
            ProcessIntent::ForceTerminate
        } else {
            ProcessIntent::Terminate
        };
        let admission = authority
            .admit(&target, intent)
            .map_err(|error| match error {
                ProcessError::TargetExited
                | ProcessError::TargetChanged
                | ProcessError::ExpiredTarget => "exited",
                ProcessError::ProtectedTarget | ProcessError::InspectionDenied => "denied",
                _ => "unavailable",
            })?;
        if !current() {
            return Err("stale");
        }
        let outcome = if force {
            authority.force_terminate(admission)
        } else {
            authority.terminate(admission)
        };
        outcome.map_err(|error| match error {
            ProcessOperationError::TargetExited | ProcessOperationError::TargetChanged => "exited",
            ProcessOperationError::ProtectedTarget
            | ProcessOperationError::InspectionDenied
            | ProcessOperationError::OperationAccessDenied => "denied",
            ProcessOperationError::GracefulCloseUnavailable => "gracefulUnavailable",
            ProcessOperationError::GracefulCloseTimedOut
            | ProcessOperationError::TerminationPending
            | ProcessOperationError::CompletionUnknown => "pending",
            _ => "unavailable",
        })
    }
}

#[cfg(target_os = "macos")]
#[path = "macos_process_launcher.rs"]
mod native;
