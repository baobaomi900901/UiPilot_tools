//! Normal-start transports for installed commands on an authenticated product host.
use super::super::manifest::PublicManifestV1;
use super::{
    xpc::SignedAcceptance, Cancellation, Error, RuntimeInput, RuntimeTransport, TerminalResult,
};
use std::sync::atomic::AtomicBool;

pub(super) struct SignedMainResult;

pub(super) fn normal_startup(argument_count: usize, signed_pair: impl FnOnce() -> bool) -> bool {
    argument_count == 1 && signed_pair()
}

fn admitted(manifest: &PublicManifestV1, command_id: &str) -> bool {
    manifest.signed_main_result_package() && manifest.command_by_id(command_id).is_some()
}

pub(super) fn admits_invocation(manifest: &PublicManifestV1, command_id: &str, has_image: bool) -> bool {
    admitted(manifest, command_id) && (!has_image || manifest.command_by_id(command_id).is_some_and(|command| {
        command.input_capabilities.contains(&super::super::manifest::PublicInputCapability::ImageOcr)
    }))
}

impl RuntimeTransport for SignedMainResult {
    fn supports_presentation_services(&self) -> bool {
        false
    }
    fn timeout_proof(&self) -> bool {
        true
    }
    fn readiness(&self, frame: &[u8], active: &AtomicBool) -> Option<Vec<u8>> {
        SignedAcceptance.readiness(frame, active)
    }
    fn action(&self, input: RuntimeInput<super::super::request_contract::PluginResultActionInvocation>, cancel: Cancellation) -> Result<TerminalResult, Error> {
        let manifest = input.package.manifest();
        if !manifest.runtime.result_actions || !admitted(manifest, &input.invocation.command_id) {
            return Err(Error::Unavailable);
        }
        SignedAcceptance.action(input, cancel)
    }
    fn run(&self, input: RuntimeInput, cancel: Cancellation) -> Result<TerminalResult, Error> {
        // The normal product and earlier signed acceptance builds use the same
        // inventory. Recheck the immutable manifest before any plugin reaches XPC.
        let command_id = input.invocation.command_id.as_deref().unwrap_or("default");
        if !admits_invocation(input.package.manifest(), command_id, input.invocation.image.is_some()) {
            return Err(Error::Unavailable);
        }
        SignedAcceptance.run(input, cancel)
    }
}

#[cfg(feature = "macos-plugin-signed-presentation")]
pub(super) struct SignedPresentation(std::sync::Weak<super::ManagementState>);

#[cfg(feature = "macos-plugin-signed-presentation")]
impl SignedPresentation {
    pub(super) fn new(management: &std::sync::Arc<super::ManagementState>) -> Self {
        Self(std::sync::Arc::downgrade(management))
    }

    fn roles(&self) -> u8 {
        self.0.upgrade().map_or(0, |state| {
            state
                .signed_renderer_roles
                .load(std::sync::atomic::Ordering::Acquire)
        })
    }
}

#[cfg(feature = "macos-plugin-signed-presentation")]
impl RuntimeTransport for SignedPresentation {
    fn signed_surfaces(&self) -> Option<u8> {
        Some(self.roles())
    }
    fn timeout_proof(&self) -> bool {
        true
    }

    fn readiness(&self, frame: &[u8], active: &AtomicBool) -> Option<Vec<u8>> {
        SignedMainResult.readiness(frame, active)
    }

    fn action(&self, input: RuntimeInput<super::super::request_contract::PluginResultActionInvocation>, cancel: Cancellation) -> Result<TerminalResult, Error> {
        SignedMainResult.action(input, cancel)
    }
    fn run(&self, input: RuntimeInput, cancel: Cancellation) -> Result<TerminalResult, Error> {
        let manifest = input.package.manifest();
        if manifest.signed_main_result_package() {
            return SignedMainResult.run(input, cancel);
        }
        let command = input.invocation.command_id.as_deref().unwrap_or("default");
        if (input.invocation.image.is_some() && !super::super::manifest::is_signed_ocr_panel(manifest))
            || command != "default"
            || super::super::package_macos::signed_package_surface(manifest, self.roles()).is_none()
        {
            return Err(Error::Unavailable);
        }
        SignedAcceptance.run(input, cancel)
    }

    fn panel(
        &self, input: RuntimeInput<super::super::request_contract::PluginPanelActionInvocation>, cancel: Cancellation,
    ) -> Result<TerminalResult, Error> {
        let manifest = input.package.manifest();
        let panel = super::super::package_macos::signed_package_surface(manifest, self.roles());
        if panel != Some(super::super::manifest::PublicOutputMode::Panel)
            || !manifest.panel.as_ref().is_some_and(|p| p.runtime_actions)
            || (input.invocation.image.is_some() && !super::super::manifest::is_signed_ocr_panel(manifest)) {
            return Err(Error::Unavailable);
        }
        SignedAcceptance.panel(input, cancel)
    }

    fn window(&self, input: RuntimeInput<super::super::request_contract::PluginPanelActionInvocation>, cancel: Cancellation) -> Result<TerminalResult, Error> {
        let manifest = input.package.manifest();
        if input.invocation.image.is_some() || !manifest.window.as_ref().is_some_and(|w| w.runtime_actions)
            || super::super::package_macos::signed_package_surface(manifest, self.roles()) != Some(super::super::manifest::PublicOutputMode::Window) {
            return Err(Error::Unavailable);
        }
        SignedAcceptance.window(input, cancel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_launch_requires_the_verified_pair_and_no_options() {
        assert!(normal_startup(1, || true));
        assert!(!normal_startup(1, || false));
        assert!(!normal_startup(1, crate::plugin_runtime_preflight)); // Cargo test has no signed product bundle.
        for count in [0, 2, 3] {
            assert!(!normal_startup(count, || panic!(
                "unexpected identity check"
            )));
        }
        assert!(!SignedMainResult.supports_presentation_services());
    }

    #[cfg(feature = "macos-plugin-signed-presentation")]
    #[test]
    fn installed_catalog_follows_authenticated_roles_and_rechecks_opening() {
        use crate::public_plugins::{
            launcher_runtime_macos::LauncherRuntime,
            management_macos::ManagementState,
            manifest::{PublicPlatform, PublicPluginHost},
            package_macos::read_signed_surface_source,
            PluginTestDirectory,
        };
        use std::{
            fs,
            path::Path,
            sync::{atomic::Ordering, Arc},
            time::Duration,
        };
        let temp = PluginTestDirectory::new();
        let root = temp.root();
        let host = Arc::new(ManagementState::default());
        // Supply the role verdict directly to exercise inventory and routing. No
        // signature, XPC session or renderer is created by this test.
        let runtime = LauncherRuntime::construct(
            host.clone(),
            crate::result_registry::ResultRegistries::default()
                .main()
                .clone(),
            Some(Arc::new(SignedPresentation::new(&host))),
            Duration::from_secs(1),
        );
        let epoch = host.epoch().unwrap();
        let platform = PublicPluginHost::current(PublicPlatform::Macos);
        let examples = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/public-plugins")
            .canonicalize()
            .unwrap();
        let notes = examples.join("com.uipilot.notes/package");
        let window = root.join("window-fixture");
        fs::create_dir(&window).unwrap();
        fs::create_dir(window.join("dist")).unwrap();
        let demo = examples.join("com.uipilot.demo-win/package");
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(demo.join("plugin.json")).unwrap()).unwrap();
        manifest["supportedPlatforms"] = serde_json::json!(["macos", "windows"]);
        manifest["permissions"] = serde_json::json!(["ui.window"]);
        fs::write(
            window.join("plugin.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        for entry in fs::read_dir(demo.join("dist")).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), window.join("dist").join(entry.file_name())).unwrap();
        }
        assert_eq!(runtime.signed_surfaces(), Some(0));
        for roles in 0..4 {
            assert_eq!(
                read_signed_surface_source(&notes, &platform, true, roles).is_ok(),
                roles & 1 != 0
            );
            assert_eq!(
                read_signed_surface_source(&window, &platform, true, roles).is_ok(),
                roles & 2 != 0
            );
        }
        // A previously installed snapshot shares its inventory with QA and other
        // signed builds. Search and dispatch must still consult this launch's roles.
        host.with(root, |manager| {
            manager.seed_candidate_panel(
                read_signed_surface_source(&notes, &platform, true, 1).unwrap(),
            );
            manager.seed_candidate_panel(
                read_signed_surface_source(&window, &platform, true, 2).unwrap(),
            );
            Ok(())
        })
        .unwrap();
        for roles in [0, 1, 2, 3, 0] {
            host.signed_renderer_roles.store(roles, Ordering::Release);
            assert_eq!(
                host.launcher_panel_command(root, &epoch, "com.uipilot.notes", "default")
                    .unwrap()
                    .is_some(),
                roles & 1 != 0
            );
            assert_eq!(
                host.launcher_window_command(root, &epoch, "demo-win")
                    .unwrap()
                    .is_some(),
                roles & 2 != 0
            );
            for (query, allowed, activation) in [
                ("/notes", roles & 1 != 0, "panelActivation"),
                ("/demo-win", roles & 2 != 0, "windowActivation"),
            ] {
                let (_, rows) = host
                    .launcher_surface_catalog(root, query, true, true, true)
                    .unwrap();
                let row = rows
                    .iter()
                    .find(|r| r.title == query)
                    .expect("installed command is visible");
                assert_eq!(
                    serde_json::to_value(&row.activation).unwrap()["kind"] == activation,
                    allowed
                );
            }
        }
        manifest["permissions"] = serde_json::json!(["ui.window", "network.https"]);
        fs::write(
            window.join("plugin.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        assert!(read_signed_surface_source(&window, &platform, true, 3).is_err());
    }

    #[cfg(feature = "macos-plugin-signed-presentation")]
    #[test]
    fn released_ocr_archive_requires_panel_role_and_only_its_declared_baidu_contract() {
        use crate::public_plugins::{
            launcher_runtime_macos::LauncherRuntime,
            management_macos::{Error as ManagementError, ManagementState, OfficialPlugins, SourceKind},
            manifest::{PublicManifestV1, PublicPermission, PublicPlatform, PublicPluginHost},
            package_macos::{read_signed_surface_source, SIGNED_PANEL_ROLE, SIGNED_WINDOW_ROLE},
            PluginTestDirectory,
        };
        use std::{path::Path, sync::{Arc, atomic::{AtomicU8, Ordering}}, time::Duration};
        let temp = PluginTestDirectory::new();
        let root = temp.root();
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/launcher-local-qa/com.uipilot.ocr-1.1.0-mac-qa.uipilot-plugin");
        let platform = PublicPluginHost::current(PublicPlatform::Macos);
        for role in [0, SIGNED_WINDOW_ROLE] {
            assert!(read_signed_surface_source(&path, &platform, false, role).is_err());
        }
        let verified = read_signed_surface_source(&path, &platform, false, SIGNED_PANEL_ROLE).unwrap();
        assert!(super::super::super::manifest::is_signed_ocr_panel(verified.manifest()));
        let original = serde_json::to_value(verified.manifest()).unwrap();
        for (pointer, value) in [
            ("/network/httpsHosts/0", serde_json::json!("example.com")),
            ("/permissions/0", serde_json::json!("clipboard.read")),
            ("/command/inputCapabilities", serde_json::json!([])),
            ("/share/source", serde_json::json!(false)),
        ] {
            let mut altered = original.clone();
            *altered.pointer_mut(pointer).unwrap() = value;
            assert!(serde_json::from_value::<PublicManifestV1>(altered).ok()
                .is_none_or(|m| !super::super::super::manifest::is_signed_ocr_panel(&m)));
        }
        let host = Arc::new(ManagementState::default());
        let roles = Arc::new(AtomicU8::new(SIGNED_PANEL_ROLE));
        // Even a valid legacy OCR package with a live Panel role must not
        // replace the built-in feature through manual installation.
        let _runtime = LauncherRuntime::local_service_with_roles(
            host.clone(), crate::result_registry::ResultRegistries::default().main().clone(),
            Duration::from_secs(5), Some(roles.clone()),
        );
        let service = OfficialPlugins::new(host.clone(), root.to_owned());
        let attempt = host.with(root, |manager| {
            let revision = manager.list()?.revision;
            let selection = manager.reserve(SourceKind::Archive, &revision)?;
            manager.selected(selection, Some(&path))
        });
        assert!(matches!(attempt, Err(ManagementError::IncompatiblePlatform)));
        let inventory = host.with(root, |manager| manager.list()).unwrap();
        assert_eq!(inventory.revision, "0");
        assert!(inventory.plugins.is_empty());
        assert!(service.official_targets().is_empty());

        // A package retained from an older installation may still have a
        // grant, but must never reappear as a launcher or official update.
        host.with(root, |manager| {
            manager.seed_candidate_panel(verified);
            assert!(manager.list()?.plugins.is_empty());
            Ok(())
        }).unwrap();
        assert!(service.official_targets().is_empty());
        let epoch = host.epoch().unwrap();
        let resolve = || host.launcher_panel_command(root, &epoch, "com.uipilot.ocr", "default").unwrap();
        assert!(resolve().is_none());
        roles.store(SIGNED_WINDOW_ROLE, Ordering::Release);
        assert!(resolve().is_none());
        roles.store(SIGNED_PANEL_ROLE, Ordering::Release);
        host.with(root, |manager| {
            let revision = manager.list()?.revision;
            manager.permission("com.uipilot.ocr", PublicPermission::UiPanel, false, &revision)
        }).unwrap();
        assert!(resolve().is_none());
    }

    #[test]
    fn only_current_public_main_result_commands_reach_the_product_transport() {
        const RETURN: &[u8] = include_bytes!(
            "../../../examples/public-plugins/com.uipilot.demo-return/package/plugin.json"
        );
        let manifest = serde_json::from_slice(RETURN).unwrap();
        assert!(admitted(&manifest, "default"));
        assert!(!admitted(&manifest, "missing"));
        let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/public-plugins");
        for package in ["text-snippet", "demo-http", "demo-auth-check", "demo-credentials"] {
            let bytes = std::fs::read(examples.join(format!("com.uipilot.{package}/package/plugin.json"))).unwrap();
            let mut json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert!(!serde_json::from_value::<PublicManifestV1>(json.clone()).unwrap().signed_main_result_package());
            json["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
            let manifest: PublicManifestV1 = serde_json::from_value(json.clone()).unwrap();
            for (id, _) in manifest.normalized_commands() { assert!(admitted(&manifest, id), "{package}:{id}"); }
            if package == "demo-auth-check" {
                json["network"]["credentials"][0]["host"] = serde_json::json!("wrong.example");
                assert!(!serde_json::from_value::<PublicManifestV1>(json).unwrap().signed_main_result_package());
            }
        }
        for bytes in [
            include_bytes!(
                "../../../examples/public-plugins/com.uipilot.demo-panel/package/plugin.json"
            )
            .as_slice(),
            include_bytes!(
                "../../../examples/public-plugins/com.uipilot.demo-win/package/plugin.json"
            )
            .as_slice(),
        ] {
            let mut manifest: serde_json::Value = serde_json::from_slice(bytes).unwrap();
            manifest["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
            assert!(!admitted(
                &serde_json::from_value(manifest).unwrap(),
                "default"
            ));
        }
    }
}
