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

pub(crate) fn run() -> bool {
    isolated(|management, registry| {
        LauncherRuntime::construct(
            management,
            registry,
            Some(Arc::new(SignedAcceptance)),
            BUDGET,
        )
    })
}

fn isolated(
    factory: impl FnOnce(Arc<ManagementState>, ResultRegistry) -> Arc<LauncherRuntime>,
) -> bool {
    let Ok(temp) = tempfile::Builder::new()
        .prefix("uipilot-signed-smoke-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in("/private/tmp")
    else {
        return false;
    };
    let management = Arc::new(ManagementState::default());
    management.enable_signed_network_candidate();
    let registry = ResultRegistries::default().main().clone();
    let runtime = factory(management.clone(), registry.clone());
    let passed = exercise(temp.path(), &management, &registry, &runtime).is_some();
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
    temp.close().is_ok() && passed && drained
}

fn exercise(
    root: &Path,
    management: &ManagementState,
    registry: &ResultRegistry,
    runtime: &LauncherRuntime,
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
    for (sequence, greeting) in [(1, "first"), (2, "second")] {
        inventory = management
            .with(root, |m| {
                m.settings(
                    PLUGIN,
                    &BTreeMap::from([("greeting".into(), greeting.into())]),
                    &inventory.revision,
                )
            })
            .ok()?;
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
        previous = Some(result.request_id);
    }
    Some(())
}

#[cfg(test)]
#[test]
fn private_smoke_runs_normal_install_and_two_distinct_command_publications() {
    assert!(isolated(|management, registry| {
        LauncherRuntime::local_service_with_registry(management, registry, BUDGET)
    }));
    assert!(!isolated(LauncherRuntime::closed));
}

#[cfg(test)]
#[test]
fn a_failed_second_command_never_completes_the_smoke_check() {
    use super::{Cancellation, Error, RuntimeInput, RuntimeTransport, TerminalResult};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct StopAfterFirst(Arc<AtomicUsize>);
    impl RuntimeTransport for StopAfterFirst {
        fn readiness(&self, frame: &[u8], active: &AtomicBool) -> Option<Vec<u8>> {
            super::xpc::readiness_local(frame, active)
        }
        fn run(&self, input: RuntimeInput, cancel: Cancellation) -> Result<TerminalResult, Error> {
            if self.0.fetch_add(1, Ordering::Relaxed) == 0 {
                super::xpc::test_engine_port(input, cancel)
            } else {
                Err(Error::Unavailable)
            }
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    assert!(!isolated(|management, registry| {
        LauncherRuntime::construct(
            management,
            registry,
            Some(Arc::new(StopAfterFirst(calls.clone()))),
            BUDGET,
        )
    }));
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}
