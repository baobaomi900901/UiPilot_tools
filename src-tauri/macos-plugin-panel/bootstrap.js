((sessionKey, requiresKeys, receivesShares, offersShares, imageEpoch, runtimeActions, shareMenu, clipboardDeclared,speechDeclared, launcherShare) => {
  'use strict'
  /*__PANEL_CONTEXT_ACTIONS__*/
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
  const deepFreeze=immutable
  const namedError=name=>Object.assign(new Error(name),{name})
  const invoke=async (command,args)=>{
    if (!active) throw namedError('ExpiredPanelSession')
    const operation=command.replace('plugin_panel_speech_','')
    if (!['voices','state','play','stop'].includes(operation)) throw namedError('PermissionDenied')
    let reply
    try {reply=parse(await post('speech\n'+stringify({operation,...(args.input===undefined?{}:{input:args.input})})))}
    catch {throw namedError('ExpiredPanelSession')}
    if (!active) throw namedError('ExpiredPanelSession')
    if (reply.error) throw namedError(reply.error)
    return reply.data
  }
  /*__PANEL_SPEECH__*/
  if (speechDeclared) panelEffects.reset(sessionKey)
  let statusSequence = 0n, sessionEpoch = imageEpoch
  const images = imageEpoch ? createPanelImageBridge({
    enabled: true, epoch: () => sessionEpoch, active: () => active, registered: () => everRegistered,
    json: {
      snapshot: (input, keys) => {
        if (!input || ownKeys(input).length !== keys.length || !keys.every(key => Object.hasOwn(input,key))) throw new TypeError()
        return immutable(input)
      },
      error: name => Object.assign(new Error(name),{name}), errorName: () => 'ExpiredPanelSession',
    },
    invoke: async () => { await post('image.clear'); await takeImage() },
  }) : null
  const takeImage = async () => { if (active && images) images.receive(parse(await post('image.take'))) }
  let shareSource, shareReceiver, settledRequest
  const receiveShare = async requestId => {
    const event = parse(await post('share.claim\n' + requestId))
    if (!event || !active || settledRequest !== requestId) return
    let accepted = false
    try {
      const result = shareReceiver?.(immutable(event))
      if (result && typeof result.then === 'function') Promise.resolve(result).catch(() => {})
      else accepted = !!result && ownKeys(result).length === 1 && result.accepted === true
    } catch {}
    if (active && settledRequest === requestId) await post('share.received\n' + stringify({ requestId, transferId: event.transferId, accepted }))
  }
  let receivedUpdate = false
  const applyTheme = update => {
    /*__MACOS_THEME__*/
  }
  const take = async () => {
    settledRequest = undefined
    if (!active || !updateHandler) return
    if (running) { queued = true; return }
    running = true
    try {
      do {
        queued = false
        try {
          const update = parse(await post('take'))
          if (!active || !update || !updateHandler) continue
          images?.prepare(update.sessionEpoch)
          sessionEpoch = update.sessionEpoch
          actions.reset()
          receivedUpdate = true
          applyTheme(update)
          await updateHandler(immutable(update))
          if (!active) return
          const notice = freeze({ sessionEpoch: update.sessionEpoch, requestId: update.requestId })
          if (parse(await post(stringify(notice))) && active && !queued) {
            settledRequest = notice.requestId
            images?.markReady()
            if (images) void takeImage().catch(() => {})
            const handler = readyHandler
            void Promise.resolve().then(async () => {
              if (!active || settledRequest !== notice.requestId || handler !== readyHandler) return
              try {
                if (handler) await handler(notice)
                if (receivesShares && active && settledRequest === notice.requestId) await receiveShare(notice.requestId)
              } catch {
                if (receivesShares && active && settledRequest === notice.requestId) await post('share.failed\n' + notice.requestId)
              }
            }).catch(() => {})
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
  const mutateHistory = async (message) => {
    if (!active) throw historyError('ExpiredPanelSession')
    const reply = parse(await post(message))
    if (!active) throw historyError('ExpiredPanelSession')
    if (reply.error) throw historyError(reply.error)
    await refreshHistory()
  }
  // The capture listener runs before package scripts. Only a synchronous call
  // from that very trusted DOM dispatch can consume the native content ticket.
  let contentEnter
  const dispatchPhase = window.Event && Object.getOwnPropertyDescriptor(window.Event.prototype, 'eventPhase')?.get
  const history = freeze({
    async pasteSelected(input) {
      if (!active) throw historyError('ExpiredPanelSession')
      if (!input || typeof input !== 'object' || Array.isArray(input) ||
          ownKeys(input).length !== 1 || ownKeys(input)[0] !== 'id' || typeof input.id !== 'string')
        throw new TypeError('invalid clipboard history selected input')
      const press = contentEnter
      contentEnter = undefined
      if (!press || window.event !== press.event || !dispatchPhase || !dispatchPhase.call(press.event) ||
          !settledRequest || settledRequest !== press.request || !document.hasFocus())
        throw historyError('ExpiredPanelSession')
      const reply = parse(await post('history.pasteSelected\n' + stringify({id:input.id, requestId:press.request})))
      if (!active) throw historyError('ExpiredPanelSession')
      if (reply.error) throw historyError(reply.error)
      if (reply.outcome !== 'admitted' || typeof reply.sequence !== 'string' || !/^[1-9][0-9]{0,19}$/.test(reply.sequence))
        throw historyError('PasteTargetUnavailable')
      setTimeout(async () => {
        if (!active || settledRequest !== press.request) return
        try {
          const outcome = parse(await post('history.pasteObserved\n' + reply.sequence))
          if (!outcome?.error) return
        } catch { /* An expired page no longer owns its status. */ }
        if (active && settledRequest === press.request)
          await api.setStatus({message:'粘贴未完成，请松开按键并重新按回车。', tone:'error'}).catch(() => {})
      }, 0)
      return freeze({outcome:'admitted'})
    },
    async remove(input) {
      if (!input || typeof input !== 'object' || Array.isArray(input) || ownKeys(input).length !== 1 ||
          ownKeys(input)[0] !== 'id' || typeof input.id !== 'string') throw new TypeError('invalid clipboard history remove input')
      const id = /^[1-9][0-9]{0,19}$/.test(input.id) ? input.id : 'invalid'
      await mutateHistory('history.remove\n' + id)
    },
    async clear() { await mutateHistory('history.clear') },
    async list(input = {}) {
      if (!active) throw historyError('ExpiredPanelSession')
      if (!input || typeof input !== 'object' || Array.isArray(input) || ownKeys(input).some(key => key !== 'query')
          || (input.query !== undefined && typeof input.query !== 'string')) throw new TypeError('invalid clipboard history query')
      const query = input.query
      if (query !== undefined && (query.length > 1024 || [...query].length > 512)) throw historyError('InvalidQuery')
      return readHistory(query)
    },
    async paste(input) {
      if (!active) throw historyError('ExpiredPanelSession')
      const proto = input && typeof input === 'object' ? Object.getPrototypeOf(input) : undefined
      if (proto === undefined || (proto !== null && Object.getPrototypeOf(proto) !== null) || Array.isArray(input) ||
          ownKeys(input).length !== 2 || !ownKeys(input).includes('id') || !ownKeys(input).includes('routeSequence') ||
          typeof input.id !== 'string' || typeof input.routeSequence !== 'string') throw new TypeError('invalid clipboard history paste input')
      const sequence = input.routeSequence
      if (!/^[1-9][0-9]{0,19}$/.test(sequence) || BigInt(sequence) > 18446744073709551615n) throw new TypeError('invalid clipboard history paste input')
      const reply = parse(await post('history.paste\n' + stringify({id: input.id, routeSequence: sequence})))
      if (!active) throw historyError('ExpiredPanelSession')
      if (reply.error) throw historyError(reply.error)
      if (reply.outcome !== 'admitted') throw historyError('PasteTargetUnavailable')
      setTimeout(() => { if (active) post('history.pasteObserved\n' + sequence).catch(() => {}) }, 0)
      return freeze({outcome:'admitted'})
    },
    async copy(input) {
      if (!active) throw historyError('ExpiredPanelSession')
      if (!input || typeof input !== 'object' || Array.isArray(input) || ownKeys(input).length !== 1 ||
          ownKeys(input)[0] !== 'id' || typeof input.id !== 'string' || !input.id) throw new TypeError('invalid clipboard history copy input')
      const id = /^[1-9][0-9]{0,19}$/.test(input.id) ? input.id : 'invalid'
      const reply = parse(await post('history.copy\n' + id))
      if (!active) throw historyError('ExpiredPanelSession')
      if (reply.error) throw historyError(reply.error)
      if (reply.outcome !== 'copied') throw historyError('ClipboardWriteFailed')
      return freeze({ outcome:'copied' })
    },
    onChanged(handler) {
      if (!active || subscriber || typeof handler !== 'function') throw new TypeError('one clipboard history receiver required')
      const owner = {handler, revision: undefined}
      subscriber = owner
      Promise.resolve().then(() => { if (subscriber === owner) void refreshHistory() })
      return () => { if (subscriber === owner) subscriber = undefined }
    },
  })
  let keyHandler, keyRegistered = false, readySent = false, readyAccepted = false, keyRunning = false, keyQueued = false, handlingKey = false
  const sendReady = () => {
    if (!active || !updateHandler || readySent || (requiresKeys && !keyRegistered)) return
    readySent = true
    void post('ready').then(reply => {
      if (!active) return
      readyAccepted = reply === 'true' || reply === '"dark"' || reply === '"light"'
      if (!receivedUpdate && (reply === '"dark"' || reply === '"light"')) {
        applyTheme({theme:parse(reply)})
      }
      return take()
    }).catch(() => {})
  }
  const takeKeys = async () => {
    if (!active || !keyHandler) return
    if (keyRunning) { keyQueued = true; return }
    keyRunning = true
    try {
      do {
        keyQueued = false
        const next = parse(await post('keys.take'))
        if (active && keyHandler && next) {
          handlingKey = true
          try {
            if (next.requestId === settledRequest) await keyHandler(immutable(next.event))
          } catch {} finally {
            try { await post('keys.done\n' + stringify({requestId: next.requestId, routeSequence: next.event.routeSequence})) }
            finally { handlingKey = false }
          }
          keyQueued = true
        }
      } while (active && keyHandler && keyQueued)
    } finally { keyRunning = false }
  }
  const actions = installPanelContextActions({
    document, window, getEpoch: () => sessionEpoch, createMenu: createContextActionsMenu, primaryModifier: 'meta',
    getShare: shareMenu && offersShares ? () => {
      if (!active || !settledRequest || !shareSource) return null
      const id = settledRequest
      return {id:'host-share',title:'分享',icon:'arrow',
        ...(!sourceSnapshot(id) ? {disabledReason:'没有可分享的有效文字（最多 16 KiB）'} : {}),
        run: async () => {
          if (!active || id !== settledRequest) return
          const serialized = launcherShare ? sourceSnapshot(id) : null
          if (launcherShare && !serialized) return
          const operation = launcherShare
            ? 'share.begin\n' + stringify({requestId:id, payload:parse(serialized)})
            : 'share.choose\n' + id
          if (!parse(await post(operation))) throw historyError('ExpiredPanelSession')
        }}
    } : undefined,
    onHostMenuReady: (epoch, ticket) => {
      if (active && epoch === sessionEpoch) void post('actions.ready\n' + ticket).catch(() => {})
    },
    restoreHostSelection: async (epoch, ticket) => {
      if (!active || epoch !== sessionEpoch) throw historyError('ExpiredPanelSession')
      await window.uipilotPluginPanel.focusHostInput()
      if (active && epoch === sessionEpoch) await post('actions.restore\n' + ticket)
    },
    invoke: (name,args) => active && name === 'plugin_panel_actions_submit' &&
      args.sessionEpoch === sessionEpoch && typeof args.ticket === 'string' && args.ticket.length <= 64
      ? post('actions.submit\n'+args.ticket) : Promise.reject(historyError('ExpiredPanelSession')),
  })
  const menuKeys = new WeakSet()
  const modalOpen = () => !!document.querySelector('dialog[open], [aria-modal="true"]')
  document.addEventListener('keydown', event => {
    contentEnter = undefined
    if (active && sessionEpoch && actions.handleKey(event)) {
      menuKeys.add(event)
      return
    }
    if (active && settledRequest && event.isTrusted && event.key === 'Enter' && !event.repeat &&
        !event.isComposing && event.keyCode !== 229 && !event.metaKey && !event.ctrlKey &&
        !event.altKey && !event.shiftKey && !event.defaultPrevented && !modalOpen() && document.hasFocus() &&
        event.target === document.activeElement &&
        !event.target?.closest?.('input,textarea,select,[contenteditable]:not([contenteditable="false"]),[role="textbox"]'))
      contentEnter = {event, request:settledRequest}
    if (!active || !readyAccepted || !event.isTrusted || event.key !== 'Escape' ||
        event.repeat || event.isComposing || event.keyCode === 229 || event.metaKey ||
        event.ctrlKey || event.altKey || event.shiftKey || modalOpen() || !document.hasFocus()) return
    const epoch = sessionEpoch
    // Package handlers, including later window listeners, may consume this key.
    setTimeout(() => {
      if (active && epoch === sessionEpoch && document.hasFocus() && !modalOpen() && !event.defaultPrevented)
        void api.requestHide().catch(() => {})
    }, 0)
  }, true)
  window.addEventListener('keydown', event => {
    if (!active || !readyAccepted || !event.isTrusted || !event.metaKey || event.ctrlKey ||
        event.shiftKey || event.altKey || event.repeat || event.isComposing ||
        event.keyCode === 229 || event.key.toLowerCase() !== 'f' || menuKeys.has(event) || modalOpen()) return
    const epoch = sessionEpoch
    // Package handlers registered later can claim the shortcut for their own search.
    setTimeout(() => {
      if (active && epoch === sessionEpoch && !event.defaultPrevented && document.hasFocus() &&
          !modalOpen()) {
        void api.focusHostInput().catch(() => {})
      }
    }, 0)
  })
  let requestPending = false
  const panelRequest = async function(input) {
    if (!active) throw panelJson.error('ExpiredPanelSession')
    if (!settledRequest || handlingKey) throw panelJson.error('PanelRequestBusyError')
    const requestId = settledRequest
    let value
    try {
      if (arguments.length !== 1) throw new TypeError()
      value = panelJson.snapshot(input, ['action','payload'], true, images ? ['imageId'] : [])
      if (!panelJson.validAction(value.action) || (value.imageId !== undefined && !panelJson.validImageId(value.imageId))) throw new TypeError()
    } catch { throw panelJson.error('InvalidPanelRequestError') }
    if (requestPending) throw panelJson.error('PanelRequestBusyError')
    requestPending = true
    try {
      const reply = parse(await post('action\n' + stringify({...value,requestId})))
      if (!active || settledRequest !== requestId) throw panelJson.error('PanelRequestCancelledError')
      if (reply.error) throw panelJson.error(panelJson.errorName(reply.error))
      return panelJson.reply(reply.data)
    } finally { requestPending = false }
  }
  const storageCall = async op => {
    if (!active) throw panelJson.error('ExpiredWindowSessionError')
    const reply = parse(await post('storage\n' + JSON.stringify(op)))
    if (!active) throw panelJson.error('ExpiredWindowSessionError')
    if (reply.error) throw panelJson.error(reply.error)
    return reply.data
  }
  const storageKey = key => {
    if(typeof key !== 'string' || !/^[a-z][a-z0-9.-]{0,63}$/.test(key) || ['constructor','prototype','__proto__'].includes(key)) throw panelJson.error('InvalidKey')
    return key
  }
  const api = {
    async focusHostInput() {
      if (!active) return
      try { await post('host.focus') }
      catch (e) { if (active && !['expiredDocument','ExpiredWindowSessionError'].includes(e?.message ?? e)) throw historyError('windowFailed') }
    },
    async requestHide() {
      if (!active) return
      let ticket
      try { ticket=parse(await post('host.hide.admit')) }
      catch (e) { if (active && !['expiredDocument','ExpiredWindowSessionError'].includes(e?.message ?? e)) throw historyError('windowFailed'); return }
      if (!active || ticket===null) return
      if (typeof ticket!=='string' || !/^[1-9][0-9]{0,19}$/.test(ticket)) throw historyError('windowFailed')
      void post('host.hide.observed\n'+ticket).catch(()=>{})
      setTimeout(() => { if (active) void post('host.hide.commit\n'+ticket).catch(() => {}) }, 0)
    },
    storage: freeze({
      get: async key => storageCall({operation:'get',key:storageKey(key)}),
      set: async (key,value) => {
        storageKey(key)
        let op
        try { op=panelJson.snapshot({operation:'set',key,value},['operation','key','value'],true,[],{bytes:5*1024*1024+4096,nodes:5*1024*1024,depth:125}) }
        catch { throw panelJson.error('InvalidValue') }
        await storageCall(op)
      },
      remove: async key => { await storageCall({operation:'remove',key:storageKey(key)}) },
    }),
    ...(runtimeActions ? {request: panelRequest} : {}),
    onActions(provider) {
      if (!active) throw historyError('ExpiredPanelSession')
      return actions.register(provider)
    },
    async setStatus(input) {
      if (!active) throw historyError('ExpiredPanelSession')
      if (!input || typeof input !== 'object' || Array.isArray(input) || ownKeys(input).some(key => key !== 'message' && key !== 'tone')
          || typeof input.message !== 'string' || input.message.length > 1024 || [...input.message].length > 512 || input.message.includes('\0')
          || !['info','success','error'].includes(input.tone ?? 'info')) throw new TypeError('invalid panel status')
      if (statusSequence >= 18446744073709551615n) throw historyError('ExpiredPanelSession')
      try { await post('status\n' + stringify({sequence:String(++statusSequence),status:{message:input.message,tone:input.tone ?? 'info'}})) }
      catch { throw historyError('ExpiredPanelSession') }
      if (!active) throw historyError('ExpiredPanelSession')
    },
    onHostKey(handler) {
      if (!active || !requiresKeys || keyHandler || typeof handler !== 'function') throw new TypeError('invalid host-key receiver')
      keyHandler = handler
      void post('keys.ready').then(() => { keyRegistered = true; sendReady() }).catch(() => {})
      return () => {
        if (keyHandler !== handler) return
        keyHandler = undefined
        void post('keys.leave').catch(() => {})
      }
    },
    ...(receivesShares || offersShares ? { share: freeze({
      ...(offersShares ? { onSource(handler) {
        if (!active || shareSource || typeof handler !== 'function') throw new TypeError('one share source required')
        shareSource = handler
        return () => { if (shareSource === handler) shareSource = undefined }
      } } : {}),
      ...(receivesShares ? {
      onReceive(handler) {
        if (!active || everRegistered || shareReceiver || typeof handler !== 'function') throw new TypeError('one share receiver required')
        shareReceiver = handler
        return () => { if (shareReceiver === handler) shareReceiver = undefined }
      },
      } : {}),
    }) } : {}),
    ...(images ? {onImageChanged: images.register, clearImage: images.clear()} : {}),
    ...(clipboardDeclared ? {clipboard: freeze({async writeText(input) {
      if (!active) throw historyError('ExpiredPanelSession')
      const invalid = () => historyError('InvalidPanelText')
      let text
      try {
        const proto = Object.getPrototypeOf(input)
        if ((proto !== null && Object.getPrototypeOf(proto) !== null) || Reflect.ownKeys(input).length !== 1) throw invalid()
        const property = Object.getOwnPropertyDescriptor(input,'text')
        if (!property?.enumerable || typeof property.value !== 'string') throw invalid()
        text = property.value
        if (!text.length || text.includes('\0') || text.length > 16384 || new TextEncoder().encode(text).length > 16384) throw invalid()
      } catch { throw invalid() }
      let reply
      try { reply = parse(await post('clipboard.write\n' + text)) } catch { throw historyError('ExpiredPanelSession') }
      if (!active) throw historyError('ExpiredPanelSession')
      if (reply.error) throw historyError(reply.error)
    }})} : {}),
    ...(speechDeclared ? {speech:panelEffects.speech()} : {}),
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
      sendReady()
      return () => { if (updateHandler === handler) updateHandler = undefined }
    },
  }
  Object.defineProperty(window, 'uipilotPluginPanel', { value: freeze(api) })
  Object.defineProperty(window, '__UIPILOT_PANEL_TAKE__', { value: take })
  const sourceSnapshot = request => {
    if (!active || request !== settledRequest || !settledRequest || !shareSource) return null
    try {
      const value = shareSource()
      if (value && typeof value.then === 'function') { Promise.resolve(value).catch(() => {}); return null }
      const type = value?.type, text = value?.text
      if (type !== 'text/plain' || typeof text !== 'string' || !text.trim() || text.includes('\0') ||
          /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/u.test(text) ||
          text.length > 16384 || new TextEncoder().encode(text).length > 16384 || !active || request !== settledRequest) return null
      return stringify({type,text})
    } catch { return null }
  }
  if (offersShares) Object.defineProperty(window, '__UIPILOT_PANEL_SHARE_SNAPSHOT__', {value: sourceSnapshot})
  if (images) Object.defineProperty(window, '__UIPILOT_PANEL_IMAGE__', {value: takeImage})
  Object.defineProperty(window, '__UIPILOT_PANEL_KEYS__', { value: takeKeys })
  Object.defineProperty(window, '__UIPILOT_PANEL_HISTORY_CHANGED__', { value: refreshHistory })
  window.addEventListener('pagehide', () => { active = false; if (speechDeclared) panelEffects.reset(null); images?.close(); actions.reset(); subscriber = cachedHistory = undefined; shareSource = shareReceiver = updateHandler = readyHandler = undefined }, { once: true })
})
