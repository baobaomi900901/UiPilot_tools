//! Host-owned delivery state. Only the host can construct a source. Plugin requests
//! supply a payload and request ID, never a document or builtin identity.
use crate::settings::BuiltinFeature;
use super::lifecycle_macos::InstalledView;
use super::manifest::{PublicOutputMode, PublicPermission};
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(crate) struct Document {
    plugin: String,
    command: String,
    epoch: u64,
    document: Arc<()>,
}
impl Document {
    pub(crate) fn attached(plugin: String, command: String, epoch: u64) -> Self {
        Self {
            plugin,
            command,
            epoch,
            document: Arc::new(()),
        }
    }
    pub(super) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.document, &other.document)
    }
}

const BUILTIN: &str = "@builtin";
const TRANSLATE: &str = "translate";
const TRANSLATE_BYTES: usize = 8192;

#[derive(Clone)]
pub(crate) enum Source {
    Panel {
        doc: Document,
        request: String,
    },
    Builtin {
        feature: BuiltinFeature,
        invocation: u64,
        dark: bool,
    },
}
impl Source {
    // The launcher checks builtin invocation and settings at its own boundary.
    pub(super) fn panel_current(
        &self,
        panels: &super::panel_document_macos::PanelDocuments,
    ) -> bool {
        match self {
            Self::Panel { doc, request } => panels.share_request(doc) == Some(request.as_str()),
            Self::Builtin { .. } => true,
        }
    }
    pub(super) fn epoch(&self) -> u64 {
        match self {
            Self::Panel { doc, .. } => doc.epoch,
            Self::Builtin { invocation, .. } => *invocation,
        }
    }
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Panel { doc, request },
                Self::Panel {
                    doc: other,
                    request: id,
                },
            ) => doc.same(other) && request == id,
            (
                Self::Builtin {
                    feature,
                    invocation,
                    ..
                },
                Self::Builtin {
                    feature: other,
                    invocation: id,
                    ..
                },
            ) => feature == other && invocation == id,
            _ => false,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Payload {
    r#type: String,
    text: String,
}
impl Payload {
    pub(super) fn plain(text: String) -> Self {
        Self {
            r#type: "text/plain".into(),
            text,
        }
    }
}
fn fits(value: &impl Serialize) -> bool {
    serde_json::to_vec(value).is_ok_and(|bytes| bytes.len() <= 65536)
}
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Receiver {
    plugin_id: String,
    plugin_name: String,
    receiver_id: String,
    title: String,
    command_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    command_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    icon_url: Option<String>,
    max_bytes: usize,
    disabled_reason: Option<&'static str>,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Choice {
    transfer_id: String,
    source_epoch: String,
    receivers: Vec<Receiver>,
}
impl Choice {
    pub(super) fn id(&self) -> u64 { self.transfer_id.parse().expect("host-issued transfer id") }
    pub(super) fn label(&self,plugin:&str,receiver:&str)->Option<&str>{
        self.receivers.iter().find(|r|r.plugin_id==plugin && r.receiver_id==receiver && r.disabled_reason.is_none()).map(|r|r.plugin_name.as_str())
    }
    pub(super) fn receiver(&self, index: usize) -> Option<(&str,&str)> {
        let row = self.receivers.get(index)?;
        row.disabled_reason.is_none().then_some((&row.plugin_id,&row.receiver_id))
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Delivery {
    version: u8,
    transfer_id: String,
    receiver_id: String,
    session_epoch: String,
    payload: Payload,
}
fn panel(row: &InstalledView) -> bool {
    row.enabled
        && row.fault.is_none()
        && !row.cleanup_pending
        && row.manifest.panel.is_some()
        && row
            .manifest
            .permissions
            .contains(&PublicPermission::UiPanel)
        && row.grants.contains(&PublicPermission::UiPanel)
}
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum Receipt {
    Accepted,
    Rejected,
}
pub(crate) struct Opening {
    id: u64,
    authority: Arc<()>,
    pub(crate) plugin_id: String,
    pub(crate) command_id: String,
}
enum Phase {
    Choosing(Vec<Receiver>),
    Opening(Receiver, Arc<()>),
    Delivering {
        receiver: Receiver,
        target: Document,
        request: String,
        ready: bool,
        claimed: bool,
    },
}
struct Transfer {
    id: u64,
    revision: u64,
    source: Source,
    phase: Phase,
    payload: Option<Payload>,
    deadline: Option<Instant>,
}
#[derive(Default)]
pub(crate) struct Shares {
    next: u64,
    active: Option<Transfer>,
}
impl Shares {
    pub(super) fn abandon_chooser(&mut self, id: u64, source: &Source) {
        if self.active.as_ref().is_some_and(|s| s.id == id && s.source.same(source) && matches!(s.phase,Phase::Choosing(_))) {
            self.reset();
        }
    }
    pub(super) fn document_closed(&mut self, doc: &Document) {
        if self.active.as_ref().is_some_and(|s| match &s.phase {
            Phase::Choosing(_) => matches!(&s.source, Source::Panel { doc: source, .. } if source.same(doc)),
            Phase::Delivering {target,..} => target.same(doc),
            Phase::Opening(_,_) => false,
        }) { self.reset(); }
    }
    pub(crate) fn reset(&mut self) {
        self.active = None;
    }
    pub(crate) fn inventory_changed(&mut self, revision: u64) {
        if self.active.as_ref().is_some_and(|s| s.revision != revision) {
            self.reset();
        }
    }
    pub(crate) fn expire(&mut self, now: Instant) {
        if self
            .active
            .as_ref()
            .and_then(|s| s.deadline)
            .is_some_and(|end| now >= end)
        {
            self.reset();
        }
    }
    fn live(&mut self, id: u64, revision: u64, now: Instant) -> Option<&mut Transfer> {
        // An old worker or receiver may settle after a new inventory revision
        // already started another transfer. Its revision cannot invalidate that transfer.
        if self.active.as_ref()?.id != id {
            return None;
        }
        self.inventory_changed(revision);
        self.expire(now);
        self.active.as_mut()
    }
    pub(crate) fn begin(
        &mut self,
        source: &Source,
        revision: u64,
        rows: &[InstalledView],
        payload: Payload,
        translation_enabled: bool,
    ) -> Option<Choice> {
        self.inventory_changed(revision);
        self.expire(Instant::now());
        if self.active.is_some()
            || payload.r#type != "text/plain"
            || payload.text.trim().is_empty()
            || payload.text.contains('\0')
            || payload.text.len() > 16384
            || !fits(&(source.epoch().to_string(), &payload))
        {
            return None;
        }
        let eligible = rows.iter().filter(|row| panel(row));
        let exclude = match source {
            Source::Panel { doc, .. } => {
                if !eligible.clone().any(|row| {
                    row.manifest.plugin_id == doc.plugin
                        && row
                            .manifest
                            .share
                            .as_ref()
                            .is_some_and(|s| s.source == Some(true))
                        && row.manifest.normalized_commands().any(|(id, c)| {
                            id == doc.command && c.output_mode == PublicOutputMode::Panel
                        })
                }) {
                    return None;
                }
                Some(doc.plugin.as_str())
            }
            Source::Builtin {
                feature: BuiltinFeature::Ocr | BuiltinFeature::Translate,
                ..
            } => None,
            _ => return None,
        };
        let mut receivers = vec![];
        if translation_enabled
            && !matches!(
                source,
                Source::Builtin {
                    feature: BuiltinFeature::Translate,
                    ..
                }
            )
        {
            receivers.push(Receiver {
                plugin_id: BUILTIN.into(),
                plugin_name: "内置翻译".into(),
                receiver_id: TRANSLATE.into(),
                title: "翻译".into(),
                command_id: TRANSLATE.into(),
                command_name: Some(TRANSLATE.into()),
                icon_url: None,
                max_bytes: TRANSLATE_BYTES,
                disabled_reason: (payload.text.len() > TRANSLATE_BYTES)
                    .then_some("文字超过此接收者上限"),
            });
        }
        for row in eligible.filter(|row| Some(row.manifest.plugin_id.as_str()) != exclude) {
            for r in row
                .manifest
                .share
                .as_ref()
                .and_then(|s| s.receivers.as_ref())
                .into_iter()
                .flatten()
            {
                let command_name = row.manifest.normalized_commands()
                    .find(|(id, _)| *id == r.command_id)
                    .map(|(id, command)| {
                        row.commands.get(id)
                            .map_or(command.default_name.as_str(), |p| p.name(&command.default_name))
                            .to_owned()
                    });
                receivers.push(Receiver {
                    plugin_id: row.manifest.plugin_id.clone(),
                    plugin_name: row.manifest.name.clone(),
                    receiver_id: r.id.clone(),
                    title: r.title.clone(),
                    command_id: r.command_id.clone(),
                    command_name,
                    icon_url: row.icon_url.clone(),
                    max_bytes: r.max_bytes as usize,
                    disabled_reason: (payload.text.len() > r.max_bytes as usize)
                        .then_some("文字超过此接收者上限"),
                });
            }
        }
        receivers.sort_by(|a, b| {
            (&a.plugin_name, &a.title, &a.plugin_id, &a.receiver_id).cmp(&(
                &b.plugin_name,
                &b.title,
                &b.plugin_id,
                &b.receiver_id,
            ))
        });
        let id = self.next.checked_add(1)?;
        let mut choice = Choice {
            transfer_id: id.to_string(),
            source_epoch: source.epoch().to_string(),
            receivers,
        };
        // Presentation details must not displace receivers from the 64 KiB chooser.
        if !fits(&choice) {
            for row in &mut choice.receivers {
                row.icon_url = None;
            }
            if !fits(&choice) {
                for row in &mut choice.receivers {
                    row.command_name = None;
                }
                if !fits(&choice) {
                    return None;
                }
            }
        }
        self.next = id;
        self.active = Some(Transfer {
            id,
            revision,
            source: source.clone(),
            phase: Phase::Choosing(choice.receivers.clone()),
            payload: Some(payload),
            deadline: None,
        });
        Some(choice)
    }
    /// A cancelled chooser restores focus only to its still-attached source.
    pub(crate) fn cancel_choosing(
        &mut self,
        id: u64,
        revision: u64,
        source: &Source,
        now: Instant,
    ) -> bool {
        let Some(s) = self.live(id, revision, now) else {
            return false;
        };
        if !matches!(s.phase, Phase::Choosing(_)) || !s.source.same(source) {
            return false;
        }
        self.reset();
        true
    }
    pub(super) fn take_translation(
        &mut self,
        id: u64,
        revision: u64,
        source: &Source,
        now: Instant,
    ) -> Option<String> {
        let s = self.live(id, revision, now)?;
        let Phase::Choosing(rows) = &s.phase else {
            return None;
        };
        if !s.source.same(source)
            || !rows.iter().any(|r| {
                r.plugin_id == BUILTIN && r.receiver_id == TRANSLATE && r.disabled_reason.is_none()
            })
        {
            return None;
        }
        let text = s.payload.take()?.text;
        self.reset();
        Some(text)
    }
    pub(crate) fn select(
        &mut self,
        id: u64,
        revision: u64,
        source: &Source,
        plugin: &str,
        receiver: &str,
        now: Instant,
    ) -> Option<Opening> {
        let s = self.live(id, revision, now)?;
        if plugin == BUILTIN || !s.source.same(source) {
            return None;
        }
        let Phase::Choosing(rows) = &s.phase else {
            return None;
        };
        let row = rows
            .iter()
            .find(|r| {
                r.plugin_id == plugin && r.receiver_id == receiver && r.disabled_reason.is_none()
            })?
            .clone();
        let authority = Arc::new(());
        let command = Opening {
            id,
            authority: authority.clone(),
            plugin_id: row.plugin_id.clone(),
            command_id: row.command_id.clone(),
        };
        s.deadline = Some(now.checked_add(Duration::from_secs(30))?);
        s.phase = Phase::Opening(row, authority);
        Some(command)
    }
    pub(super) fn source_current(&mut self, ticket:&Opening, revision:u64, current:impl FnOnce(&Source)->bool) -> bool {
        self.opening_deadline(ticket, revision, Instant::now()).is_some()
            && self.active.as_ref().is_some_and(|s|current(&s.source))
    }
    pub(super) fn current_id(&mut self, id:u64) -> bool {
        self.expire(Instant::now());
        self.active.as_ref().is_some_and(|s|s.id == id)
    }
    pub(super) fn end(&mut self,id:u64) {
        if self.active.as_ref().is_some_and(|s|s.id == id) { self.reset(); }
    }
    pub(super) fn opening_deadline(&mut self, opening:&Opening, revision:u64, now:Instant) -> Option<Instant> {
        let state=self.live(opening.id,revision,now)?;
        if !matches!(&state.phase, Phase::Opening(row,authority) if row.plugin_id==opening.plugin_id && row.command_id==opening.command_id && Arc::ptr_eq(authority,&opening.authority)) {return None;}
        state.deadline
    }
    pub(super) fn abort_opening(&mut self, opening:&Opening) {
        if self.active.as_ref().is_some_and(|s| s.id==opening.id && matches!(&s.phase,Phase::Opening(_,a) if Arc::ptr_eq(a,&opening.authority))) {self.reset();}
    }
    pub(crate) fn attach_target(
        &mut self,
        opening: &Opening,
        revision: u64,
        target: &Document,
        request: &str,
        now: Instant,
    ) -> bool {
        let Some(s) = self.live(opening.id, revision, now) else {
            return false;
        };
        let Phase::Opening(receiver, authority) = &s.phase else {
            return false;
        };
        if !Arc::ptr_eq(authority, &opening.authority)
            || target.plugin != receiver.plugin_id
            || target.command != receiver.command_id
            || request.is_empty()
        {
            return false;
        }
        s.phase = Phase::Delivering {
            receiver: receiver.clone(),
            target: target.clone(),
            request: request.into(),
            ready: false,
            claimed: false,
        };
        true
    }
    pub(super) fn ready_failed(&mut self, revision: u64, caller: &Document, request_id: &str) {
        if self.active.as_ref().is_some_and(|s| s.revision == revision &&
            matches!(&s.phase, Phase::Delivering {target, request, claimed:false, ..} if target.same(caller) && request == request_id)) {
            self.reset();
        }
    }
    pub(super) fn claim_settled(&mut self, revision: u64, caller: &Document, request: &str, now: Instant) -> Option<Delivery> {
        let id = self.active.as_ref()?.id;
        self.target_ready(id, revision, caller, request, now);
        self.claim(id, revision, caller, request, now)
    }
    pub(crate) fn target_ready(
        &mut self,
        id: u64,
        revision: u64,
        caller: &Document,
        request_id: &str,
        now: Instant,
    ) -> bool {
        let Some(s) = self.live(id, revision, now) else {
            return false;
        };
        let Phase::Delivering {
            target,
            request,
            ready,
            ..
        } = &mut s.phase
        else {
            return false;
        };
        if *ready || !target.same(caller) || request != request_id {
            return false;
        }
        *ready = true;
        true
    }
    pub(crate) fn claim(
        &mut self,
        id: u64,
        revision: u64,
        caller: &Document,
        request_id: &str,
        now: Instant,
    ) -> Option<Delivery> {
        let s = self.live(id, revision, now)?;
        let Phase::Delivering {
            receiver,
            target,
            request,
            ready,
            claimed,
        } = &mut s.phase
        else {
            return None;
        };
        if !*ready || *claimed || !target.same(caller) || request != request_id {
            return None;
        }
        *claimed = true;
        let delivery = Delivery {
            version: 1,
            transfer_id: id.to_string(),
            receiver_id: receiver.receiver_id.clone(),
            session_epoch: target.epoch.to_string(),
            payload: s.payload.take()?,
        };
        fits(&delivery).then_some(delivery)
    }
    pub(crate) fn received(
        &mut self,
        id: u64,
        revision: u64,
        caller: &Document,
        request_id: &str,
        accepted: bool,
        now: Instant,
    ) -> Option<Receipt> {
        let Some(s) = self.live(id, revision, now) else {
            return None;
        };
        if !matches!(&s.phase, Phase::Delivering { target, request,claimed:true,.. } if target.same(caller) && request == request_id)
        {
            return None;
        }
        self.reset();
        Some(if accepted {
            Receipt::Accepted
        } else {
            Receipt::Rejected
        })
    }
}

#[cfg(test)]
#[path = "share_macos_tests.rs"]
pub(super) mod tests;
