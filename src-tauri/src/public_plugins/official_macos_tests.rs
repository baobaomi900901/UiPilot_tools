use super::*;
use crate::public_plugins::{
    alarm_asset::PreparedAlarmAsset,
    notifications_macos::Notifications,
    timer_macos::{TimerCall, Timers},
    timers::{PluginTimerStartInput, SystemClock},
};
use crate::updates::{Entry, OfficialArchive};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Write};

const NOTES: &str = "com.uipilot.notes";
const TIMER: &str = "com.uipilot.pomodoro";

fn archive(id: &str, version: &str, marker: &str) -> (Vec<u8>, Entry) {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let mut manifest: Value = serde_json::from_slice(include_bytes!(
        "../../../examples/public-plugins/com.uipilot.demo-settings/package/plugin.json"
    ))
    .unwrap();
    manifest["pluginId"] = json!(id);
    manifest["version"] = json!(version);
    manifest["command"]["defaultName"] = json!(id.rsplit('.').next().unwrap());
    for (name, content) in [
        ("plugin.json", serde_json::to_vec(&manifest).unwrap()),
        (
            "runtime.js",
            format!("export async function onCommand() {{}} // {marker}").into_bytes(),
        ),
    ] {
        writer
            .start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(&content).unwrap();
    }
    let bytes = writer.finish().unwrap().into_inner();
    let entry = Entry {
        plugin_id: id.into(),
        version: version.into(),
        minimum_host_version: "0.2.0".into(),
        supported_platforms: vec!["macos".into(), "windows".into()],
        size: bytes.len() as u64,
        sha256: format!("{:x}", Sha256::digest(&bytes)),
        url: String::new(),
        notes: "example".into(),
    };
    (bytes, entry)
}

struct Host {
    temp: Temp,
    state: Arc<ManagementState>,
    service: OfficialPlugins,
}
impl Host {
    fn new() -> Self {
        let temp = Temp::new();
        let state = Arc::new(ManagementState::default());
        let service = OfficialPlugins::new(state.clone(), temp.0.clone());
        Self {
            temp,
            state,
            service,
        }
    }
    fn with<T>(&self, f: impl FnOnce(&mut Management) -> Result<T>) -> T {
        self.state.with(&self.temp.0, f).unwrap()
    }
    fn install(&self, id: &str) -> Snapshot {
        let path = self.temp.0.join("manual.uipilot-plugin");
        fs::write(&path, archive(id, "1.0.0", "a").0).unwrap();
        let p = self.with(|m| {
            let revision = m.list()?.revision;
            let ticket = m.reserve(SourceKind::Archive, &revision)?;
            m.selected(ticket, Some(&path))?.ok_or(Error::Stale)
        });
        self.commit(&p, &p.expected_revision).unwrap()
    }
    fn offer(&self, id: &str, version: &str, marker: &str) -> OfficialArchive {
        let target = self
            .service
            .official_targets()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap();
        let (bytes, entry) = archive(id, version, marker);
        OfficialArchive {
            target,
            entry,
            bytes,
        }
    }
    fn preview(&self, id: &str, version: &str, marker: &str) -> Preview {
        let offer = self.offer(id, version, marker);
        self.with(|m| {
            let rev = m.list()?.revision;
            m.prepare_official(offer, &rev)
        })
    }
    fn commit(&self, p: &Preview, revision: &str) -> Result<Snapshot> {
        self.state.commit_install(
            &self.temp.0,
            self.state.epoch().unwrap(),
            &p.token,
            revision,
            p.required_permissions.clone(),
        )
    }
}

#[test]
fn bound_reopen_preserves_instance_preferences_and_disabled_state() {
    let host = Host::new();
    let installed = host.install(NOTES);
    host.with(|m| {
        let s = m.command_preference(
            NOTES,
            "default",
            CommandPreference {
                favorite: true,
                name_override: Some("my-notes".into()),
                hotkey: None,
            },
            &installed.revision,
        )?;
        let s = m.command_shortcut(NOTES, "default", Some("Meta+K".into()), &s.revision)?;
        let s = m.settings(
            NOTES,
            &BTreeMap::from([("count".into(), json!(5))]),
            &s.revision,
        )?;
        m.enabled(NOTES, false, &s.revision)
    });
    let p = host.preview(NOTES, "1.1.0", "a");
    let after = host.commit(&p, &p.expected_revision).unwrap();
    let item = &after.plugins[0];
    assert_eq!(item.version, "1.1.0");
    assert!(!item.enabled);
    assert_eq!(item.values["count"], 5);
    assert_eq!(item.commands[0].hotkey.as_deref(), Some("Meta+K"));
    assert!(item.commands[0].favorite);
    assert_eq!(item.commands[0].name, "my-notes");
    assert!(matches!(
        host.commit(&p, &after.revision),
        Err(Error::Stale)
    ));
    let target = host.service.official_targets().pop().unwrap();
    assert!(target.bound);
    let duplicate = host.offer(NOTES, "1.1.0", "a");
    assert!(matches!(
        host.state.with(&host.temp.0, |m| m
            .prepare_official(duplicate, &after.revision)),
        Err(Error::Stale)
    ));
    let Host {
        temp,
        state,
        service,
    } = host;
    drop(service);
    drop(state);
    let reopen = OfficialPlugins::new(Arc::default(), temp.0.clone());
    assert_eq!(reopen.official_targets(), [target]);
}

#[test]
fn validates_bytes_manifest_and_explicit_source_and_excludes_development() {
    let host = Host::new();
    host.install(NOTES);
    let (mut bytes, mut entry) = archive(NOTES, "1.1.0", "a");
    assert!(host.service.validate_official_archive(&bytes, &entry));
    entry.supported_platforms = vec!["windows".into()];
    assert!(!host.service.validate_official_archive(&bytes, &entry));
    entry.supported_platforms.push("macos".into());
    entry.minimum_host_version = "300.0.0".into();
    assert!(!host.service.validate_official_archive(&bytes, &entry));
    entry.minimum_host_version = "0.2.0".into();
    bytes.push(0);
    assert!(!host.service.validate_official_archive(&bytes, &entry));
    let stale = host.offer(NOTES, "1.1.0", "a");
    let latest = host.install(NOTES);
    assert!(matches!(
        host.state.with(&host.temp.0, |m| m
            .prepare_official(stale, &latest.revision)),
        Err(Error::Stale)
    ));
    let path = host.temp.0.join("package/plugin.json");
    let mut manifest: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["pluginId"] = json!(NOTES);
    fs::write(path, serde_json::to_vec(&manifest).unwrap()).unwrap();
    host.with(|m| Ok(host.temp.install(m)));
    assert!(host.service.official_targets().is_empty());
}

#[test]
fn paused_timer_defers_code_replacement_but_source_binding_and_other_items_continue() {
    let host = Host::new();
    host.install(TIMER);
    host.install(NOTES);
    let generation = host.with(|m| {
        Ok(m.host
            .management_snapshot()?
            .1
            .iter()
            .find(|p| p.manifest.plugin_id == TIMER)
            .unwrap()
            .generation)
    });
    let notices = Notifications::new(
        Arc::new(crate::macos_messages::Messages::load(&host.temp.0)),
        |_, _, _| {},
    );
    assert!(host.state.register_notifications(notices.clone()));
    let timers = Timers::new(Arc::new(SystemClock::open().unwrap()), notices.clone());
    assert!(host.state.register_timers(timers.clone()));
    notices.authorize(TIMER, generation, "Timer");
    let alarm=PreparedAlarmAsset::from_snapshot(include_bytes!("../../../examples/public-plugins/com.uipilot.pomodoro/package/assets/sounds/timer-alarm.wav")).unwrap().activate(TIMER,generation,generation,"timer");
    let start = || {
        timers.call(
            &alarm,
            TimerCall::Start {
                input: Some(PluginTimerStartInput {
                    duration_ms: 60000,
                    completion_message: "Done".into(),
                }),
            },
        )
    };
    start().unwrap();
    assert!(host.state.begin_app_update().is_err());
    let different = host.preview(TIMER, "1.0.0", "different");
    assert!(matches!(
        host.commit(&different, &different.expected_revision),
        Err(Error::PluginInUse)
    ));
    let p = host.preview(TIMER, "1.0.0", "a");
    host.commit(&p, &p.expected_revision).unwrap();
    assert!(host
        .service
        .official_targets()
        .iter()
        .any(|t| t.id == TIMER && t.bound));
    timers.call(&alarm, TimerCall::Stop).unwrap();
    let timer = host.preview(TIMER, "1.1.0", "a");
    let notes = host.preview(NOTES, "1.1.0", "a");
    assert!(matches!(
        host.commit(&timer, &timer.expected_revision),
        Err(Error::PluginInUse)
    ));
    let success = host.commit(&notes, &notes.expected_revision).unwrap();
    assert_eq!(
        success
            .plugins
            .iter()
            .find(|p| p.plugin_id == TIMER)
            .unwrap()
            .version,
        "1.0.0"
    );
    timers.call(&alarm, TimerCall::Reset).unwrap();
    let barrier = host.state.begin_app_update().unwrap();
    assert!(host.service.checked_official_targets().is_err());
    assert!(start().is_err());
    assert!(matches!(
        host.state.with(&host.temp.0, |m| m.list()),
        Err(Error::Busy)
    ));
    drop(barrier);
    let later = host.preview(TIMER, "1.1.0", "a");
    host.commit(&later, &later.expected_revision).unwrap();
}

#[test]
fn batch_advances_only_its_own_approvals_and_rejects_changed_inventory() {
    let host = Host::new();
    host.install(TIMER);
    host.install(NOTES);
    let a = host.preview(TIMER, "1.1.0", "a");
    let b = host.preview(NOTES, "1.1.0", "a");
    let first = host.commit(&a, &a.expected_revision).unwrap();
    let next = host.commit(&b, &first.revision).unwrap();
    assert!(next.plugins.iter().all(|p| p.version == "1.1.0"));
    let stale = host.preview(TIMER, "1.2.0", "a");
    let changed = host.with(|m| m.enabled(TIMER, false, &stale.expected_revision));
    assert!(matches!(
        host.commit(&stale, &changed.revision),
        Err(Error::Stale)
    ));
}

#[test]
fn window_and_panel_protect_until_actual_close_even_with_lingering_handles() {
    use crate::public_plugins::{
        package_macos::PanelContent,
        request_contract::{PluginInvocationTheme, PluginRequestContext},
        webview_audio_guard::{
            complete_bootstrap, NativeNavigation, WebViewGuardAuthority, WebViewGuardError,
            WebViewGuardOwner,
        },
        window_document_macos::WindowUpdate,
    };
    struct Navigation;
    impl NativeNavigation for Navigation {
        fn navigate(&mut self) -> std::result::Result<(), WebViewGuardError> {
            Ok(())
        }
    }
    let host = Host::new();
    let package = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("examples/public-plugins");
    let platform = PublicPluginHost::current(PublicPlatform::Windows);
    let pomodoro =
        PanelContent::released_fixture(&package.join(TIMER).join("package"), false, &platform)
            .unwrap();
    host.with(|m| {
        m.seed_candidate_panel(pomodoro);
        Ok(())
    });
    let context = PluginRequestContext {
        plugin_id: TIMER.into(),
        plugin_generation: 1,
        request_id: "public-request-0000000000000001".into(),
    };
    let authority = Arc::new(WebViewGuardAuthority::default());
    let guard = |id: &str, epoch| {
        let key = authority
            .issue(WebViewGuardOwner::Content {
                label: format!("test-{epoch}"),
                plugin_id: id.into(),
                session_generation: epoch,
            })
            .unwrap();
        complete_bootstrap(&authority, &key, &mut Navigation).unwrap();
        key
    };
    let doc = host
        .state
        .attach_guarded_window(
            &host.temp.0,
            &host.state.epoch().unwrap(),
            &context,
            1,
            1,
            authority.clone(),
            guard(TIMER, 1),
            WindowUpdate {
                request_id: context.request_id.clone(),
                input: "".into(),
                platform: "macos",
                theme: PluginInvocationTheme::Light,
                instance_number: 1,
                invoked_at: "2026-12-13T00:00:00Z".into(),
                data: json!({}),
            },
        )
        .unwrap();
    assert!(host.state.begin_app_update().is_err());
    let p = host.preview(TIMER, "9.0.0", "b");
    assert!(matches!(
        host.commit(&p, &p.expected_revision),
        Err(Error::PluginInUse)
    ));
    doc.close();
    drop(host.state.begin_app_update().unwrap());
    assert!(!doc.current());
    let panel = PanelContent::read(
        &package.join("com.uipilot.demo-panel/package"),
        false,
        &platform,
    )
    .unwrap();
    let identity = host
        .state
        .panels
        .lock()
        .unwrap()
        .attach(
            panel,
            2,
            1,
            1,
            authority.clone(),
            guard("com.uipilot.demo-panel", 2),
        )
        .unwrap();
    assert!(host.state.begin_app_update().is_err());
    host.state.panels.lock().unwrap().close_document(&identity);
    drop(host.state.begin_app_update().unwrap());
    let p = host.preview(TIMER, "9.0.0", "b");
    assert_eq!(
        host.commit(&p, &p.expected_revision).unwrap().plugins[0].version,
        "9.0.0"
    );
}

#[test]
fn failed_replacement_keeps_original_snapshot_and_origin() {
    let host = Host::new();
    host.install(NOTES);
    let previous = host.service.official_targets();
    let p = host.preview(NOTES, "1.1.0", "b");
    host.with(|m| {
        m.host.inject_commit_failure(
            crate::public_plugins::private_file_macos::Failure::BeforeRename,
        );
        Ok(())
    });
    assert!(matches!(
        host.commit(&p, &p.expected_revision),
        Err(Error::InstallNotCommitted)
    ));
    assert_eq!(host.service.official_targets(), previous);
    assert_eq!(host.with(|m| m.list()).plugins[0].version, "1.0.0");
    let p = host.preview(NOTES, "1.1.0", "b");
    host.commit(&p, &p.expected_revision).unwrap();
    assert!(host.service.official_targets()[0].bound);
}

#[cfg(all(
    feature = "macos-plugin-signed-presentation",
    not(feature = "macos-plugin-local-qa")
))]
#[test]
fn all_three_tracked_packages_upgrade_through_mac_signed_role_validation() {
    use crate::public_plugins::{
        launcher_runtime_macos::LauncherRuntime, package_macos::read_signed_surface_source,
    };
    let host = Host::new();
    let _runtime = LauncherRuntime::local_service_with_roles(
        host.state.clone(),
        crate::result_registry::ResultRegistries::default()
            .main()
            .clone(),
        Duration::from_secs(30),
        Some(Arc::new(std::sync::atomic::AtomicU8::new(3))),
    );
    let ids = [NOTES, TIMER, "com.uipilot.clipboard-history"];
    for id in ids {
        host.install(id);
    }
    let mut items = Vec::new();
    for id in ids {
        let source = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("examples/public-plugins")
            .join(id)
            .join("package");
        let package = read_signed_surface_source(
            &source,
            &PublicPluginHost::current(PublicPlatform::Macos),
            true,
            3,
        )
        .unwrap();
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in package.resources() {
            writer
                .start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
        let mut offer = host.offer(id, &package.manifest().version, "unused");
        offer.bytes = writer.finish().unwrap().into_inner();
        offer.entry.size = offer.bytes.len() as u64;
        offer.entry.sha256 = format!("{:x}", Sha256::digest(&offer.bytes));
        offer.entry.minimum_host_version = package.manifest().minimum_host_version.clone();
        assert!(host
            .service
            .validate_official_archive(&offer.bytes, &offer.entry));
        items.push(host.with(|m| {
            let r = m.list()?.revision;
            m.prepare_official(offer, &r)
        }));
    }
    let mut revision = items[0].expected_revision.clone();
    for p in items {
        assert!(!p.required_permissions.is_empty());
        let after = host.commit(&p, &revision).unwrap();
        revision = after.revision;
        let row = after
            .plugins
            .iter()
            .find(|item| item.plugin_id == p.plugin.plugin_id)
            .unwrap();
        assert_eq!(row.version, p.plugin.version);
        assert!(row.available_output.is_some());
    }
    assert_eq!(
        host.service
            .official_targets()
            .iter()
            .filter(|t| t.bound)
            .count(),
        3
    );
}

#[test]
fn retired_page_and_uncertain_writes_reconcile_offers_without_retrying_the_commit() {
    use crate::macos_plugin_management::reconcile_offers;
    use crate::public_plugins::private_file_macos::Failure;

    for expected in [Error::Stale, Error::CommitUncertain] {
        let host = Host::new();
        host.install(NOTES);
        let mut offers = host.service.official_targets();
        let preview = host.preview(NOTES, "1.1.0", "new");
        if expected == Error::Stale {
            // Hotkey refresh is called after persistence but before the final
            // page check. Retire the IPC owner at this exact point.
            let page = Arc::downgrade(&host.state);
            assert!(host
                .state
                .hotkeys_changed
                .set(Arc::new(move || {
                    page.upgrade().unwrap().reset_page();
                }))
                .is_ok());
        } else {
            host.with(|m| {
                m.host.inject_commit_failure(Failure::AfterRename);
                Ok(())
            });
        }
        let result = host.commit(&preview, &preview.expected_revision);
        let result = reconcile_offers(result, || {
            let installed = host.service.checked_official_targets().unwrap();
            assert_eq!(installed[0].version, "1.1.0");
            assert!(installed[0].bound);
            offers.retain(|target| installed.contains(target));
        });
        assert!(matches!(result, Err(error) if error == expected));
        assert!(offers.is_empty());
    }
}
