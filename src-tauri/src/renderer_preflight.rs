//! Fixed acceptance-only resources and status reporting.
#[path = "renderer_identity_macos.rs"]
mod identity;

use std::path::PathBuf;

#[used]
#[link_section = "__TEXT,__uiprqa"]
static BUILD_MARKER: [u8; 16] = *b"UIPILOT-CEF-QA06";

pub(super) struct Verified {
    pub browser: PathBuf,
    pub team: String,
    pub hash: String,
    pub material: super::renderer_material::TemplatesMaterial,
}

pub(super) fn verified() -> Result<Verified, &'static str> {
    std::hint::black_box(&BUILD_MARKER);
    let app = identity::current_app()?;
    if !identity::inspect_layout(&app) {
        return Err("invalidRendererBundle");
    }
    let material = super::renderer_material::load(&app).ok_or("invalidTemplatesMaterial")?;
    let peer = identity::verify(&app)?;
    Ok(Verified {
        browser: peer.browser,
        team: peer.team,
        hash: peer.hash,
        material,
    })
}

pub(super) fn check() -> (&'static str, i32) {
    match verified() {
        Ok(_) => ("eligibleNotStarted", 0),
        Err(status) => (status, 3),
    }
}
