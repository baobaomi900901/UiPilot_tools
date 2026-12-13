use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{mpsc, Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use serde_json::Value;
use tauri::{
    webview::{NewWindowResponse, WebviewBuilder},
    AppHandle, LogicalPosition, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewUrl,
    WebviewWindow,
};

#[cfg(windows)]
use webview2_com::{
    FocusChangedEventHandler, ProcessFailedEventHandler, WindowCloseRequestedEventHandler,
};

use crate::public_plugins::{
    inert_url, prepare_windows_webview, verify_windows_webview_muted, PanelHostKeyDeclaration,
    PanelHostKeyFocus, PluginInvocationTheme, PublicPluginManagementError, PublicPluginService,
    WebViewGuardOwner,
};

const CONTENT_READY_TIMEOUT: Duration = Duration::from_secs(5);
const CONTENT_ACK_TIMEOUT: Duration = Duration::from_secs(5);
pub(crate) const HOST_INPUT_FOCUS_TIMEOUT: Duration = Duration::from_secs(2);
const INTERNAL_BLUR_GRACE: Duration = Duration::from_millis(250);
const CONTENT_BLUR_RECHECK_DELAY: Duration = Duration::from_millis(50);
const HOST_KEY_QUEUE_CAPACITY: usize = 8;
pub(crate) use crate::public_plugins::panel_keys::HOST_KEY_ACK_TIMEOUT;
const PANEL_FALLBACK_SIZE: f64 = 1.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PanelBounds {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) width: f64,
    pub(crate) height: f64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PanelBoundsError {
    InvalidBounds,
    Stale,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PanelSessionIdentity {
    pub(crate) session_epoch: u64,
    pub(crate) plugin_id: String,
    pub(crate) generation: u64,
    pub(crate) activation_id: u64,
    pub(crate) admission_epoch: u64,
    pub(crate) command_label: String,
    pub(crate) content_label: String,
    pub(crate) host_keys: Vec<PanelHostKeyDeclaration>,
    pub(crate) host_key_focus: PanelHostKeyFocus,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PanelOwner {
    pub(crate) plugin_id: String,
    pub(crate) plugin_generation: u64,
    pub(crate) activation_id: u64,
    pub(crate) admission_epoch: u64,
    pub(crate) command_label: String,
    pub(crate) request_id: String,
    pub(crate) submission_token: String,
    pub(crate) argument: String,
    pub(crate) host_keys: Vec<PanelHostKeyDeclaration>,
    pub(crate) host_key_focus: PanelHostKeyFocus,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PanelPhase {
    AwaitingReady,
    AwaitingAck,
    Acknowledged,
    Ready,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PanelCallError {
    InvalidCaller,
    ExpiredSession,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PendingDispatch {
    pub(crate) request_id: String,
    pub(crate) submission_token: String,
    pub(crate) argument: String,
    pub(crate) theme: PluginInvocationTheme,
    pub(crate) invoked_at: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PanelSettlementError {
    Stale,
    Unavailable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum PanelAdmissionError<E> {
    Stale,
    Unavailable,
    Operation(E),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PanelDeliveryTicket {
    session_epoch: u64,
    request_id: String,
    submission_token: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AppFocusLossTicket {
    session_epoch: Option<u64>,
    focus_revision: u64,
    show_generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AppBlurDecision {
    Confirmed,
    NativeAppFocused,
    Unavailable,
    SessionMismatch,
    ShowGenerationMismatch,
    FocusRevisionMismatch,
    ContentNotVisible,
    MainContentFocused,
    ContentFocused,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct HostInputFocusIdentity {
    pub(crate) session_epoch: u64,
    pub(crate) focus_request_id: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostInputFocusPhase {
    Prepared,
    NativeClaimed,
    AwaitingAck,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct HostInputFocusTicket {
    identity: HostInputFocusIdentity,
    phase: HostInputFocusPhase,
    confirmed_main_focus_revision: Option<u64>,
    deadline: Instant,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HostInputFocusOutcome {
    Focused,
    Noop,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HostInputFocusAdvance {
    Advanced,
    Noop,
    Expired,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum QueueDispatchOutcome {
    Buffered,
    Ready,
}

pub(crate) use crate::public_plugins::panel_keys::{HostKeyEnqueueInput, PluginPanelHostKey};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum HostKeyEnqueueOutcome {
    Enqueued { route_sequence: u64 },
    DroppedQueueFull,
    Noop,
    ProtocolViolation,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HostKeyEnqueueDecision {
    pub(crate) outcome: HostKeyEnqueueOutcome,
    pub(crate) start_pump: bool,
    pub(crate) terminate_session: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostKeyDeliveryPhase {
    Prepared,
    ReadyToDeliver,
    DeliveredAwaitingAck,
    Accomplished,
    Cancelled,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HostKeyDeliveryTicket {
    pub(crate) session_epoch: u64,
    pub(crate) content_label: String,
    pub(crate) route_sequence: u64,
    pub(crate) declaration: PanelHostKeyDeclaration,
    pub(crate) key: PluginPanelHostKey,
    pub(crate) ctrl_key: bool,
    pub(crate) meta_key: bool,
    pub(crate) shift_key: bool,
    pub(crate) alt_key: bool,
    pub(crate) host_key_focus: PanelHostKeyFocus,
}

impl HostKeyDeliveryTicket {
    pub(crate) fn requires_content_focus(&self) -> bool {
        self.host_key_focus == PanelHostKeyFocus::Content
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HostKeyPasteTicket {
    content_token: Option<String>,
    pub(crate) session_epoch: u64,
    pub(crate) content_label: String,
    pub(crate) route_sequence: u64,
}

#[derive(Clone, Debug)]
struct HostKeyInFlight {
    ticket: HostKeyDeliveryTicket,
    phase: HostKeyDeliveryPhase,
    ack_deadline: Option<Instant>,
    paste_reserved: bool,
    paste_consumed: bool,
}

#[derive(Clone, Debug)]
struct HostKeyRouteState {
    next_route_sequence: u64,
    next_expected_client_sequence: u64,
    receiver_armed: bool,
    native_focus_blur_expected: bool,
    queue: VecDeque<HostKeyDeliveryTicket>,
    in_flight: Option<HostKeyInFlight>,
    pump_running: bool,
}

impl Default for HostKeyRouteState {
    fn default() -> Self {
        Self {
            next_route_sequence: 1,
            next_expected_client_sequence: 1,
            receiver_armed: false,
            native_focus_blur_expected: false,
            queue: VecDeque::new(),
            in_flight: None,
            pump_running: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HostKeyAckOutcome {
    Pending,
    Acknowledged,
    TimedOut,
    Stale,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PanelHideTicketIdentity {
    pub(crate) session_epoch: u64,
    pub(crate) hide_ticket_id: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PanelHideTicketPhase {
    Admitted,
    Observed,
    Committed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PanelHideTicket {
    identity: PanelHideTicketIdentity,
    phase: PanelHideTicketPhase,
}

struct LiveSession {
    images: Option<Arc<crate::panel_image::PanelImages>>,
    delivered_image_revision: Option<String>,
    speech_lease: crate::panel_effects::EffectLease,
    identity: PanelSessionIdentity,
    show_generation: u64,
    phase: PanelPhase,
    current_request_id: String,
    current_submission_token: String,
    pending: Option<PendingDispatch>,
    ready_notification: Option<PanelDeliveryTicket>,
    content_enter: Option<content_enter::Grant>,
    content_focused: bool,
    actions_focus_blur_expected: bool,
    content_visible: bool,
    host_key_route: HostKeyRouteState,
    runtime_request: Option<crate::public_plugins::PanelActionRegistration>,
}

mod content_enter;
mod image_session;
mod sharing;
pub(crate) use image_session::deliver_image_change;

fn invalidate_session_locked(core: &mut ControllerCore) -> Option<LiveSession> {
    let mut session = core.session.take()?;
    if let Some(share) = core.share.as_mut() {
        match share.view.phase {
            crate::plugin_share::Phase::Opening if share.source == session.identity => {},
            crate::plugin_share::Phase::Opening if share.target.as_ref() == Some(&session.identity) => share.fail(),
            crate::plugin_share::Phase::Error => {},
            crate::plugin_share::Phase::Delivering => share.fail(),
            _ => { core.share = None; },
        }
    }
    session.images.take();
    session.speech_lease.revoke();
    session.runtime_request.take();
    Some(session)
}

#[derive(Default)]
struct ControllerCore {
    next_epoch: u64,
    next_share: u64,
    share: Option<crate::plugin_share::Session>,
    next_focus_request_id: u64,
    next_hide_ticket_id: u64,
    session: Option<LiveSession>,
    hide_ticket: Option<PanelHideTicket>,
    host_input_focus: Option<HostInputFocusTicket>,
    host_input_focus_settlements: BTreeMap<u64, HostInputFocusOutcome>,
    native_host_input_focus_claims: BTreeSet<u64>,
    focus_revision: u64,
    show_generation: u64,
    main_content_focused: bool,
    internal_blur_until: Option<Instant>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PanelFocusTraceState {
    show_generation: u64,
    focus_revision: u64,
    session_epoch: Option<u64>,
    session_show_generation: Option<u64>,
    main_content_focused: bool,
    content_focused: bool,
    content_visible: bool,
}

#[derive(Default)]
pub(crate) struct PluginPanelController {
    core: Mutex<ControllerCore>,
    changed: Condvar,
}

pub(crate) use crate::public_plugins::PluginPanelUpdate;

pub(crate) const PUBLIC_PANEL_BOOTSTRAP_TEMPLATE: &str = r#"
(() => {
  'use strict';
  __PANEL_JSON__
  __PANEL_IMAGE_BRIDGE__
  __CONTEXT_ACTIONS_UI__
  const runtimeActions = __RUNTIME_ACTIONS__;
  const imagesEnabled = __IMAGES_ENABLED__;
  let handler = null;
  let updateRegistered = false;
  let readyReceiver = null;
  let readyUpdate = null;
  let readyGeneration = 0;
  let documentActive = true;
  let hostKeyHandler = null;
  let hostKeyRegistrationViolation = false;
  let invoke = null;
  let readySent = false;
  let storageSession = null;
  let clipboardHistorySession = null;
  let liveSessionEpoch = '__SESSION_EPOCH__';
  const imageBridge = createPanelImageBridge({ enabled: imagesEnabled, epoch: () => liveSessionEpoch,
    active: () => documentActive, registered: () => updateRegistered,
    invoke: (...args) => invoke(...args), json: panelJson });
  window.addEventListener?.('uipilot-plugin-panel-image-changed', event => imageBridge.receive(event.detail));
  let shareSource = null, shareReceiver = null;
  const shareSnapshot = () => {
    if (!shareSource || !documentActive || !readyUpdate?.notified) return null;
    const started = Date.now();
    try {
      const value = shareSource();
      if (Date.now() - started > 2000 || !value || typeof value.then === 'function' ||
          value.type !== 'text/plain' || typeof value.text !== 'string' || !value.text.trim() ||
          value.text.includes('\0') || /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(value.text) ||
          new TextEncoder().encode(value.text).length > 16384) return null;
      return { type: 'text/plain', text: value.text };
    } catch (_) { return null; }
  };
  const shareAction = () => {
    if (!shareSource) return null;
    const available = shareSnapshot();
    return { id: 'host-share', title: '分享', icon: 'arrow',
      ...(available ? {} : { disabledReason: '没有可分享的有效文字（最多 16 KiB）' }),
      run: async () => {
        const payload = shareSnapshot();
        if (!payload || !invoke) return;
        await invoke('plugin_share_begin', { sessionEpoch: liveSessionEpoch, payload });
      } };
  };
  const receiveShare = async current => {
    if (!documentActive || readyUpdate !== current || current.generation !== readyGeneration) return;
    const args = { sessionEpoch: current.sessionEpoch, requestId: current.requestId };
    const event = await invoke('plugin_share_claim', args);
    if (!event || !documentActive || readyUpdate !== current || current.generation !== readyGeneration) return;
    // Claim precedes return on the host; mark locally before invoking untrusted plugin code.
    let accepted = false;
    try {
      const result = shareReceiver?.(deepFreeze(event));
      accepted = !!result && typeof result.then !== 'function' && Object.keys(result).length === 1 && result.accepted === true;
      if (result && typeof result.then === 'function') Promise.resolve(result).catch(() => {});
    } catch (_) {}
    if (documentActive && readyUpdate === current) await invoke('plugin_share_received', { ...args, transferId: event.transferId, accepted });
  };
  const contextActions = installPanelContextActions({ document, window, createMenu: createContextActionsMenu, getShare: shareAction,
    getEpoch: () => liveSessionEpoch, invoke: (...args) => invoke(...args) });
  const deepFreeze = (value, seen = new WeakSet()) => {
    if ((typeof value !== 'object' && typeof value !== 'function') || value === null || seen.has(value)) return value;
    seen.add(value);
    for (const key of Reflect.ownKeys(value)) deepFreeze(value[key], seen);
    return Object.freeze(value);
  };
  const compareU64Decimal = (left, right) => left.length === right.length
    ? left.localeCompare(right)
    : left.length < right.length ? -1 : 1;
  const canonicalU64 = (value) => typeof value === 'string'
    && /^(0|[1-9][0-9]*)$/.test(value);
  const namedError = (name) => {
    const error = new Error(name);
    error.name = name;
    return error;
  };
  const mapClipboardHistoryError = (error) => {
    const raw = error && typeof error === 'object'
      ? error.code || error.name || error.message
      : undefined;
    if (raw === 'PermissionDenied' || raw === 'permissionDenied') return namedError('PermissionDenied');
    if (raw === 'ExpiredPanelSession' || raw === 'ExpiredWindowSessionError') return namedError('ExpiredPanelSession');
    if (raw === 'RecordNotFound') return namedError('RecordNotFound');
    if (raw === 'RecordUnavailable') return namedError('RecordUnavailable');
    if (raw === 'PasteTargetUnavailable') return namedError('PasteTargetUnavailable');
    if (raw === 'ClipboardWriteFailed') return namedError('ClipboardWriteFailed');
    if (raw === 'InvalidQuery') return namedError('InvalidQuery');
    return error;
  };
  const assertPlainObject = (value, message) => {
    if (!value || typeof value !== 'object' || Array.isArray(value)) throw new TypeError(message);
    return value;
  };
  const normalizeClipboardHistoryEntry = (entry) => {
    const value = assertPlainObject(entry, 'invalid clipboard history entry');
    if (typeof value.id !== 'string' || typeof value.capturedAt !== 'string') {
      throw new TypeError('invalid clipboard history entry');
    }
    if (value.kind === 'text') {
      if (Object.keys(value).sort().join(',') !== 'capturedAt,id,kind,textPreview' || typeof value.textPreview !== 'string') {
        throw new TypeError('invalid clipboard history text entry');
      }
      return deepFreeze({ id: value.id, kind: 'text', capturedAt: value.capturedAt, textPreview: value.textPreview });
    }
    if (value.kind === 'image') {
      const validSize = Number.isSafeInteger(value.width) && value.width > 0
        && Number.isSafeInteger(value.height) && value.height > 0;
      if (
        Object.keys(value).sort().join(',') !== 'capturedAt,height,id,kind,previewDataUrl,width' ||
        typeof value.previewDataUrl !== 'string' ||
        !value.previewDataUrl.startsWith('data:image/png;base64,') ||
        !validSize
      ) {
        throw new TypeError('invalid clipboard history image entry');
      }
      return deepFreeze({
        id: value.id,
        kind: 'image',
        capturedAt: value.capturedAt,
        previewDataUrl: value.previewDataUrl,
        width: value.width,
        height: value.height,
      });
    }
    if (value.kind === 'files') {
      const validCount = Number.isSafeInteger(value.fileCount) && value.fileCount >= 0;
      if (
        Object.keys(value).sort().join(',') !== 'available,capturedAt,fileCount,firstFileName,id,kind' ||
        typeof value.firstFileName !== 'string' ||
        typeof value.available !== 'boolean' ||
        !validCount
      ) {
        throw new TypeError('invalid clipboard history files entry');
      }
      return deepFreeze({
        id: value.id,
        kind: 'files',
        capturedAt: value.capturedAt,
        firstFileName: value.firstFileName,
        fileCount: value.fileCount,
        available: value.available,
      });
    }
    throw new TypeError('invalid clipboard history entry kind');
  };
  const normalizeClipboardHistorySnapshot = (snapshot) => {
    const value = assertPlainObject(snapshot, 'invalid clipboard history snapshot');
    if (Object.keys(value).sort().join(',') !== 'entries,revision' || !canonicalU64(value.revision) || !Array.isArray(value.entries)) {
      throw new TypeError('invalid clipboard history snapshot');
    }
    return deepFreeze({
      revision: value.revision,
      entries: value.entries.map(normalizeClipboardHistoryEntry),
    });
  };
  const normalizeClipboardHistoryPasteOutcome = (outcome) => {
    const value = assertPlainObject(outcome, 'invalid clipboard history paste outcome');
    if (Object.keys(value).sort().join(',') !== 'outcome' || value.outcome !== 'admitted') {
      throw new TypeError('invalid clipboard history paste outcome');
    }
    return deepFreeze({ outcome: 'admitted' });
  };
  const normalizeClipboardHistoryCopyOutcome = (outcome) => {
    const value = assertPlainObject(outcome, 'invalid clipboard history copy outcome');
    if (Object.keys(value).sort().join(',') !== 'outcome' || value.outcome !== 'copied') {
      throw new TypeError('invalid clipboard history copy outcome');
    }
    return deepFreeze({ outcome: 'copied' });
  };
  __PANEL_EFFECTS__
  panelEffects.reset(liveSessionEpoch);
  const hostKeys = deepFreeze(__HOST_KEYS__);
  const expiredStorage = deepFreeze({
    get: async () => { throw new Error('ExpiredWindowSessionError'); },
    set: async () => { throw new Error('ExpiredWindowSessionError'); },
    remove: async () => { throw new Error('ExpiredWindowSessionError'); },
  });
  const expiredClipboardHistory = deepFreeze({
    list: async () => { throw namedError('ExpiredPanelSession'); },
    onChanged: () => { throw namedError('ExpiredPanelSession'); },
    paste: async () => { throw namedError('ExpiredPanelSession'); },
    pasteSelected: async () => { throw namedError('ExpiredPanelSession'); },
    copy: async () => { throw namedError('ExpiredPanelSession'); },
    remove: async () => { throw namedError('ExpiredPanelSession'); },
    clear: async () => { throw namedError('ExpiredPanelSession'); },
  });
  const createStorageSession = (sessionEpoch) => {
    const session = { sessionEpoch, active: true };
    const call = async (command, args = {}) => {
      if (!session.active || storageSession !== session || !invoke) throw new Error('ExpiredWindowSessionError');
      return invoke(command, { sessionEpoch, ...args });
    };
    session.storage = deepFreeze({
      async get(key) { return call('plugin_panel_storage_get', { key }); },
      async set(key, value) { await call('plugin_panel_storage_set', { key, value: deepFreeze(value) }); },
      async remove(key) { await call('plugin_panel_storage_remove', { key }); },
    });
    return session;
  };
  let nextContentPaste = 0;
  const createClipboardHistorySession = (sessionEpoch) => {
    const session = {
      sessionEpoch,
      active: true,
      snapshot: null,
      handler: null,
      lastDeliveredRevision: null,
      readToken: 0,
      refreshInFlight: false,
      refreshDirty: false,
      pollTimer: null,
    };
    const close = () => {
      session.active = false;
      session.handler = null;
      if (session.pollTimer !== null) {
        clearInterval(session.pollTimer);
        session.pollTimer = null;
      }
    };
    const call = async (command, args = {}) => {
      if (!session.active || clipboardHistorySession !== session || !invoke) throw namedError('ExpiredPanelSession');
      try {
        const result = await invoke(command, { sessionEpoch, ...args });
        if (!session.active || clipboardHistorySession !== session) throw namedError('ExpiredPanelSession');
        return result;
      } catch (error) {
        throw mapClipboardHistoryError(error);
      }
    };
    const acceptSnapshot = (snapshot, forceNewest) => {
      if (!session.active || clipboardHistorySession !== session) throw namedError('ExpiredPanelSession');
      const next = normalizeClipboardHistorySnapshot(snapshot);
      const current = session.snapshot;
      if (forceNewest || !current || compareU64Decimal(next.revision, current.revision) > 0) {
        session.snapshot = next;
      }
      return session.snapshot || next;
    };
    const deliverSnapshot = (snapshot, force) => {
      if (!session.handler) return;
      const shouldDeliver = force || !session.lastDeliveredRevision
        || compareU64Decimal(snapshot.revision, session.lastDeliveredRevision) > 0;
      if (!shouldDeliver) return;
      session.lastDeliveredRevision = snapshot.revision;
      try {
        const result = session.handler(snapshot);
        if (result && typeof result.then === 'function') result.catch(() => undefined);
      } catch (_) {}
    };
    const readLatest = async () => {
      return acceptSnapshot(await call('plugin_panel_clipboard_history_list'), false);
    };
    const refresh = async (force = false) => {
      if (!session.active || clipboardHistorySession !== session) return;
      if (session.refreshInFlight) {
        session.refreshDirty = true;
        return;
      }
      session.refreshInFlight = true;
      try {
        deliverSnapshot(await readLatest(), force);
      } catch (error) {
        if (error && error.name === 'ExpiredPanelSession') close();
      } finally {
        session.refreshInFlight = false;
        if (session.refreshDirty) {
          session.refreshDirty = false;
          void refresh(false);
        }
      }
    };
    session.close = close;
    session.facade = deepFreeze({
      async list(input) {
        if (input !== undefined) {
          const value = assertPlainObject(input, 'invalid clipboard history query');
          if (Object.keys(value).some(key => key !== 'query') ||
            (value.query !== undefined && typeof value.query !== 'string')) {
            throw new TypeError('invalid clipboard history query');
          }
          if (value.query !== undefined && Array.from(value.query).length > 512) throw namedError('InvalidQuery');
          if (value.query !== undefined) {
            // Queries may share a revision but have different results. Never let
            // them replace the unfiltered snapshot used by onChanged polling.
            return normalizeClipboardHistorySnapshot(await call('plugin_panel_clipboard_history_list', { query: value.query }));
          }
        }
        const token = ++session.readToken;
        const snapshot = normalizeClipboardHistorySnapshot(await call('plugin_panel_clipboard_history_list'));
        const current = session.snapshot;
        if (token === session.readToken || !current || compareU64Decimal(snapshot.revision, current.revision) > 0) {
          session.snapshot = snapshot;
        }
        return session.snapshot || snapshot;
      },
      onChanged(next) {
        if (session.handler || typeof next !== 'function') throw new TypeError('one clipboardHistory.onChanged handler required');
        session.handler = next;
        queueMicrotask(() => { void refresh(true); });
        session.pollTimer = setInterval(() => { void refresh(false); }, 500);
        return () => {
          if (!session.active || session.handler !== next) return;
          session.handler = null;
          if (session.pollTimer !== null) {
            clearInterval(session.pollTimer);
            session.pollTimer = null;
          }
        };
      },
      async pasteSelected(input) {
        const value = assertPlainObject(input, 'invalid clipboard history paste input');
        if (Object.keys(value).join(',') !== 'id' || typeof value.id !== 'string' || !value.id || value.id.length > 256) {
          throw new TypeError('invalid clipboard history paste input');
        }
        if (!session.active || clipboardHistorySession !== session) throw namedError('ExpiredPanelSession');
        const id = value.id, request = ++nextContentPaste;
        const token = await new Promise((resolve, reject) => {
          const close = () => {
            clearTimeout(timer);
            window.removeEventListener('uipilot-history-content-paste-granted', granted);
          };
          const granted = event => {
            const response = event.detail;
            if (!Array.isArray(response) || response[0] !== sessionEpoch || response[1] !== request ||
                typeof response[2] !== 'string' || !/^[0-9a-f]{32}$/.test(response[2])) return;
            close(); resolve(response[2]);
          };
          const rejectExpired = () => { close(); reject(namedError('ExpiredPanelSession')); };
          const timer = setTimeout(rejectExpired, 500);
          window.addEventListener('uipilot-history-content-paste-granted', granted);
          const accepted = !window.dispatchEvent(new CustomEvent('uipilot-history-content-paste-request', {
            detail: JSON.stringify({id,call:request}), cancelable:true
          }));
          if (!accepted) rejectExpired();
        });
        return normalizeClipboardHistoryPasteOutcome(await call('plugin_panel_clipboard_history_paste', {
          id, routeSequence: 'content-' + token
        }));
      },
      async paste(input) {
        const value = assertPlainObject(input, 'invalid clipboard history paste input');
        if (
          Object.keys(value).sort().join(',') !== 'id,routeSequence' ||
          typeof value.id !== 'string' ||
          !canonicalU64(value.routeSequence) ||
          value.routeSequence === '0'
        ) {
          throw new TypeError('invalid clipboard history paste input');
        }
        return normalizeClipboardHistoryPasteOutcome(await call('plugin_panel_clipboard_history_paste', {
          id: value.id,
          routeSequence: value.routeSequence,
        }));
      },
      async copy(input) {
        const value = assertPlainObject(input, 'invalid clipboard history copy input');
        if (Object.keys(value).sort().join(',') !== 'id' || typeof value.id !== 'string' || !value.id) {
          throw new TypeError('invalid clipboard history copy input');
        }
        return normalizeClipboardHistoryCopyOutcome(await call('plugin_panel_clipboard_history_copy', { id: value.id }));
      },
      async remove(input) {
        const value = assertPlainObject(input, 'invalid clipboard history remove input');
        if (Object.keys(value).sort().join(',') !== 'id' || typeof value.id !== 'string') {
          throw new TypeError('invalid clipboard history remove input');
        }
        await call('plugin_panel_clipboard_history_remove', { id: value.id });
        await refresh(true);
      },
      async clear() {
        await call('plugin_panel_clipboard_history_clear');
        await refresh(true);
      },
    });
    return session;
  };
  storageSession = createStorageSession(liveSessionEpoch);
  clipboardHistorySession = createClipboardHistorySession(liveSessionEpoch);
  const sendReady = async () => {
    if (!invoke || !handler || readySent || (hostKeys.length > 0 && !hostKeyHandler)) return;
    readySent = true;
    await invoke('plugin_panel_content_ready', {
      sessionEpoch: '__SESSION_EPOCH__',
      hostKeyReceiverRegistered: hostKeyHandler !== null,
      hostKeyRegistrationViolation,
    });
  };
  const requestPanelHide = () => {
    if (!invoke) return Promise.reject(new Error('ExpiredWindowSessionError'));
    const sessionEpoch = liveSessionEpoch;
    return invoke('plugin_panel_request_hide_admit', { sessionEpoch }).then((result) => {
      if (result?.outcome === 'noop') return;
      if (
        result?.outcome !== 'admitted' || typeof result.hideTicketId !== 'string' ||
        !/^[1-9][0-9]*$/.test(result.hideTicketId)
      ) throw new Error('windowFailed');
      return new Promise((resolve) => {
        resolve();
        void invoke('plugin_panel_request_hide_admit_observed', {
          sessionEpoch,
          hideTicketId: result.hideTicketId,
        }).catch(() => undefined);
        setTimeout(() => {
          void invoke('plugin_panel_request_hide_commit', {
            sessionEpoch,
            hideTicketId: result.hideTicketId,
          }).catch(() => undefined);
        }, 0);
      });
    });
  };
  let statusSequence = 0n;
  const apiShape = {
    share: {
      onSource(next) {
        if (shareSource || typeof next !== 'function') throw new TypeError('one source provider required');
        shareSource = next;
        return () => { if (shareSource === next) shareSource = null; };
      },
      onReceive(next) {
        if (shareReceiver || typeof next !== 'function') throw new TypeError('one share receiver required');
        shareReceiver = next;
        return () => { if (shareReceiver === next) shareReceiver = null; };
      },
    },
    onActions(next) { return contextActions.register(next); },
    get setStatus() {
      const epoch = liveSessionEpoch;
      return async (input) => {
        if (!invoke || epoch !== liveSessionEpoch) throw new Error('ExpiredPanelSession');
        const value = assertPlainObject(input, 'invalid panel status');
        const tone = value.tone ?? 'info';
        if (Object.keys(value).some(key => key !== 'message' && key !== 'tone') ||
            typeof value.message !== 'string' || [...value.message].length > 512 ||
            value.message.includes('\u0000') || !['info', 'success', 'error'].includes(tone)) {
          throw new TypeError('invalid panel status');
        }
        if (statusSequence >= 18446744073709551615n) throw new Error('ExpiredPanelSession');
        await invoke('plugin_panel_set_status', {
          sessionEpoch: epoch, sequence: String(++statusSequence),
          status: { message: value.message, tone },
        });
      };
    },
    onReady(next) {
      if (updateRegistered || readyReceiver || typeof next !== 'function') throw new TypeError('register one onReady handler before onUpdate');
      const receiver = { handler: next };
      readyReceiver = receiver;
      return () => { if (readyReceiver === receiver) readyReceiver = null; };
    },
    onUpdate(next) {
      updateRegistered = true;
      if (handler || typeof next !== 'function') throw new TypeError('one onUpdate handler required');
      handler = next;
      void sendReady();
      return () => { if (handler === next) handler = null; };
    },
    onHostKey(next) {
      if (hostKeyHandler || typeof next !== 'function') throw new TypeError('one onHostKey handler required');
      if (hostKeys.length === 0) {
        hostKeyRegistrationViolation = true;
        void sendReady();
        throw new TypeError('onHostKey requires panel.hostKeys');
      }
      hostKeyHandler = next;
      void sendReady();
      return () => {
        if (hostKeyHandler !== next) return;
        hostKeyHandler = null;
        void api.requestHide();
      };
    },
    async focusHostInput() {
      if (!invoke) throw new Error('ExpiredWindowSessionError');
      await invoke('plugin_panel_focus_host_input', { sessionEpoch: '__SESSION_EPOCH__' });
    },
    requestHide() { return requestPanelHide(); },
    get storage() { return storageSession ? storageSession.storage : expiredStorage; },
    get clipboardHistory() { return clipboardHistorySession ? clipboardHistorySession.facade : expiredClipboardHistory; },
  };
  if (__CLIPBOARD_ENABLED__) Object.defineProperty(apiShape, 'clipboard', { enumerable: true, get: panelEffects.clipboard });
  if (__SPEECH_ENABLED__) Object.defineProperty(apiShape, 'speech', { enumerable: true, get: panelEffects.speech });
  if (imagesEnabled) {
    apiShape.onImageChanged = next => imageBridge.register(next);
    Object.defineProperty(apiShape, 'clearImage', { enumerable: true, get: () => imageBridge.clear() });
  }
  if (runtimeActions) {
    let pending = false;
    const makeRequest = (epoch) => async function(input) {
      if (!documentActive || epoch !== liveSessionEpoch || !invoke) throw panelJson.error('ExpiredPanelSession');
      let request;
      try {
        if (arguments.length !== 1) throw new Error();
        request = panelJson.snapshot(input, ['action', 'payload'], true, imagesEnabled ? ['imageId'] : []);
        if (!panelJson.validAction(request.action)) throw panelJson.error('InvalidPanelRequestError');
        if (request.imageId !== undefined && !panelJson.validImageId(request.imageId)) {
          throw panelJson.error('InvalidPanelRequestError');
        }
      } catch (_) { throw panelJson.error('InvalidPanelRequestError'); }
      if (pending) throw panelJson.error('PanelRequestBusyError');
      pending = true;
      try {
        const data = await invoke('plugin_panel_request', { sessionEpoch: epoch, request });
        if (!documentActive || epoch !== liveSessionEpoch) throw panelJson.error('ExpiredPanelSession');
        return panelJson.reply(data);
      } catch (error) {
        if (!documentActive || epoch !== liveSessionEpoch) throw panelJson.error('ExpiredPanelSession');
        throw panelJson.error(panelJson.errorName(error));
      } finally { pending = false; }
    };
    Object.defineProperty(apiShape, 'request', { enumerable: true, get() { return makeRequest(liveSessionEpoch); } });
  }
  const api = deepFreeze(apiShape);
  Object.defineProperty(window, 'uipilotPluginPanel', { value: api, configurable: false });
  Object.defineProperty(window, '__UIPILOT_PLUGIN_PANEL_PREPARE__', {
    configurable: false,
    value: ({ sessionEpoch }) => {
      contextActions.reset();
      if (typeof sessionEpoch !== 'string' || !/^(0|[1-9][0-9]*)$/.test(sessionEpoch) || sessionEpoch === '0') {
        throw new TypeError('invalid session epoch');
      }
      if (storageSession && storageSession.sessionEpoch !== sessionEpoch) storageSession.active = false;
      if (clipboardHistorySession && clipboardHistorySession.sessionEpoch !== sessionEpoch) clipboardHistorySession.close();
      readyGeneration++;
      readyUpdate = null;
      imageBridge.prepare(sessionEpoch);
      liveSessionEpoch = sessionEpoch;
      panelEffects.reset(sessionEpoch);
      if (!storageSession || storageSession.sessionEpoch !== sessionEpoch) {
        storageSession = createStorageSession(sessionEpoch);
      }
      if (!clipboardHistorySession || clipboardHistorySession.sessionEpoch !== sessionEpoch) {
        clipboardHistorySession = createClipboardHistorySession(sessionEpoch);
      }
    },
  });
  Object.defineProperty(window, '__UIPILOT_PLUGIN_PANEL_UPDATE__', {
    configurable: false,
    value: async (update) => {
      contextActions.reset();
      if (!handler || !invoke) throw new Error('content not ready');
      readyUpdate = { sessionEpoch: update.sessionEpoch, requestId: update.requestId, generation: ++readyGeneration, notified: false };
      const root = document.documentElement;
      const dark = update.theme === 'dark';
      const tokens = dark
        ? ['#07080a','#0d0d0d','#f4f4f6','#9c9c9d','#242728','#ffffff','#ff6161']
        : ['#f7f7f8','#ffffff','#171719','#6f6f74','#d9d9dc','#18191a','#c62828'];
      const names = ['background','surface','text','text-muted','border','accent','danger'];
      names.forEach((name, index) => root.style.setProperty(`--uipilot-color-${name}`, tokens[index]));
      root.style.setProperty('--uipilot-font-family', "Inter, 'Microsoft YaHei UI', system-ui, sans-serif");
      await handler(deepFreeze(update));
      await invoke('plugin_panel_content_ack', {
        requestId: update.requestId,
        sessionEpoch: update.sessionEpoch,
      });
    },
  });
  Object.defineProperty(window, '__UIPILOT_PLUGIN_PANEL_READY__', {
    configurable: false,
    value: (notice) => {
      const current = readyUpdate;
      if (!documentActive || !current || !notice || current.notified ||
          notice.sessionEpoch !== liveSessionEpoch || notice.sessionEpoch !== current.sessionEpoch ||
          notice.requestId !== current.requestId) return;
      current.notified = true;
      const receiver = readyReceiver;
      const event = deepFreeze({ sessionEpoch: current.sessionEpoch, requestId: current.requestId });
      queueMicrotask(async () => {
        if (!documentActive || readyUpdate !== current || current.generation !== readyGeneration || readyReceiver !== receiver) return;
        try {
          if (receiver) await receiver.handler(event);
          await receiveShare(current);
        } catch (_) {
          // Target initialization errors stay target-owned; a failed receive ends delivery.
          if (documentActive && readyUpdate === current) {
            void invoke('plugin_share_ready_failed', { sessionEpoch: current.sessionEpoch, requestId: current.requestId }).catch(() => {});
          }
        }
      });
      imageBridge.markReady();
    },
  });
  window.addEventListener?.('pagehide', () => {
    documentActive = false;
    readyGeneration++;
    readyUpdate = null;
    readyReceiver = null;
    shareSource = null; shareReceiver = null;
    imageBridge.close();
  });
  Object.defineProperty(window, '__UIPILOT_PLUGIN_PANEL_HOST_KEY__', {
    configurable: false,
    value: async (event) => {
      if (!hostKeyHandler || !invoke) throw new Error('Host-key receiver unavailable');
      try {
        await hostKeyHandler(deepFreeze(event));
      } finally {
        await invoke('plugin_panel_host_key_ack', {
          sessionEpoch: event.sessionEpoch,
          routeSequence: event.routeSequence,
        });
      }
    },
  });
  document.addEventListener('keydown', (event) => {
    if (contextActions.handleKey(event)) return;
    if (
      event.key.toLowerCase() === 'f' && event.ctrlKey !== event.metaKey &&
      !event.shiftKey && !event.altKey
    ) event.preventDefault();
    const isComposing = event.isComposing;
    const hadOpenDialog = document.querySelector('dialog[open]') !== null;
    const keyIsEscape = event.key === 'Escape';
    queueMicrotask(() => {
      if (keyIsEscape && !isComposing && !hadOpenDialog && !event.defaultPrevented) {
        void requestPanelHide();
      }
    });
  }, { capture: true });
  const wait = () => {
    const internals = window.__TAURI_INTERNALS__;
    if (!internals) return setTimeout(wait, 0);
    invoke = internals.invoke.bind(internals);
    Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
    void sendReady();
  };
  wait();
})();
"#;

#[cfg(test)]
fn panel_bootstrap(session_epoch: u64, host_keys: &[PanelHostKeyDeclaration]) -> String {
    panel_bootstrap_with_actions(session_epoch, host_keys, false)
}
#[cfg(test)]
fn panel_bootstrap_with_actions(
    session_epoch: u64,
    host_keys: &[PanelHostKeyDeclaration],
    actions: bool,
) -> String {
    panel_bootstrap_with_effects(session_epoch, host_keys, actions, false, false, false)
}
fn panel_bootstrap_with_effects(
    session_epoch: u64,
    host_keys: &[PanelHostKeyDeclaration],
    actions: bool,
    clipboard: bool,
    speech: bool,
    images: bool,
) -> String {
    PUBLIC_PANEL_BOOTSTRAP_TEMPLATE
        .replace("__PANEL_IMAGE_BRIDGE__", include_str!("panel_image_bridge.js"))
        .replace("__IMAGES_ENABLED__", if images { "true" } else { "false" })
        .replace("__PANEL_EFFECTS__", include_str!("panel_effects.js"))
        .replace("__CLIPBOARD_ENABLED__", if clipboard { "true" } else { "false" })
        .replace("__SPEECH_ENABLED__", if speech { "true" } else { "false" })
        .replace("__CONTEXT_ACTIONS_UI__", &format!("{}\n{}",
            include_str!("../../src/context-actions-ui.js").replace("export function", "function"),
            include_str!("../../src/panel-context-actions.js").replace("export function", "function")))
        .replace(
            "__PANEL_JSON__",
            crate::public_plugins::panel_action::JSON_BOOTSTRAP,
        )
        .replace(
            "__RUNTIME_ACTIONS__",
            if actions { "true" } else { "false" },
        )
        .replace("__SESSION_EPOCH__", &session_epoch.to_string())
        .replace(
            "__HOST_KEYS__",
            &serde_json::to_string(host_keys).expect("Host-key declarations serialize"),
        )
}

fn label_component(plugin_id: &str) -> Option<String> {
    let encoded = plugin_id
        .as_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    (!encoded.is_empty()).then_some(encoded)
}

fn decode_label_component(value: &str) -> Option<String> {
    if value.is_empty() || !value.len().is_multiple_of(2) {
        return None;
    }
    let bytes = (0..value.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&value[index..index + 2], 16).ok())
        .collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

pub(crate) fn plugin_panel_content_label(plugin_id: &str, session_epoch: u64) -> Option<String> {
    if session_epoch == 0 {
        return None;
    }
    label_component(plugin_id)
        .map(|value| format!("plugin-panel-content-{value}-s{session_epoch:016x}"))
}

pub(crate) fn plugin_id_from_panel_content_label(label: &str) -> Option<String> {
    let encoded = label.strip_prefix("plugin-panel-content-")?;
    let (plugin_id, session) = encoded.rsplit_once("-s")?;
    if session.len() != 16 || u64::from_str_radix(session, 16).ok()? == 0 {
        return None;
    }
    decode_label_component(plugin_id)
}

fn disarm_host_key_route(route: &mut HostKeyRouteState) {
    route.receiver_armed = false;
    route.native_focus_blur_expected = false;
    route.queue.clear();
    route.pump_running = false;
    if let Some(in_flight) = route.in_flight.as_mut() {
        in_flight.phase = HostKeyDeliveryPhase::Cancelled;
    }
}

fn finish_host_key_ack_locked(
    core: &mut ControllerCore,
    ticket: &HostKeyDeliveryTicket,
    now: Instant,
    changed: &Condvar,
) -> HostKeyAckOutcome {
    let Some(session) = core
        .session
        .as_mut()
        .filter(|session| session.identity.session_epoch == ticket.session_epoch)
    else {
        return HostKeyAckOutcome::Stale;
    };
    let Some(in_flight) = session.host_key_route.in_flight.as_ref() else {
        return HostKeyAckOutcome::Stale;
    };
    if in_flight.ticket != *ticket {
        return HostKeyAckOutcome::Stale;
    }
    if in_flight.phase == HostKeyDeliveryPhase::Accomplished {
        session.host_key_route.native_focus_blur_expected = false;
        session.host_key_route.in_flight = None;
        changed.notify_all();
        return HostKeyAckOutcome::Acknowledged;
    }
    if in_flight.phase != HostKeyDeliveryPhase::DeliveredAwaitingAck {
        return HostKeyAckOutcome::Stale;
    }
    let Some(deadline) = in_flight.ack_deadline else {
        return HostKeyAckOutcome::Stale;
    };
    if now < deadline {
        return HostKeyAckOutcome::Pending;
    }
    if let Some(in_flight) = session.host_key_route.in_flight.as_mut() {
        in_flight.phase = HostKeyDeliveryPhase::Cancelled;
    }
    disarm_host_key_route(&mut session.host_key_route);
    changed.notify_all();
    HostKeyAckOutcome::TimedOut
}

impl PluginPanelController {
    pub(crate) fn host_shown(&self) -> Option<u64> {
        let mut core = self.core.lock().ok()?;
        core.share = None;
        let show_generation = core.show_generation.checked_add(1)?;
        let focus_revision = core.focus_revision.checked_add(1)?;
        core.show_generation = show_generation;
        core.focus_revision = focus_revision;
        core.main_content_focused = false;
        core.internal_blur_until = None;
        core.hide_ticket = None;
        core.host_input_focus = None;
        self.changed.notify_all();
        Some(show_generation)
    }

    pub(crate) fn blocks_replacement(&self, id: &str) -> bool {
        self.core.lock().map_or(true, |core| {
            core.session.as_ref().is_some_and(|session| session.identity.plugin_id == id)
        })
    }

    pub(crate) fn live_identity(&self) -> Option<PanelSessionIdentity> {
        self.core
            .lock()
            .ok()?
            .session
            .as_ref()
            .map(|session| session.identity.clone())
    }

    fn focus_trace_state(&self) -> Option<PanelFocusTraceState> {
        let core = self.core.lock().ok()?;
        let session_epoch = core
            .session
            .as_ref()
            .map(|session| session.identity.session_epoch);
        let content_visible = core
            .session
            .as_ref()
            .is_some_and(|session| session.content_visible);
        Some(PanelFocusTraceState {
            show_generation: core.show_generation,
            focus_revision: core.focus_revision,
            session_epoch,
            session_show_generation: core.session.as_ref().map(|session| session.show_generation),
            main_content_focused: core.main_content_focused,
            content_focused: core
                .session
                .as_ref()
                .is_some_and(|session| session.content_focused),
            content_visible,
        })
    }

    pub(crate) fn claim_bounds_identity(
        &self,
        session_epoch: u64,
    ) -> Result<PanelSessionIdentity, PanelBoundsError> {
        self.core
            .lock()
            .map_err(|_| PanelBoundsError::Unavailable)?
            .session
            .as_ref()
            .filter(|session| session.identity.session_epoch == session_epoch)
            .map(|session| session.identity.clone())
            .ok_or(PanelBoundsError::Stale)
    }

    pub(crate) fn expect_actions_focus(&self, epoch: u64, expected: bool) -> Result<(), PanelBoundsError> {
        let mut core = self.core.lock().map_err(|_| PanelBoundsError::Unavailable)?;
        let session = core.session.as_mut().filter(|session| session.identity.session_epoch == epoch)
            .ok_or(PanelBoundsError::Stale)?;
        if expected { session.content_enter = None; }
        session.actions_focus_blur_expected = expected && !session.content_focused;
        Ok(())
    }

    pub(crate) fn mark_content_visible(&self, session_epoch: u64) -> Result<(), PanelBoundsError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelBoundsError::Unavailable)?;
        let Some(session) = core.session.as_mut() else {
            return Err(PanelBoundsError::Stale);
        };
        if session.identity.session_epoch != session_epoch {
            return Err(PanelBoundsError::Stale);
        }
        session.content_visible = true;
        self.changed.notify_all();
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn open_session(&self, owner: PanelOwner) -> Option<PanelSessionIdentity> {
        self.replace_session(owner, None).map(|(identity, _)| identity)
    }
    fn replace_session(&self, owner: PanelOwner, share_id: Option<&str>) -> Option<(PanelSessionIdentity, Option<PanelSessionIdentity>)> {
        let mut core = self.core.lock().ok()?;
        if crate::public_plugins::replacement_pending(&owner.plugin_id) { return None; }
        if share_id.is_none() { core.share = None; }
        if let Some(id) = share_id {
            let current = core.session.as_ref()?.identity.clone();
            let share = core.share.as_ref()?;
            if share.view.transfer_id != id || share.view.phase != crate::plugin_share::Phase::Opening || share.source != current || share.target.is_some() || Instant::now() >= share.deadline { return None; }
        }
        let previous = core.session.as_ref().map(|s| s.identity.clone());
        let session_epoch = core.next_epoch.checked_add(1)?;
        let content_label = plugin_panel_content_label(&owner.plugin_id, session_epoch)?;
        core.next_epoch = session_epoch;
        let identity = PanelSessionIdentity {
            session_epoch,
            plugin_id: owner.plugin_id.clone(),
            generation: owner.plugin_generation,
            activation_id: owner.activation_id,
            admission_epoch: owner.admission_epoch,
            command_label: owner.command_label.clone(),
            content_label,
            host_keys: owner.host_keys.clone(),
            host_key_focus: owner.host_key_focus,
        };
        let show_generation = core.show_generation;
        invalidate_session_locked(&mut core);
        if let Some(share) = core.share.as_mut().filter(|s| s.view.phase == crate::plugin_share::Phase::Opening) {
            if share.selected.as_ref().is_some_and(|r| r.plugin_id == identity.plugin_id && r.generation == identity.generation && r.activation_id == identity.activation_id && r.admission_epoch == identity.admission_epoch) {
                share.target = Some(identity.clone());
            } else { share.fail(); }
        }
        core.session = Some(LiveSession {
            images: None,
            delivered_image_revision: None,
            speech_lease: crate::panel_effects::EffectLease::new(),
            identity: identity.clone(),
            show_generation,
            phase: PanelPhase::AwaitingReady,
            current_request_id: owner.request_id,
            current_submission_token: owner.submission_token,
            pending: None,
            ready_notification: None,
            content_enter: None,
            content_focused: false,
            actions_focus_blur_expected: false,
            content_visible: false,
            host_key_route: HostKeyRouteState::default(),
            runtime_request: None,
        });
        core.hide_ticket = None;
        core.host_input_focus = None;
        core.internal_blur_until = None;
        self.changed.notify_all();
        Some((identity, previous))
    }

    pub(crate) fn admit_hide(
        &self,
        caller_label: &str,
        session_epoch: u64,
    ) -> Result<Option<PanelHideTicketIdentity>, PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        let current = core.session.as_ref().is_some_and(|session| {
            session.identity.content_label == caller_label
                && session.identity.session_epoch == session_epoch
        });
        if !current || core.hide_ticket.is_some() {
            return Ok(None);
        }
        let hide_ticket_id = core
            .next_hide_ticket_id
            .checked_add(1)
            .ok_or(PanelSettlementError::Unavailable)?;
        core.next_hide_ticket_id = hide_ticket_id;
        let identity = PanelHideTicketIdentity {
            session_epoch,
            hide_ticket_id,
        };
        core.hide_ticket = Some(PanelHideTicket {
            identity,
            phase: PanelHideTicketPhase::Admitted,
        });
        Ok(Some(identity))
    }

    pub(crate) fn observe_hide(&self, identity: PanelHideTicketIdentity) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let Some(ticket) = core.hide_ticket.as_mut() else {
            return false;
        };
        if ticket.identity != identity || ticket.phase != PanelHideTicketPhase::Admitted {
            return false;
        }
        ticket.phase = PanelHideTicketPhase::Observed;
        true
    }

    pub(crate) fn claim_hide_commit(
        &self,
        identity: PanelHideTicketIdentity,
    ) -> Option<PanelSessionIdentity> {
        let mut core = self.core.lock().ok()?;
        let session_identity = core.session.as_ref()?.identity.clone();
        if session_identity.session_epoch != identity.session_epoch {
            return None;
        }
        let ticket = core.hide_ticket.as_mut()?;
        if ticket.identity != identity
            || !matches!(
                ticket.phase,
                PanelHideTicketPhase::Admitted | PanelHideTicketPhase::Observed
            )
        {
            return None;
        }
        ticket.phase = PanelHideTicketPhase::Committed;
        Some(session_identity)
    }

    pub(crate) fn claim_hide_fallback(
        &self,
        identity: PanelHideTicketIdentity,
        expected_phase: PanelHideTicketPhase,
    ) -> Option<PanelSessionIdentity> {
        if expected_phase == PanelHideTicketPhase::Committed {
            return None;
        }
        let mut core = self.core.lock().ok()?;
        let session_identity = core.session.as_ref()?.identity.clone();
        if session_identity.session_epoch != identity.session_epoch {
            return None;
        }
        let ticket = core.hide_ticket.as_mut()?;
        if ticket.identity != identity || ticket.phase != expected_phase {
            return None;
        }
        ticket.phase = PanelHideTicketPhase::Committed;
        Some(session_identity)
    }

    pub(crate) fn fail_hide_commit(&self, identity: PanelHideTicketIdentity) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        if !core
            .session
            .as_ref()
            .is_some_and(|session| session.identity.session_epoch == identity.session_epoch)
            || !core.hide_ticket.as_ref().is_some_and(|ticket| {
                ticket.identity == identity && ticket.phase == PanelHideTicketPhase::Committed
            })
        {
            return false;
        }
        core.hide_ticket = None;
        true
    }

    #[cfg(test)]
    fn set_next_hide_ticket_id(&self, value: u64) {
        if let Ok(mut core) = self.core.lock() {
            core.next_hide_ticket_id = value;
        }
    }

    pub(crate) fn prepare_host_input_focus(
        &self,
        caller_label: &str,
        session_epoch: u64,
        deadline: Instant,
    ) -> Result<Option<HostInputFocusIdentity>, PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        let current = core.session.as_ref().is_some_and(|session| {
            session.identity.content_label == caller_label
                && session.identity.session_epoch == session_epoch
        });
        if !current {
            return Ok(None);
        }
        let focus_request_id = core
            .next_focus_request_id
            .checked_add(1)
            .ok_or(PanelSettlementError::Unavailable)?;
        core.next_focus_request_id = focus_request_id;
        let identity = HostInputFocusIdentity {
            session_epoch,
            focus_request_id,
        };
        core.host_input_focus = Some(HostInputFocusTicket {
            identity,
            phase: HostInputFocusPhase::Prepared,
            confirmed_main_focus_revision: None,
            deadline,
        });
        self.changed.notify_all();
        Ok(Some(identity))
    }

    pub(crate) fn claim_host_input_focus(
        &self,
        identity: HostInputFocusIdentity,
    ) -> Result<HostInputFocusAdvance, PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        let session_matches = core
            .session
            .as_ref()
            .is_some_and(|session| session.identity.session_epoch == identity.session_epoch);
        let Some(ticket) = core.host_input_focus.as_mut() else {
            return Ok(HostInputFocusAdvance::Noop);
        };
        if !session_matches
            || ticket.identity != identity
            || ticket.phase != HostInputFocusPhase::Prepared
        {
            return Ok(HostInputFocusAdvance::Noop);
        }
        if Instant::now() >= ticket.deadline {
            core.host_input_focus = None;
            self.changed.notify_all();
            return Ok(HostInputFocusAdvance::Expired);
        }
        ticket.phase = HostInputFocusPhase::NativeClaimed;
        core.native_host_input_focus_claims
            .insert(identity.focus_request_id);
        Ok(HostInputFocusAdvance::Advanced)
    }

    pub(crate) fn fail_native_host_input_focus(
        &self,
        identity: HostInputFocusIdentity,
    ) -> Result<bool, PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        core.native_host_input_focus_claims
            .remove(&identity.focus_request_id);
        let current = core.host_input_focus.as_ref().is_some_and(|ticket| {
            ticket.identity == identity && ticket.phase == HostInputFocusPhase::NativeClaimed
        });
        if current {
            core.host_input_focus = None;
            self.changed.notify_all();
        }
        Ok(current)
    }

    pub(crate) fn confirm_native_host_input_focus(
        &self,
        identity: HostInputFocusIdentity,
        now: Instant,
    ) -> Result<HostInputFocusAdvance, PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        if !core
            .native_host_input_focus_claims
            .remove(&identity.focus_request_id)
        {
            return Ok(HostInputFocusAdvance::Noop);
        }
        let current = core
            .session
            .as_ref()
            .is_some_and(|session| session.identity.session_epoch == identity.session_epoch)
            && core.host_input_focus.as_ref().is_some_and(|ticket| {
                ticket.identity == identity && ticket.phase == HostInputFocusPhase::NativeClaimed
            });
        let revision = core
            .focus_revision
            .checked_add(1)
            .ok_or(PanelSettlementError::Unavailable)?;
        core.focus_revision = revision;
        core.main_content_focused = true;
        if let Some(session) = core.session.as_mut() {
            session.content_focused = false;
            session.content_enter = None;
            session.actions_focus_blur_expected = false;
        }
        if !current {
            self.changed.notify_all();
            return Ok(HostInputFocusAdvance::Noop);
        }
        let ticket = core
            .host_input_focus
            .as_mut()
            .expect("validated host input focus ticket");
        let expired = now >= ticket.deadline;
        ticket.confirmed_main_focus_revision = Some(revision);
        if expired {
            core.host_input_focus = None;
            core.host_input_focus_settlements
                .insert(identity.focus_request_id, HostInputFocusOutcome::Failed);
            self.changed.notify_all();
            return Ok(HostInputFocusAdvance::Expired);
        }
        ticket.phase = HostInputFocusPhase::AwaitingAck;
        self.changed.notify_all();
        Ok(HostInputFocusAdvance::Advanced)
    }

    pub(crate) fn ack_host_input_focus(
        &self,
        identity: HostInputFocusIdentity,
        focused: bool,
    ) -> Result<bool, PanelSettlementError> {
        self.ack_host_input_focus_at(identity, focused, Instant::now())
    }

    fn ack_host_input_focus_at(
        &self,
        identity: HostInputFocusIdentity,
        focused: bool,
        now: Instant,
    ) -> Result<bool, PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        let Some(ticket) = core.host_input_focus.as_ref() else {
            return Ok(false);
        };
        if ticket.identity != identity || ticket.phase != HostInputFocusPhase::AwaitingAck {
            return Ok(false);
        }
        let session_is_current = core.session.as_ref().is_some_and(|session| {
            session.identity.session_epoch == identity.session_epoch && !session.content_focused
        });
        let accepted = focused
            && session_is_current
            && core.main_content_focused
            && ticket.confirmed_main_focus_revision == Some(core.focus_revision)
            && now < ticket.deadline;
        let outcome = if accepted {
            HostInputFocusOutcome::Focused
        } else {
            HostInputFocusOutcome::Failed
        };
        core.host_input_focus = None;
        core.host_input_focus_settlements
            .insert(identity.focus_request_id, outcome);
        self.changed.notify_all();
        Ok(true)
    }

    pub(crate) fn cancel_host_input_focus(
        &self,
        identity: HostInputFocusIdentity,
    ) -> Result<bool, PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        if core
            .host_input_focus_settlements
            .remove(&identity.focus_request_id)
            .is_some()
        {
            self.changed.notify_all();
            return Ok(true);
        }
        if core
            .host_input_focus
            .as_ref()
            .is_none_or(|ticket| ticket.identity != identity)
        {
            return Ok(false);
        }
        core.host_input_focus = None;
        self.changed.notify_all();
        Ok(true)
    }

    pub(crate) fn wait_host_input_focus(
        &self,
        identity: HostInputFocusIdentity,
    ) -> Result<HostInputFocusOutcome, PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        loop {
            if let Some(outcome) = core
                .host_input_focus_settlements
                .remove(&identity.focus_request_id)
            {
                return Ok(outcome);
            }
            let Some(ticket) = core.host_input_focus.as_ref() else {
                return Ok(HostInputFocusOutcome::Noop);
            };
            if ticket.identity != identity {
                return Ok(HostInputFocusOutcome::Noop);
            }
            let deadline = ticket.deadline;
            let now = Instant::now();
            if now >= deadline {
                core.host_input_focus = None;
                self.changed.notify_all();
                return Ok(HostInputFocusOutcome::Failed);
            }
            let (next, _) = self
                .changed
                .wait_timeout(core, deadline.saturating_duration_since(now))
                .map_err(|_| PanelSettlementError::Unavailable)?;
            core = next;
        }
    }

    pub(crate) fn main_content_got_focus(&self) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let show_generation = core.show_generation;
        Self::main_content_got_focus_locked(&mut core, show_generation).is_some()
    }

    pub(crate) fn main_content_got_focus_for_show(&self, show_generation: u64) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        Self::main_content_got_focus_locked(&mut core, show_generation).is_some()
    }

    fn main_content_got_focus_locked(
        core: &mut ControllerCore,
        show_generation: u64,
    ) -> Option<u64> {
        if core.show_generation != show_generation {
            return None;
        }
        let revision = core.focus_revision.checked_add(1)?;
        core.focus_revision = revision;
        core.main_content_focused = true;
        let live_epoch = core
            .session
            .as_ref()
            .map(|session| session.identity.session_epoch);
        if let Some(session) = core.session.as_mut() {
            session.content_focused = false;
            session.content_enter = None;
            session.actions_focus_blur_expected = false;
        }
        if let Some(ticket) = core.host_input_focus.as_mut() {
            if Some(ticket.identity.session_epoch) == live_epoch
                && matches!(
                    ticket.phase,
                    HostInputFocusPhase::NativeClaimed | HostInputFocusPhase::AwaitingAck
                )
            {
                ticket.confirmed_main_focus_revision = Some(revision);
            }
        }
        Some(revision)
    }

    pub(crate) fn main_content_lost_focus(
        &self,
        expected_transfer_blur: bool,
    ) -> Option<AppFocusLossTicket> {
        let mut core = self.core.lock().ok()?;
        let show_generation = core.show_generation;
        Self::main_content_lost_focus_locked(&mut core, show_generation, expected_transfer_blur)
    }

    #[cfg(test)]
    pub(crate) fn main_content_lost_focus_for_show(
        &self,
        show_generation: u64,
        expected_transfer_blur: bool,
    ) -> Option<AppFocusLossTicket> {
        let mut core = self.core.lock().ok()?;
        Self::main_content_lost_focus_locked(&mut core, show_generation, expected_transfer_blur)
    }

    fn main_content_lost_focus_locked(
        core: &mut ControllerCore,
        show_generation: u64,
        expected_transfer_blur: bool,
    ) -> Option<AppFocusLossTicket> {
        if core.show_generation != show_generation {
            return None;
        }
        let revision = core.focus_revision.checked_add(1)?;
        core.focus_revision = revision;
        core.main_content_focused = false;
        let host_key_focus_transfer = core.session.as_mut().is_some_and(|session| {
            let actions = std::mem::take(&mut session.actions_focus_blur_expected);
            std::mem::take(&mut session.host_key_route.native_focus_blur_expected) || actions
        });
        if expected_transfer_blur
            || host_key_focus_transfer
            || core
                .session
                .as_ref()
                .is_some_and(|session| !session.content_visible || session.content_focused)
        {
            return None;
        }
        Some(AppFocusLossTicket {
            session_epoch: core
                .session
                .as_ref()
                .map(|session| session.identity.session_epoch),
            focus_revision: revision,
            show_generation,
        })
    }

    pub(crate) fn content_got_focus(&self, label: &str, session_epoch: u64) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        if !core.session.as_ref().is_some_and(|session| {
            session.identity.content_label == label
                && session.identity.session_epoch == session_epoch
                && session.show_generation == core.show_generation
        }) {
            return false;
        }
        let Some(revision) = core.focus_revision.checked_add(1) else {
            return false;
        };
        core.focus_revision = revision;
        core.main_content_focused = false;
        let session = core
            .session
            .as_mut()
            .expect("validated panel focus session");
        session.content_focused = true;
        session.actions_focus_blur_expected = false;
        session.host_key_route.native_focus_blur_expected = false;
        true
    }

    pub(crate) fn content_lost_focus(
        &self,
        label: &str,
        session_epoch: u64,
    ) -> Option<AppFocusLossTicket> {
        let mut core = self.core.lock().ok()?;
        let show_generation = core.show_generation;
        if !core.session.as_ref().is_some_and(|session| {
            session.identity.content_label == label
                && session.identity.session_epoch == session_epoch
                && session.show_generation == show_generation
        }) {
            return None;
        }
        let revision = core.focus_revision.checked_add(1)?;
        core.focus_revision = revision;
        core.session
            .as_mut()
            .expect("validated panel focus session")
            .content_focused = false;
        core.session.as_mut()?.content_enter = None;
        if core
            .session
            .as_ref()
            .is_some_and(|session| !session.content_visible)
        {
            return None;
        }
        (!core.main_content_focused).then_some(AppFocusLossTicket {
            session_epoch: Some(session_epoch),
            focus_revision: revision,
            show_generation,
        })
    }

    #[cfg(test)]
    pub(crate) fn confirm_app_blur(&self, ticket: &AppFocusLossTicket) -> bool {
        self.confirm_app_blur_with_native_focus(ticket, false)
    }

    #[cfg(test)]
    pub(crate) fn confirm_app_blur_with_native_focus(
        &self,
        ticket: &AppFocusLossTicket,
        native_app_focused: bool,
    ) -> bool {
        self.app_blur_decision(ticket, native_app_focused) == AppBlurDecision::Confirmed
    }

    fn app_blur_decision(
        &self,
        ticket: &AppFocusLossTicket,
        native_app_focused: bool,
    ) -> AppBlurDecision {
        if native_app_focused {
            return AppBlurDecision::NativeAppFocused;
        }
        let Ok(core) = self.core.lock() else {
            return AppBlurDecision::Unavailable;
        };
        let current_epoch = core
            .session
            .as_ref()
            .map(|session| session.identity.session_epoch);
        if current_epoch != ticket.session_epoch {
            return AppBlurDecision::SessionMismatch;
        }
        if core.show_generation != ticket.show_generation {
            return AppBlurDecision::ShowGenerationMismatch;
        }
        if core.focus_revision != ticket.focus_revision {
            return AppBlurDecision::FocusRevisionMismatch;
        }
        if core
            .session
            .as_ref()
            .is_some_and(|session| !session.content_visible)
        {
            return AppBlurDecision::ContentNotVisible;
        }
        if core.main_content_focused {
            return AppBlurDecision::MainContentFocused;
        }
        if core
            .session
            .as_ref()
            .is_some_and(|session| session.content_focused)
        {
            return AppBlurDecision::ContentFocused;
        }
        AppBlurDecision::Confirmed
    }

    pub(crate) fn consume_internal_main_blur(&self, now: Instant) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        if core.main_content_focused || core.session.is_some() {
            return true;
        }
        core.internal_blur_until
            .take()
            .is_some_and(|deadline| now <= deadline)
    }

    pub(crate) fn host_hidden(&self) {
        // Recovery is only for revocation. New admission continues to fail on poison.
        let mut core = self
            .core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        core.focus_revision = core.focus_revision.saturating_add(1);
        core.show_generation = core.show_generation.saturating_add(1);
        core.main_content_focused = false;
        core.internal_blur_until = None;
        core.share = None;
        invalidate_session_locked(&mut core);
        core.hide_ticket = None;
        core.host_input_focus = None;
        self.changed.notify_all();
    }

    pub(crate) fn queue_dispatch(
        &self,
        session_epoch: u64,
        dispatch: PendingDispatch,
    ) -> Result<QueueDispatchOutcome, PublicPluginManagementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PublicPluginManagementError::Unavailable)?;
        let session = core
            .session
            .as_mut()
            .filter(|session| session.identity.session_epoch == session_epoch)
            .ok_or(PublicPluginManagementError::Unavailable)?;
        if session.phase == PanelPhase::Ready {
            session.pending = None;
            session.current_request_id = dispatch.request_id;
            session.current_submission_token = dispatch.submission_token;
            self.changed.notify_all();
            return Ok(QueueDispatchOutcome::Ready);
        }
        if session.phase == PanelPhase::Acknowledged {
            session.pending = Some(dispatch);
            return Ok(QueueDispatchOutcome::Buffered);
        }
        if session.phase == PanelPhase::AwaitingReady {
            session.current_request_id = dispatch.request_id.clone();
            session.current_submission_token = dispatch.submission_token.clone();
        }
        session.pending = Some(dispatch);
        self.changed.notify_all();
        Ok(QueueDispatchOutcome::Buffered)
    }

    #[cfg(test)]
    pub(crate) fn wait_until_dispatchable(
        &self,
        session_epoch: u64,
        request_id: &str,
        submission_token: &str,
        _timeout: Duration,
    ) -> Result<PendingDispatch, PanelSettlementError> {
        match self.wait_until_dispatchable_and_admit(
            session_epoch,
            request_id,
            submission_token,
            || Ok::<_, ()>(()),
        ) {
            Ok((dispatch, ())) => Ok(dispatch),
            Err(PanelAdmissionError::Stale) => Err(PanelSettlementError::Stale),
            Err(PanelAdmissionError::Unavailable | PanelAdmissionError::Operation(())) => {
                Err(PanelSettlementError::Unavailable)
            }
        }
    }

    pub(crate) fn admit_current_dispatch<T, E>(
        &self,
        session_epoch: u64,
        request_id: &str,
        submission_token: &str,
        operation: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, PanelAdmissionError<E>> {
        let core = self
            .core
            .lock()
            .map_err(|_| PanelAdmissionError::Unavailable)?;
        let session = core
            .session
            .as_ref()
            .filter(|session| session.identity.session_epoch == session_epoch)
            .ok_or(PanelAdmissionError::Stale)?;
        if session.phase != PanelPhase::Ready
            || session.current_request_id != request_id
            || session.current_submission_token != submission_token
        {
            return Err(PanelAdmissionError::Stale);
        }
        operation().map_err(PanelAdmissionError::Operation)
    }

    pub(crate) fn wait_until_dispatchable_and_admit<T, E>(
        &self,
        session_epoch: u64,
        request_id: &str,
        submission_token: &str,
        operation: impl FnOnce() -> Result<T, E>,
    ) -> Result<(PendingDispatch, T), PanelAdmissionError<E>> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelAdmissionError::Unavailable)?;
        loop {
            let session = core
                .session
                .as_mut()
                .filter(|session| session.identity.session_epoch == session_epoch)
                .ok_or(PanelAdmissionError::Stale)?;
            let pending_matches = session.pending.as_ref().is_some_and(|pending| {
                pending.request_id == request_id && pending.submission_token == submission_token
            });
            if !pending_matches {
                return Err(PanelAdmissionError::Stale);
            }
            if session.phase == PanelPhase::Ready {
                let dispatch = session.pending.take().ok_or(PanelAdmissionError::Stale)?;
                session.current_request_id = dispatch.request_id.clone();
                session.current_submission_token = dispatch.submission_token.clone();
                let result = operation().map_err(PanelAdmissionError::Operation)?;
                self.changed.notify_all();
                return Ok((dispatch, result));
            }
            core = self
                .changed
                .wait(core)
                .map_err(|_| PanelAdmissionError::Unavailable)?;
        }
    }

    #[cfg(test)]
    pub(crate) fn promote_pending_dispatch(&self, session_epoch: u64) -> Option<PendingDispatch> {
        let mut core = self.core.lock().ok()?;
        let session = core
            .session
            .as_mut()
            .filter(|session| session.identity.session_epoch == session_epoch)?;
        if session.phase != PanelPhase::Ready {
            return None;
        }
        let dispatch = session.pending.take()?;
        session.current_request_id = dispatch.request_id.clone();
        session.current_submission_token = dispatch.submission_token.clone();
        Some(dispatch)
    }

    pub(crate) fn claim_delivery_settlement(
        &self,
        session_epoch: u64,
        request_id: &str,
        submission_token: &str,
    ) -> Result<(), PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        let session = core
            .session
            .as_mut()
            .filter(|session| session.identity.session_epoch == session_epoch)
            .ok_or(PanelSettlementError::Stale)?;
        if session.current_request_id != request_id
            || session.current_submission_token != submission_token
            || session.phase != PanelPhase::Ready
        {
            return Err(PanelSettlementError::Stale);
        }
        session.phase = PanelPhase::AwaitingAck;
        Ok(())
    }

    // Publish under the same gate as replacement/teardown. eval only queues JS;
    // it must not wait for a callback or acquire this controller again.
    fn publish_settled_ready(
        &self,
        identity: &PanelSessionIdentity,
        ticket: &PanelDeliveryTicket,
        publish: impl FnOnce() -> Result<(), ()>,
    ) -> Result<bool, PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        let Some(session) = core.session.as_mut() else {
            return Ok(false);
        };
        if session.identity != *identity
            || session.identity.session_epoch != ticket.session_epoch
            || session.current_request_id != ticket.request_id
            || session.current_submission_token != ticket.submission_token
            || session.phase != PanelPhase::Ready
            || session.pending.is_some()
            || session.ready_notification.as_ref() == Some(ticket)
        {
            return Ok(false);
        }
        session.ready_notification = Some(ticket.clone());
        publish().map_err(|()| PanelSettlementError::Unavailable)?;
        Ok(true)
    }

    fn classify_delivery_failure(&self, ticket: &PanelDeliveryTicket) -> PanelSettlementError {
        let Ok(core) = self.core.lock() else {
            return PanelSettlementError::Unavailable;
        };
        let current = core.session.as_ref().is_some_and(|session| {
            session.identity.session_epoch == ticket.session_epoch
                && session.current_request_id == ticket.request_id
                && session.current_submission_token == ticket.submission_token
                && matches!(
                    session.phase,
                    PanelPhase::AwaitingAck | PanelPhase::Acknowledged | PanelPhase::Ready
                )
        });
        if current {
            PanelSettlementError::Unavailable
        } else {
            PanelSettlementError::Stale
        }
    }

    pub(crate) fn enqueue_host_key(
        &self,
        session_epoch: u64,
        input: HostKeyEnqueueInput,
    ) -> Result<HostKeyEnqueueDecision, PanelSettlementError> {
        let mut core = self
            .core
            .lock()
            .map_err(|_| PanelSettlementError::Unavailable)?;
        let Some(session) = core
            .session
            .as_mut()
            .filter(|session| session.identity.session_epoch == session_epoch)
        else {
            return Ok(HostKeyEnqueueDecision {
                outcome: HostKeyEnqueueOutcome::Noop,
                start_pump: false,
                terminate_session: false,
            });
        };
        let route = &mut session.host_key_route;
        if session.phase != PanelPhase::Ready
            || !route.receiver_armed
            || !session.identity.host_keys.contains(&input.declaration)
            || !input.valid_chord()
        {
            return Ok(HostKeyEnqueueDecision {
                outcome: HostKeyEnqueueOutcome::Noop,
                start_pump: false,
                terminate_session: false,
            });
        }
        if input.client_sequence < route.next_expected_client_sequence {
            return Ok(HostKeyEnqueueDecision {
                outcome: HostKeyEnqueueOutcome::Noop,
                start_pump: false,
                terminate_session: false,
            });
        }
        if input.client_sequence > route.next_expected_client_sequence {
            disarm_host_key_route(route);
            return Ok(HostKeyEnqueueDecision {
                outcome: HostKeyEnqueueOutcome::ProtocolViolation,
                start_pump: false,
                terminate_session: true,
            });
        }
        let Some(next_expected) = route.next_expected_client_sequence.checked_add(1) else {
            disarm_host_key_route(route);
            return Ok(HostKeyEnqueueDecision {
                outcome: HostKeyEnqueueOutcome::ProtocolViolation,
                start_pump: false,
                terminate_session: true,
            });
        };
        route.next_expected_client_sequence = next_expected;
        if route.queue.len() >= HOST_KEY_QUEUE_CAPACITY {
            return Ok(HostKeyEnqueueDecision {
                outcome: HostKeyEnqueueOutcome::DroppedQueueFull,
                start_pump: false,
                terminate_session: false,
            });
        }
        let Some(next_route_sequence) = route.next_route_sequence.checked_add(1) else {
            disarm_host_key_route(route);
            return Ok(HostKeyEnqueueDecision {
                outcome: HostKeyEnqueueOutcome::ProtocolViolation,
                start_pump: false,
                terminate_session: true,
            });
        };
        let route_sequence = route.next_route_sequence;
        route.next_route_sequence = next_route_sequence;
        route.queue.push_back(HostKeyDeliveryTicket {
            session_epoch,
            content_label: session.identity.content_label.clone(),
            route_sequence,
            declaration: input.declaration,
            key: input.key,
            ctrl_key: input.ctrl_key,
            meta_key: input.meta_key,
            shift_key: input.shift_key,
            alt_key: input.alt_key,
            host_key_focus: session.identity.host_key_focus,
        });
        let start_pump = !route.pump_running;
        route.pump_running = true;
        Ok(HostKeyEnqueueDecision {
            outcome: HostKeyEnqueueOutcome::Enqueued { route_sequence },
            start_pump,
            terminate_session: false,
        })
    }

    pub(crate) fn claim_next_host_key(&self) -> Option<HostKeyDeliveryTicket> {
        let mut core = self.core.lock().ok()?;
        let session = core.session.as_mut()?;
        let route = &mut session.host_key_route;
        if !route.receiver_armed || route.in_flight.is_some() {
            return None;
        }
        let Some(ticket) = route.queue.pop_front() else {
            route.pump_running = false;
            return None;
        };
        route.in_flight = Some(HostKeyInFlight {
            ticket: ticket.clone(),
            phase: HostKeyDeliveryPhase::Prepared,
            ack_deadline: None,
            paste_reserved: false,
            paste_consumed: false,
        });
        route.native_focus_blur_expected = ticket.requires_content_focus();
        Some(ticket)
    }

    pub(crate) fn mark_host_key_ready_to_deliver(&self, ticket: &HostKeyDeliveryTicket) -> bool {
        self.advance_host_key_phase(
            ticket,
            HostKeyDeliveryPhase::Prepared,
            HostKeyDeliveryPhase::ReadyToDeliver,
            None,
        )
    }

    pub(crate) fn mark_host_key_delivered(
        &self,
        ticket: &HostKeyDeliveryTicket,
        ack_deadline: Instant,
    ) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let Some(session) = core.session.as_mut() else {
            return false;
        };
        let Some(in_flight) = session.host_key_route.in_flight.as_mut() else {
            return false;
        };
        if in_flight.ticket != *ticket {
            return false;
        }
        match in_flight.phase {
            HostKeyDeliveryPhase::ReadyToDeliver => {
                in_flight.phase = HostKeyDeliveryPhase::DeliveredAwaitingAck;
                in_flight.ack_deadline = Some(ack_deadline);
                self.changed.notify_all();
                true
            }
            HostKeyDeliveryPhase::Accomplished => true,
            _ => false,
        }
    }

    fn advance_host_key_phase(
        &self,
        ticket: &HostKeyDeliveryTicket,
        expected: HostKeyDeliveryPhase,
        next: HostKeyDeliveryPhase,
        ack_deadline: Option<Instant>,
    ) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let Some(session) = core.session.as_mut() else {
            return false;
        };
        let Some(in_flight) = session.host_key_route.in_flight.as_mut() else {
            return false;
        };
        if in_flight.ticket != *ticket || in_flight.phase != expected {
            return false;
        }
        in_flight.phase = next;
        in_flight.ack_deadline = ack_deadline;
        self.changed.notify_all();
        true
    }

    pub(crate) fn ack_host_key(
        &self,
        content_label: &str,
        session_epoch: u64,
        route_sequence: u64,
    ) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let Some(session) = core.session.as_mut() else {
            return false;
        };
        if session.identity.content_label != content_label
            || session.identity.session_epoch != session_epoch
        {
            return false;
        }
        let Some(in_flight) = session.host_key_route.in_flight.as_mut() else {
            return false;
        };
        if in_flight.ticket.route_sequence != route_sequence
            || !matches!(
                in_flight.phase,
                HostKeyDeliveryPhase::ReadyToDeliver | HostKeyDeliveryPhase::DeliveredAwaitingAck
            )
        {
            return false;
        }
        in_flight.phase = HostKeyDeliveryPhase::Accomplished;
        self.changed.notify_all();
        true
    }

    pub(crate) fn begin_enter_host_key_paste(
        &self,
        content_label: &str,
        session_epoch: u64,
        route_sequence: u64,
    ) -> Option<HostKeyPasteTicket> {
        let mut core = self.core.lock().ok()?;
        let session = core.session.as_mut()?;
        if session.identity.content_label != content_label
            || session.identity.session_epoch != session_epoch
        {
            return None;
        }
        let in_flight = session.host_key_route.in_flight.as_mut()?;
        if in_flight.ticket.route_sequence != route_sequence
            || in_flight.ticket.declaration != PanelHostKeyDeclaration::Enter
            || in_flight.ticket.key != PluginPanelHostKey::Enter
            || !matches!(
                in_flight.phase,
                HostKeyDeliveryPhase::ReadyToDeliver | HostKeyDeliveryPhase::DeliveredAwaitingAck
            )
            || in_flight.paste_reserved
            || in_flight.paste_consumed
        {
            return None;
        }
        in_flight.paste_reserved = true;
        Some(HostKeyPasteTicket {
            content_token: None,
            session_epoch,
            content_label: content_label.to_owned(),
            route_sequence,
        })
    }

    pub(crate) fn cancel_enter_host_key_paste(&self, ticket: HostKeyPasteTicket) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let Some(session) = core.session.as_mut() else {
            return false;
        };
        if session.identity.content_label != ticket.content_label
            || session.identity.session_epoch != ticket.session_epoch
        {
            return false;
        }
        if let Some(token) = &ticket.content_token {
            return content_enter::finish(session, token, false);
        }
        let Some(in_flight) = session.host_key_route.in_flight.as_mut() else {
            return false;
        };
        if in_flight.ticket.route_sequence != ticket.route_sequence
            || !in_flight.paste_reserved
            || in_flight.paste_consumed
        {
            return false;
        }
        in_flight.paste_reserved = false;
        true
    }

    pub(crate) fn commit_enter_host_key_paste(&self, ticket: HostKeyPasteTicket) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let Some(session) = core.session.as_mut() else {
            return false;
        };
        if session.identity.content_label != ticket.content_label
            || session.identity.session_epoch != ticket.session_epoch
        {
            return false;
        }
        if let Some(token) = &ticket.content_token {
            return content_enter::finish(session, token, true);
        }
        let Some(in_flight) = session.host_key_route.in_flight.as_mut() else {
            return false;
        };
        if in_flight.ticket.route_sequence != ticket.route_sequence
            || !in_flight.paste_reserved
            || in_flight.paste_consumed
        {
            return false;
        }
        in_flight.paste_reserved = false;
        in_flight.paste_consumed = true;
        true
    }

    #[cfg(test)]
    pub(crate) fn finish_host_key_ack(
        &self,
        ticket: &HostKeyDeliveryTicket,
        now: Instant,
    ) -> HostKeyAckOutcome {
        let Ok(mut core) = self.core.lock() else {
            return HostKeyAckOutcome::Stale;
        };
        finish_host_key_ack_locked(&mut core, ticket, now, &self.changed)
    }

    pub(crate) fn wait_host_key_ack(&self, ticket: &HostKeyDeliveryTicket) -> HostKeyAckOutcome {
        let Ok(mut core) = self.core.lock() else {
            return HostKeyAckOutcome::Stale;
        };
        loop {
            let outcome =
                finish_host_key_ack_locked(&mut core, ticket, Instant::now(), &self.changed);
            if outcome != HostKeyAckOutcome::Pending {
                return outcome;
            }
            let Some(deadline) = core
                .session
                .as_ref()
                .and_then(|session| session.host_key_route.in_flight.as_ref())
                .and_then(|in_flight| in_flight.ack_deadline)
            else {
                return HostKeyAckOutcome::Stale;
            };
            let Ok((next, _)) = self
                .changed
                .wait_timeout(core, deadline.saturating_duration_since(Instant::now()))
            else {
                return HostKeyAckOutcome::Stale;
            };
            core = next;
        }
    }

    pub(crate) fn fail_host_key_delivery(
        &self,
        ticket: &HostKeyDeliveryTicket,
    ) -> Option<PanelSessionIdentity> {
        let mut core = self.core.lock().ok()?;
        let session = core.session.as_mut()?;
        if session.identity.session_epoch != ticket.session_epoch
            || session
                .host_key_route
                .in_flight
                .as_ref()
                .is_none_or(|in_flight| in_flight.ticket != *ticket)
        {
            return None;
        }
        if let Some(in_flight) = session.host_key_route.in_flight.as_mut() {
            in_flight.phase = HostKeyDeliveryPhase::Cancelled;
        }
        disarm_host_key_route(&mut session.host_key_route);
        self.changed.notify_all();
        Some(session.identity.clone())
    }

    pub(crate) fn mark_ready(
        &self,
        content_label: &str,
        session_epoch: u64,
        host_key_receiver_registered: bool,
        host_key_registration_violation: bool,
    ) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let Some(session) = core.session.as_mut() else {
            return false;
        };
        if session.identity.content_label != content_label
            || session.identity.session_epoch != session_epoch
        {
            return false;
        }
        let host_keys_required = !session.identity.host_keys.is_empty();
        if host_key_registration_violation || host_keys_required != host_key_receiver_registered {
            return false;
        }
        if session.phase != PanelPhase::AwaitingReady {
            return session.phase == PanelPhase::Ready;
        }
        session.phase = PanelPhase::Ready;
        session.host_key_route.receiver_armed = host_keys_required;
        self.changed.notify_all();
        true
    }

    pub(crate) fn mark_ack(
        &self,
        content_label: &str,
        session_epoch: u64,
        request_id: &str,
    ) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let Some(session) = core.session.as_mut() else {
            return false;
        };
        if session.identity.content_label != content_label
            || session.identity.session_epoch != session_epoch
            || session.current_request_id != request_id
        {
            return false;
        }
        if session.phase != PanelPhase::AwaitingAck {
            return false;
        }
        session.phase = PanelPhase::Acknowledged;
        self.changed.notify_all();
        true
    }

    pub(crate) fn wait_until_ready(
        &self,
        session_epoch: u64,
        timeout: Duration,
    ) -> Result<(), PublicPluginManagementError> {
        let Ok(mut core) = self.core.lock() else {
            return Err(PublicPluginManagementError::Unavailable);
        };
        let deadline = std::time::Instant::now()
            .checked_add(timeout)
            .ok_or(PublicPluginManagementError::Unavailable)?;
        loop {
            let ready = core.session.as_ref().is_some_and(|session| {
                session.identity.session_epoch == session_epoch
                    && session.phase == PanelPhase::Ready
            });
            if ready {
                return Ok(());
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Err(PublicPluginManagementError::RuntimeNotReady);
            }
            let (guard, result) = self
                .changed
                .wait_timeout(core, deadline.saturating_duration_since(now))
                .map_err(|_| PublicPluginManagementError::Unavailable)?;
            core = guard;
            if result.timed_out() {
                return Err(PublicPluginManagementError::RuntimeNotReady);
            }
        }
    }

    pub(crate) fn wait_until_acked(
        &self,
        session_epoch: u64,
        request_id: &str,
        timeout: Duration,
    ) -> Result<(), PanelSettlementError> {
        let Ok(mut core) = self.core.lock() else {
            return Err(PanelSettlementError::Unavailable);
        };
        let deadline = std::time::Instant::now()
            .checked_add(timeout)
            .ok_or(PanelSettlementError::Unavailable)?;
        loop {
            match core.session.as_mut() {
                None => return Err(PanelSettlementError::Stale),
                Some(session) if session.identity.session_epoch != session_epoch => {
                    return Err(PanelSettlementError::Stale);
                }
                Some(session) if session.current_request_id != request_id => {
                    return Err(PanelSettlementError::Stale);
                }
                Some(session) if session.phase == PanelPhase::Acknowledged => {
                    session.phase = PanelPhase::Ready;
                    self.changed.notify_all();
                    return Ok(());
                }
                Some(session) if session.phase == PanelPhase::Ready => return Ok(()),
                Some(_) => {}
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Err(PanelSettlementError::Unavailable);
            }
            let (guard, _) = self
                .changed
                .wait_timeout(core, deadline.saturating_duration_since(now))
                .map_err(|_| PanelSettlementError::Unavailable)?;
            core = guard;
        }
    }

    pub(crate) fn admit_panel_action(
        self: &Arc<Self>,
        service: &Arc<PublicPluginService>,
        label: &str,
        epoch: u64,
        request: crate::public_plugins::panel_action::PanelActionRequest,
    ) -> Result<
        (
            crate::public_plugins::ScheduledPluginRequest,
            mpsc::Receiver<Result<Value, crate::public_plugins::panel_action::PanelActionError>>,
        ),
        crate::public_plugins::panel_action::PanelActionError,
    > {
        use crate::public_plugins::panel_action::PanelActionError as E;
        let mut core = self
            .core
            .lock()
            .map_err(|_| E::PanelRequestUnavailableError)?;
        let session = core.session.as_mut().ok_or(E::ExpiredPanelSession)?;
        if session.identity.content_label != label || session.identity.session_epoch != epoch {
            return Err(E::ExpiredPanelSession);
        }
        if session.phase != PanelPhase::Ready
            || session.pending.is_some()
            || session.host_key_route.in_flight.is_some()
            || session.runtime_request.as_ref().is_some_and(|r| r.active())
        {
            return Err(E::PanelRequestBusyError);
        }
        session.runtime_request.take();
        let (dispatch, registration, receiver) =
            service.prepare_panel_action(self, &session.identity, request, session.images.as_ref())?;
        session.runtime_request = Some(registration);
        Ok((dispatch, receiver))
    }

    pub(crate) fn finish_panel_action(
        &self,
        identity: &PanelSessionIdentity,
        context: &crate::public_plugins::PluginRequestContext,
        claim_authority: impl FnOnce() -> Result<
            (),
            crate::public_plugins::panel_action::PanelActionError,
        >,
    ) -> Result<(), crate::public_plugins::panel_action::PanelActionError> {
        use crate::public_plugins::panel_action::PanelActionError as E;
        let mut core = self
            .core
            .lock()
            .map_err(|_| E::PanelRequestUnavailableError)?;
        let session = core
            .session
            .as_mut()
            .filter(|s| s.identity == *identity)
            .ok_or(E::ExpiredPanelSession)?;
        if !session
            .runtime_request
            .as_ref()
            .is_some_and(|r| r.matches(context) && r.active())
        {
            return Err(E::ExpiredPanelSession);
        }
        let result = claim_authority();
        if let Some(registration) = session.runtime_request.take() {
            registration.disarm();
        }
        result
    }

    pub(crate) fn teardown_generation(
        &self,
        plugin_id: &str,
        generation: u64,
    ) -> Option<PanelSessionIdentity> {
        let mut core = self
            .core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if core.session.as_ref().is_none_or(|s| {
            s.identity.plugin_id != plugin_id || s.identity.generation != generation
        }) {
            return None;
        }
        let session = invalidate_session_locked(&mut core)?;
        core.host_input_focus = None;
        core.hide_ticket = None;
        self.changed.notify_all();
        Some(session.identity)
    }

    pub(crate) fn retire_content_request(&self, label: &str) {
        let mut core = self
            .core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(session) = core
            .session
            .as_mut()
            .filter(|s| s.identity.content_label == label)
        {
            session.runtime_request.take();
        }
    }

    #[cfg(test)]
    pub(crate) fn poison_core_for_test(&self) {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = self.core.lock().unwrap();
            panic!("synthetic controller poison");
        }));
    }

    pub(crate) fn begin_content_call(
        &self,
        content_label: &str,
        session_epoch: u64,
        mutable: bool,
    ) -> Result<PanelSessionIdentity, PanelCallError> {
        let plugin_id = plugin_id_from_panel_content_label(content_label)
            .ok_or(PanelCallError::InvalidCaller)?;
        let core = self.core.lock().map_err(|_| PanelCallError::Unavailable)?;
        let session = core
            .session
            .as_ref()
            .ok_or(PanelCallError::ExpiredSession)?;
        if session.identity.content_label != content_label
            || session.identity.plugin_id != plugin_id
        {
            return Err(PanelCallError::InvalidCaller);
        }
        if session.identity.session_epoch != session_epoch {
            return Err(PanelCallError::ExpiredSession);
        }
        let allowed = match session.phase {
            PanelPhase::AwaitingReady => !mutable,
            PanelPhase::AwaitingAck | PanelPhase::Acknowledged | PanelPhase::Ready => true,
        };
        if !allowed {
            return Err(PanelCallError::ExpiredSession);
        }
        Ok(session.identity.clone())
    }

    #[allow(dead_code)]
    pub(crate) fn begin_storage_call(
        &self,
        content_label: &str,
        session_epoch: u64,
        mutable: bool,
    ) -> Result<PanelSessionIdentity, PanelCallError> {
        self.begin_content_call(content_label, session_epoch, mutable)
    }

    /// The caller holds the plugin authorization gate first. Keep the current
    /// panel stable through the synchronous clipboard write; the effect must
    /// not re-enter the controller or acquire plugin authorization locks.
    pub(crate) fn with_current_clipboard_history_copy<T>(
        &self,
        content_label: &str,
        session_epoch: u64,
        effect: impl FnOnce(&PanelSessionIdentity) -> Result<T, crate::clipboard_history::ClipboardHistoryPasteError>,
    ) -> Result<T, crate::clipboard_history::ClipboardHistoryPasteError> {
        use crate::clipboard_history::ClipboardHistoryPasteError;
        let plugin_id = plugin_id_from_panel_content_label(content_label)
            .ok_or(ClipboardHistoryPasteError::ExpiredPanelSession)?;
        let core = self.core.lock().map_err(|_| ClipboardHistoryPasteError::ExpiredPanelSession)?;
        let session = core.session.as_ref().ok_or(ClipboardHistoryPasteError::ExpiredPanelSession)?;
        if session.identity.content_label != content_label
            || session.identity.plugin_id != plugin_id
            || session.identity.session_epoch != session_epoch
            || session.phase == PanelPhase::AwaitingReady
        {
            return Err(ClipboardHistoryPasteError::ExpiredPanelSession);
        }
        effect(&session.identity)
    }

    pub(crate) fn with_current_text_effect<T>(
        &self,
        label: &str,
        epoch: u64,
        effect: impl FnOnce(
            &PanelSessionIdentity,
            crate::panel_effects::EffectLease,
        ) -> Result<T, crate::panel_effects::EffectError>,
    ) -> Result<T, crate::panel_effects::EffectError> {
        use crate::panel_effects::EffectError as E;
        let plugin_id = plugin_id_from_panel_content_label(label).ok_or(E::ExpiredPanelSession)?;
        let core = self.core.lock().map_err(|_| E::ExpiredPanelSession)?;
        let session = core.session.as_ref().ok_or(E::ExpiredPanelSession)?;
        if session.identity.content_label != label
            || session.identity.plugin_id != plugin_id
            || session.identity.session_epoch != epoch
            || session.phase == PanelPhase::AwaitingReady
        {
            return Err(E::ExpiredPanelSession);
        }
        effect(&session.identity, session.speech_lease.clone())
    }

    pub(crate) fn teardown_session(
        &self,
        session_epoch: Option<u64>,
    ) -> Option<PanelSessionIdentity> {
        let mut core = self
            .core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if session_epoch.is_some_and(|epoch| {
            core.session
                .as_ref()
                .is_none_or(|s| s.identity.session_epoch != epoch)
        }) {
            return None;
        }
        let session = invalidate_session_locked(&mut core)?;
        core.internal_blur_until = Instant::now().checked_add(INTERNAL_BLUR_GRACE);
        core.host_input_focus = None;
        core.hide_ticket = None;
        self.changed.notify_all();
        Some(session.identity)
    }

    pub(crate) fn teardown_plugin(&self, plugin_id: &str) -> Option<PanelSessionIdentity> {
        let mut core = self
            .core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if core
            .session
            .as_ref()
            .is_none_or(|session| session.identity.plugin_id != plugin_id)
        {
            return None;
        }
        let identity = invalidate_session_locked(&mut core)?.identity;
        core.internal_blur_until = Instant::now().checked_add(INTERNAL_BLUR_GRACE);
        core.host_input_focus = None;
        core.hide_ticket = None;
        self.changed.notify_all();
        Some(identity)
    }

    pub(crate) fn teardown_current(
        &self,
        session_epoch: u64,
        request_id: &str,
        submission_token: &str,
    ) -> Option<PanelSessionIdentity> {
        let mut core = self
            .core
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let current = core.session.as_ref().is_some_and(|session| {
            session.identity.session_epoch == session_epoch
                && session.current_request_id == request_id
                && session.current_submission_token == submission_token
        });
        if !current {
            return None;
        }
        let identity = invalidate_session_locked(&mut core)?.identity;
        core.internal_blur_until = Instant::now().checked_add(INTERNAL_BLUR_GRACE);
        core.host_input_focus = None;
        core.hide_ticket = None;
        self.changed.notify_all();
        Some(identity)
    }

    #[cfg(test)]
    pub(crate) fn accepted_submission_token(
        &self,
        session_epoch: u64,
        submission_token: &str,
    ) -> bool {
        let Ok(core) = self.core.lock() else {
            return false;
        };
        core.session.as_ref().is_some_and(|session| {
            session.identity.session_epoch == session_epoch
                && session.current_submission_token == submission_token
        })
    }

    #[cfg(test)]
    fn set_host_key_sequences(
        &self,
        session_epoch: u64,
        next_expected_client_sequence: u64,
        next_route_sequence: u64,
    ) -> bool {
        let Ok(mut core) = self.core.lock() else {
            return false;
        };
        let Some(session) = core
            .session
            .as_mut()
            .filter(|session| session.identity.session_epoch == session_epoch)
        else {
            return false;
        };
        session.host_key_route.next_expected_client_sequence = next_expected_client_sequence;
        session.host_key_route.next_route_sequence = next_route_sequence;
        true
    }
}

#[cfg(test)]
pub(crate) fn content_ready(
    controller: &PluginPanelController,
    label: &str,
    session_epoch: u64,
) -> bool {
    controller.mark_ready(label, session_epoch, false, false)
}

pub(crate) fn content_ready_with_host_keys(
    controller: &PluginPanelController,
    label: &str,
    session_epoch: u64,
    host_key_receiver_registered: bool,
    host_key_registration_violation: bool,
) -> bool {
    controller.mark_ready(
        label,
        session_epoch,
        host_key_receiver_registered,
        host_key_registration_violation,
    )
}

pub(crate) fn content_ack(
    controller: &PluginPanelController,
    label: &str,
    session_epoch: u64,
    request_id: &str,
) -> bool {
    controller.mark_ack(label, session_epoch, request_id)
}

pub(crate) fn destroy_content(app: &AppHandle, content_label: &str) {
    if let Some(controller) = app.try_state::<Arc<PluginPanelController>>() {
        controller.retire_content_request(content_label);
        if let Some(identity) = controller
            .live_identity()
            .filter(|i| i.content_label == content_label)
        {
            controller.teardown_session(Some(identity.session_epoch));
        }
    }
    if let Some(webview) = app.get_webview(content_label) {
        let _ = webview.close();
    }
}

pub(crate) fn teardown(
    app: &AppHandle,
    controller: &PluginPanelController,
    session_epoch: Option<u64>,
) {
    if let Some(identity) = controller.teardown_session(session_epoch) {
        destroy_content(app, &identity.content_label);
    }
}

pub(crate) fn teardown_plugin(
    app: &AppHandle,
    controller: &PluginPanelController,
    plugin_id: &str,
) -> Option<PanelSessionIdentity> {
    let identity = controller.teardown_plugin(plugin_id)?;
    destroy_content(app, &identity.content_label);
    Some(identity)
}

fn teardown_plugin_checked_with(
    controller: &PluginPanelController,
    plugin_id: &str,
    close: impl FnOnce() -> Result<(), PublicPluginManagementError>,
) -> (
    Option<PanelSessionIdentity>,
    Result<(), PublicPluginManagementError>,
) {
    let identity = controller.teardown_plugin(plugin_id);
    // Keep the retired identity available for the host reset event even on failure.
    let result = close();
    (identity, result)
}

pub(crate) fn teardown_plugin_checked(
    app: &AppHandle,
    controller: &PluginPanelController,
    plugin_id: &str,
) -> (
    Option<PanelSessionIdentity>,
    Result<(), PublicPluginManagementError>,
) {
    teardown_plugin_checked_with(controller, plugin_id, || {
        let mut result = Ok(());
        // Failed native closes can outlive their retired session. Include those
        // owned webviews on retries, without touching another plugin's panel.
        for (label, webview) in app.webviews() {
            if plugin_id_from_panel_content_label(&label).as_deref() == Some(plugin_id) {
                controller.retire_content_request(&label);
                if webview.close().is_err() {
                    result = Err(PublicPluginManagementError::Unavailable);
                }
            }
        }
        result
    })
}

fn main_physical_size(main: &tauri::Window) -> Result<(f64, f64), PanelBoundsError> {
    let size = main
        .inner_size()
        .map_err(|_| PanelBoundsError::Unavailable)?;
    let width = size.width as f64;
    let height = size.height as f64;
    if !width.is_finite() || !height.is_finite() || width < 1.0 || height < 1.0 {
        return Err(PanelBoundsError::Unavailable);
    }
    Ok((width, height))
}

fn clamp_panel_bounds(
    main_width: f64,
    main_height: f64,
    requested: PanelBounds,
) -> Result<PanelBounds, PanelBoundsError> {
    if !main_width.is_finite()
        || !main_height.is_finite()
        || main_width < 1.0
        || main_height < 1.0
        || !requested.x.is_finite()
        || !requested.y.is_finite()
        || !requested.width.is_finite()
        || !requested.height.is_finite()
        || requested.width <= 0.0
        || requested.height <= 0.0
    {
        return Err(PanelBoundsError::InvalidBounds);
    }

    let x = requested.x.clamp(0.0, main_width - 1.0);
    let y = requested.y.clamp(0.0, main_height - 1.0);
    Ok(PanelBounds {
        x,
        y,
        width: requested.width.max(1.0).min(main_width - x),
        height: requested.height.max(1.0).min(main_height - y),
    })
}

#[cfg(windows)]
fn panel_focus_trace_enabled() -> bool {
    std::env::var("UIPILOT_PANEL_FOCUS_TRACE")
        .map(|value| {
            !matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "" | "0" | "false" | "off" | "no"
            )
        })
        .unwrap_or(false)
}

#[cfg(windows)]
fn optional_u64(value: Option<u64>) -> String {
    value
        .map(|value| value.to_string())
        .unwrap_or_else(|| "none".into())
}

#[cfg(windows)]
fn focus_state_fragment(state: Option<PanelFocusTraceState>) -> String {
    let Some(state) = state else {
        return "state=unavailable".into();
    };
    format!(
        "showGeneration={} focusRevision={} sessionEpoch={} sessionShowGeneration={} mainFocused={} contentFocused={} contentVisible={}",
        state.show_generation,
        state.focus_revision,
        optional_u64(state.session_epoch),
        optional_u64(state.session_show_generation),
        state.main_content_focused,
        state.content_focused,
        state.content_visible
    )
}

#[cfg(windows)]
fn focus_ticket_fragment(ticket: Option<&AppFocusLossTicket>) -> String {
    let Some(ticket) = ticket else {
        return "ticket=none".into();
    };
    format!(
        "ticket={{showGeneration={},focusRevision={},sessionEpoch={}}}",
        ticket.show_generation,
        ticket.focus_revision,
        optional_u64(ticket.session_epoch)
    )
}

#[cfg(windows)]
pub(crate) fn trace_panel_focus(
    app: &AppHandle,
    controller: &PluginPanelController,
    event: &str,
    detail: impl FnOnce() -> String,
) {
    if !panel_focus_trace_enabled() {
        return;
    }
    eprintln!(
        "[DEBUG-panel-focus] event={} {} detail={} {}",
        event,
        focus_state_fragment(controller.focus_trace_state()),
        detail(),
        crate::lifecycle::main_foreground_trace_summary(app)
    );
}

#[cfg(not(windows))]
pub(crate) fn trace_panel_focus(
    _app: &AppHandle,
    _controller: &PluginPanelController,
    _event: &str,
    _detail: impl FnOnce() -> String,
) {
}

pub(crate) fn set_bounds(
    app: &AppHandle,
    controller: &PluginPanelController,
    session_epoch: u64,
    requested: PanelBounds,
) -> Result<(), PanelBoundsError> {
    let identity = controller.claim_bounds_identity(session_epoch)?;
    let main = app
        .get_window("main")
        .ok_or(PanelBoundsError::Unavailable)?;
    let (main_width, main_height) = main_physical_size(&main)?;
    let bounds = clamp_panel_bounds(main_width, main_height, requested)?;
    let content = app
        .get_webview(&identity.content_label)
        .ok_or(PanelBoundsError::Unavailable)?;
    content
        .set_bounds(tauri::Rect {
            position: tauri::Position::Physical(PhysicalPosition::new(
                bounds.x.round() as i32,
                bounds.y.round() as i32,
            )),
            size: tauri::Size::Physical(PhysicalSize::new(
                bounds.width.round() as u32,
                bounds.height.round() as u32,
            )),
        })
        .map_err(|_| PanelBoundsError::Unavailable)?;
    trace_panel_focus(app, controller, "content-bounds", || {
        format!(
            "sessionEpoch={} requested={:?} clamped={:?}",
            session_epoch, requested, bounds
        )
    });
    controller.claim_bounds_identity(session_epoch)?;
    {
        let mut core = controller.core.lock().map_err(|_| PanelBoundsError::Unavailable)?;
        if core.share.as_ref().is_some_and(|s| s.locked()) { return Ok(()); }
        let session = core.session.as_mut().filter(|s| s.identity == identity).ok_or(PanelBoundsError::Stale)?;
        content.show().map_err(|_| PanelBoundsError::Unavailable)?;
        session.content_visible = true;
    }
    trace_panel_focus(app, controller, "content-show", || {
        format!("sessionEpoch={session_epoch}")
    });
    Ok(())
}

pub(crate) fn mount(
    app: &AppHandle,
    controller: Arc<PluginPanelController>,
    owner: PanelOwner,
    panel_entry: &str,
    image: Option<Option<crate::launcher_image::LauncherImage>>,
) -> Result<PanelSessionIdentity, PublicPluginManagementError> {
    mount_scoped(app, controller, owner, panel_entry, image, None)
}
pub(crate) fn mount_shared(
    app: &AppHandle, controller: Arc<PluginPanelController>, owner: PanelOwner, panel_entry: &str,
    image: Option<Option<crate::launcher_image::LauncherImage>>, share_id: &str,
) -> Result<PanelSessionIdentity, PublicPluginManagementError> {
    mount_scoped(app, controller, owner, panel_entry, image, Some(share_id))
}
fn mount_scoped(
    app: &AppHandle, controller: Arc<PluginPanelController>, owner: PanelOwner, panel_entry: &str,
    image: Option<Option<crate::launcher_image::LauncherImage>>, share_id: Option<&str>,
) -> Result<PanelSessionIdentity, PublicPluginManagementError> {
    let (identity, previous) = controller.replace_session(owner, share_id).ok_or(PublicPluginManagementError::Unavailable)?;
    if let Some(previous) = previous { destroy_content(app, &previous.content_label); }
    if let Some(image) = image {
        controller.configure_images(identity.session_epoch, image).map_err(|_| PublicPluginManagementError::Unavailable)?;
    }
    trace_panel_focus(app, controller.as_ref(), "session-open", || {
        format!("sessionEpoch={}", identity.session_epoch)
    });
    if let Err(error) = mount_webview(app, Arc::clone(&controller), &identity, panel_entry) {
        teardown(app, &controller, Some(identity.session_epoch));
        return Err(error);
    }
    controller
        .wait_until_ready(identity.session_epoch, CONTENT_READY_TIMEOUT)
        .inspect_err(|_| {
            teardown(app, &controller, Some(identity.session_epoch));
        })?;
    Ok(identity)
}

fn mount_webview(
    app: &AppHandle,
    controller: Arc<PluginPanelController>,
    identity: &PanelSessionIdentity,
    panel_entry: &str,
) -> Result<(), PublicPluginManagementError> {
    trace_panel_focus(app, controller.as_ref(), "mount-begin", || {
        format!("sessionEpoch={}", identity.session_epoch)
    });
    if app.get_webview(&identity.content_label).is_some() {
        destroy_content(app, &identity.content_label);
    }
    let main = app
        .get_window("main")
        .ok_or(PublicPluginManagementError::Unavailable)?;
    let content_url = tauri::Url::parse(&format!(
        "uipilot-public-plugin://localhost/{}",
        panel_entry.trim_start_matches('/')
    ))
    .map_err(|_| PublicPluginManagementError::Unavailable)?;
    let inert = inert_url().map_err(|_| PublicPluginManagementError::Unavailable)?;
    let navigation_controller = Arc::clone(&controller);
    let navigation_epoch = identity.session_epoch;
    let navigation_app = app.clone();
    let navigation_label = identity.content_label.clone();
    let navigated = std::sync::atomic::AtomicBool::new(false);
    let content = WebviewBuilder::new(
        identity.content_label.clone(),
        WebviewUrl::CustomProtocol(inert),
    )
    .on_navigation(move |url| {
        if url.path() == "/__uipilot_inert.html"
            && !navigated.load(std::sync::atomic::Ordering::Acquire)
        {
            return matches!(url.scheme(), "uipilot-public-plugin" | "http")
                && url.port().is_none()
                && url.host_str().is_some_and(|h| {
                    h.eq_ignore_ascii_case("localhost")
                        || h.eq_ignore_ascii_case("uipilot-public-plugin.localhost")
                });
        }
        if navigated.swap(true, std::sync::atomic::Ordering::AcqRel) {
            navigation_controller.teardown_session(Some(navigation_epoch));
            let cleanup_app = navigation_app.clone();
            let cleanup_label = navigation_label.clone();
            let _ = navigation_app
                .run_on_main_thread(move || destroy_content(&cleanup_app, &cleanup_label));
            return false;
        }
        matches!(url.scheme(), "uipilot-public-plugin" | "http")
            && url.host_str().is_some_and(|host| {
                host.eq_ignore_ascii_case("localhost")
                    || host.eq_ignore_ascii_case("uipilot-public-plugin.localhost")
            })
            && url.port().is_none()
    })
    .on_new_window(|_, _| NewWindowResponse::Deny)
    .on_download(|_, _| false);
    let content = main
        .add_child(
            content,
            LogicalPosition::new(0.0, 0.0),
            LogicalSize::new(PANEL_FALLBACK_SIZE, PANEL_FALLBACK_SIZE),
        )
        .map_err(|_| PublicPluginManagementError::Unavailable)?;
    trace_panel_focus(app, controller.as_ref(), "content-add-child", || {
        format!("sessionEpoch={}", identity.session_epoch)
    });
    if content.hide().is_err() {
        destroy_content(app, &identity.content_label);
        return Err(PublicPluginManagementError::Unavailable);
    }
    trace_panel_focus(app, controller.as_ref(), "content-initial-hide", || {
        format!("sessionEpoch={}", identity.session_epoch)
    });
    if register_content_focus_events(app, &content, Arc::clone(&controller), identity).is_err() {
        destroy_content(app, &identity.content_label);
        return Err(PublicPluginManagementError::Unavailable);
    }
    trace_panel_focus(app, controller.as_ref(), "content-focus-registered", || {
        format!("sessionEpoch={}", identity.session_epoch)
    });

    #[cfg(windows)]
    if app.state::<Arc<PublicPluginService>>().manager()?.panel_declares_history_paste(&identity.plugin_id)?
        && content_enter::install(&content, Arc::clone(&controller), identity, &content_url).is_err() {
        eprintln!("Panel content Enter support unavailable for this WebView2 document");
    }
    let guard_controller = Arc::clone(&controller);
    let guard_app = app.clone();
    let guard_label = identity.content_label.clone();
    let guard_epoch = identity.session_epoch;
    let on_unmuted = Arc::new(move |_owner| {
        let _ = guard_controller.teardown_session(Some(guard_epoch));
        destroy_content(&guard_app, &guard_label);
    });

    if prepare_windows_webview(
        &content,
        app.state::<Arc<PublicPluginService>>().webview_guards(),
        WebViewGuardOwner::Content {
            label: identity.content_label.clone(),
            plugin_id: identity.plugin_id.clone(),
            session_generation: identity.session_epoch,
        },
        panel_bootstrap_with_effects(
            identity.session_epoch,
            &identity.host_keys,
            app.state::<Arc<PublicPluginService>>()
                .manager()?
                .panel_actions_enabled(identity),
            app.state::<Arc<PublicPluginService>>().manager()?.panel_effect_declared(identity, crate::public_plugins::PublicPermission::ClipboardWrite),
            app.state::<Arc<PublicPluginService>>().manager()?.panel_effect_declared(identity, crate::public_plugins::PublicPermission::SpeechSpeak),
            app.state::<Arc<PublicPluginService>>().manager()?.panel_images_enabled(identity),
        ),
        content_url,
        on_unmuted,
        CONTENT_READY_TIMEOUT,
    )
    .is_err()
    {
        destroy_content(app, &identity.content_label);
        return Err(PublicPluginManagementError::RuntimeNotReady);
    }
    let _ = verify_windows_webview_muted(&content, CONTENT_READY_TIMEOUT);
    trace_panel_focus(app, controller.as_ref(), "mount-prepared", || {
        format!("sessionEpoch={}", identity.session_epoch)
    });
    Ok(())
}

#[cfg(windows)]
pub(crate) fn register_main_focus_events(
    app: &AppHandle,
    main: &WebviewWindow,
    controller: Arc<PluginPanelController>,
    lifecycle: Arc<crate::lifecycle::LifecycleCoordinator>,
) -> Result<(), ()> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let got_app = app.clone();
    let got_controller = Arc::clone(&controller);
    let got_lifecycle = Arc::clone(&lifecycle);
    let lost_app = app.clone();
    main.with_webview(move |platform| {
        let got = FocusChangedEventHandler::create(Box::new(move |_, _| {
            got_lifecycle.observe_main_activation_focus(
                crate::lifecycle::main_window_owns_native_foreground(&got_app),
            );
            let accepted = got_controller.main_content_got_focus();
            trace_panel_focus(&got_app, got_controller.as_ref(), "main-got-focus", || {
                format!("accepted={accepted}")
            });
            Ok(())
        }));
        let lost = FocusChangedEventHandler::create(Box::new(move |_, _| {
            let transfers =
                lost_app.state::<Arc<crate::window_transfer::MainWindowTransferCoordinator>>();
            let expected_transfer_blur = transfers.consume_expected_main_webview_blur();
            let transient_focus_suppressed =
                lifecycle.main_activation_blur_suppressed() || lifecycle.settings_pinned();
            let ticket = controller
                .main_content_lost_focus(expected_transfer_blur || transient_focus_suppressed);
            trace_panel_focus(&lost_app, controller.as_ref(), "main-lost-focus", || {
                format!(
                    "expectedTransferBlur={} transientSuppressed={} {}",
                    expected_transfer_blur,
                    transient_focus_suppressed,
                    focus_ticket_fragment(ticket.as_ref())
                )
            });
            if let Some(ticket) = ticket {
                schedule_app_blur(lost_app.clone(), Arc::clone(&controller), ticket);
            }
            Ok(())
        }));
        let mut got_token = 0;
        let mut lost_token = 0;
        let native = platform.controller();
        let result = unsafe {
            native
                .add_GotFocus(&got, &mut got_token)
                .and_then(|_| native.add_LostFocus(&lost, &mut lost_token))
        }
        .map_err(|_| ());
        let _ = sender.send(result);
    })
    .map_err(|_| ())?;
    receiver
        .recv_timeout(CONTENT_READY_TIMEOUT)
        .map_err(|_| ())?
}

#[cfg(not(windows))]
pub(crate) fn register_main_focus_events(
    _app: &AppHandle,
    _main: &WebviewWindow,
    _controller: Arc<PluginPanelController>,
    _lifecycle: Arc<crate::lifecycle::LifecycleCoordinator>,
) -> Result<(), ()> {
    Ok(())
}

#[cfg(windows)]
fn register_content_focus_events(
    app: &AppHandle,
    content: &tauri::Webview,
    controller: Arc<PluginPanelController>,
    identity: &PanelSessionIdentity,
) -> Result<(), PublicPluginManagementError> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let got_app = app.clone();
    let got_controller = Arc::clone(&controller);
    let got_label = identity.content_label.clone();
    let got_epoch = identity.session_epoch;
    let lost_controller = Arc::clone(&controller);
    let lost_label = identity.content_label.clone();
    let lost_epoch = identity.session_epoch;
    let lost_app = app.clone();
    let failed_controller = Arc::clone(&controller);
    let closed_controller = Arc::clone(&controller);
    let ended_epoch = identity.session_epoch;
    content
        .with_webview(move |platform| {
            let failed = ProcessFailedEventHandler::create(Box::new(move |_, _| {
                failed_controller.teardown_session(Some(ended_epoch));
                Ok(())
            }));
            let closed = WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                closed_controller.teardown_session(Some(ended_epoch));
                Ok(())
            }));
            let got = FocusChangedEventHandler::create(Box::new(move |_, _| {
                let accepted = got_controller.content_got_focus(&got_label, got_epoch);
                trace_panel_focus(
                    &got_app,
                    got_controller.as_ref(),
                    "content-got-focus",
                    || format!("sessionEpoch={got_epoch} accepted={accepted}"),
                );
                Ok(())
            }));
            let lost = FocusChangedEventHandler::create(Box::new(move |_, _| {
                let ticket = lost_controller.content_lost_focus(&lost_label, lost_epoch);
                trace_panel_focus(
                    &lost_app,
                    lost_controller.as_ref(),
                    "content-lost-focus",
                    || {
                        format!(
                            "sessionEpoch={} {}",
                            lost_epoch,
                            focus_ticket_fragment(ticket.as_ref())
                        )
                    },
                );
                if let Some(ticket) = ticket {
                    schedule_app_blur(lost_app.clone(), Arc::clone(&lost_controller), ticket);
                }
                Ok(())
            }));
            let mut got_token = 0;
            let mut lost_token = 0;
            let native = platform.controller();
            let mut failed_token = 0;
            let mut closed_token = 0;
            let result = unsafe {
                native
                    .CoreWebView2()
                    .and_then(|core| {
                        core.add_ProcessFailed(&failed, &mut failed_token)
                            .and_then(|_| core.add_WindowCloseRequested(&closed, &mut closed_token))
                    })
                    .and_then(|_| native.add_GotFocus(&got, &mut got_token))
                    .and_then(|_| native.add_LostFocus(&lost, &mut lost_token))
            }
            .map_err(|_| ());
            let _ = sender.send(result);
        })
        .map_err(|_| PublicPluginManagementError::Unavailable)?;
    receiver
        .recv_timeout(CONTENT_READY_TIMEOUT)
        .map_err(|_| PublicPluginManagementError::Unavailable)?
        .map_err(|_| PublicPluginManagementError::Unavailable)
}

#[cfg(not(windows))]
fn register_content_focus_events(
    _app: &AppHandle,
    _content: &tauri::Webview,
    _controller: Arc<PluginPanelController>,
    _identity: &PanelSessionIdentity,
) -> Result<(), PublicPluginManagementError> {
    Err(PublicPluginManagementError::Unavailable)
}

#[cfg(windows)]
fn schedule_app_blur(
    app: AppHandle,
    controller: Arc<PluginPanelController>,
    ticket: AppFocusLossTicket,
) {
    std::thread::spawn(move || {
        std::thread::sleep(CONTENT_BLUR_RECHECK_DELAY);
        let dispatch_app = app.clone();
        let _ = app.run_on_main_thread(move || {
            let native_app_focused =
                crate::lifecycle::main_window_owns_native_foreground(&dispatch_app);
            let decision = controller.app_blur_decision(&ticket, native_app_focused);
            trace_panel_focus(&dispatch_app, controller.as_ref(), "blur-recheck", || {
                format!(
                    "nativeAppFocused={} decision={:?} {}",
                    native_app_focused,
                    decision,
                    focus_ticket_fragment(Some(&ticket))
                )
            });
            if decision != AppBlurDecision::Confirmed {
                return;
            }
            let Some(window) = dispatch_app.get_window("main") else {
                return;
            };
            trace_panel_focus(&dispatch_app, controller.as_ref(), "blur-hide", || {
                focus_ticket_fragment(Some(&ticket))
            });
            let registries = dispatch_app.state::<crate::result_registry::ResultRegistries>();
            let _ = crate::commands::clear_and_hide_window(
                registries.main(),
                &window,
                crate::commands::HideReason::Blur,
            );
        });
    });
}

fn deliver_update(
    app: &AppHandle,
    controller: &PluginPanelController,
    identity: &PanelSessionIdentity,
    ticket: &PanelDeliveryTicket,
    update: PluginPanelUpdate,
) -> Result<(), PanelSettlementError> {
    let content = settle_delivery_operation(
        controller,
        ticket,
        app.get_webview(&identity.content_label).ok_or(()),
    )?;
    let session_payload = settle_delivery_operation(
        controller,
        ticket,
        serde_json::to_string(&serde_json::json!({
            "sessionEpoch": identity.session_epoch.to_string(),
        })),
    )?;
    settle_delivery_operation(
        controller,
        ticket,
        content.eval(format!(
            "window.__UIPILOT_PLUGIN_PANEL_PREPARE__({session_payload});"
        )),
    )?;
    let payload = settle_delivery_operation(controller, ticket, serde_json::to_string(&update))?;
    settle_delivery_operation(
        controller,
        ticket,
        content.eval(format!(
            "window.__UIPILOT_PLUGIN_PANEL_UPDATE__({payload});"
        )),
    )?;
    controller.wait_until_acked(
        identity.session_epoch,
        &update.request_id,
        CONTENT_ACK_TIMEOUT,
    )?;
    let ready_payload = serde_json::to_string(&serde_json::json!({
        "sessionEpoch": identity.session_epoch.to_string(),
        "requestId": update.request_id,
    }))
    .map_err(|_| PanelSettlementError::Unavailable)?;
    controller.publish_settled_ready(identity, ticket, || {
        content
            .eval(format!(
                "window.__UIPILOT_PLUGIN_PANEL_READY__({ready_payload});"
            ))
            .map_err(|_| ())
    })?;
    deliver_image_change(app, controller, identity.session_epoch)?;
    Ok(())
}

pub(crate) fn claim_panel_delivery(
    controller: &PluginPanelController,
    session_epoch: u64,
    request_id: &str,
    submission_token: &str,
) -> Result<PanelDeliveryTicket, PanelSettlementError> {
    controller.claim_delivery_settlement(session_epoch, request_id, submission_token)?;
    Ok(PanelDeliveryTicket {
        session_epoch,
        request_id: request_id.to_owned(),
        submission_token: submission_token.to_owned(),
    })
}

fn settle_delivery_operation<T, E>(
    controller: &PluginPanelController,
    ticket: &PanelDeliveryTicket,
    result: Result<T, E>,
) -> Result<T, PanelSettlementError> {
    result.map_err(|_| controller.classify_delivery_failure(ticket))
}

pub(crate) fn deliver_panel_update(
    app: &AppHandle,
    controller: &PluginPanelController,
    identity: &PanelSessionIdentity,
    submission_token: &str,
    update: PluginPanelUpdate,
) -> Result<(), PanelSettlementError> {
    let ticket = claim_panel_delivery(
        controller,
        identity.session_epoch,
        &update.request_id,
        submission_token,
    )?;
    deliver_update(app, controller, identity, &ticket, update)
}

fn focus_host_key_content_if_required<E>(
    ticket: &HostKeyDeliveryTicket,
    focus_content: impl FnOnce() -> Result<(), E>,
) -> Result<(), E> {
    if ticket.requires_content_focus() {
        focus_content()?;
    }
    Ok(())
}

pub(crate) fn start_host_key_pump(app: AppHandle, controller: Arc<PluginPanelController>) {
    std::thread::spawn(move || {
        while let Some(ticket) = controller.claim_next_host_key() {
            let delivered = (|| {
                let content = app.get_webview(&ticket.content_label).ok_or(())?;
                focus_host_key_content_if_required(&ticket, || {
                    content.set_focus().map_err(|_| ())
                })?;
                if !controller.mark_host_key_ready_to_deliver(&ticket) {
                    return Err(());
                }
                let payload = serde_json::to_string(&serde_json::json!({
                    "key": ticket.key,
                    "ctrlKey": ticket.ctrl_key,
                    "metaKey": ticket.meta_key,
                    "shiftKey": ticket.shift_key,
                    "altKey": ticket.alt_key,
                    "sessionEpoch": ticket.session_epoch.to_string(),
                    "routeSequence": ticket.route_sequence.to_string(),
                }))
                .map_err(|_| ())?;
                content
                    .eval(format!(
                        "window.__UIPILOT_PLUGIN_PANEL_HOST_KEY__({payload});"
                    ))
                    .map_err(|_| ())?;
                let deadline = Instant::now().checked_add(HOST_KEY_ACK_TIMEOUT).ok_or(())?;
                controller
                    .mark_host_key_delivered(&ticket, deadline)
                    .then_some(())
                    .ok_or(())
            })();
            if delivered.is_err() {
                if controller.fail_host_key_delivery(&ticket).is_some() {
                    schedule_host_key_terminal_hide(app.clone());
                }
                return;
            }
            match controller.wait_host_key_ack(&ticket) {
                HostKeyAckOutcome::Acknowledged => {}
                HostKeyAckOutcome::TimedOut => {
                    if controller.fail_host_key_delivery(&ticket).is_some() {
                        schedule_host_key_terminal_hide(app.clone());
                    }
                    return;
                }
                HostKeyAckOutcome::Pending | HostKeyAckOutcome::Stale => return,
            }
        }
    });
}

fn schedule_host_key_terminal_hide(app: AppHandle) {
    let dispatch_app = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(window) = dispatch_app.get_window("main") else {
            return;
        };
        let registries = dispatch_app.state::<crate::result_registry::ResultRegistries>();
        let _ = crate::commands::clear_and_hide_window(
            registries.main(),
            &window,
            crate::commands::HideReason::ExplicitReturn,
        );
    });
}

pub(crate) fn commit_panel_hide(
    app: &AppHandle,
    controller: Arc<PluginPanelController>,
    identity: PanelHideTicketIdentity,
) -> Result<bool, ()> {
    if controller.claim_hide_commit(identity).is_none() {
        return Ok(false);
    }
    schedule_committed_panel_hide(app.clone(), controller, identity).map(|()| true)
}

pub(crate) fn schedule_panel_hide_fallback(
    app: AppHandle,
    controller: Arc<PluginPanelController>,
    identity: PanelHideTicketIdentity,
    expected_phase: PanelHideTicketPhase,
    delay: Duration,
) {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        if controller
            .claim_hide_fallback(identity, expected_phase)
            .is_some()
        {
            let _ = schedule_committed_panel_hide(app, controller, identity);
        }
    });
}

fn finish_committed_panel_hide(
    controller: &PluginPanelController,
    identity: PanelHideTicketIdentity,
    result: Result<(), ()>,
) -> Result<(), ()> {
    if result.is_err() {
        controller.fail_hide_commit(identity);
    }
    result
}

fn schedule_committed_panel_hide(
    app: AppHandle,
    controller: Arc<PluginPanelController>,
    identity: PanelHideTicketIdentity,
) -> Result<(), ()> {
    let dispatch_app = app.clone();
    let dispatch_controller = Arc::clone(&controller);
    let scheduled = app
        .run_on_main_thread(move || {
            let result = (|| {
                let Some(window) = dispatch_app.get_window("main") else {
                    eprintln!(
                        "[plugin-panel] committed hide failed for session {}; stage=main-window-missing",
                        identity.session_epoch
                    );
                    return Err(());
                };
                let registries = dispatch_app.state::<crate::result_registry::ResultRegistries>();
                let result = crate::commands::clear_and_hide_window(
                    registries.main(),
                    &window,
                    crate::commands::HideReason::ExplicitReturn,
                );
                if let Err(error) = &result {
                    eprintln!(
                        "[plugin-panel] committed hide failed for session {}; stage=shared-hide error={error:?}",
                        identity.session_epoch
                    );
                }
                result.map_err(|_| ())
            })();
            finish_committed_panel_hide(dispatch_controller.as_ref(), identity, result).ok();
        })
        .map_err(|_| ());
    if finish_committed_panel_hide(controller.as_ref(), identity, scheduled).is_err() {
        eprintln!(
            "[plugin-panel] committed hide scheduling failed for session {}; ticket released",
            identity.session_epoch
        );
        return Err(());
    }
    Ok(())
}

pub(crate) fn queue_dispatch(
    controller: &PluginPanelController,
    session_epoch: u64,
    dispatch: PendingDispatch,
) -> Result<QueueDispatchOutcome, PublicPluginManagementError> {
    controller.queue_dispatch(session_epoch, dispatch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Duration;

    pub(super) fn owner(request: &str) -> PanelOwner {
        PanelOwner {
            plugin_id: "com.uipilot.demo-panel".into(),
            plugin_generation: 1,
            activation_id: 2,
            admission_epoch: 3,
            command_label: "bbm".into(),
            request_id: request.into(),
            submission_token: format!("token-{request}"),
            argument: "hello".into(),
            host_keys: Vec::new(),
            host_key_focus: PanelHostKeyFocus::Content,
        }
    }

    fn focus_deadline() -> Instant {
        Instant::now() + Duration::from_secs(1)
    }

    fn assert_content_visible(controller: &PluginPanelController, identity: &PanelSessionIdentity) {
        assert!(controller
            .mark_content_visible(identity.session_epoch)
            .is_ok());
    }

    fn assert_focus_advanced(result: Result<HostInputFocusAdvance, PanelSettlementError>) {
        assert_eq!(result, Ok(HostInputFocusAdvance::Advanced));
    }

    #[test]
    fn permission_access_panel_teardown_reports_native_failure_and_retires_bounds() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("permission-close")).unwrap();
        let calls = std::cell::Cell::new(0);
        let (retired, result) =
            teardown_plugin_checked_with(&controller, &identity.plugin_id, || {
                calls.set(calls.get() + 1);
                assert!(controller.live_identity().is_none());
                Err(PublicPluginManagementError::Unavailable)
            });
        assert_eq!(retired, Some(identity.clone()));
        assert!(matches!(
            result,
            Err(PublicPluginManagementError::Unavailable)
        ));
        assert_eq!(calls.get(), 1);
        assert!(controller
            .begin_content_call(&identity.content_label, identity.session_epoch, false)
            .is_err());
        assert!(matches!(
            controller.claim_bounds_identity(identity.session_epoch),
            Err(PanelBoundsError::Stale)
        ));
        let (retired, result) =
            teardown_plugin_checked_with(&controller, &identity.plugin_id, || {
                calls.set(calls.get() + 1);
                Ok(())
            });
        assert!(retired.is_none());
        assert!(result.is_ok());
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn panel_labels_are_hex_encoded_and_round_trip() {
        let label = plugin_panel_content_label("com.uipilot.demo-panel", 42).unwrap();
        assert!(label.starts_with("plugin-panel-content-"));
        assert!(label.ends_with("-s000000000000002a"));
        assert_eq!(
            plugin_id_from_panel_content_label(&label).as_deref(),
            Some("com.uipilot.demo-panel")
        );
        assert!(plugin_id_from_panel_content_label("plugin-content-abc").is_none());
        assert!(plugin_id_from_panel_content_label("plugin-panel-content-zz").is_none());
        assert!(plugin_id_from_panel_content_label(
            "plugin-panel-content-636f6d-s0000000000000000"
        )
        .is_none());
        assert!(plugin_id_from_panel_content_label("plugin-panel-content-636f6d-s1").is_none());
    }

    #[test]
    fn official_replace_preserves_live_panel_and_rejects_late_open() {
        let controller = PluginPanelController::default();
        let mut request = owner("test");
        request.plugin_id = "com.example.panel-replace".into();
        let id = &request.plugin_id;
        let session = controller.open_session(request.clone()).unwrap();
        assert!(controller.blocks_replacement(id));
        assert_eq!(controller.live_identity(), Some(session.clone()));
        controller.teardown_session(Some(session.session_epoch));
        let guard = crate::public_plugins::claim_replacement_for_test(id);
        assert!(controller.open_session(request.clone()).is_none());
        assert!(!controller.blocks_replacement(id));
        drop(guard);
        assert!(controller.open_session(request).is_some());
    }

    #[test]
    fn session_epoch_bumps_and_teardown_drops_live_session() {
        let controller = PluginPanelController::default();
        let first = controller.open_session(owner("a")).unwrap();
        let second = controller.open_session(owner("b")).unwrap();
        assert_ne!(first.session_epoch, second.session_epoch);
        assert_ne!(first.content_label, second.content_label);
        assert_eq!(
            controller.live_identity().map(|value| value.session_epoch),
            Some(second.session_epoch)
        );
        assert!(controller
            .teardown_session(Some(first.session_epoch))
            .is_none());
        assert!(controller
            .teardown_session(Some(second.session_epoch))
            .is_some());
    }

    #[test]
    fn panel_mount_content_focus_noise_before_visible_does_not_hide() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();

        assert!(controller.content_got_focus(&identity.content_label, identity.session_epoch,));
        assert!(controller
            .content_lost_focus(&identity.content_label, identity.session_epoch)
            .is_none());
    }

    #[test]
    fn panel_mount_main_focus_loss_before_visible_does_not_hide() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();

        assert!(controller.main_content_got_focus());
        assert!(controller.main_content_lost_focus(false).is_none());
        assert_eq!(controller.live_identity(), Some(identity));
    }

    #[test]
    fn panel_focus_loss_hides_only_after_content_is_visible() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert_content_visible(&controller, &identity);

        assert!(controller.content_got_focus(&identity.content_label, identity.session_epoch,));
        let stale = controller
            .content_lost_focus(&identity.content_label, identity.session_epoch)
            .unwrap();
        assert!(controller.main_content_got_focus());
        assert!(!controller.confirm_app_blur(&stale));

        assert!(controller.content_got_focus(&identity.content_label, identity.session_epoch,));
        let current = controller
            .content_lost_focus(&identity.content_label, identity.session_epoch)
            .unwrap();
        assert!(controller.confirm_app_blur(&current));
    }

    #[test]
    fn live_panel_and_recent_teardown_consume_only_internal_main_blurs() {
        let controller = PluginPanelController::default();
        let now = Instant::now();
        let identity = controller.open_session(owner("a")).unwrap();

        assert!(controller.consume_internal_main_blur(now));
        assert!(controller
            .teardown_session(Some(identity.session_epoch))
            .is_some());
        assert!(controller.consume_internal_main_blur(now));
        assert!(!controller.consume_internal_main_blur(now));
        assert!(!controller
            .consume_internal_main_blur(now + INTERNAL_BLUR_GRACE + Duration::from_millis(1)));
    }

    #[test]
    fn main_content_focus_suppresses_spurious_window_blur_without_a_panel() {
        let controller = PluginPanelController::default();
        let now = Instant::now();

        assert!(!controller.consume_internal_main_blur(now));
        assert!(controller.main_content_got_focus());
        assert!(controller.consume_internal_main_blur(now));
        assert!(controller.consume_internal_main_blur(now));
        let ticket = controller.main_content_lost_focus(false).unwrap();
        assert!(!controller.consume_internal_main_blur(now));
        assert!(controller.confirm_app_blur(&ticket));
    }

    #[test]
    fn main_focus_loss_with_visible_panel_schedules_hide_when_panel_never_owned_focus() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert_content_visible(&controller, &identity);

        assert!(controller.main_content_got_focus());
        let ticket = controller.main_content_lost_focus(false).unwrap();

        assert_eq!(ticket.session_epoch, Some(identity.session_epoch));
        assert!(controller.consume_internal_main_blur(Instant::now()));
        assert!(controller.confirm_app_blur(&ticket));
    }

    #[test]
    fn main_webview_blur_honors_transient_focus_suppression_before_scheduling_hide() {
        let source = include_str!("plugin_panel.rs").replace("\r\n", "\n");
        let callback = source
            .split("pub(crate) fn register_main_focus_events(")
            .nth(1)
            .and_then(|tail| tail.split("#[cfg(not(windows))]").next())
            .expect("Windows main focus registration is missing");
        let suppression = callback
            .find("lifecycle.transient_focus_loss_suppressed()")
            .expect("transient focus suppression check is missing");
        let ticket = callback
            .find("main_content_lost_focus(expected_transfer_blur || transient_focus_suppressed)")
            .expect("main content blur must receive the combined suppression decision");
        let schedule = callback
            .find("schedule_app_blur(")
            .expect("main content blur scheduling is missing");

        assert!(suppression < ticket && ticket < schedule);
    }

    #[test]
    fn panel_focus_invalidates_main_focus_loss_ticket() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert_content_visible(&controller, &identity);

        assert!(controller.main_content_got_focus());
        let ticket = controller.main_content_lost_focus(false).unwrap();
        assert!(controller.content_got_focus(&identity.content_label, identity.session_epoch));

        assert!(!controller.confirm_app_blur(&ticket));
    }

    #[test]
    fn actions_focus_transfer_is_session_bound_consumed_once_and_cleared_on_failure() {
        let controller = PluginPanelController::default();
        let identity = host_key_session(&controller);
        assert_content_visible(&controller, &identity);
        assert!(controller.main_content_got_focus());
        assert!(controller.expect_actions_focus(identity.session_epoch + 1, true).is_err());
        controller.expect_actions_focus(identity.session_epoch, true).unwrap();
        assert!(controller.main_content_lost_focus(false).is_none());
        assert!(controller.main_content_got_focus());
        controller.expect_actions_focus(identity.session_epoch, true).unwrap();
        controller.expect_actions_focus(identity.session_epoch, false).unwrap();
        assert!(controller.main_content_lost_focus(false).is_some());
    }

    #[test]
    fn host_key_native_focus_transfer_does_not_create_app_blur_ticket() {
        let controller = PluginPanelController::default();
        let identity = host_key_session(&controller);
        assert_content_visible(&controller, &identity);
        assert!(controller.main_content_got_focus());
        assert!(matches!(
            controller
                .enqueue_host_key(identity.session_epoch, host_key_input(1))
                .unwrap()
                .outcome,
            HostKeyEnqueueOutcome::Enqueued { .. }
        ));

        let ticket = controller.claim_next_host_key().unwrap();

        assert!(ticket.requires_content_focus());
        assert!(controller.main_content_lost_focus(false).is_none());
        assert!(controller.mark_host_key_ready_to_deliver(&ticket));
    }

    #[test]
    fn host_key_host_focus_policy_keeps_native_blur_unexpected_and_remains_deliverable() {
        let controller = PluginPanelController::default();
        let mut panel_owner = owner("host-focus");
        panel_owner.host_keys = vec![PanelHostKeyDeclaration::ArrowDown];
        panel_owner.host_key_focus = crate::public_plugins::PanelHostKeyFocus::Host;
        let identity = controller.open_session(panel_owner).unwrap();
        assert!(controller.mark_ready(
            &identity.content_label,
            identity.session_epoch,
            true,
            false,
        ));
        assert_content_visible(&controller, &identity);
        assert!(controller.main_content_got_focus());
        assert!(matches!(
            controller
                .enqueue_host_key(identity.session_epoch, host_key_input(1))
                .unwrap()
                .outcome,
            HostKeyEnqueueOutcome::Enqueued { .. }
        ));

        let ticket = controller.claim_next_host_key().unwrap();

        assert_eq!(
            ticket.host_key_focus,
            crate::public_plugins::PanelHostKeyFocus::Host
        );
        assert!(!ticket.requires_content_focus());
        assert!(controller.main_content_lost_focus(false).is_some());
        assert!(controller.mark_host_key_ready_to_deliver(&ticket));
        assert!(controller.mark_host_key_delivered(&ticket, Instant::now() + HOST_KEY_ACK_TIMEOUT,));
    }

    #[test]
    fn host_key_focus_policy_calls_native_content_focus_only_for_content_strategy() {
        for (focus, expected_calls) in [
            (PanelHostKeyFocus::Content, 1),
            (PanelHostKeyFocus::Host, 0),
        ] {
            let calls = Cell::new(0);
            let ticket = HostKeyDeliveryTicket {
                session_epoch: 1,
                content_label: "content".into(),
                route_sequence: 1,
                declaration: PanelHostKeyDeclaration::Tab,
                key: PluginPanelHostKey::Tab,
                ctrl_key: false,
                meta_key: false,
                shift_key: false,
                alt_key: false,
                host_key_focus: focus,
            };

            assert_eq!(
                focus_host_key_content_if_required(&ticket, || {
                    calls.set(calls.get() + 1);
                    Ok::<_, ()>(())
                }),
                Ok(())
            );
            assert_eq!(calls.get(), expected_calls);
        }
    }

    #[test]
    fn expected_window_transfer_blur_does_not_create_app_hide_ticket() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();

        assert!(controller.main_content_got_focus());
        assert!(controller.main_content_lost_focus(true).is_none());
        assert_eq!(controller.live_identity(), Some(identity));
    }

    #[test]
    fn host_hide_invalidates_pending_panel_focus_loss() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert_content_visible(&controller, &identity);

        assert!(controller.content_got_focus(&identity.content_label, identity.session_epoch));
        let ticket = controller
            .content_lost_focus(&identity.content_label, identity.session_epoch)
            .unwrap();
        controller.host_hidden();

        assert!(!controller.confirm_app_blur(&ticket));
        assert!(controller.live_identity().is_none());
    }

    #[test]
    fn stale_blur_from_previous_show_generation_cannot_hide_reopened_panel() {
        let controller = PluginPanelController::default();
        let first_show = controller.host_shown().unwrap();
        let first = controller.open_session(owner("a")).unwrap();
        assert_content_visible(&controller, &first);
        assert!(controller.main_content_got_focus_for_show(first_show));
        let stale_ticket = controller
            .main_content_lost_focus_for_show(first_show, false)
            .unwrap();

        controller.host_hidden();
        let second_show = controller.host_shown().unwrap();
        let second = controller.open_session(owner("b")).unwrap();
        assert_content_visible(&controller, &second);
        assert!(controller.main_content_got_focus_for_show(second_show));

        assert!(!controller.confirm_app_blur(&stale_ticket));
        assert!(controller
            .main_content_lost_focus_for_show(first_show, false)
            .is_none());
        assert_eq!(controller.live_identity(), Some(second.clone()));

        let real_blur = controller
            .main_content_lost_focus_for_show(second_show, false)
            .unwrap();
        assert_eq!(real_blur.session_epoch, Some(second.session_epoch));
        assert!(second.session_epoch > first.session_epoch);
        assert!(controller.confirm_app_blur_with_native_focus(&real_blur, false));
    }

    #[test]
    fn native_foreground_ownership_blocks_late_blur_confirmation() {
        let controller = PluginPanelController::default();
        let show = controller.host_shown().unwrap();
        let identity = controller.open_session(owner("a")).unwrap();
        assert_content_visible(&controller, &identity);
        assert!(controller.main_content_got_focus_for_show(show));

        let blur = controller
            .main_content_lost_focus_for_show(show, false)
            .unwrap();

        assert!(!controller.confirm_app_blur_with_native_focus(&blur, true));
        assert!(controller.confirm_app_blur_with_native_focus(&blur, false));
        assert_eq!(blur.session_epoch, Some(identity.session_epoch));
    }

    #[test]
    fn repeated_reopen_cycles_reject_previous_generation_main_blurs() {
        let controller = PluginPanelController::default();
        let mut previous_show = None;

        for index in 0..20 {
            let show = controller.host_shown().unwrap();
            let request = format!("cycle-{index}");
            let identity = controller.open_session(owner(&request)).unwrap();
            assert_content_visible(&controller, &identity);
            assert!(controller.main_content_got_focus_for_show(show));

            if let Some(old_show) = previous_show {
                assert!(controller
                    .main_content_lost_focus_for_show(old_show, false)
                    .is_none());
                assert_eq!(controller.live_identity(), Some(identity.clone()));
            }

            let blur = controller
                .main_content_lost_focus_for_show(show, false)
                .unwrap();
            assert!(controller.confirm_app_blur_with_native_focus(&blur, false));
            controller.host_hidden();
            previous_show = Some(show);
        }
    }

    #[test]
    fn host_input_focus_current_request_acks_only_the_confirmed_main_revision() {
        let controller = PluginPanelController::default();
        let session = controller.open_session(owner("a")).unwrap();
        assert!(controller.content_got_focus(&session.content_label, session.session_epoch));

        let request = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .unwrap();
        assert_focus_advanced(controller.claim_host_input_focus(request));
        assert_focus_advanced(controller.confirm_native_host_input_focus(request, Instant::now()));
        assert!(controller.ack_host_input_focus(request, true).unwrap());
        assert_eq!(
            controller.wait_host_input_focus(request),
            Ok(HostInputFocusOutcome::Focused)
        );
        assert_eq!(controller.live_identity(), Some(session));
    }

    #[test]
    fn host_input_focus_latest_request_supersedes_the_previous_waiter() {
        let controller = PluginPanelController::default();
        let session = controller.open_session(owner("a")).unwrap();

        let first = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .unwrap();
        let second = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .unwrap();

        assert!(second.focus_request_id > first.focus_request_id);
        assert_eq!(
            controller.wait_host_input_focus(first),
            Ok(HostInputFocusOutcome::Noop)
        );
        assert_eq!(
            controller.claim_host_input_focus(first),
            Ok(HostInputFocusAdvance::Noop)
        );
        assert_focus_advanced(controller.claim_host_input_focus(second));
    }

    #[test]
    fn host_input_focus_current_timeout_fails_but_stale_timeout_is_a_noop() {
        let controller = PluginPanelController::default();
        let session = controller.open_session(owner("a")).unwrap();
        let current = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                Instant::now(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            controller.wait_host_input_focus(current),
            Ok(HostInputFocusOutcome::Failed)
        );

        let stale = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                Instant::now(),
            )
            .unwrap()
            .unwrap();
        let replacement = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            controller.wait_host_input_focus(stale),
            Ok(HostInputFocusOutcome::Noop)
        );
        assert_focus_advanced(controller.claim_host_input_focus(replacement));
    }

    #[test]
    fn host_input_focus_terminal_ack_survives_a_newer_prepare() {
        for (focused, lose_focus, expired, expected) in [
            (false, false, false, HostInputFocusOutcome::Failed),
            (true, true, false, HostInputFocusOutcome::Failed),
            (true, false, true, HostInputFocusOutcome::Failed),
            (true, false, false, HostInputFocusOutcome::Focused),
        ] {
            let controller = PluginPanelController::default();
            let session = controller.open_session(owner("a")).unwrap();
            assert_content_visible(&controller, &session);
            assert!(controller.content_got_focus(&session.content_label, session.session_epoch));
            let deadline = focus_deadline();
            let first = controller
                .prepare_host_input_focus(&session.content_label, session.session_epoch, deadline)
                .unwrap()
                .unwrap();
            assert_focus_advanced(controller.claim_host_input_focus(first));
            assert_focus_advanced(
                controller.confirm_native_host_input_focus(first, Instant::now()),
            );
            let blur = lose_focus.then(|| controller.main_content_lost_focus(false).unwrap());
            let ack_time = if expired { deadline } else { Instant::now() };
            assert!(controller
                .ack_host_input_focus_at(first, focused, ack_time)
                .unwrap());

            let second = controller
                .prepare_host_input_focus(
                    &session.content_label,
                    session.session_epoch,
                    focus_deadline(),
                )
                .unwrap()
                .unwrap();
            assert_eq!(controller.wait_host_input_focus(first), Ok(expected));
            assert_focus_advanced(controller.claim_host_input_focus(second));
            if let Some(blur) = blur {
                assert!(controller.confirm_app_blur(&blur));
            }
        }
    }

    #[test]
    fn host_input_focus_terminal_ack_survives_session_teardown() {
        let controller = PluginPanelController::default();
        let session = controller.open_session(owner("a")).unwrap();
        let request = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .unwrap();
        assert_focus_advanced(controller.claim_host_input_focus(request));
        assert_focus_advanced(controller.confirm_native_host_input_focus(request, Instant::now()));
        assert!(controller.ack_host_input_focus(request, false).unwrap());
        assert!(controller
            .teardown_session(Some(session.session_epoch))
            .is_some());
        assert_eq!(
            controller.wait_host_input_focus(request),
            Ok(HostInputFocusOutcome::Failed)
        );
    }

    #[test]
    fn host_input_focus_stale_caller_and_teardown_before_claim_are_noops() {
        let controller = PluginPanelController::default();
        let session = controller.open_session(owner("a")).unwrap();

        assert!(controller
            .prepare_host_input_focus(
                "plugin-panel-content-forged-s0000000000000001",
                session.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .is_none());
        assert!(controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch + 1,
                focus_deadline(),
            )
            .unwrap()
            .is_none());

        let request = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .unwrap();
        assert!(controller
            .teardown_session(Some(session.session_epoch))
            .is_some());
        assert_eq!(
            controller.claim_host_input_focus(request),
            Ok(HostInputFocusAdvance::Noop)
        );
        assert_eq!(
            controller.wait_host_input_focus(request),
            Ok(HostInputFocusOutcome::Noop)
        );
    }

    #[test]
    fn host_input_focus_claim_then_teardown_makes_late_confirm_and_ack_stale() {
        let controller = PluginPanelController::default();
        let session = controller.open_session(owner("a")).unwrap();
        assert_content_visible(&controller, &session);
        assert!(controller.main_content_got_focus());
        let blur = controller.main_content_lost_focus(false).unwrap();
        let request = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .unwrap();
        assert_focus_advanced(controller.claim_host_input_focus(request));

        assert!(controller
            .teardown_session(Some(session.session_epoch))
            .is_some());
        assert_eq!(
            controller.confirm_native_host_input_focus(request, Instant::now()),
            Ok(HostInputFocusAdvance::Noop)
        );
        assert!(!controller.ack_host_input_focus(request, true).unwrap());
        assert_eq!(
            controller.wait_host_input_focus(request),
            Ok(HostInputFocusOutcome::Noop)
        );
        assert!(controller.live_identity().is_none());
        assert!(!controller.confirm_app_blur(&blur));
    }

    #[test]
    fn host_input_focus_old_ack_and_timeout_cannot_touch_replacement_session() {
        let controller = PluginPanelController::default();
        let first = controller.open_session(owner("a")).unwrap();
        let first_deadline = focus_deadline();
        let request = controller
            .prepare_host_input_focus(&first.content_label, first.session_epoch, first_deadline)
            .unwrap()
            .unwrap();
        assert_focus_advanced(controller.claim_host_input_focus(request));
        assert_focus_advanced(controller.confirm_native_host_input_focus(request, Instant::now()));
        assert!(controller
            .teardown_session(Some(first.session_epoch))
            .is_some());
        let second = controller.open_session(owner("b")).unwrap();
        let replacement = controller
            .prepare_host_input_focus(
                &second.content_label,
                second.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .unwrap();

        assert!(!controller
            .ack_host_input_focus_at(request, true, first_deadline)
            .unwrap());
        assert_eq!(
            controller.wait_host_input_focus(request),
            Ok(HostInputFocusOutcome::Noop)
        );
        assert_focus_advanced(controller.claim_host_input_focus(replacement));
        assert_focus_advanced(
            controller.confirm_native_host_input_focus(replacement, Instant::now()),
        );
        assert!(controller.ack_host_input_focus(replacement, true).unwrap());
        assert_eq!(
            controller.wait_host_input_focus(replacement),
            Ok(HostInputFocusOutcome::Focused)
        );
        assert_eq!(controller.live_identity(), Some(second));
    }

    #[test]
    fn host_input_focus_true_ack_after_real_blur_cannot_cancel_hide() {
        let controller = PluginPanelController::default();
        let session = controller.open_session(owner("a")).unwrap();
        assert_content_visible(&controller, &session);
        assert!(controller.content_got_focus(&session.content_label, session.session_epoch));
        let request = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .unwrap();
        assert_focus_advanced(controller.claim_host_input_focus(request));
        assert_focus_advanced(controller.confirm_native_host_input_focus(request, Instant::now()));

        let blur = controller.main_content_lost_focus(false).unwrap();
        assert!(controller.ack_host_input_focus(request, true).unwrap());
        assert_eq!(
            controller.wait_host_input_focus(request),
            Ok(HostInputFocusOutcome::Failed)
        );
        assert!(controller.confirm_app_blur(&blur));
    }

    #[test]
    fn host_input_focus_native_failure_preserves_existing_blur_ticket() {
        let controller = PluginPanelController::default();
        let session = controller.open_session(owner("a")).unwrap();
        assert_content_visible(&controller, &session);
        assert!(controller.main_content_got_focus());
        let blur = controller.main_content_lost_focus(false).unwrap();

        let request = controller
            .prepare_host_input_focus(
                &session.content_label,
                session.session_epoch,
                focus_deadline(),
            )
            .unwrap()
            .unwrap();
        assert_focus_advanced(controller.claim_host_input_focus(request));
        assert!(controller.fail_native_host_input_focus(request).unwrap());

        assert!(controller.confirm_app_blur(&blur));
    }

    #[test]
    fn plugin_mutation_teardown_only_removes_the_matching_live_session() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();

        assert!(controller.teardown_plugin("com.uipilot.other").is_none());
        assert_eq!(controller.live_identity(), Some(identity.clone()));
        assert_eq!(
            controller.teardown_plugin("com.uipilot.demo-panel"),
            Some(identity)
        );
        assert!(controller.live_identity().is_none());
    }

    fn pending_dispatch(
        request: &str,
        argument: &str,
        theme: PluginInvocationTheme,
    ) -> PendingDispatch {
        PendingDispatch {
            request_id: request.into(),
            submission_token: format!("token-{request}"),
            argument: argument.into(),
            theme,
            invoked_at: format!("t-{request}"),
        }
    }

    fn content_ready_session(controller: &PluginPanelController) -> PanelSessionIdentity {
        let identity = controller.open_session(owner("a")).unwrap();
        assert!(content_ready(
            controller,
            &identity.content_label,
            identity.session_epoch,
        ));
        identity
    }

    fn host_key_session(controller: &PluginPanelController) -> PanelSessionIdentity {
        let mut panel_owner = owner("host-key");
        panel_owner.host_keys = vec![
            PanelHostKeyDeclaration::ArrowDown,
            PanelHostKeyDeclaration::ArrowUp,
        ];
        let identity = controller.open_session(panel_owner).unwrap();
        assert!(controller.mark_ready(
            &identity.content_label,
            identity.session_epoch,
            true,
            false,
        ));
        identity
    }

    fn enter_host_key_session(controller: &PluginPanelController) -> PanelSessionIdentity {
        let mut panel_owner = owner("enter-host-key");
        panel_owner.host_keys = vec![PanelHostKeyDeclaration::Enter];
        let identity = controller.open_session(panel_owner).unwrap();
        assert!(controller.mark_ready(
            &identity.content_label,
            identity.session_epoch,
            true,
            false,
        ));
        identity
    }

    fn host_key_input(client_sequence: u64) -> HostKeyEnqueueInput {
        HostKeyEnqueueInput {
            client_sequence,
            declaration: PanelHostKeyDeclaration::ArrowDown,
            key: PluginPanelHostKey::ArrowDown,
            ctrl_key: false,
            meta_key: false,
            shift_key: false,
            alt_key: false,
        }
    }

    fn enter_host_key_input(client_sequence: u64) -> HostKeyEnqueueInput {
        HostKeyEnqueueInput {
            client_sequence,
            declaration: PanelHostKeyDeclaration::Enter,
            key: PluginPanelHostKey::Enter,
            ctrl_key: false,
            meta_key: false,
            shift_key: false,
            alt_key: false,
        }
    }

    fn host_key_chord(
        declaration: PanelHostKeyDeclaration,
        key: PluginPanelHostKey,
        ctrl_key: bool,
        meta_key: bool,
        shift_key: bool,
        alt_key: bool,
    ) -> HostKeyEnqueueInput {
        HostKeyEnqueueInput {
            client_sequence: 1,
            declaration,
            key,
            ctrl_key,
            meta_key,
            shift_key,
            alt_key,
        }
    }

    #[test]
    fn delete_host_key_requires_exact_chord() {
        let valid = host_key_chord(PanelHostKeyDeclaration::Delete, PluginPanelHostKey::Delete, false, false, false, false);
        assert!(valid.valid_chord());
        for invalid in [
            HostKeyEnqueueInput { ctrl_key: true, ..valid },
            HostKeyEnqueueInput { meta_key: true, ..valid },
            HostKeyEnqueueInput { shift_key: true, ..valid },
            HostKeyEnqueueInput { alt_key: true, ..valid },
            HostKeyEnqueueInput { key: PluginPanelHostKey::Enter, ..valid },
            HostKeyEnqueueInput { declaration: PanelHostKeyDeclaration::Enter, ..valid },
        ] { assert!(!invalid.valid_chord()); }
    }

    #[test]
    fn host_key_extended_chords_require_exact_modifiers() {
        assert!(host_key_chord(
            PanelHostKeyDeclaration::Tab,
            PluginPanelHostKey::Tab,
            false,
            false,
            false,
            false,
        )
        .valid_chord());
        assert!(!host_key_chord(
            PanelHostKeyDeclaration::Tab,
            PluginPanelHostKey::Tab,
            false,
            false,
            true,
            false,
        )
        .valid_chord());

        assert!(host_key_chord(
            PanelHostKeyDeclaration::ShiftTab,
            PluginPanelHostKey::Tab,
            false,
            false,
            true,
            false,
        )
        .valid_chord());
        assert!(!host_key_chord(
            PanelHostKeyDeclaration::ShiftTab,
            PluginPanelHostKey::Tab,
            false,
            false,
            false,
            false,
        )
        .valid_chord());

        assert!(host_key_chord(
            PanelHostKeyDeclaration::Enter,
            PluginPanelHostKey::Enter,
            false,
            false,
            false,
            false,
        )
        .valid_chord());
        assert!(!host_key_chord(
            PanelHostKeyDeclaration::Enter,
            PluginPanelHostKey::Enter,
            false,
            false,
            true,
            false,
        )
        .valid_chord());
        assert!(!host_key_chord(
            PanelHostKeyDeclaration::Enter,
            PluginPanelHostKey::Tab,
            false,
            false,
            false,
            false,
        )
        .valid_chord());
    }

    #[test]
    fn host_key_ready_gate_rejects_missing_receiver_and_sticky_empty_registration() {
        let controller = PluginPanelController::default();
        let mut required_owner = owner("required");
        required_owner.host_keys = vec![PanelHostKeyDeclaration::ArrowDown];
        let required = controller.open_session(required_owner).unwrap();
        assert!(!controller.mark_ready(
            &required.content_label,
            required.session_epoch,
            false,
            false,
        ));

        let empty = controller.open_session(owner("empty")).unwrap();
        assert!(!controller.mark_ready(&empty.content_label, empty.session_epoch, false, true,));
    }

    #[test]
    fn host_key_queue_is_expected_only_serial_and_queue_full_consumes_sequences() {
        let controller = PluginPanelController::default();
        let identity = host_key_session(&controller);
        let first = controller
            .enqueue_host_key(identity.session_epoch, host_key_input(1))
            .unwrap();
        assert_eq!(
            first.outcome,
            HostKeyEnqueueOutcome::Enqueued { route_sequence: 1 }
        );
        assert!(first.start_pump);
        let first_ticket = controller.claim_next_host_key().unwrap();
        assert!(controller.claim_next_host_key().is_none());
        assert!(controller.mark_host_key_ready_to_deliver(&first_ticket));
        assert!(controller
            .mark_host_key_delivered(&first_ticket, Instant::now() + HOST_KEY_ACK_TIMEOUT,));

        for sequence in 2..=9 {
            assert!(matches!(
                controller
                    .enqueue_host_key(identity.session_epoch, host_key_input(sequence))
                    .unwrap()
                    .outcome,
                HostKeyEnqueueOutcome::Enqueued { .. }
            ));
        }
        for sequence in [10, 11] {
            assert_eq!(
                controller
                    .enqueue_host_key(identity.session_epoch, host_key_input(sequence))
                    .unwrap()
                    .outcome,
                HostKeyEnqueueOutcome::DroppedQueueFull,
            );
        }
        assert_eq!(
            controller
                .enqueue_host_key(identity.session_epoch, host_key_input(9))
                .unwrap()
                .outcome,
            HostKeyEnqueueOutcome::Noop,
        );
        assert!(controller.ack_host_key(
            &identity.content_label,
            identity.session_epoch,
            first_ticket.route_sequence,
        ));
        assert_eq!(
            controller.finish_host_key_ack(&first_ticket, Instant::now()),
            HostKeyAckOutcome::Acknowledged,
        );
        assert!(controller.claim_next_host_key().is_some());
        assert!(matches!(
            controller
                .enqueue_host_key(identity.session_epoch, host_key_input(12))
                .unwrap()
                .outcome,
            HostKeyEnqueueOutcome::Enqueued { .. }
        ));

        let reordered = controller
            .enqueue_host_key(identity.session_epoch, host_key_input(14))
            .unwrap();
        assert_eq!(reordered.outcome, HostKeyEnqueueOutcome::ProtocolViolation);
        assert!(reordered.terminate_session);
    }

    #[test]
    fn host_key_ack_before_eval_returns_is_buffered() {
        let controller = PluginPanelController::default();
        let identity = host_key_session(&controller);
        controller
            .enqueue_host_key(identity.session_epoch, host_key_input(1))
            .unwrap();
        let ticket = controller.claim_next_host_key().unwrap();
        assert!(controller.mark_host_key_ready_to_deliver(&ticket));

        assert!(controller.ack_host_key(
            &identity.content_label,
            identity.session_epoch,
            ticket.route_sequence,
        ));
        assert!(controller.mark_host_key_delivered(&ticket, Instant::now() + HOST_KEY_ACK_TIMEOUT,));
        assert_eq!(
            controller.finish_host_key_ack(&ticket, Instant::now()),
            HostKeyAckOutcome::Acknowledged,
        );
    }

    #[test]
    fn enter_host_key_paste_ticket_is_single_use_without_breaking_ack() {
        let controller = PluginPanelController::default();
        let identity = enter_host_key_session(&controller);
        controller
            .enqueue_host_key(identity.session_epoch, enter_host_key_input(1))
            .unwrap();
        let ticket = controller.claim_next_host_key().unwrap();
        assert!(controller.mark_host_key_ready_to_deliver(&ticket));
        assert!(controller.mark_host_key_delivered(&ticket, Instant::now() + HOST_KEY_ACK_TIMEOUT,));

        let paste = controller
            .begin_enter_host_key_paste(
                &identity.content_label,
                identity.session_epoch,
                ticket.route_sequence,
            )
            .expect("paste ticket should be admitted");
        assert!(
            controller
                .begin_enter_host_key_paste(
                    &identity.content_label,
                    identity.session_epoch,
                    ticket.route_sequence,
                )
                .is_none(),
            "duplicate paste calls must be rejected before clipboard writes"
        );
        assert!(controller.cancel_enter_host_key_paste(paste));
        let paste = controller
            .begin_enter_host_key_paste(
                &identity.content_label,
                identity.session_epoch,
                ticket.route_sequence,
            )
            .expect("cancelled paste ticket should be retryable");
        assert!(controller.commit_enter_host_key_paste(paste));
        assert!(
            controller
                .begin_enter_host_key_paste(
                    &identity.content_label,
                    identity.session_epoch,
                    ticket.route_sequence,
                )
                .is_none(),
            "committed paste tickets stay consumed"
        );

        assert!(controller.ack_host_key(
            &identity.content_label,
            identity.session_epoch,
            ticket.route_sequence,
        ));
        assert_eq!(
            controller.finish_host_key_ack(&ticket, Instant::now()),
            HostKeyAckOutcome::Acknowledged,
        );
    }

    #[test]
    fn host_key_ack_timeout_disarms_without_overlapping_the_next_delivery() {
        let controller = PluginPanelController::default();
        let identity = host_key_session(&controller);
        controller
            .enqueue_host_key(identity.session_epoch, host_key_input(1))
            .unwrap();
        controller
            .enqueue_host_key(identity.session_epoch, host_key_input(2))
            .unwrap();
        let ticket = controller.claim_next_host_key().unwrap();
        assert!(controller.mark_host_key_ready_to_deliver(&ticket));
        assert!(controller.mark_host_key_delivered(&ticket, Instant::now()));
        assert_eq!(
            controller.finish_host_key_ack(&ticket, Instant::now()),
            HostKeyAckOutcome::TimedOut,
        );
        assert!(controller.claim_next_host_key().is_none());
        assert_eq!(
            controller
                .enqueue_host_key(identity.session_epoch, host_key_input(3))
                .unwrap()
                .outcome,
            HostKeyEnqueueOutcome::Noop,
        );
    }

    #[test]
    fn host_key_counters_and_stale_sessions_fail_closed_without_wrap() {
        let controller = PluginPanelController::default();
        let first = host_key_session(&controller);
        assert!(controller.set_host_key_sequences(first.session_epoch, u64::MAX, 1));
        let exhausted_client = controller
            .enqueue_host_key(first.session_epoch, host_key_input(u64::MAX))
            .unwrap();
        assert_eq!(
            exhausted_client.outcome,
            HostKeyEnqueueOutcome::ProtocolViolation
        );
        assert!(exhausted_client.terminate_session);

        let second = host_key_session(&controller);
        assert_eq!(
            controller
                .enqueue_host_key(first.session_epoch, host_key_input(1))
                .unwrap()
                .outcome,
            HostKeyEnqueueOutcome::Noop,
        );
        assert!(controller.set_host_key_sequences(second.session_epoch, 1, u64::MAX));
        let exhausted_route = controller
            .enqueue_host_key(second.session_epoch, host_key_input(1))
            .unwrap();
        assert_eq!(
            exhausted_route.outcome,
            HostKeyEnqueueOutcome::ProtocolViolation
        );
        assert!(exhausted_route.terminate_session);
    }

    #[test]
    fn panel_bootstrap_registers_one_host_key_handler_and_acks_after_settlement() {
        let bootstrap = PUBLIC_PANEL_BOOTSTRAP_TEMPLATE.replace("\r\n", "\n");
        for required in [
            "onHostKey(next)",
            "hostKeyRegistrationViolation = true",
            "__UIPILOT_PLUGIN_PANEL_HOST_KEY__",
            "await hostKeyHandler(deepFreeze(event))",
            "finally",
            "plugin_panel_host_key_ack",
        ] {
            assert!(
                bootstrap.contains(required),
                "missing bootstrap fragment: {required}"
            );
        }
    }

    #[test]
    fn panel_hide_ticket_observed_and_commit_orders_hide_exactly_once() {
        let controller = PluginPanelController::default();
        let observed_session = content_ready_session(&controller);
        let observed = controller
            .admit_hide(
                &observed_session.content_label,
                observed_session.session_epoch,
            )
            .unwrap()
            .unwrap();
        assert!(controller.observe_hide(observed));
        assert!(controller.claim_hide_commit(observed).is_some());
        assert!(controller.claim_hide_commit(observed).is_none());
        assert!(!controller.observe_hide(observed));

        let commit_first_session = content_ready_session(&controller);
        let commit_first = controller
            .admit_hide(
                &commit_first_session.content_label,
                commit_first_session.session_epoch,
            )
            .unwrap()
            .unwrap();
        assert!(controller.claim_hide_commit(commit_first).is_some());
        assert!(!controller.observe_hide(commit_first));
        assert!(controller.claim_hide_commit(commit_first).is_none());
    }

    #[test]
    fn failed_panel_hide_commit_releases_ticket_for_same_session_retry() {
        let controller = PluginPanelController::default();
        let session = content_ready_session(&controller);
        let first = controller
            .admit_hide(&session.content_label, session.session_epoch)
            .unwrap()
            .unwrap();
        assert!(controller.claim_hide_commit(first).is_some());

        assert_eq!(
            finish_committed_panel_hide(&controller, first, Err(())),
            Err(())
        );

        let retry = controller
            .admit_hide(&session.content_label, session.session_epoch)
            .unwrap()
            .unwrap();
        assert!(controller.claim_hide_commit(retry).is_some());
        let replacement = content_ready_session(&controller);
        let replacement_ticket = controller
            .admit_hide(&replacement.content_label, replacement.session_epoch)
            .unwrap()
            .unwrap();
        assert!(!controller.fail_hide_commit(retry));
        assert!(controller.claim_hide_commit(replacement_ticket).is_some());
    }

    #[test]
    fn panel_hide_paths_use_the_native_main_window_registry() {
        let source = include_str!("plugin_panel.rs").replace("\r\n", "\n");
        for function_name in [
            "fn schedule_app_blur(",
            "fn schedule_host_key_terminal_hide(",
            "fn schedule_committed_panel_hide(",
        ] {
            let body = source
                .split(function_name)
                .nth(1)
                .and_then(|tail| tail.split("\n}\n").next())
                .expect("panel hide function must exist");
            assert!(body.contains("get_window(\"main\")"));
            assert!(!body.contains("get_webview_window(\"main\")"));
        }
    }

    #[test]
    fn panel_hide_fallback_is_phase_specific_and_stale_after_new_session() {
        let controller = PluginPanelController::default();
        let admitted_session = content_ready_session(&controller);
        let admitted = controller
            .admit_hide(
                &admitted_session.content_label,
                admitted_session.session_epoch,
            )
            .unwrap()
            .unwrap();
        assert!(controller
            .claim_hide_fallback(admitted, PanelHideTicketPhase::Observed)
            .is_none());
        assert!(controller
            .claim_hide_fallback(admitted, PanelHideTicketPhase::Admitted)
            .is_some());

        let observed_session = content_ready_session(&controller);
        let observed = controller
            .admit_hide(
                &observed_session.content_label,
                observed_session.session_epoch,
            )
            .unwrap()
            .unwrap();
        assert!(controller.observe_hide(observed));
        assert!(controller
            .claim_hide_fallback(observed, PanelHideTicketPhase::Admitted)
            .is_none());
        assert!(controller
            .claim_hide_fallback(observed, PanelHideTicketPhase::Observed)
            .is_some());

        let stale_session = content_ready_session(&controller);
        let stale = controller
            .admit_hide(&stale_session.content_label, stale_session.session_epoch)
            .unwrap()
            .unwrap();
        let replacement = content_ready_session(&controller);
        assert_ne!(stale.session_epoch, replacement.session_epoch);
        assert!(controller
            .claim_hide_fallback(stale, PanelHideTicketPhase::Admitted)
            .is_none());
    }

    #[test]
    fn panel_hide_ticket_exhaustion_fails_closed_without_reuse() {
        let controller = PluginPanelController::default();
        let session = content_ready_session(&controller);
        controller.set_next_hide_ticket_id(u64::MAX);
        assert_eq!(
            controller.admit_hide(&session.content_label, session.session_epoch),
            Err(PanelSettlementError::Unavailable),
        );
    }

    #[test]
    fn panel_bootstrap_hide_and_escape_follow_the_frozen_ordering() {
        let bootstrap = PUBLIC_PANEL_BOOTSTRAP_TEMPLATE.replace("\r\n", "\n");
        let resolve = bootstrap
            .find("resolve();")
            .expect("hide Promise resolve is missing");
        let observed = bootstrap
            .find("plugin_panel_request_hide_admit_observed")
            .expect("observed invoke is missing");
        let commit = bootstrap
            .find("setTimeout(() =>")
            .expect("next-macrotask commit is missing");
        assert!(resolve < observed && observed < commit);
        for required in [
            "plugin_panel_request_hide_admit",
            "plugin_panel_request_hide_commit",
            "addEventListener('keydown'",
            "queueMicrotask(() =>",
            "dialog[open]",
            "event.defaultPrevented",
            "capture: true",
        ] {
            assert!(
                bootstrap.contains(required),
                "missing hide fragment: {required}"
            );
        }
    }

    #[test]
    fn not_ready_keeps_only_latest_pending_argument() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("a", "one", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Buffered
        );
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("b", "two", PluginInvocationTheme::Light),
                )
                .unwrap(),
            QueueDispatchOutcome::Buffered
        );
        assert!(content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch,
        ));
        let pending = controller
            .promote_pending_dispatch(identity.session_epoch)
            .unwrap();
        assert_eq!(pending.request_id, "b");
        assert_eq!(pending.argument, "two");
        assert!(controller
            .promote_pending_dispatch(identity.session_epoch)
            .is_none());
    }

    #[test]
    fn pending_dispatch_stores_argument_only_for_runtime_after_ready() {
        let source = include_str!("plugin_panel.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("plugin panel test module marker is missing");
        assert!(production.contains("struct PendingDispatch"));
        assert!(!production.contains("struct PendingArgument"));
        assert!(!production.contains("pending.data"));
        assert!(production.contains("pub(crate) fn promote_pending_dispatch"));
        assert!(production.contains("pub(crate) fn queue_dispatch"));
        assert!(production.contains("pub(crate) fn claim_delivery_settlement"));
        assert!(!production.contains("pub(crate) fn buffer_pending_dispatch"));
        assert!(!production.contains("pub(crate) fn bind_submission"));
        assert!(!production.contains("drain_pending_updates"));
        assert!(!production.contains("submit_update"));
    }

    #[test]
    fn first_runtime_delivery_settles_after_content_ready_without_spurious_ack() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert!(content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch,
        ));
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("a", "hello", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(!content_ack(
            &controller,
            &identity.content_label,
            identity.session_epoch,
            "a"
        ));
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "a", "token-a")
            .is_ok());
    }

    #[test]
    fn ready_admission_discards_stale_pending_before_later_promotion() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("b", "buffered", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Buffered
        );
        assert!(content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch,
        ));
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("c", "ready", PluginInvocationTheme::Light),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(controller
            .promote_pending_dispatch(identity.session_epoch)
            .is_none());
        assert_eq!(
            controller.claim_delivery_settlement(identity.session_epoch, "b", "token-b"),
            Err(PanelSettlementError::Stale)
        );
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "c", "token-c")
            .is_ok());
    }

    #[test]
    fn promote_pending_binds_atomically_and_later_ready_supersedes() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("b", "buffered", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Buffered
        );
        assert!(content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch,
        ));
        let promoted = controller
            .promote_pending_dispatch(identity.session_epoch)
            .unwrap();
        assert_eq!(promoted.request_id, "b");
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("c", "ready", PluginInvocationTheme::Light),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert_eq!(
            controller.claim_delivery_settlement(identity.session_epoch, "b", "token-b"),
            Err(PanelSettlementError::Stale)
        );
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "c", "token-c")
            .is_ok());
    }

    #[test]
    fn superseding_queue_dispatch_invalidates_stale_runtime_settlement() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("a", "one", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("b", "two", PluginInvocationTheme::Light),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert_eq!(
            controller.claim_delivery_settlement(identity.session_epoch, "a", "token-a"),
            Err(PanelSettlementError::Stale)
        );
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "b", "token-b")
            .is_ok());
    }

    #[test]
    fn runtime_admission_cannot_reverse_newer_enter_order() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        controller
            .queue_dispatch(
                identity.session_epoch,
                pending_dispatch("b", "two", PluginInvocationTheme::Light),
            )
            .unwrap();
        controller
            .queue_dispatch(
                identity.session_epoch,
                pending_dispatch("c", "three", PluginInvocationTheme::Dark),
            )
            .unwrap();

        assert!(matches!(
            controller.admit_current_dispatch(
                identity.session_epoch,
                "b",
                "token-b",
                || Ok::<_, ()>("B"),
            ),
            Err(PanelAdmissionError::Stale)
        ));
        assert_eq!(
            controller
                .admit_current_dispatch(
                    identity.session_epoch,
                    "c",
                    "token-c",
                    || Ok::<_, ()>("C"),
                )
                .unwrap(),
            "C"
        );
    }

    #[test]
    fn concurrent_enter_admissions_keep_single_current_token() {
        use std::{
            sync::{Arc, Barrier},
            thread,
        };

        let controller = Arc::new(PluginPanelController::default());
        let identity = content_ready_session(&controller);
        let epoch = identity.session_epoch;
        let barrier = Arc::new(Barrier::new(2));
        let first = {
            let controller = Arc::clone(&controller);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                controller.queue_dispatch(
                    epoch,
                    PendingDispatch {
                        request_id: "a".into(),
                        submission_token: "token-a".into(),
                        argument: "a".into(),
                        theme: PluginInvocationTheme::Dark,
                        invoked_at: "t0".into(),
                    },
                )
            })
        };
        let second = {
            let controller = Arc::clone(&controller);
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                controller.queue_dispatch(
                    epoch,
                    PendingDispatch {
                        request_id: "b".into(),
                        submission_token: "token-b".into(),
                        argument: "b".into(),
                        theme: PluginInvocationTheme::Light,
                        invoked_at: "t1".into(),
                    },
                )
            })
        };
        assert_eq!(first.join().unwrap().unwrap(), QueueDispatchOutcome::Ready);
        assert_eq!(second.join().unwrap().unwrap(), QueueDispatchOutcome::Ready);
        let accepts_a = controller.accepted_submission_token(epoch, "token-a");
        let accepts_b = controller.accepted_submission_token(epoch, "token-b");
        assert_ne!(accepts_a, accepts_b);
        if accepts_a {
            assert!(controller
                .claim_delivery_settlement(epoch, "b", "token-b")
                .is_err());
            assert!(controller
                .claim_delivery_settlement(epoch, "a", "token-a")
                .is_ok());
        } else {
            assert!(controller
                .claim_delivery_settlement(epoch, "a", "token-a")
                .is_err());
            assert!(controller
                .claim_delivery_settlement(epoch, "b", "token-b")
                .is_ok());
        }
    }

    #[test]
    fn ready_and_ack_are_bound_to_exact_label_request_and_session_epoch() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("request-1")).unwrap();
        assert!(!content_ready(
            &controller,
            "plugin-panel-content-forged",
            identity.session_epoch
        ));
        assert!(!content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch + 1
        ));
        assert!(content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch
        ));
        assert!(!content_ack(
            &controller,
            &identity.content_label,
            identity.session_epoch,
            "wrong-request"
        ));
        assert!(!content_ack(
            &controller,
            &identity.content_label,
            identity.session_epoch,
            "request-1"
        ));
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("request-1", "hello", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "request-1", "token-request-1")
            .is_ok());
        assert!(content_ack(
            &controller,
            &identity.content_label,
            identity.session_epoch,
            "request-1"
        ));
        controller.teardown_session(Some(identity.session_epoch));
        assert!(!content_ack(
            &controller,
            &identity.content_label,
            identity.session_epoch,
            "request-1"
        ));
    }

    #[test]
    fn stale_ack_from_previous_session_cannot_complete_new_session() {
        let controller = PluginPanelController::default();
        let first = controller.open_session(owner("a")).unwrap();
        let label = first.content_label.clone();
        let stale_epoch = first.session_epoch;
        assert!(content_ready(&controller, &label, stale_epoch));
        controller.teardown_session(None);
        let second = controller.open_session(owner("b")).unwrap();
        assert_ne!(second.content_label, label);
        assert!(!content_ack(&controller, &label, stale_epoch, "a"));
        assert!(content_ready(
            &controller,
            &second.content_label,
            second.session_epoch
        ));
        assert_eq!(
            controller
                .queue_dispatch(
                    second.session_epoch,
                    pending_dispatch("b", "hello", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(controller
            .claim_delivery_settlement(second.session_epoch, "b", "token-b")
            .is_ok());
        assert!(content_ack(
            &controller,
            &second.content_label,
            second.session_epoch,
            "b"
        ));
    }

    #[test]
    fn stale_ready_from_previous_session_cannot_unlock_new_session() {
        let controller = PluginPanelController::default();
        let first = controller.open_session(owner("a")).unwrap();
        let label = first.content_label.clone();
        let stale_epoch = first.session_epoch;
        controller.teardown_session(None);
        let second = controller.open_session(owner("b")).unwrap();
        assert_ne!(second.content_label, label);
        assert_ne!(second.session_epoch, stale_epoch);
        assert!(!content_ready(&controller, &label, stale_epoch));
        assert!(content_ready(
            &controller,
            &second.content_label,
            second.session_epoch
        ));
    }

    #[test]
    fn submission_token_is_bound_to_live_session() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert!(controller.accepted_submission_token(identity.session_epoch, "token-a"));
        assert!(content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch,
        ));
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("b", "two", PluginInvocationTheme::Light),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(!controller.accepted_submission_token(identity.session_epoch, "token-a"));
        assert!(controller.accepted_submission_token(identity.session_epoch, "token-b"));
    }

    #[test]
    fn settled_ready_requires_ack_settlement_and_claims_exact_ticket_once() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        let ticket =
            claim_panel_delivery(&controller, identity.session_epoch, "a", "token-a").unwrap();
        let emitted = std::cell::Cell::new(0);
        let publish = || {
            emitted.set(emitted.get() + 1);
            Ok::<_, ()>(())
        };
        assert!(!controller
            .publish_settled_ready(&identity, &ticket, publish)
            .unwrap());
        assert!(content_ack(
            &controller,
            &identity.content_label,
            identity.session_epoch,
            "a"
        ));
        assert!(!controller
            .publish_settled_ready(&identity, &ticket, publish)
            .unwrap());
        controller
            .wait_until_acked(identity.session_epoch, "a", Duration::from_secs(1))
            .unwrap();
        let mut wrong = ticket.clone();
        wrong.submission_token = "wrong".into();
        assert!(!controller
            .publish_settled_ready(&identity, &wrong, publish)
            .unwrap());
        let mut wrong_owner = identity.clone();
        wrong_owner.generation += 1;
        assert!(!controller
            .publish_settled_ready(&wrong_owner, &ticket, publish)
            .unwrap());
        assert!(controller
            .publish_settled_ready(&identity, &ticket, publish)
            .unwrap());
        controller
            .wait_until_acked(identity.session_epoch, "a", Duration::from_secs(1))
            .unwrap();
        assert!(!controller
            .publish_settled_ready(&identity, &ticket, publish)
            .unwrap());
        assert_eq!(emitted.get(), 1);
        controller.teardown_session(None);
        assert!(!controller
            .publish_settled_ready(&identity, &ticket, publish)
            .unwrap());
    }

    #[test]
    fn panel_images_only_publish_latest_after_settled_ready_and_never_duplicate() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        controller.configure_images(identity.session_epoch, None).unwrap();
        let image = crate::launcher_image::normalize_rgba(1,1,&[1,2,3,255]).unwrap();
        {
            let core = controller.core.lock().unwrap();
            let images = core.session.as_ref().unwrap().images.as_ref().unwrap();
            images.replace(Some(image.clone())).unwrap();
            images.replace(Some(image)).unwrap();
        }
        assert!(!controller.publish_image_change(identity.session_epoch, |_,_| panic!("not Ready")).unwrap());
        let ticket = claim_panel_delivery(&controller,identity.session_epoch,"a","token-a").unwrap();
        assert!(content_ack(&controller,&identity.content_label,identity.session_epoch,"a"));
        controller.wait_until_acked(identity.session_epoch,"a",Duration::from_secs(1)).unwrap();
        assert!(!controller.publish_image_change(identity.session_epoch, |_,_| panic!("Ready not published")).unwrap());
        controller.publish_settled_ready(&identity,&ticket,|| Ok(())).unwrap();
        assert!(controller.publish_image_change(identity.session_epoch, |_,event| { assert_eq!(event.revision,"3"); assert!(event.image.is_some()); Ok(()) }).unwrap());
        assert!(!controller.publish_image_change(identity.session_epoch, |_,_| panic!("duplicate")).unwrap());
        controller.host_hidden();
        assert!(!controller.publish_image_change(identity.session_epoch, |_,_| panic!("hidden")).unwrap());
    }

    #[test]
    fn settled_ready_waits_for_delayed_ack_and_serializes_publication_with_teardown() {
        let controller = Arc::new(PluginPanelController::default());
        let identity = content_ready_session(&controller);
        let ticket =
            claim_panel_delivery(&controller, identity.session_epoch, "a", "token-a").unwrap();
        let (tx, rx) = mpsc::channel();
        let worker = controller.clone();
        let worker_identity = identity.clone();
        let join = std::thread::spawn(move || {
            worker
                .wait_until_acked(worker_identity.session_epoch, "a", Duration::from_secs(3))
                .unwrap();
            worker
                .publish_settled_ready(&worker_identity, &ticket, || {
                    // Replacement/teardown takes the same gate; no gap after claim.
                    assert!(worker.core.try_lock().is_err());
                    tx.send(()).unwrap();
                    Ok(())
                })
                .unwrap()
        });
        assert!(rx.recv_timeout(Duration::from_millis(510)).is_err());
        content_ack(
            &controller,
            &identity.content_label,
            identity.session_epoch,
            "a",
        );
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(join.join().unwrap());
    }

    #[test]
    fn settled_ready_suppresses_buffered_and_promoted_replacements() {
        for promote in [false, true] {
            let controller = PluginPanelController::default();
            let identity = content_ready_session(&controller);
            let a =
                claim_panel_delivery(&controller, identity.session_epoch, "a", "token-a").unwrap();
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("b", "two", PluginInvocationTheme::Light),
                )
                .unwrap();
            content_ack(
                &controller,
                &identity.content_label,
                identity.session_epoch,
                "a",
            );
            controller
                .wait_until_acked(identity.session_epoch, "a", Duration::from_secs(1))
                .unwrap();
            if promote {
                controller
                    .promote_pending_dispatch(identity.session_epoch)
                    .unwrap();
            }
            assert!(!controller
                .publish_settled_ready(&identity, &a, || panic!("stale A published"))
                .unwrap());
            if !promote {
                controller
                    .promote_pending_dispatch(identity.session_epoch)
                    .unwrap();
            }
            let b =
                claim_panel_delivery(&controller, identity.session_epoch, "b", "token-b").unwrap();
            content_ack(
                &controller,
                &identity.content_label,
                identity.session_epoch,
                "b",
            );
            controller
                .wait_until_acked(identity.session_epoch, "b", Duration::from_secs(1))
                .unwrap();
            assert!(controller
                .publish_settled_ready(&identity, &b, || Ok::<_, ()>(()))
                .unwrap());
            controller.teardown_plugin(&identity.plugin_id);
            let replacement = controller.open_session(owner("c")).unwrap();
            assert_ne!(replacement.session_epoch, identity.session_epoch);
            assert!(!controller
                .publish_settled_ready(&identity, &b, || panic!("revoked published"))
                .unwrap());
        }
    }

    #[test]
    fn pending_buffered_during_ack_survives_until_runtime_dispatch() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert!(content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch
        ));
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("a", "one", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "a", "token-a")
            .is_ok());
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("b", "two", PluginInvocationTheme::Light),
                )
                .unwrap(),
            QueueDispatchOutcome::Buffered
        );
        assert!(content_ack(
            &controller,
            &identity.content_label,
            identity.session_epoch,
            "a"
        ));
        assert!(controller
            .wait_until_acked(identity.session_epoch, "a", Duration::from_secs(1))
            .is_ok());
        let pending = controller
            .promote_pending_dispatch(identity.session_epoch)
            .unwrap();
        assert_eq!(pending.request_id, "b");
        assert_eq!(pending.argument, "two");
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "b", "token-b")
            .is_ok());
    }

    #[test]
    fn only_latest_buffered_enter_becomes_runtime_dispatchable() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        controller
            .queue_dispatch(
                identity.session_epoch,
                pending_dispatch("a", "one", PluginInvocationTheme::Dark),
            )
            .unwrap();
        controller
            .claim_delivery_settlement(identity.session_epoch, "a", "token-a")
            .unwrap();
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("b", "two", PluginInvocationTheme::Light),
                )
                .unwrap(),
            QueueDispatchOutcome::Buffered
        );
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("c", "three", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Buffered
        );
        assert!(content_ack(
            &controller,
            &identity.content_label,
            identity.session_epoch,
            "a"
        ));
        controller
            .wait_until_acked(identity.session_epoch, "a", Duration::from_secs(1))
            .unwrap();

        assert_eq!(
            controller.wait_until_dispatchable(
                identity.session_epoch,
                "b",
                "token-b",
                Duration::from_secs(1),
            ),
            Err(PanelSettlementError::Stale)
        );
        let promoted = controller
            .wait_until_dispatchable(
                identity.session_epoch,
                "c",
                "token-c",
                Duration::from_secs(1),
            )
            .unwrap();
        assert_eq!(promoted.argument, "three");
    }

    #[test]
    fn buffered_enter_is_stale_after_panel_teardown() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        controller
            .queue_dispatch(
                identity.session_epoch,
                pending_dispatch("a", "one", PluginInvocationTheme::Dark),
            )
            .unwrap();
        controller
            .claim_delivery_settlement(identity.session_epoch, "a", "token-a")
            .unwrap();
        controller
            .queue_dispatch(
                identity.session_epoch,
                pending_dispatch("b", "two", PluginInvocationTheme::Light),
            )
            .unwrap();
        controller.teardown_session(Some(identity.session_epoch));

        assert_eq!(
            controller.wait_until_dispatchable(
                identity.session_epoch,
                "b",
                "token-b",
                Duration::from_secs(1),
            ),
            Err(PanelSettlementError::Stale)
        );
    }

    #[test]
    fn late_submission_after_teardown_is_ignored() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        controller.teardown_session(Some(identity.session_epoch));
        assert!(controller
            .queue_dispatch(
                identity.session_epoch,
                pending_dispatch("late", "x", PluginInvocationTheme::Dark),
            )
            .is_err());
    }

    #[test]
    fn empty_argument_is_a_valid_panel_submission() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        let dispatch = pending_dispatch("empty", "", PluginInvocationTheme::Dark);
        assert_eq!(dispatch.argument, "");
        assert_eq!(
            controller
                .queue_dispatch(identity.session_epoch, dispatch)
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "empty", "token-empty")
            .is_ok());
    }

    #[test]
    fn queue_dispatch_buffers_before_ready_and_promotes_after_content_ready() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        let dispatch = pending_dispatch("a", "hello", PluginInvocationTheme::Dark);
        assert_eq!(
            queue_dispatch(&controller, identity.session_epoch, dispatch.clone()).unwrap(),
            QueueDispatchOutcome::Buffered
        );
        assert!(content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch
        ));
        let promoted = controller
            .promote_pending_dispatch(identity.session_epoch)
            .unwrap();
        assert_eq!(promoted.request_id, "a");
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "a", "token-a")
            .is_ok());
    }

    #[test]
    fn claim_panel_delivery_returns_stale_when_submission_superseded() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("a", "one", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("b", "two", PluginInvocationTheme::Light),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert_eq!(
            claim_panel_delivery(&controller, identity.session_epoch, "a", "token-a"),
            Err(PanelSettlementError::Stale)
        );
    }

    #[test]
    fn native_delivery_failure_is_stale_after_claimed_session_teardown() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("a", "one", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        let ticket =
            claim_panel_delivery(&controller, identity.session_epoch, "a", "token-a").unwrap();
        controller.teardown_session(Some(identity.session_epoch));

        assert_eq!(
            settle_delivery_operation(&controller, &ticket, Err::<(), _>(())),
            Err(PanelSettlementError::Stale)
        );
    }

    #[test]
    fn native_delivery_failure_is_unavailable_for_live_claimed_session() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("a", "one", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        let ticket =
            claim_panel_delivery(&controller, identity.session_epoch, "a", "token-a").unwrap();

        assert_eq!(
            settle_delivery_operation(&controller, &ticket, Err::<(), _>(())),
            Err(PanelSettlementError::Unavailable)
        );
    }

    #[test]
    fn stale_failure_cannot_teardown_a_newer_submission() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        controller
            .queue_dispatch(
                identity.session_epoch,
                pending_dispatch("a", "one", PluginInvocationTheme::Dark),
            )
            .unwrap();
        controller
            .queue_dispatch(
                identity.session_epoch,
                pending_dispatch("b", "two", PluginInvocationTheme::Light),
            )
            .unwrap();

        let stale = controller.teardown_current(identity.session_epoch, "a", "token-a");
        assert!(stale.is_none());
        assert!(controller.accepted_submission_token(identity.session_epoch, "token-b"));

        let current = controller
            .teardown_current(identity.session_epoch, "b", "token-b")
            .unwrap();
        assert_eq!(current, identity);
        assert!(controller.live_identity().is_none());
    }

    #[test]
    fn acknowledged_enter_buffers_before_wait_consumes_ack() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("a", "one", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "a", "token-a")
            .is_ok());
        assert!(content_ack(
            &controller,
            &identity.content_label,
            identity.session_epoch,
            "a"
        ));
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("b", "two", PluginInvocationTheme::Light),
                )
                .unwrap(),
            QueueDispatchOutcome::Buffered
        );
        assert_eq!(
            controller
                .wait_until_acked(identity.session_epoch, "a", Duration::from_secs(1))
                .unwrap(),
            ()
        );
        assert!(controller.accepted_submission_token(identity.session_epoch, "token-a"));
        let pending = controller
            .promote_pending_dispatch(identity.session_epoch)
            .unwrap();
        assert_eq!(pending.request_id, "b");
    }

    #[test]
    fn wait_until_acked_returns_stale_after_teardown() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("a", "one", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "a", "token-a")
            .is_ok());
        controller.teardown_session(Some(identity.session_epoch));
        assert_eq!(
            controller.wait_until_acked(identity.session_epoch, "a", Duration::from_secs(1)),
            Err(PanelSettlementError::Stale)
        );
    }

    #[test]
    fn wait_until_acked_returns_stale_when_session_epoch_superseded() {
        let controller = PluginPanelController::default();
        let first = content_ready_session(&controller);
        assert_eq!(
            controller
                .queue_dispatch(
                    first.session_epoch,
                    pending_dispatch("a", "one", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(controller
            .claim_delivery_settlement(first.session_epoch, "a", "token-a")
            .is_ok());
        controller.teardown_session(Some(first.session_epoch));
        let second = controller.open_session(owner("b")).unwrap();
        assert!(content_ready(
            &controller,
            &second.content_label,
            second.session_epoch,
        ));
        assert_eq!(
            controller.wait_until_acked(first.session_epoch, "a", Duration::from_secs(1)),
            Err(PanelSettlementError::Stale)
        );
    }

    #[test]
    fn wait_until_acked_times_out_with_unavailable_for_live_unacked_delivery() {
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        assert_eq!(
            controller
                .queue_dispatch(
                    identity.session_epoch,
                    pending_dispatch("a", "one", PluginInvocationTheme::Dark),
                )
                .unwrap(),
            QueueDispatchOutcome::Ready
        );
        assert!(controller
            .claim_delivery_settlement(identity.session_epoch, "a", "token-a")
            .is_ok());
        assert_eq!(
            controller.wait_until_acked(identity.session_epoch, "a", Duration::from_millis(1)),
            Err(PanelSettlementError::Unavailable)
        );
    }

    #[test]
    fn clipboard_history_copy_requires_current_ready_session_and_serializes_effect() {
        use crate::clipboard_history::ClipboardHistoryPasteError;
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        let called = std::cell::Cell::new(false);
        let rejected = controller.with_current_clipboard_history_copy(
            &identity.content_label, identity.session_epoch, |_| { called.set(true); Ok(()) });
        assert_eq!(rejected, Err(ClipboardHistoryPasteError::ExpiredPanelSession));
        assert!(!called.get());
        assert!(content_ready(&controller, &identity.content_label, identity.session_epoch));
        let result = controller.with_current_clipboard_history_copy(
            &identity.content_label, identity.session_epoch, |current| {
                assert_eq!(current, &identity);
                // Session replacement/teardown uses this same gate. It cannot
                // interleave between validation and the clipboard effect.
                assert!(controller.core.try_lock().is_err());
                called.set(true);
                Ok("copied")
            });
        assert_eq!(result, Ok("copied"));
        assert!(called.get());
        called.set(false);
        controller.teardown_session(Some(identity.session_epoch));
        let rejected = controller.with_current_clipboard_history_copy(
            &identity.content_label, identity.session_epoch, |_| { called.set(true); Ok(()) });
        assert_eq!(rejected, Err(ClipboardHistoryPasteError::ExpiredPanelSession));
        assert!(!called.get());
    }

    #[test]
    fn clipboard_history_copy_rejects_forged_caller_and_replaced_epoch() {
        use crate::clipboard_history::ClipboardHistoryPasteError;
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert!(content_ready(&controller, &identity.content_label, identity.session_epoch));
        for (label, epoch) in [("forged", identity.session_epoch),
            (identity.content_label.as_str(), identity.session_epoch + 1)] {
            assert_eq!(controller.with_current_clipboard_history_copy(label, epoch,
                |_| -> Result<(), ClipboardHistoryPasteError> { panic!("unauthorized write") }),
                Err(ClipboardHistoryPasteError::ExpiredPanelSession));
        }
    }

    #[test]
    fn text_effect_session_lease_revokes_on_every_teardown_path() {
        for path in 0..6 {
            let controller = PluginPanelController::default();
            let identity = content_ready_session(&controller);
            let lease = controller
                .with_current_text_effect(
                    &identity.content_label,
                    identity.session_epoch,
                    |_, lease| Ok(lease),
                )
                .unwrap();
            assert!(lease.valid());
            match path {
                0 => {
                    controller.host_hidden();
                }
                1 => {
                    controller.teardown_session(Some(identity.session_epoch));
                }
                2 => {
                    controller.teardown_plugin(&identity.plugin_id);
                }
                3 => {
                    controller.teardown_generation(&identity.plugin_id, identity.generation);
                }
                4 => {
                    controller.teardown_current(identity.session_epoch, "a", "token-a");
                }
                _ => {
                    controller.open_session(owner("replacement"));
                }
            }
            assert!(!lease.valid(), "teardown path {path}");
        }
    }
    #[test]
    fn text_effect_copy_rejects_wrong_caller_and_keeps_failures() {
        use crate::panel_effects::EffectError as E;
        let controller = PluginPanelController::default();
        let identity = content_ready_session(&controller);
        for label in ["main", "plugin-runtime-forged", "plugin-content-forged"] {
            assert_eq!(
                controller.with_current_text_effect(label, identity.session_epoch, |_, _| Ok(())),
                Err(E::ExpiredPanelSession)
            );
        }
        assert_eq!(
            controller.with_current_text_effect(
                &identity.content_label,
                identity.session_epoch,
                |_, _| Err::<(), _>(E::ClipboardWriteFailed)
            ),
            Err(E::ClipboardWriteFailed)
        );
        controller.open_session(owner("new"));
        assert_eq!(
            controller.with_current_text_effect(
                &identity.content_label,
                identity.session_epoch,
                |_, _| Ok(())
            ),
            Err(E::ExpiredPanelSession)
        );
    }

    #[test]
    fn storage_calls_require_live_panel_session_and_epoch() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert_eq!(
            controller.begin_storage_call(
                "plugin-panel-content-forged",
                identity.session_epoch,
                false
            ),
            Err(PanelCallError::InvalidCaller)
        );
        assert_eq!(
            controller.begin_storage_call(
                &identity.content_label,
                identity.session_epoch + 1,
                false
            ),
            Err(PanelCallError::ExpiredSession)
        );
        assert!(controller
            .begin_storage_call(&identity.content_label, identity.session_epoch, false)
            .is_ok());
        assert_eq!(
            controller.begin_storage_call(&identity.content_label, identity.session_epoch, true),
            Err(PanelCallError::ExpiredSession)
        );
        assert!(content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch
        ));
        assert!(controller
            .begin_storage_call(&identity.content_label, identity.session_epoch, true)
            .is_ok());
        controller.teardown_session(Some(identity.session_epoch));
        assert_eq!(
            controller.begin_storage_call(&identity.content_label, identity.session_epoch, false),
            Err(PanelCallError::ExpiredSession)
        );
    }

    #[test]
    fn content_calls_require_live_panel_session_and_epoch() {
        let controller = PluginPanelController::default();
        let identity = controller.open_session(owner("a")).unwrap();
        assert_eq!(
            controller.begin_content_call(
                "plugin-panel-content-forged",
                identity.session_epoch,
                false
            ),
            Err(PanelCallError::InvalidCaller)
        );
        assert_eq!(
            controller.begin_content_call(
                &identity.content_label,
                identity.session_epoch + 1,
                false
            ),
            Err(PanelCallError::ExpiredSession)
        );
        assert!(controller
            .begin_content_call(&identity.content_label, identity.session_epoch, false)
            .is_ok());
        assert_eq!(
            controller.begin_content_call(&identity.content_label, identity.session_epoch, true),
            Err(PanelCallError::ExpiredSession)
        );
        assert!(content_ready(
            &controller,
            &identity.content_label,
            identity.session_epoch
        ));
        assert!(controller
            .begin_content_call(&identity.content_label, identity.session_epoch, true)
            .is_ok());
    }

    #[test]
    fn panel_bootstrap_exposes_host_keys_focus_update_and_storage() {
        let bootstrap = panel_bootstrap(42, &[PanelHostKeyDeclaration::ArrowDown]);
        let api_body = bootstrap
            .split("const apiShape = {\n")
            .nth(1)
            .and_then(|tail| tail.split("\n  };\n").next())
            .expect("public panel API object is missing");
        let public_members = api_body
            .lines()
            .filter_map(|line| {
                let member = line.strip_prefix("    ")?;
                (!member.starts_with(' ') && !member.starts_with('}') && !member.is_empty())
                    .then_some(member)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            public_members,
            vec![
                "share: {",
                "onActions(next) { return contextActions.register(next); },",
                "get setStatus() {",
                "onReady(next) {",
                "onUpdate(next) {",
                "onHostKey(next) {",
                "async focusHostInput() {",
                "requestHide() { return requestPanelHide(); },",
                "get storage() { return storageSession ? storageSession.storage : expiredStorage; },",
                "get clipboardHistory() { return clipboardHistorySession ? clipboardHistorySession.facade : expiredClipboardHistory; },",
            ]
        );
        for required in [
            "uipilotPluginPanel",
            "onUpdate(next)",
            "onHostKey(next)",
            "async focusHostInput()",
            "plugin_panel_focus_host_input",
            "sessionEpoch: '42'",
            "plugin_panel_content_ready",
            "sessionEpoch: '42'",
            "plugin_panel_content_ack",
            "sessionEpoch: update.sessionEpoch",
            "plugin_panel_storage_get",
            "plugin_panel_storage_set",
            "plugin_panel_storage_remove",
            "plugin_panel_clipboard_history_list",
            "plugin_panel_clipboard_history_paste",
            "plugin_panel_clipboard_history_remove",
            "plugin_panel_clipboard_history_clear",
            "onChanged(next)",
            "paste(input)",
            "Reflect.deleteProperty(window, '__TAURI_INTERNALS__')",
            "__UIPILOT_PLUGIN_PANEL_UPDATE__",
            "sessionEpoch",
        ] {
            assert!(
                bootstrap.contains(required),
                "missing bootstrap fragment: {required}"
            );
        }
        for forbidden in [
            "plugin_window_",
            "timer",
            "close:",
            "iframe",
            "srcdoc",
            "fetch(",
            "WebSocket",
            "navigator.clipboard",
            "notifications",
        ] {
            assert!(
                !bootstrap.contains(forbidden),
                "forbidden bootstrap fragment: {forbidden}"
            );
        }
    }

    #[test]
    fn panel_bootstrap_injects_raycast_light_and_dark_theme_tokens() {
        let bootstrap = panel_bootstrap(42, &[]);

        for required in [
            "['#07080a','#0d0d0d','#f4f4f6','#9c9c9d','#242728','#ffffff','#ff6161']",
            "['#f7f7f8','#ffffff','#171719','#6f6f74','#d9d9dc','#18191a','#c62828']",
            "Inter, 'Microsoft YaHei UI', system-ui, sans-serif",
        ] {
            assert!(
                bootstrap.contains(required),
                "missing Raycast panel theme fragment: {required}"
            );
        }

        for legacy in ["#202020", "#2b2b2b", "#69b1ff", "#0067c0"] {
            assert!(
                !bootstrap.contains(legacy),
                "legacy panel theme token remains: {legacy}"
            );
        }
    }

    #[test]
    fn mount_waits_for_content_ready_without_runtime_data() {
        let source = include_str!("plugin_panel.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("plugin panel test module marker is missing");
        let mount_body = production
            .split("pub(crate) fn mount(")
            .nth(1)
            .and_then(|tail| tail.split("\nfn mount_webview").next())
            .expect("mount body is missing");
        assert!(!mount_body.contains("deliver_update"));
        assert!(!mount_body.contains("deliver_panel_update"));
        assert!(mount_body.contains("wait_until_ready"));
    }

    #[test]
    fn panel_bootstrap_is_owned_and_not_leaked() {
        let source = include_str!("plugin_panel.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("plugin panel test module marker is missing");
        assert!(!production.contains("Box::leak"));
        assert!(production.contains("fn panel_bootstrap("));
        assert!(production.contains("host_keys: &[PanelHostKeyDeclaration]"));
    }

    #[test]
    fn host_panel_uses_child_webview_isolation_contract() {
        let source = include_str!("plugin_panel.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("plugin panel test module marker is missing");
        for required in [
            "WebviewBuilder::new(",
            "WebviewUrl::CustomProtocol(inert)",
            "prepare_windows_webview(",
            "panel_bootstrap_with_actions(",
            ".on_navigation(",
            ".on_new_window(|_, _| NewWindowResponse::Deny)",
            ".on_download(|_, _| false)",
            ".add_child(",
            "register_content_focus_events(",
            ".add_GotFocus(",
            ".add_LostFocus(",
            "get_window(\"main\")",
            "plugin-panel-content-",
        ] {
            assert!(
                production.contains(required),
                "missing isolation fragment: {required}"
            );
        }
        for forbidden in [
            "NewWindowResponse::Allow",
            "WebviewUrl::External",
            "file://",
            "<iframe",
            "srcdoc",
            "innerHTML",
            ".initialization_script(PUBLIC_PANEL_BOOTSTRAP_TEMPLATE)",
            "navigate_main",
        ] {
            assert!(
                !production.contains(forbidden),
                "forbidden panel fragment: {forbidden}"
            );
        }
    }

    #[test]
    fn panel_bounds_are_clamped_to_the_main_physical_client_area() {
        let bounds = clamp_panel_bounds(
            720.0,
            420.0,
            PanelBounds {
                x: -8.0,
                y: 64.0,
                width: 800.0,
                height: 400.0,
            },
        )
        .unwrap();

        assert_eq!((bounds.x, bounds.y), (0.0, 64.0));
        assert_eq!((bounds.width, bounds.height), (720.0, 356.0));

        let edge = clamp_panel_bounds(
            20.0,
            20.0,
            PanelBounds {
                x: 30.0,
                y: 30.0,
                width: 10.0,
                height: 10.0,
            },
        )
        .unwrap();
        assert_eq!((edge.x, edge.y), (19.0, 19.0));
        assert_eq!((edge.width, edge.height), (1.0, 1.0));
    }

    #[test]
    fn panel_bounds_reject_non_finite_or_non_positive_dimensions() {
        for bounds in [
            PanelBounds {
                x: f64::NAN,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
            PanelBounds {
                x: 0.0,
                y: 0.0,
                width: 0.0,
                height: 1.0,
            },
            PanelBounds {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: f64::INFINITY,
            },
        ] {
            assert_eq!(
                clamp_panel_bounds(720.0, 420.0, bounds),
                Err(PanelBoundsError::InvalidBounds)
            );
        }
    }

    #[test]
    fn panel_bounds_identity_requires_the_exact_live_session() {
        let controller = PluginPanelController::default();
        let first = controller.open_session(owner("a")).unwrap();
        assert_eq!(
            controller.claim_bounds_identity(first.session_epoch),
            Ok(first.clone())
        );

        let second = controller.open_session(owner("b")).unwrap();
        assert_eq!(
            controller.claim_bounds_identity(first.session_epoch),
            Err(PanelBoundsError::Stale)
        );
        assert_eq!(
            controller.claim_bounds_identity(second.session_epoch),
            Ok(second)
        );
    }

    #[test]
    fn child_webview_stays_hidden_until_dynamic_bounds_are_applied() {
        let source = include_str!("plugin_panel.rs").replace("\r\n", "\n");
        let production = source
            .split("#[cfg(test)]\nmod tests")
            .next()
            .expect("plugin panel test module marker is missing");
        let bounds_update = production
            .split("pub(crate) fn set_bounds(")
            .nth(1)
            .and_then(|tail| tail.split("\npub(crate) fn mount(").next())
            .expect("panel bounds update is missing");

        assert!(production.contains("content.hide()"));
        assert!(bounds_update.contains(".set_bounds("));
        assert!(bounds_update.contains("content.show()"));
        assert!(!production.contains("PANEL_HORIZONTAL_INSET"));
        assert!(!production.contains("PANEL_TOP_OFFSET"));
        assert!(!production.contains("PANEL_BOTTOM_INSET"));
    }
}
