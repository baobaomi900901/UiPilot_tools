//! Headless acceptance through the actual installed-package runtime transport.
use super::{xpc::SignedAcceptance, InvocationTheme, LauncherRuntime, Route};
use crate::public_plugins::management_macos::{ManagementState, SourceKind};
use crate::result_registry::{ResultRegistries, ResultRegistry};
use std::os::unix::fs::PermissionsExt;
use std::{collections::BTreeMap, fs, path::Path, sync::Arc, time::Duration};

const PLUGIN: &str = "com.uipilot.demo-settings";
const PACKAGE: &str =
    include_str!("../../../examples/public-plugins/com.uipilot.demo-settings/package/plugin.json");
const MODULE: &str =
    include_str!("../../../examples/public-plugins/com.uipilot.demo-settings/package/runtime.js");
const BUDGET: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    InstallReadiness,
    FirstCommand,
    SecondCommand,
    Sandbox,
    Cleanup,
}

impl Phase {
    pub(crate) fn report(self) -> &'static str {
        match self {
            Self::InstallReadiness => {
                r#"{"status":"signedSmokeFailed","phase":"installReadiness"}"#
            }
            Self::FirstCommand => r#"{"status":"signedSmokeFailed","phase":"firstCommand"}"#,
            Self::SecondCommand => r#"{"status":"signedSmokeFailed","phase":"secondCommand"}"#,
            Self::Sandbox => r#"{"status":"signedSmokeFailed","phase":"sandbox"}"#,
            Self::Cleanup => r#"{"status":"signedSmokeFailed","phase":"cleanup"}"#,
        }
    }
}

pub(crate) fn run() -> Result<(), Phase> {
    isolated(|management, registry| {
        LauncherRuntime::construct(
            management,
            registry,
            Some(Arc::new(SignedAcceptance)),
            BUDGET,
        )
    })?;
    sandbox_check()
}

fn sandbox_check() -> Result<(), Phase> {
    use std::{fs::OpenOptions, net::{Ipv4Addr, TcpListener}, sync::atomic::AtomicBool};
    let fixture = tempfile::Builder::new()
        .prefix("uipilot-sandbox-").rand_bytes(24)
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/Users/Shared").map_err(|_| Phase::Sandbox)?;
    let check = || -> Option<()> {
        let suffix = fixture.path().file_name()?.to_str()?.strip_prefix("uipilot-sandbox-")?;
        if suffix.len() != 24 || !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) { return None; }
        let path = fixture.path().join("sentinel");
        let _sentinel = OpenOptions::new().create_new(true).read(true).write(true).open(path).ok()?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
        let port = listener.local_addr().ok()?.port();
        if port < 49152 { return None; }
        let mut frame = vec![0];
        frame.extend_from_slice(suffix.as_bytes());
        frame.extend_from_slice(&port.to_be_bytes());
        let reply = SignedAcceptance.submit_no_data(&frame, &AtomicBool::new(true))?;
        (reply == b"sandbox-denied-v1").then_some(())
    };
    let result = check().ok_or(Phase::Sandbox);
    fixture.close().map_err(|_| Phase::Cleanup)?;
    result
}

fn isolated(
    factory: impl FnOnce(Arc<ManagementState>, ResultRegistry) -> Arc<LauncherRuntime>,
) -> Result<(), Phase> {
    let Ok(temp) = tempfile::Builder::new()
        .prefix("uipilot-signed-smoke-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/private/tmp")
    else {
        return Err(Phase::InstallReadiness);
    };
    let management = Arc::new(ManagementState::default());
    management.enable_signed_network_candidate();
    let registry = ResultRegistries::default().main().clone();
    let runtime = factory(management.clone(), registry.clone());
    let mut phase = Phase::InstallReadiness;
    let result = exercise(temp.path(), &management, &registry, &runtime, &mut phase).ok_or(phase);
    let owner = runtime
        .lane
        .lock()
        .unwrap()
        .active
        .as_ref()
        .map(|run| run.identity.clone());
    runtime.invalidate_current();
    let drained = owner.is_none_or(|owner| management.close_runtime(&owner).is_ok());
    drop(runtime);
    drop(management);
    let removed = temp.close().is_ok();
    result.and(if removed && drained {
        Ok(())
    } else {
        Err(Phase::Cleanup)
    })
}

fn exercise(
    root: &Path,
    management: &ManagementState,
    registry: &ResultRegistry,
    runtime: &LauncherRuntime,
    phase: &mut Phase,
) -> Option<()> {
    let source = root.join("package");
    fs::create_dir(&source).ok()?;
    fs::write(source.join("plugin.json"), PACKAGE).ok()?;
    fs::write(source.join("runtime.js"), MODULE).ok()?;
    let pending = management
        .with(root, |m| {
            let revision = m.list()?.revision;
            let select = m.reserve(SourceKind::Directory, &revision)?;
            m.selected(select, Some(&source))
        })
        .ok()??;
    if pending.plugin.plugin_id != PLUGIN || !pending.required_permissions.is_empty() {
        return None;
    }
    let mut inventory = management
        .commit_install(
            root,
            management.epoch().ok()?,
            &pending.token,
            &pending.expected_revision,
            Vec::new(),
        )
        .ok()?;
    let mut previous = None;
    registry.on_show("1".into());
    runtime.begin_invocation(1);
    for (sequence, greeting, command_phase) in [
        (1, "first", Phase::FirstCommand),
        (2, "second", Phase::SecondCommand),
    ] {
        *phase = command_phase;
        inventory = management
            .with(root, |m| {
                m.settings(
                    PLUGIN,
                    &BTreeMap::from([("greeting".into(), greeting.into())]),
                    &inventory.revision,
                )
            })
            .ok()?;
        #[cfg(feature="macos-plugin-local-qa")]
        let started = std::time::Instant::now();
        let Route::Published(result) = runtime
            .route(
                root,
                1,
                sequence,
                "/settings-demo",
                InvocationTheme::Light,
                true,
                None,
            )
            .ok()?
        else {
            return None;
        };
        let [row] = result.items.as_slice() else {
            return None;
        };
        if row.title != format!("{greeting} × 2")
            || row.result_id.is_empty()
            || result.request_id.is_empty()
            || previous.as_ref() == Some(&result.request_id)
        {
            return None;
        }
        #[cfg(feature="macos-plugin-local-qa")]
        eprintln!("localQaCommand {sequence} elapsedMs={}", started.elapsed().as_millis());
        previous = Some(result.request_id);
    }
    Some(())
}

#[cfg(test)]
#[test]
fn private_smoke_runs_normal_install_and_two_distinct_command_publications() {
    assert_eq!(
        isolated(|management, registry| {
            LauncherRuntime::local_service_with_registry(management, registry, BUDGET)
        }),
        Ok(())
    );
    assert_eq!(
        isolated(LauncherRuntime::closed),
        Err(Phase::InstallReadiness)
    );
}

#[cfg(test)]
#[test]
fn a_failed_second_command_never_completes_the_smoke_check() {
    use super::{Cancellation, Error, RuntimeInput, RuntimeTransport, TerminalResult};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct FailAt {
        calls: Arc<AtomicUsize>,
        index: usize,
    }
    impl RuntimeTransport for FailAt {
        fn readiness(&self, frame: &[u8], active: &AtomicBool) -> Option<Vec<u8>> {
            super::xpc::readiness_local(frame, active)
        }
        fn run(&self, input: RuntimeInput, cancel: Cancellation) -> Result<TerminalResult, Error> {
            if self.calls.fetch_add(1, Ordering::Relaxed) == self.index {
                Err(Error::Unavailable)
            } else {
                super::xpc::test_engine_port(input, cancel)
            }
        }
    }

    for (index, phase) in [(0, Phase::FirstCommand), (1, Phase::SecondCommand)] {
        let calls = Arc::new(AtomicUsize::new(0));
        assert_eq!(
            isolated(|management, registry| LauncherRuntime::construct(
                management,
                registry,
                Some(Arc::new(FailAt {
                    calls: calls.clone(),
                    index
                })),
                BUDGET,
            )),
            Err(phase)
        );
        assert_eq!(calls.load(Ordering::Relaxed), index + 1);
    }
}

#[cfg(feature = "macos-plugin-renderer-acceptance")]
pub(crate) use super::super::runtime_data_macos::RuntimeDataHost as FixedStore;

#[cfg(feature = "macos-plugin-renderer-acceptance")]
pub(crate) fn prepare_fixed_store(root: &Path) -> Option<FixedStore> {
    super::xpc::prepare_fixed_store(root)
}

#[cfg(feature = "macos-plugin-renderer-acceptance")]
pub(crate) fn frozen_templates_first(
    store: FixedStore,
    module: &[u8],
    request: &str,
    peer: std::os::fd::OwnedFd,
    deadline: std::time::Instant,
) -> Option<Vec<u8>> {
    super::xpc::frozen_templates_first(store, module, request, peer, deadline)
}

#[cfg(feature = "macos-plugin-signed-installed-acceptance")]
pub(crate) fn frozen_workbench_first(store: FixedStore, request: &str, peer: std::os::fd::OwnedFd,
    deadline: std::time::Instant) -> Option<Vec<u8>> {
    super::xpc::frozen_workbench_first(store, request, peer, deadline)
}
