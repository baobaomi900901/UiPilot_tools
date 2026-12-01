//! The launcher can select an installed receiver. Only its bound document can claim text.
use super::*;
use crate::public_plugins::management_macos::ManagementEpoch;
use crate::public_plugins::share_macos::{Choice, Payload};

#[derive(Clone, Copy, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    Choosing,
    Opening,
    Delivering,
    Accepted,
    Error,
}

pub(super) struct TransferView {
    choice: Choice,
    source: Document,
    epoch: ManagementEpoch,
    source_session: u64,
    request: String,
    phase: Phase,
    target: Option<(u64, Value)>,
    target_label: Option<String>,
}
impl TransferView {
    fn owner_session(&self) -> u64 {
        self.target
            .as_ref()
            .map_or(self.source_session, |(id, _)| *id)
    }

    fn json(&self) -> Option<Value> {
        let mut state = serde_json::to_value(&self.choice).ok()?;
        state["phase"] = serde_json::to_value(self.phase).ok()?;
        if self.phase != Phase::Choosing {
            state["receivers"] = json!([]);
        }
        // The main UI applies bounds as soon as it sees a new identity. Keep the
        // native overlay on the source until the receiver document acknowledges.
        state["target"] = if self.phase == Phase::Accepted {
            self.target
                .as_ref()
                .map_or(Value::Null, |(_, identity)| identity.clone())
        } else {
            Value::Null
        };
        state["targetLabel"] = json!(self.target_label);
        state["error"] = if self.phase == Phase::Error {
            json!("分享未完成")
        } else {
            Value::Null
        };
        Some(state)
    }
}

fn owner(app: &AppHandle) -> Option<Arc<Owner>> {
    Some(app.try_state::<Arc<Owner>>()?.inner().clone())
}

fn hide(active: &Arc<Active>, hidden: bool) {
    active.share_hidden.store(hidden, Ordering::Release);
    let session = active.clone();
    let _ = active.app.run_on_main_thread(move || {
        let view = session.view.load(Ordering::Acquire);
        if view != 0 && session.current() {
            unsafe {
                uipilot_panel_view_share_hidden(
                    view as *mut c_void,
                    session.share_hidden.load(Ordering::Acquire),
                );
            }
        }
    });
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Begin {
    request_id: String,
    payload: Payload,
}

pub(super) fn begin(active: &Arc<Active>, endpoint: &Endpoint, bytes: &str) -> Option<bool> {
    if bytes.len() > 65536 {
        return None;
    }
    let input: Begin = serde_json::from_str(bytes).ok()?;
    let host = owner(&active.app)?;
    let epoch = host.host.epoch().ok()?;
    let mut slot = host.share_view.lock().ok()?;
    if let Some(previous) = slot.as_ref() {
        if previous.owner_session() == active.epoch && previous.phase != Phase::Accepted {
            return Some(false);
        }
        // A current, authenticated source can retire a view abandoned by a previous document.
        if !active.current() {
            return None;
        }
        host.host.shares.lock().ok()?.end(previous.choice.id());
        *slot = None;
    }
    let choice = host
        .host
        .begin_document_share(
            &host.root,
            &epoch,
            &endpoint.doc,
            &input.request_id,
            input.payload,
        )
        .ok()?;
    *slot = Some(TransferView {
        choice,
        source: endpoint.doc.clone(),
        epoch,
        source_session: active.epoch,
        request: input.request_id,
        phase: Phase::Choosing,
        target: None,
        target_label: None,
    });
    drop(slot);
    hide(active, true);
    Some(true)
}

fn retire_if_owned(slot: &mut Option<TransferView>, session: u64) -> Option<u64> {
    if slot.as_ref()?.owner_session() == session {
        return Some(slot.take()?.choice.id());
    }
    None
}

pub(super) fn retired(app: &AppHandle, session: u64) {
    let Some(host) = owner(app) else { return };
    let Ok(mut slot) = host.share_view.lock() else {
        return;
    };
    // During a successful hand-off the transfer already belongs to the new
    // document when the previous browser is retired.
    if let Some(id) = retire_if_owned(&mut slot, session) {
        if let Ok(mut shares) = host.host.shares.lock() {
            shares.end(id);
        }
    }
}
pub(super) fn initial_hidden(host: &Owner, session: u64) -> bool {
    host.share_view.lock().is_ok_and(|slot| {
        slot.as_ref()
            .is_some_and(|v| v.owner_session() == session && v.phase != Phase::Accepted)
    })
}
pub(crate) fn share_state(app: &AppHandle) -> Option<Value> {
    let host = owner(app)?;
    let mut slot = host.share_view.lock().ok()?;
    let view = slot.as_mut()?;
    let id = view.choice.id();
    let session = view
        .target
        .as_ref()
        .map_or(view.source_session, |(s, _)| *s);
    if view.phase == Phase::Accepted && !host.current(session) {
        *slot = None;
        return None;
    }
    if !matches!(view.phase, Phase::Accepted | Phase::Error)
        && !host.host.shares.lock().ok()?.current_id(id)
    {
        view.phase = Phase::Error;
    }
    view.json()
}

fn transfer_id(value: &str) -> Option<u64> {
    let id = value.parse::<u64>().ok()?;
    (id != 0 && id.to_string() == value).then_some(id)
}

pub(crate) fn share_select(app: &AppHandle, transfer: &str, plugin: &str, receiver: &str) -> bool {
    let Some((host, id)) = owner(app).zip(transfer_id(transfer)) else {
        return false;
    };
    let selected = (|| {
        let mut slot = host.share_view.lock().ok()?;
        let view = slot.as_mut()?;
        if view.phase != Phase::Choosing || view.choice.id() != id {
            return None;
        }
        let theme = host
            .host
            .panels
            .lock()
            .ok()?
            .source_theme(&view.source, &view.request)?;
        let label = view.choice.label(plugin, receiver)?.to_owned();
        let command = host
            .host
            .launcher_panel_command(&host.root, &view.epoch, plugin, "default")
            .ok()??;
        let opening = host
            .host
            .select_share_receiver(
                &host.root,
                &view.epoch,
                id,
                &view.source,
                &view.request,
                plugin,
                receiver,
            )
            .ok()?;
        view.phase = Phase::Opening;
        view.target_label = Some(label);
        Some((view.epoch.clone(), theme, command, opening))
    })();
    let Some((epoch, theme, command, opening)) = selected else {
        return false;
    };
    let result = (|| {
        let session = host
            .next
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_add(1))
            .ok()?;
        let init = host
            .runtime
            .initialize_share_target(&host.root, &epoch, opening, theme)?;
        let browser = host.panel_browser(&command, session)?;
        let authority = Arc::new(WebViewGuardAuthority::default());
        let guard = authority
            .issue(WebViewGuardOwner::Content {
                label: format!("cef-panel-{session}"),
                plugin_id: command.plugin.clone(),
                session_generation: session,
            })
            .ok()?;
        if !authority.admit_renderer_navigation(&guard) {
            return None;
        }
        let identity = serde_json::to_value(command.identity(session)).ok()?;
        let mut slot = host.share_view.lock().ok()?;
        let view = slot
            .as_mut()
            .filter(|v| v.choice.id() == id && v.phase == Phase::Opening)?;
        let doc = init.attach(session, authority, guard, None)?;
        if !host
            .host
            .panels
            .lock()
            .ok()?
            .adopt_share_target(&doc, command, session)
        {
            host.host.panels.lock().ok()?.close_document(&doc);
            return None;
        }
        view.target = Some((session, identity));
        view.phase = Phase::Delivering;
        drop(slot);
        let port = DocumentPort::Panel(Endpoint {
            doc: doc.clone(),
            host: host.host.clone(),
            share: None,
        });
        if host.attach_browser(session, browser, None, port).is_none() {
            host.host.panels.lock().ok()?.close_document(&doc);
            return None;
        }
        if host
            .share_view
            .lock()
            .ok()?
            .as_ref()
            .is_none_or(|v| v.choice.id() != id)
        {
            host.close(session);
            return None;
        }
        Some(())
    })();
    if result.is_none() {
        if let Ok(mut slot) = host.share_view.lock() {
            if let Some(view) = slot.as_mut().filter(|v| v.choice.id() == id) {
                view.phase = Phase::Error;
                if let Ok(mut shares) = host.host.shares.lock() {
                    shares.end(id);
                }
            }
        }
    }
    result.is_some()
}

pub(super) fn received(active: &Arc<Active>, ep: &Endpoint, bytes: &str) -> Option<String> {
    if bytes.len() > Endpoint::limit(15) {
        return None;
    }
    let ack: Value = serde_json::from_str(bytes).ok()?;
    let id = transfer_id(ack["transferId"].as_str()?)?;
    let accepted = ack["accepted"].as_bool()?;
    let host = owner(&active.app)?;
    let mut slot = host.share_view.lock().ok()?;
    let view = slot.as_mut().filter(|v| {
        v.choice.id() == id
            && v.phase == Phase::Delivering
            && v.target.as_ref().is_some_and(|(s, _)| *s == active.epoch)
    })?;
    let (kind, reply) = ep.route(15, bytes.as_bytes())?;
    if kind != 1 || reply != b"true" {
        return None;
    }
    view.phase = if accepted {
        Phase::Accepted
    } else {
        Phase::Error
    };
    drop(slot);
    hide(active, !accepted);
    Some("true".into())
}

pub(crate) fn share_end(app: &AppHandle, transfer: &str) -> bool {
    let Some((host, id)) = owner(app).zip(transfer_id(transfer)) else {
        return false;
    };
    let Ok(mut slot) = host.share_view.lock() else {
        return false;
    };
    if slot.as_ref().is_none_or(|v| v.choice.id() != id) {
        return false;
    }
    let view = slot.take().unwrap();
    if let Ok(mut shares) = host.host.shares.lock() {
        shares.end(id);
    }
    drop(slot);
    match view.phase {
        Phase::Choosing => {
            if let Some(active) = host.get(view.source_session) {
                hide(&active, false);
            }
        }
        _ => host.close(view.target.map_or(view.source_session, |(s, _)| s)),
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_plugins::share_macos::tests::valid_source_choice;

    fn source_view(phase: Phase) -> TransferView {
        let (source, choice) = valid_source_choice();
        TransferView {
            choice,
            source,
            source_session: 1,
            epoch: ManagementState::default().epoch().unwrap(),
            request: "request".into(),
            phase,
            target: None,
            target_label: None,
        }
    }

    #[test]
    fn closing_source_cancels_chooser_or_error_without_polling() {
        for phase in [Phase::Choosing, Phase::Error, Phase::Opening] {
            let mut slot = Some(source_view(phase));
            assert_eq!(retire_if_owned(&mut slot, 6), None);
            assert_eq!(retire_if_owned(&mut slot, 1), Some(1));
            assert!(slot.is_none());
        }
    }

    #[test]
    fn closing_source_after_target_attachment_preserves_the_new_receiver() {
        let mut view = source_view(Phase::Delivering);
        view.target = Some((2, json!({"sessionEpoch":"2"})));
        assert_eq!(view.json().unwrap()["target"], Value::Null);
        view.phase = Phase::Accepted;
        assert_eq!(view.json().unwrap()["target"]["sessionEpoch"], "2");
        let mut slot = Some(view);
        assert_eq!(retire_if_owned(&mut slot, 1), None);
        assert_eq!(retire_if_owned(&mut slot, 2), Some(1));
    }
}
