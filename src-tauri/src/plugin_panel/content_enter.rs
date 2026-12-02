use super::{
    HostKeyPasteTicket, LiveSession, PanelPhase, PanelSessionIdentity, PluginPanelController,
};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const LIFETIME: Duration = Duration::from_millis(500);

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Receipt {
    id: String,
    call: u64,
    token: String,
    pressed_ms: u64,
}

pub(super) struct Grant {
    id: String,
    token: String,
    until: Instant,
    reserved: bool,
    spent: bool,
}

fn eligible(session: &LiveSession) -> bool {
    session.phase == PanelPhase::Ready
        && session.content_visible
        && session.content_focused
        && !session.actions_focus_blur_expected
}

impl PluginPanelController {
    fn record_content_enter(&self, expected: &PanelSessionIdentity, receipt: &Receipt) -> bool {
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
            return false;
        };
        let Some(age) = now.checked_sub(Duration::from_millis(receipt.pressed_ms)) else {
            return false;
        };
        let Some(remaining) = LIFETIME.checked_sub(age) else {
            return false;
        };
        if remaining.is_zero()
            || receipt.id.is_empty()
            || receipt.id.len() > 256
            || receipt.call == 0
            || receipt.token.len() != 32
            || !receipt.token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return false;
        }
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let show = core.show_generation;
        let Some(s) = core
            .session
            .as_mut()
            .filter(|s| s.identity == *expected && s.show_generation == show && eligible(s))
        else {
            return false;
        };
        if s.content_enter
            .as_ref()
            .is_some_and(|g| g.token == receipt.token || g.reserved)
        {
            return false;
        }
        s.content_enter = Some(Grant {
            id: receipt.id.clone(),
            token: receipt.token.clone(),
            until: Instant::now() + remaining,
            reserved: false,
            spent: false,
        });
        true
    }

    pub(crate) fn begin_content_enter_paste(
        &self,
        label: &str,
        epoch: u64,
        token: &str,
        id: &str,
    ) -> Option<HostKeyPasteTicket> {
        let mut core = self.core.lock().ok()?;
        let show = core.show_generation;
        let session = core.session.as_mut().filter(|s| {
            s.identity.content_label == label
                && s.identity.session_epoch == epoch
                && s.show_generation == show
                && eligible(s)
        })?;
        let grant = session.content_enter.as_mut()?;
        if grant.until <= Instant::now()
            || grant.reserved
            || grant.spent
            || grant.id != id
            || grant.token != token
        {
            return None;
        }
        grant.reserved = true;
        Some(HostKeyPasteTicket {
            session_epoch: epoch,
            content_label: label.to_owned(),
            route_sequence: 0,
            content_token: Some(token.to_owned()),
        })
    }
}

pub(super) fn finish(session: &mut LiveSession, token: &str, commit: bool) -> bool {
    if !session
        .content_enter
        .as_ref()
        .is_some_and(|g| g.reserved && g.token == token)
    {
        return false;
    }
    let current = eligible(session);
    let grant = session.content_enter.as_mut().unwrap();
    grant.reserved = false;
    grant.spent = true;
    !commit || current
}

#[cfg(windows)]
mod native;
#[cfg(windows)]
pub(super) use native::install;

#[cfg(test)]
mod tests {
    use super::*;
    fn live() -> (PluginPanelController, PanelSessionIdentity) {
        let controller = PluginPanelController::default();
        let identity = controller
            .open_session(super::super::tests::owner("content-enter"))
            .unwrap();
        {
            let mut core = controller.core.lock().unwrap();
            let s = core.session.as_mut().unwrap();
            s.phase = PanelPhase::Ready;
            s.content_visible = true;
        }
        assert!(controller.content_got_focus(&identity.content_label, identity.session_epoch));
        (controller, identity)
    }
    fn receipt(n: u32) -> Receipt {
        Receipt {
            id: "history-7".into(),
            call: n as u64,
            token: format!("{n:032x}"),
            pressed_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_millis() as u64,
        }
    }
    #[test]
    fn content_paste_is_bound_to_the_trusted_record_and_cannot_be_reissued_or_replayed() {
        let (controller, identity) = live();
        let r = receipt(1);
        let claim = |id: &str, token: &str| {
            controller.begin_content_enter_paste(
                &identity.content_label,
                identity.session_epoch,
                token,
                id,
            )
        };
        assert!(claim(&r.id, &r.token).is_none());
        assert!(controller.record_content_enter(&identity, &r));
        assert!(claim("other", &r.token).is_none());
        assert!(claim(&r.id, "unknown").is_none());
        let admitted = claim(&r.id, &r.token).unwrap();
        assert!(!controller.record_content_enter(&identity, &r));
        assert!(!controller.record_content_enter(&identity, &receipt(2)));
        assert!(claim(&r.id, &r.token).is_none());
        // A slow clipboard write has already reserved this action; its duration no longer governs admission.
        controller
            .core
            .lock()
            .unwrap()
            .session
            .as_mut()
            .unwrap()
            .content_enter
            .as_mut()
            .unwrap()
            .until = Instant::now();
        assert!(controller.commit_enter_host_key_paste(admitted.clone()));
        assert!(!controller.commit_enter_host_key_paste(admitted));
        assert!(!controller.record_content_enter(&identity, &r));
        assert!(claim(&r.id, &r.token).is_none());
    }
    #[test]
    fn content_paste_expires_on_timeout_menu_blur_or_document_retirement() {
        let (controller, identity) = live();
        let mut old = receipt(1);
        old.pressed_ms -= 2000;
        assert!(!controller.record_content_enter(&identity, &old));
        let r = receipt(2);
        let claim = || {
            controller.begin_content_enter_paste(
                &identity.content_label,
                identity.session_epoch,
                &r.token,
                &r.id,
            )
        };
        assert!(controller.record_content_enter(&identity, &r));
        controller
            .expect_actions_focus(identity.session_epoch, true)
            .unwrap();
        assert!(claim().is_none());
        assert!(controller.record_content_enter(&identity, &r));
        controller.content_lost_focus(&identity.content_label, identity.session_epoch);
        assert!(!controller.record_content_enter(&identity, &r));
        assert!(controller.content_got_focus(&identity.content_label, identity.session_epoch));
        assert!(claim().is_none());
        assert!(controller.record_content_enter(&identity, &r));
        let ticket = claim().unwrap();
        assert!(controller.cancel_enter_host_key_paste(ticket));
        assert!(claim().is_none());
        controller.teardown_session(Some(identity.session_epoch));
        assert!(!controller.record_content_enter(&identity, &r));
    }
}
