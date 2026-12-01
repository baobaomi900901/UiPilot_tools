use super::*;
use crate::manifest::{parse_manifest, PublicPlatform, PublicPluginHost};
use std::collections::BTreeMap;
const OCR: &[u8] = include_bytes!("../../../tests/fixtures/public-plugins/macos-share/ocr.json");
const TRANSLATE: &[u8] =
    include_bytes!("../../../tests/fixtures/public-plugins/macos-share/translate.json");
fn package(bytes: &[u8]) -> InstalledView {
    let host = PublicPluginHost {
        platform: PublicPlatform::Windows,
        version: [0, 22, 0],
        api_version: 1,
    };
    let manifest = parse_manifest(bytes, &host).unwrap();
    assert!(parse_manifest(bytes, &PublicPluginHost::current(PublicPlatform::Macos)).is_err());
    InstalledView {
        generation:1,
        fault: None,
        icon_url: None,
        enabled: true,
        cleanup_pending: false,
        grants: manifest.permissions.iter().copied().collect(),
        manifest,
        commands: BTreeMap::new(),
        settings: BTreeMap::new(),
    }
}
fn text(value: &str) -> Payload {
    Payload {
        r#type: "text/plain".into(),
        text: value.into(),
    }
}
fn source() -> Document {
    Document::attached("com.uipilot.ocr".into(), "default".into(), 1)
}
fn target() -> Document {
    Document::attached("com.uipilot.translate".into(), "default".into(), 2)
}
#[cfg(any(feature="macos-plugin-local-qa",feature="macos-plugin-signed-presentation"))]
pub(in crate::public_plugins) fn valid_source_choice() -> (Document, Choice) {
    let source = source();
    let choice = Shares::default().begin(&source, 1, &[package(OCR), package(TRANSLATE)], text("test")).unwrap();
    (source, choice)
}
#[test]
fn official_ocr_to_translation_preserves_edits_and_only_the_selected_document_claims_once() {
    let mut shares = Shares::default();
    let source = source();
    let target = target();
    let now = Instant::now();
    let mut rows = [package(OCR), package(TRANSLATE)];
    for row in &mut rows { row.grants.retain(|p| *p == PublicPermission::UiPanel); }
    let value = "  第一次\n编辑后的 OCR 文字  ";
    let choice = shares.begin(&source, 1, &rows, text(value)).unwrap();
    assert_eq!(choice.receivers.len(), 1);
    assert_eq!(choice.receivers[0].max_bytes, 8192);
    assert!(!serde_json::to_string(&choice)
        .unwrap()
        .contains(value.trim()));
    let id = choice.transfer_id.parse().unwrap();
    assert!(shares.claim(id, 1, &target, "init", now).is_none());
    assert!(shares
        .select(
            id,
            1,
            &super::tests::source(),
            &target.plugin,
            "translate",
            now
        )
        .is_none());
    let opening = shares
        .select(id, 1, &source, &target.plugin, "translate", now)
        .unwrap();
    assert_eq!(
        (&opening.plugin_id, &opening.command_id),
        (&target.plugin, &target.command)
    );
    assert!(!shares.source_current(&opening, 1, |doc| doc.same(&super::tests::source())));
    assert!(shares.source_current(&opening, 1, |doc| doc.same(&source)));
    assert!(!shares.target_ready(id, 1, &target, "init", now));
    assert!(shares.attach_target(&opening, 1, &target, "init", now));
    assert!(!shares.target_ready(id, 1, &super::tests::target(), "init", now));
    assert!(shares.claim(id, 1, &target, "init", now).is_none());
    assert!(shares
        .select(id, 1, &source, &target.plugin, "translate", now)
        .is_none());
    assert!(shares.claim_settled(1, &super::tests::target(), "init", now).is_none());
    assert!(shares.claim_settled(1, &target, "previous", now).is_none());
    assert!(shares
        .claim(id, 1, &super::tests::target(), "init", now)
        .is_none());
    assert!(shares.claim(id, 1, &target, "previous", now).is_none());
    let delivery = shares.claim_settled(1, &target, "init", now).unwrap();
    assert!(shares.claim_settled(1, &target, "init", now).is_none());
    assert_eq!(delivery.payload.text, value);
    assert!(shares.claim(id, 1, &target, "init", now).is_none());
    assert_eq!(
        shares.received(id, 1, &target, "init", true, now),
        Some(Receipt::Accepted)
    );
    assert!(shares.received(id, 1, &target, "init", true, now).is_none());
    let again = shares
        .begin(&target, 1, &rows, text("翻译后的结果"))
        .unwrap();
    assert!(again.receivers.is_empty()); // OCR is source-only and self is excluded.
}
#[test]
fn limits_grants_invalidation_and_deadline_release_the_only_payload() {
    let mut shares = Shares::default();
    let source = source();
    let target = target();
    let now = Instant::now();
    let mut rows = [package(OCR), package(TRANSLATE)];
    for invalid in [
        "  ".into(),
        "a\0b".into(),
        "字".repeat(5462),
        "\u{1}".repeat(16384),
    ] {
        assert!(shares.begin(&source, 2, &rows, text(&invalid)).is_none());
    }
    let choice = shares
        .begin(&source, 2, &rows, text(&"X".repeat(16384)))
        .unwrap();
    assert!(choice.receivers[0].disabled_reason.is_some());
    assert!(shares
        .select(1, 2, &source, &target.plugin, "translate", now)
        .is_none());
    assert!(!shares.cancel_choosing(1, 2, &target, now));
    assert!(shares.cancel_choosing(1, 2, &source, now));
    rows[1].grants.remove(&PublicPermission::UiPanel);
    assert!(shares
        .begin(&source, 2, &rows, text("a"))
        .unwrap()
        .receivers
        .is_empty());
    shares.inventory_changed(3);
    assert!(shares.active.is_none());
    rows[1].grants.insert(PublicPermission::UiPanel);
    rows[1].fault = Some(crate::public_plugins::PublicPluginFault::RuntimeUnavailable);
    let faulted = shares.begin(&source, 3, &rows, text("a")).unwrap();
    assert!(faulted.receivers.is_empty());
    shares.end(faulted.id());
    rows[1].fault = None;
    let choice = shares
        .begin(&source, 3, &rows, text(&"X".repeat(8192)))
        .unwrap();
    let id = choice.transfer_id.parse().unwrap();
    shares
        .select(id, 3, &source, &target.plugin, "translate", now)
        .unwrap();
    assert!(!shares.target_ready(id, 3, &target, "init", now + Duration::from_secs(30)));
    assert!(shares.active.is_none());
    rows[0].cleanup_pending = true;
    assert!(shares.begin(&source, 4, &rows, text("a")).is_none());
}

#[test]
fn cancelling_or_closing_a_native_chooser_releases_only_its_own_transfer() {
    let rows = [package(OCR), package(TRANSLATE)];
    let mut shares = Shares::default();
    let source = source();
    let now = Instant::now();
    let choice = shares.begin(&source, 3, &rows, text("selected text")).unwrap();
    assert_eq!(choice.receiver(0), Some(("com.uipilot.translate", "translate")));
    assert!(choice.receiver(1).is_none());
    shares.abandon_chooser(choice.id(), &super::tests::source());
    shares.document_closed(&super::tests::source());
    assert!(shares.active.is_some());
    shares.abandon_chooser(choice.id(), &source);
    assert!(shares.active.is_none());
    let next = shares.begin(&source, 3, &rows, text("next")).unwrap();
    shares.abandon_chooser(choice.id(), &source);
    let opening = shares.select(next.id(), 3, &source, "com.uipilot.translate", "translate", now).unwrap();
    shares.document_closed(&source);
    shares.abandon_chooser(next.id(), &source);
    let target = target();
    assert!(shares.attach_target(&opening, 3, &target, "request", now));
    shares.document_closed(&super::tests::target());
    assert!(shares.active.is_some());
    shares.document_closed(&target);
    assert!(shares.active.is_none());
}

#[test]
fn retired_opening_cannot_reset_another_revision_or_deliver_into_reused_identity_fields() {
    let rows = [package(OCR), package(TRANSLATE)];
    let mut shares = Shares::default();
    let source = source();
    let target = target();
    let now = Instant::now();
    let old = shares.begin(&source, 1, &rows, text("retired")).unwrap();
    let old_opening = shares.select(old.id(), 1, &source, &target.plugin, "translate", now).unwrap();
    shares.end(old.id());
    let fresh = shares.begin(&source, 2, &rows, text("fresh")).unwrap();
    let new_opening = shares.select(fresh.id(), 2, &source, &target.plugin, "translate", now).unwrap();
    assert!(!shares.source_current(&old_opening, 1, |_| true));
    assert!(!shares.attach_target(&old_opening, 1, &target, "initial", now));
    shares.abort_opening(&old_opening);
    shares.end(old.id());
    assert!(shares.source_current(&new_opening, 2, |d| d.same(&source)));
    assert!(shares.attach_target(&new_opening, 2, &target, "initial", now));
    let event = shares.claim_settled(2, &target, "initial", now).unwrap();
    assert_eq!(event.payload.text, "fresh");
    assert!(shares.received(old.id(), 1, &target, "initial", true, now).is_none());
    assert_eq!(shares.received(fresh.id(), 2, &target, "initial", true, now), Some(Receipt::Accepted));
}

#[test]
fn lost_or_timed_out_receivers_release_the_payload_and_disallow_late_receipts() {
    let rows = [package(OCR), package(TRANSLATE)];
    let mut shares = Shares::default();
    let source = source();
    let now = Instant::now();
    for timed_out in [false, true] {
        let target = target();
        let choice = shares.begin(&source, 4, &rows, text("private text")).unwrap();
        let opening = shares.select(choice.id(), 4, &source, &target.plugin, "translate", now).unwrap();
        assert!(shares.attach_target(&opening, 4, &target, "initial", now));
        assert!(shares.claim_settled(4, &target, "initial", now).is_some());
        if timed_out { shares.expire(now + Duration::from_secs(31)); }
        else { shares.document_closed(&target); }
        assert!(!shares.current_id(choice.id()));
        assert!(shares.received(choice.id(), 4, &target, "initial", true, now).is_none());
    }
}

#[cfg(all(feature="macos-plugin-signed-presentation", not(feature="macos-plugin-local-qa")))]
#[test]
fn offline_signed_panel_share_binds_each_role_to_the_selected_document_and_request() {
    use crate::manifest::{parse_manifest_profile, PublicOutputMode};
    let installed = |plugin: &str, share| {
        let mut row = package(TRANSLATE);
        let bytes = serde_json::to_vec(&serde_json::json!({
            "schemaVersion":1, "pluginId":plugin, "name":"Offline", "version":"1.0.0",
            "apiVersion":1, "minimumHostVersion":"0.22.0", "supportedPlatforms":["windows","macos"],
            "command":{"defaultName":plugin.rsplit('.').next().unwrap(),"activationMode":"submit","outputMode":"panel","inputRequired":false},
            "runtime":{"entry":"dist/runtime.js"}, "panel":{"entry":"dist/panel.html"},
            "permissions":["ui.panel"], "share":share
        })).unwrap();
        let manifest = parse_manifest_profile(&bytes, &PublicPluginHost::current(PublicPlatform::Macos), true).unwrap();
        assert_eq!(manifest.signed_surface(),Some(PublicOutputMode::Panel));
        row.manifest = manifest;
        row.grants.retain(|p| *p == PublicPermission::UiPanel);
        row
    };
    let sender = "org.example.sender";
    let receiver = "org.example.receiver";
    let rows = [
        installed(sender, serde_json::json!({"version":1,"source":true})),
        installed(receiver, serde_json::json!({"version":1,"receivers":[
            {"id":"read","title":"Receive text","commandId":"default","types":["text/plain"],"maxBytes":32}]})),
    ];
    let source = Document::attached(sender.into(),"default".into(),1);
    let target = Document::attached(receiver.into(),"default".into(),2);
    let impostor = Document::attached(receiver.into(),"default".into(),2);
    let now = Instant::now();
    let mut shares = Shares::default();
    assert!(shares.begin(&target,1,&rows,text("not a source")).is_none());
    let choice = shares.begin(&source,1,&rows,text("  文本 🧪  ")).unwrap();
    assert_eq!(choice.receiver(0),Some((receiver,"read")));
    let id = choice.id();
    assert!(shares.select(id,1,&source,sender,"read",now).is_none());
    let opening = shares.select(id,1,&source,receiver,"read",now).unwrap();
    assert!(shares.attach_target(&opening,1,&target,"initial-update",now));
    assert!(shares.claim_settled(1,&impostor,"initial-update",now).is_none());
    assert!(shares.claim_settled(1,&target,"stale",now).is_none());
    let delivery = shares.claim_settled(1,&target,"initial-update",now).unwrap();
    assert_eq!(delivery.payload.text,"  文本 🧪  ");
    assert!(shares.claim_settled(1,&target,"initial-update",now).is_none());
    shares.inventory_changed(2);
    assert_eq!(shares.received(id,1,&target,"initial-update",true,now),None);
}
