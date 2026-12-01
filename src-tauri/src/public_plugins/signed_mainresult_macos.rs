//! Normal-start adapter for a product-signed host. Its only dispatch is a
//! main-result command from a package admitted by the ordinary Mac profile.
use super::{xpc::SignedAcceptance, Cancellation, Error, RuntimeInput, RuntimeTransport, TerminalResult};
use super::super::manifest::PublicManifestV1;
use std::sync::atomic::AtomicBool;

pub(super) struct SignedMainResult;

pub(super) fn normal_startup(argument_count: usize, signed_pair: impl FnOnce() -> bool) -> bool {
    argument_count == 1 && signed_pair()
}

fn admitted(manifest: &PublicManifestV1, command_id: &str) -> bool {
    manifest.signed_main_result_package() && manifest.command_by_id(command_id).is_some()
}

impl RuntimeTransport for SignedMainResult {
    fn supports_presentation_services(&self) -> bool { false }
    fn timeout_proof(&self) -> bool { true }
    fn readiness(&self, frame: &[u8], active: &AtomicBool) -> Option<Vec<u8>> {
        SignedAcceptance.readiness(frame, active)
    }
    fn run(&self, input: RuntimeInput, cancel: Cancellation) -> Result<TerminalResult, Error> {
        // The normal product and earlier signed acceptance builds use the same
        // inventory. Recheck the immutable manifest before any plugin reaches XPC.
        let command_id = input.invocation.command_id.as_deref().unwrap_or("default");
        if input.invocation.image.is_some() ||
            !admitted(input.package.manifest(), command_id) {
            return Err(Error::Unavailable);
        }
        SignedAcceptance.run(input, cancel)
    }
}

#[cfg(feature="macos-plugin-signed-presentation")]
pub(super) struct SignedPresentation(pub(super) std::sync::Weak<super::ManagementState>);
#[cfg(feature="macos-plugin-signed-presentation")]
impl RuntimeTransport for SignedPresentation {
    fn signed_surfaces(&self)->Option<u8>{
        Some(self.0.upgrade().map_or(0,|m|m.signed_renderer_roles.load(std::sync::atomic::Ordering::Acquire)))
    }
    fn timeout_proof(&self)->bool{true}
    fn readiness(&self,frame:&[u8],active:&AtomicBool)->Option<Vec<u8>>{SignedMainResult.readiness(frame,active)}
    fn run(&self,input:RuntimeInput,cancel:Cancellation)->Result<TerminalResult,Error> {
        let manifest=input.package.manifest();
        if manifest.signed_main_result_package(){return SignedMainResult.run(input,cancel);}
        let command=input.invocation.command_id.as_deref().unwrap_or("default");
        if input.invocation.image.is_some() || command!="default" || !manifest.signed_surface().is_some_and(|mode|
            super::super::package_macos::signed_surface_available(self.signed_surfaces().unwrap_or(0),mode)) {return Err(Error::Unavailable);}
        SignedAcceptance.run(input,cancel)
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
            assert!(!normal_startup(count, || panic!("unexpected identity check")));
        }
        assert!(!SignedMainResult.supports_presentation_services());
    }

    #[test]
    fn only_current_public_main_result_commands_reach_the_product_transport() {
        const RETURN: &[u8] = include_bytes!("../../../examples/public-plugins/com.uipilot.demo-return/package/plugin.json");
        let manifest = serde_json::from_slice(RETURN).unwrap();
        assert!(admitted(&manifest, "default"));
        assert!(!admitted(&manifest, "missing"));
        let mut candidate: serde_json::Value = serde_json::from_slice(
            include_bytes!("../../../examples/public-plugins/com.uipilot.demo-http/package/plugin.json"),
        ).unwrap();
        candidate["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
        assert!(!admitted(&serde_json::from_value(candidate).unwrap(), "default"));
        for bytes in [
            include_bytes!("../../../examples/public-plugins/com.uipilot.demo-panel/package/plugin.json").as_slice(),
            include_bytes!("../../../examples/public-plugins/com.uipilot.demo-win/package/plugin.json").as_slice(),
        ] {
            let mut manifest: serde_json::Value = serde_json::from_slice(bytes).unwrap();
            manifest["supportedPlatforms"] = serde_json::json!(["windows", "macos"]);
            assert!(!admitted(&serde_json::from_value(manifest).unwrap(), "default"));
        }
    }
}
