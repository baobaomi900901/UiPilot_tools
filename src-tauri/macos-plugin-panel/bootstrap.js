(sessionKey => {
  'use strict'
  const channel = window.webkit.messageHandlers.uipilotPanel
  const send = channel.postMessage.bind(channel)
  const post = payload => send(sessionKey + "\n" + payload)
  const parse = JSON.parse, stringify = JSON.stringify, freeze = Object.freeze
  const ownKeys = Object.keys
  let updateHandler, readyHandler, everRegistered = false, active = true, running = false, queued = false
  const immutable = value => {
    if (value && typeof value === 'object') {
      for (const key of ownKeys(value)) immutable(value[key])
      freeze(value)
    }
    return value
  }
  const take = async () => {
    if (!active || !updateHandler) return
    if (running) { queued = true; return }
    running = true
    try {
      do {
        queued = false
        try {
          const update = parse(await post('take'))
          if (!active || !update || !updateHandler) continue
          await updateHandler(immutable(update))
          if (!active) return
          const notice = freeze({ sessionEpoch: update.sessionEpoch, requestId: update.requestId })
          if (parse(await post(stringify(notice))) && active && !queued && readyHandler) {
            try { Promise.resolve(readyHandler(notice)).catch(() => {}) } catch {}
          }
        } catch { /* A replacement can expire a pending take or acknowledgement. */ }
      } while (active && queued)
    } finally { running = false }
  }
  const historyError = name => Object.assign(new Error(name), { name })
  let cachedHistory, subscriber, refreshPending = false, refreshAgain = false
  const readHistory = async query => {
    if (!active) throw historyError('ExpiredPanelSession')
    const reply = parse(await post('history.list\n' + (query ?? '')))
    if (!active) throw historyError('ExpiredPanelSession')
    if (reply.error) throw historyError(reply.error)
    const snapshot = immutable(reply.snapshot)
    if (query !== undefined) return snapshot
    if (!cachedHistory || BigInt(snapshot.revision) > BigInt(cachedHistory.revision)) cachedHistory = snapshot
    return cachedHistory
  }
  const refreshHistory = async () => {
    if (!active || !subscriber) return
    if (refreshPending) { refreshAgain = true; return }
    refreshPending = true
    try {
      do {
        refreshAgain = false
        const owner = subscriber
        try {
          const latest = await readHistory(undefined)
          if (active && subscriber === owner && latest.revision !== owner.revision) {
            owner.revision = latest.revision
            try { Promise.resolve(owner.handler(latest)).catch(() => {}) } catch {}
          }
        } catch { /* The native owner may have retired. */ }
      } while (active && subscriber && refreshAgain)
    } finally { refreshPending = false }
  }
  const history = freeze({
    async list(input = {}) {
      if (!active) throw historyError('ExpiredPanelSession')
      if (!input || typeof input !== 'object' || Array.isArray(input) || ownKeys(input).some(key => key !== 'query')
          || (input.query !== undefined && typeof input.query !== 'string')) throw new TypeError('invalid clipboard history query')
      const query = input.query
      if (query !== undefined && (query.length > 1024 || [...query].length > 512)) throw historyError('InvalidQuery')
      return readHistory(query)
    },
    onChanged(handler) {
      if (!active || subscriber || typeof handler !== 'function') throw new TypeError('one clipboard history receiver required')
      const owner = {handler, revision: undefined}
      subscriber = owner
      Promise.resolve().then(() => { if (subscriber === owner) void refreshHistory() })
      return () => { if (subscriber === owner) subscriber = undefined }
    },
  })
  const api = {
    clipboardHistory: history,
    onReady(handler) {
      if (!active || everRegistered || readyHandler || typeof handler !== 'function') throw new TypeError('invalid ready handler')
      readyHandler = handler
      return () => { if (readyHandler === handler) readyHandler = undefined }
    },
    onUpdate(handler) {
      if (!active || updateHandler || typeof handler !== 'function') throw new TypeError('invalid update handler')
      everRegistered = true
      updateHandler = handler
      void post('ready').then(take).catch(() => {})
      return () => { if (updateHandler === handler) updateHandler = undefined }
    },
  }
  Object.defineProperty(window, 'uipilotPluginPanel', { value: freeze(api) })
  Object.defineProperty(window, '__UIPILOT_PANEL_TAKE__', { value: take })
  Object.defineProperty(window, '__UIPILOT_PANEL_HISTORY_CHANGED__', { value: refreshHistory })
  window.addEventListener('pagehide', () => { active = false; subscriber = cachedHistory = undefined; updateHandler = readyHandler = undefined }, { once: true })
})
