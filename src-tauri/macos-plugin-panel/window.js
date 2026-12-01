((key, allowsFiles, runtimeActions) => {
  'use strict'
  /*__WINDOW_JSON__*/
  const bridge = window.webkit.messageHandlers.uipilotWindow
  const postMessage = bridge.postMessage.bind(bridge)
  const parse = JSON.parse, stringify = JSON.stringify, freeze = Object.freeze
  const post = value => postMessage(key + '\n' + value)
  let handler, current, closed = false, ready = false, pendingAction = false
  const expired = () => panelJson.error('ExpiredWindowSessionError')
  const request = (owner, kind, input, requireActive = true) => async () => {
    if (closed || !owner || owner !== current || (requireActive && !ready)) throw expired()
    let reply
    try { reply = parse(await post(kind + '\n' + (kind === 'file' ? owner.requestId : stringify({requestId:owner.requestId,...input})))) }
    catch (error) {
      if (closed || current !== owner) throw expired()
      const name=typeof error === 'string' ? error : error?.message
      if (['ExpiredWindowSessionError','FileOpenBusyError','WindowRequestBusyError'].includes(name)) throw panelJson.error(name)
      throw panelJson.error(kind==='timer' ? 'TimerUnavailable' : kind==='file' ? 'FileOpenFailedError' : kind==='storage' ? 'Storage' : 'WindowRequestUnavailableError')
    }
    if (closed || current !== owner) throw expired()
    if (reply.error) throw panelJson.error(reply.error)
    return reply.data
  }
  const storageKey = key => {
    if(typeof key !== 'string' || !/^[a-z][a-z0-9.-]{0,63}$/.test(key) || ['constructor','prototype','__proto__'].includes(key)) throw panelJson.error('InvalidKey')
    return key
  }
  const storage = owner => freeze({
    get: async key => request(owner,'storage',{op:{operation:'get',key:storageKey(key)}},false)(),
    set: async (key,value) => {
      storageKey(key)
      let op
      try {op=panelJson.snapshot({operation:'set',key,value},['operation','key','value'],true,[],{bytes:5*1024*1024+4096,nodes:5*1024*1024,depth:125})}
      catch {throw panelJson.error('InvalidValue')}
      await request(owner,'storage',{op})()
    },
    remove: async key => {await request(owner,'storage',{op:{operation:'remove',key:storageKey(key)}})()},
  })
  const timer = owner => {
    const read = async (op, notify, fromRead) => {
      if (!owner || owner !== current || closed) throw expired()
      const token = fromRead ? ++owner.readToken : 0
      const state = await request(owner,'timer',{op},op.operation!=='getState')()
      if (!state || !/^(0|[1-9][0-9]{0,19})$/.test(state.timerRevision) || !['idle','running','paused','fired'].includes(state.phase)) throw panelJson.error('TimerUnavailable')
      const previous=owner.timerState
      const newer=!previous || BigInt(state.timerRevision)>BigInt(previous.timerRevision)
      const equal=previous && state.timerRevision===previous.timerRevision && state.phase==='running' && previous.phase==='running'
        && state.durationMs===previous.durationMs && fromRead && token===owner.readToken
      if (newer || equal) {
        owner.timerState=freeze(state)
        if (notify && newer && owner.timerHandler) {try {owner.timerHandler(owner.timerState)} catch {}}
      }
      return owner.timerState
    }
    owner && (owner.timerWake=()=>read({operation:'getState'},true,false))
    return freeze({
      getState:()=>read({operation:'getState'},false,true),
      start:async input=>{
        let payload=null
        if(input!==undefined){
          try {payload=panelJson.snapshot(input,['durationMs','completionMessage'])}
          catch {throw panelJson.error('InvalidTimerInput')}
        }
        return read({operation:'start',input:payload},true,false)
      },
      stop:()=>read({operation:'stop'},true,false),
      reset:()=>read({operation:'reset'},true,false),
      onStateChanged(next) {
        if (!owner || owner!==current || closed) throw expired()
        if (owner.timerHandler || typeof next!=='function') throw new TypeError('one timer state handler required')
        owner.timerHandler=next
        return ()=>{if(owner.timerHandler===next) owner.timerHandler=undefined}
      }
    })
  }
  Object.defineProperty(window,'__UIPILOT_WINDOW_TIMER_CHANGED__',{value:async ()=>{
    const owner=current
    if(!owner || !owner.timerHandler || closed)return
    await owner.timerWake?.()
  }})
  const shape = {
    async close() {
      if (closed) throw expired()
      try { if (parse(await post('close')) !== true) throw expired() }
      catch { throw expired() }
      closed = true
      ready = false
      current = handler = undefined
    },
    onUpdate(next) {
      if (closed || handler || typeof next !== 'function') throw new TypeError('one window update handler required')
      handler = next
      void (async () => {
        const update = parse(await post('take'))
        if (!closed && handler === next && update) {
          current = {requestId:update.requestId,readToken:0}
          /*__MACOS_THEME__*/
          await handler(panelJson.snapshot(update,['requestId','input','platform','theme','invokedAt','instanceNumber','data']))
          if (!closed && handler === next) ready = parse(await post('ack\n' + update.requestId)) === true
        }
      })().catch(() => {ready=false})
      return () => { if (handler===next) { handler=undefined;ready=false;current=undefined } }
    },
    get storage() {return storage(current)},
    get timer() {return timer(current)},
  }
  if (allowsFiles) Object.defineProperty(shape,'files',{enumerable:true,get() {
    const owner=current
    return freeze({ openText:async function() {
      if (arguments.length) throw new TypeError('openText takes no arguments')
      const data=await request(owner,'file',{})()
      return data === null ? null : freeze(data)
    }})
  }})
  if (runtimeActions) Object.defineProperty(shape,'request',{enumerable:true,get() {
    const owner=current
    return async function(value) {
      if (closed || !owner || owner!==current) throw expired()
      if (!ready || pendingAction) throw panelJson.error('WindowRequestBusyError')
      let input
      try {
        if (arguments.length!==1) throw new TypeError()
        input=panelJson.snapshot(value,['action','payload'])
        if (!panelJson.validAction(input.action)) throw new TypeError()
      } catch { throw panelJson.error('InvalidWindowRequestError') }
      pendingAction=true
      try {return panelJson.reply(await request(owner,'action',input)())}
      finally {pendingAction=false}
    }
  }})
  Object.defineProperty(window,'uipilotPluginWindow',{value:freeze(shape)})
  window.addEventListener('pagehide',()=>{closed=true;ready=false;handler=current=undefined},{once:true})
})
