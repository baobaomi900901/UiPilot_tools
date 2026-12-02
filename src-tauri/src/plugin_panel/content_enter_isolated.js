// Runs in the host's named, non-default WebView2 execution world.
// The page may request a paste, but only this listener can notify the native binding.
(() => {
  'use strict';
  if (window !== window.top || !__ALLOWED_URLS__.includes(location.href)) return;
  const deliver = globalThis.__uiPilotContentEnter;
  if (typeof deliver !== 'function') return;
  let enter = null;
  let composing = false;
  let pending = null;
  const clear = () => { enter = null; pending = null; };
  window.addEventListener('blur', clear, true);
  window.addEventListener('pagehide', clear, true);
  window.addEventListener('keyup', event => {
    const claim = pending;
    clear();
    if (!claim || !event.isTrusted || event.key !== 'Enter' || event.isComposing || composing ||
        event.ctrlKey || event.shiftKey || event.altKey || event.metaKey || !document.hasFocus() ||
        document.hidden || document.querySelector('.uipilot-context-actions') ||
        performance.now() - claim.started >= 500) return;
    deliver(claim.message);
  }, true);
  window.addEventListener('compositionstart', () => { composing = true; clear(); }, true);
  window.addEventListener('compositionend', () => { composing = false; clear(); }, true);
  window.addEventListener('keydown', event => {
    clear();
    if (!event.isTrusted || event.key !== 'Enter' || event.repeat || event.isComposing ||
        composing || event.keyCode === 229 || event.shiftKey || event.ctrlKey ||
        event.altKey || event.metaKey || !document.hasFocus() || document.hidden ||
        document.querySelector('.uipilot-context-actions') ||
        event.composedPath().some(node => node instanceof Element &&
          (node.matches('input,textarea,select,[role="textbox"],[role="menu"],[role="menuitem"]') || node.isContentEditable))) return;
    enter = event;
  }, true);
  window.addEventListener('uipilot-history-content-paste-request', request => {
    if (!enter || enter.eventPhase === Event.NONE || !document.hasFocus() ||
        request.target !== window || typeof request.detail !== 'string') return;
    const current = enter;
    clear();
    let data;
    try { data = JSON.parse(request.detail); } catch { return; }
    if (typeof data?.id !== 'string' || !data.id || data.id.length > 256 ||
        !Number.isSafeInteger(data.call) || data.call < 1) return;
    const nonce = Array.from(crypto.getRandomValues(new Uint8Array(16)),
      n => n.toString(16).padStart(2, '0')).join('');
    // CDP is asynchronous. The page waits for native confirmation before issuing the effect.
    pending = {started:current.timeStamp, message:JSON.stringify({
      id:data.id, call:data.call, token:nonce, pressedMs:Math.floor(performance.timeOrigin + current.timeStamp)
    })};
    request.preventDefault();
  }, true);
})();
