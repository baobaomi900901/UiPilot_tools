import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import { expect, it, vi } from 'vitest'

const sharedMenu = ['../src-tauri/src/public_plugins/panel_action_json.js','context-actions-ui.js','panel-context-actions.js'].map(file => readFileSync(new URL(file, import.meta.url),'utf8')).join('\n').replaceAll('export function','function')
const script = readFileSync(new URL('../src-tauri/macos-plugin-panel/bootstrap.js', import.meta.url), 'utf8').replace('/*__PANEL_CONTEXT_ACTIONS__*/', () => sharedMenu)
const themeSource = readFileSync(new URL('../src-tauri/macos-plugin-panel/theme.js', import.meta.url), 'utf8')
const update = { sessionEpoch: '7', requestId: 'public-request-0000000000000001', data: { note: '示例' } }

function documentPort(take: () => Promise<string>, ack = async (_payload: string) => 'true', keys = false, receives = false, offers = false, actions = false, readyReply: string | Promise<string> = 'true') {
  const modal = vi.fn(() => false)
  const hasFocus = vi.fn(() => true)
  const style = {setProperty: vi.fn()}
  const post = vi.fn(async (message: string) => {
    expect(message.startsWith('fixed-synthetic-key\n')).toBe(true)
    const payload = message.slice(message.indexOf('\n') + 1)
    return payload === 'take' ? take() : payload === 'ready' ? readyReply : ack(payload)
  })
  const events = new Map<string, () => void>()
  const capture = vi.fn()
  const window = {
    webkit: { messageHandlers: { uipilotPanel: { postMessage: post } } },
    addEventListener: (key: string, fn: () => void) => events.set(key, fn),
  } as unknown as {
    __UIPILOT_PANEL_TAKE__(): Promise<void>
    __UIPILOT_PANEL_SHARE_SNAPSHOT__(request:string): string | null
    __UIPILOT_PANEL_KEYS__(): Promise<void>
    __UIPILOT_PANEL_HISTORY_CHANGED__(): Promise<void>
    uipilotPluginPanel: {
      share?: {onSource(handler:()=>unknown):()=>void; onReceive(handler:(event:{transferId:string,payload:{text:string}}) => unknown):() => void}
      focusHostInput():Promise<void>
      requestHide():Promise<void>
      request(input:unknown): Promise<unknown>
      setStatus(input:{message:string,tone?:string}):Promise<void>
      clipboardHistory: {paste(input:{id:string;routeSequence:string}):Promise<{outcome:string}>;list(input?: {query?: string}): Promise<{ revision: string, entries: unknown[] }>, onChanged(handler: (snapshot: {revision:string}) => void): () => void}
      onHostKey(callback: (event: {key:string}) => Promise<void> | void): () => void
      onUpdate(callback: (value: typeof update) => Promise<void> | void): () => void
      onReady(callback: (value: unknown) => void): void
    }
  }
  runInNewContext(`(${script.replace('/*__MACOS_THEME__*/', () => themeSource)})('fixed-synthetic-key',${keys},${receives},${offers},null,${actions})`, { window, TextEncoder, setTimeout, document: {addEventListener:capture, documentElement:{style}, querySelector:modal, hasFocus} })
  return { window, events, post, style, modal, hasFocus, capture }
}

it('delivers one frozen update to its own document and acknowledges only after its handler finishes', async () => {
  let finish!: () => void
  const work = new Promise<void>(resolve => { finish = resolve })
  const { window, post } = documentPort(async () => JSON.stringify(update))
  const ready = vi.fn()
  const received = vi.fn(async payload => { expect(Object.isFrozen(payload.data)).toBe(true); await work })
  expect(Object.keys(window.uipilotPluginPanel).sort()).toEqual(['clipboardHistory','focusHostInput','onActions','onHostKey','onReady','onUpdate','requestHide','setStatus','storage'])
  window.uipilotPluginPanel.onReady(ready)
  window.uipilotPluginPanel.onUpdate(received)
  await vi.waitFor(() => expect(received).toHaveBeenCalledOnce())
  expect(post.mock.calls.map(call => call[0].split('\n')[1])).toEqual(['ready', 'take'])
  finish()
  await vi.waitFor(() => expect(ready).toHaveBeenCalledWith({ sessionEpoch: '7', requestId: update.requestId }))
})

it('drops a pending native reply when the document leaves', async () => {
  let release!: (reply: string) => void
  const { window, events, post } = documentPort(() => new Promise(resolve => { release = resolve }))
  const seen = vi.fn()
  window.uipilotPluginPanel.onUpdate(seen)
  await vi.waitFor(() => expect(post).toHaveBeenCalledWith('fixed-synthetic-key\ntake'))
  events.get('pagehide')!()
  release(JSON.stringify(update))
  await new Promise(resolve => setTimeout(resolve, 0))
  expect(seen).not.toHaveBeenCalled()
  expect(post).toHaveBeenCalledTimes(2)
})

it.each(['pending', 'throws', 'rejects'])('keeps delivering after a %s ready callback', async mode => {
  let sequence = 0
  const { window } = documentPort(async () => JSON.stringify({ ...update, requestId: String(++sequence) }))
  const ready = vi.fn(() => {
    if (mode === 'throws') throw new Error('ready')
    if (mode === 'rejects') return Promise.reject(new Error('ready'))
    return new Promise<void>(() => {})
  })
  window.uipilotPluginPanel.onReady(ready)
  const seen = vi.fn()
  const unsubscribe = window.uipilotPluginPanel.onUpdate(seen)
  await vi.waitFor(() => expect(ready).toHaveBeenCalledTimes(1))
  await window.__UIPILOT_PANEL_TAKE__()
  expect(seen.mock.calls.map(([value]) => value.requestId)).toEqual(['1', '2'])
  unsubscribe()
  expect(() => window.uipilotPluginPanel.onReady(vi.fn())).toThrow()
})

it.each([true, false])('drains a replacement while an earlier acknowledgement is pending (expired=%s)', async expired => {
  let next = 0
  let release!: () => void
  const pending = new Promise<void>(resolve => { release = resolve })
  const ack = vi.fn(async (payload: string) => {
    if (JSON.parse(payload).requestId === '1') {
      await pending
      if (expired) throw new Error('expiredDocument')
    }
    return 'true'
  })
  const { window } = documentPort(async () => JSON.stringify({ ...update, requestId: String(++next) }), ack)
  const noticed = vi.fn()
  const seen = vi.fn()
  window.uipilotPluginPanel.onReady(noticed)
  window.uipilotPluginPanel.onUpdate(seen)
  await vi.waitFor(() => expect(ack).toHaveBeenCalledOnce())
  await window.__UIPILOT_PANEL_TAKE__()
  release()
  await vi.waitFor(() => expect(noticed).toHaveBeenCalledTimes(1))
  expect(seen.mock.calls.map(([value]) => value.requestId)).toEqual(['1', '2'])
  expect(noticed.mock.calls[0][0].requestId).toBe('2')
})

it('queries bounded history through its own document and discards a reply after teardown', async () => {
  let release!: (value: string) => void
  const wait = new Promise<string>(resolve => { release = resolve })
  const ack = vi.fn(async (payload: string) => payload.endsWith('pending') ? wait : '{"snapshot":{"revision":"3","entries":[]}}')
  const { window, events } = documentPort(async () => 'null', ack)
  const history = window.uipilotPluginPanel.clipboardHistory
  const query = '😀'.repeat(512)
  const result = await history.list({ query })
  expect(ack).toHaveBeenCalledWith('history.list\n' + query)
  expect(Object.isFrozen(result.entries)).toBe(true)
  await expect(history.list({ query: query + 'x' })).rejects.toMatchObject({ name: 'InvalidQuery' })
  const late = history.list({ query: 'pending' })
  events.get('pagehide')!()
  release('{"snapshot":{"revision":"4","entries":[]}}')
  await expect(late).rejects.toMatchObject({ name: 'ExpiredPanelSession' })
})

it('keeps revisions monotonic across concurrent history reads and isolates filtered snapshots', async () => {
  const pending: ((value: string) => void)[] = []
  const { window } = documentPort(async () => 'null', () => new Promise(resolve => pending.push(resolve)))
  const h = window.uipilotPluginPanel.clipboardHistory
  const snapshot = (revision: string, id: string) => JSON.stringify({snapshot:{revision,entries:[{id}]}})
  const a = h.list()
  const b = h.list()
  pending[1](snapshot('10', 'all'))
  expect((await b).revision).toBe('10')
  pending[0](snapshot('9', 'old'))
  expect((await a).entries).toEqual([{id:'all'}])
  const filtered = h.list({query:'new'})
  pending[2](snapshot('15','filtered'))
  expect((await filtered).entries).toEqual([{id:'filtered'}])
  const seen = vi.fn()
  const stop = h.onChanged(seen)
  await vi.waitFor(() => expect(pending.length).toBe(4))
  pending[3](snapshot('9','old'))
  await vi.waitFor(() => expect(seen).toHaveBeenCalledWith({revision:'10',entries:[{id:'all'}]}))
  const refresh = window.__UIPILOT_PANEL_HISTORY_CHANGED__()
  stop()
  const next = vi.fn()
  h.onChanged(next)
  pending[4](snapshot('11','updated'))
  await vi.waitFor(() => expect(pending.length).toBe(6))
  pending[5](snapshot('11','updated'))
  await refresh
  expect(seen).toHaveBeenCalledTimes(1)
  expect(next).toHaveBeenCalledWith({revision:'11',entries:[{id:'updated'}]})
  for (const invalid of [3, [], {query:2}, {extra:true}]) {
    await expect(h.list(invalid as never)).rejects.toMatchObject({ name:'TypeError' })
  }
})

it('waits for the declared key receiver and serializes two host-routed keys', async () => {
  let release!: () => void
  const wait = new Promise<void>(resolve => {release = resolve})
  const pending = ['ArrowDown','Tab']
  const {window,post} = documentPort(async () => JSON.stringify(update), async op => {
    if (op !== 'keys.take') return 'true'
    const key = pending.shift()
    return JSON.stringify(key ? {requestId:update.requestId,event:{key,sessionEpoch:'7'}} : null)
  }, true)
  const api = window.uipilotPluginPanel
  api.onUpdate(() => {})
  expect(post).not.toHaveBeenCalled()
  const seen = vi.fn(async ({key}) => {if (key === 'ArrowDown') await wait})
  api.onHostKey(seen)
  await vi.waitFor(() => expect(post).toHaveBeenCalledWith('fixed-synthetic-key\nready'))
  await vi.waitFor(() => expect(post.mock.calls.some(([s]) => s.includes(update.requestId))).toBe(true))
  const running = window.__UIPILOT_PANEL_KEYS__()
  await vi.waitFor(() => expect(seen).toHaveBeenCalledOnce())
  await window.__UIPILOT_PANEL_KEYS__()
  release()
  await running
  expect(seen.mock.calls.map(([event]) => event.key)).toEqual(['ArrowDown','Tab'])
  const plain = documentPort(async () => 'null')
  expect(() => plain.window.uipilotPluginPanel.onHostKey(() => {})).toThrow()
})

it.each([true, false])('acknowledges the selected document before sharing and requires a synchronous acceptance (%s)', async synchronous => {
  const receipts: unknown[] = []
  const event = {transferId:'17', payload:{text:'编辑后的文本'}}
  const { window } = documentPort(async () => JSON.stringify(update), async payload => {
    if (payload.startsWith('share.claim\n')) return JSON.stringify(event)
    if (payload.startsWith('share.received\n')) receipts.push(JSON.parse(payload.split('\n')[1]))
    return 'true'
  }, false, true)
  const receive = vi.fn((value: typeof event) => {
    expect(Object.isFrozen(value.payload)).toBe(true)
    return synchronous ? {accepted:true} : Promise.resolve({accepted:true})
  })
  window.uipilotPluginPanel.share!.onReceive(receive)
  window.uipilotPluginPanel.onUpdate(() => {})
  await vi.waitFor(() => expect(receipts).toEqual([{requestId:update.requestId,transferId:'17',accepted:synchronous}]))
  expect(receive).toHaveBeenCalledOnce()
})

it.each(['resolve', 'reject', 'replace', 'close'])('waits for asynchronous Ready before claiming (%s)', async mode => {
  let release!: () => void, fail!: () => void, sequence = 0
  const pending = new Promise<void>((ok,no) => { release = ok; fail = no })
  const messages: string[] = []
  const {window,events} = documentPort(async () => JSON.stringify({...update,requestId:String(++sequence)}), async message => {
    messages.push(message)
    return message.startsWith('share.claim') ? 'null' : 'true'
  }, false, true)
  const started = vi.fn((notice:unknown) => (notice as {requestId:string}).requestId === '1' ? pending : undefined)
  window.uipilotPluginPanel.onReady(started)
  window.uipilotPluginPanel.onUpdate(() => {})
  await vi.waitFor(() => expect(started).toHaveBeenCalledOnce())
  expect(() => window.uipilotPluginPanel.share!.onReceive(() => ({accepted:true}))).toThrow()
  expect(messages.filter(m => m.startsWith('share.'))).toEqual([])
  if (mode === 'replace') {
    await window.__UIPILOT_PANEL_TAKE__()
    await vi.waitFor(() => expect(messages).toContain('share.claim\n2'))
  }
  if (mode === 'close') events.get('pagehide')!()
  if (mode === 'reject') fail(); else release()
  await new Promise(resolve => setTimeout(resolve,0))
  expect(messages.filter(m => m.startsWith('share.'))).toEqual(mode === 'replace' ? ['share.claim\n2'] : mode === 'resolve' ? ['share.claim\n1'] : mode === 'reject' ? ['share.failed\n1'] : [])
})

it('snapshots only a declared source for its settled request and enforces the UTF-8 text limit', async () => {
  let value:unknown = {type:'text/plain',text:'  保留换行\n🙂  '}
  const {window,events,post} = documentPort(async () => JSON.stringify(update), undefined, false,false,true)
  const panel = window.uipilotPluginPanel
  const unsubscribe = panel.share!.onSource(() => value)
  expect(window.__UIPILOT_PANEL_SHARE_SNAPSHOT__(update.requestId)).toBeNull()
  panel.onUpdate(() => {})
  const snapshot = () => window.__UIPILOT_PANEL_SHARE_SNAPSHOT__(update.requestId)
  await vi.waitFor(() => expect(JSON.parse(snapshot()!)).toEqual(value))
  expect(window.__UIPILOT_PANEL_SHARE_SNAPSHOT__('other')).toBeNull()
  value = {type:'text/plain',text:'🙂'.repeat(4096)}
  expect(JSON.parse(snapshot()!).text).toHaveLength(8192)
  for (const invalid of ['🙂'.repeat(4097),'\ud800',' \n','a\0b']) {
    value = {type:'text/plain',text:invalid}
    expect(snapshot()).toBeNull()
  }
  value = Promise.reject(new Error('invalid source'))
  expect(snapshot()).toBeNull()
  expect(post.mock.calls.every(([message]) => !message.includes('保留换行'))).toBe(true)
  unsubscribe()
  expect(snapshot()).toBeNull()
  events.get('pagehide')!()
  expect(snapshot()).toBeNull()
})

it('returns Busy until update ACK and routed key callbacks finish, then expires on close', async () => {
  let settle!:()=>void, finishKey!:()=>void
  const pendingAck = new Promise<void>(resolve => {settle=resolve})
  const keyWork = new Promise<void>(resolve => {finishKey=resolve})
  let delivered = false
  const {window,events,post}=documentPort(async()=>JSON.stringify(update), async command=>{
    if (command.startsWith('{')) {await pendingAck; return 'true'}
    if (command === 'keys.take') {
      if (delivered) return 'null'
      delivered=true
      return JSON.stringify({requestId:update.requestId,event:{key:'Enter',routeSequence:'4'}})
    }
    if (command.startsWith('action\n')) return '{"data":true}'
    return 'true'
  },true,false,false,true)
  const api=window.uipilotPluginPanel
  const input=Object.assign(Object.create(null),{action:'load',payload:null})
  const key=vi.fn(()=>keyWork)
  api.onHostKey(key)
  api.onUpdate(()=>{})
  await vi.waitFor(()=>expect(post.mock.calls.some(([op])=>op.includes(update.requestId))).toBe(true))
  await expect(api.request(input)).rejects.toMatchObject({name:'PanelRequestBusyError'})
  settle()
  await vi.waitFor(async()=>expect(await api.request(input)).toBe(true))
  const work=window.__UIPILOT_PANEL_KEYS__()
  await vi.waitFor(()=>expect(key).toHaveBeenCalledOnce())
  await expect(api.request(input)).rejects.toMatchObject({name:'PanelRequestBusyError'})
  finishKey()
  await work
  expect(post.mock.calls.some(([op])=>op.includes('keys.done\n') && op.includes('"routeSequence":"4"'))).toBe(true)
  await expect(api.request(input)).resolves.toBe(true)
  events.get('pagehide')!()
  await expect(api.request(input)).rejects.toMatchObject({name:'ExpiredPanelSession'})
})

it('acknowledges host hide before committing and drops a pending commit on page exit', async () => {
  const first=documentPort(async()=>'null',async payload=>payload==='host.hide.admit' ? '"3"' : 'true')
  await first.window.uipilotPluginPanel.focusHostInput()
  expect(first.post).toHaveBeenCalledWith('fixed-synthetic-key\nhost.focus')
  await first.window.uipilotPluginPanel.requestHide()
  expect(first.post).toHaveBeenCalledWith('fixed-synthetic-key\nhost.hide.admit')
  expect(first.post).not.toHaveBeenCalledWith('fixed-synthetic-key\nhost.hide.commit\n3')
  await vi.waitFor(()=>expect(first.post).toHaveBeenCalledWith('fixed-synthetic-key\nhost.hide.commit\n3'))
  const second=documentPort(async()=>'null',async payload=>payload==='host.hide.admit' ? '"3"' : 'true')
  await second.window.uipilotPluginPanel.requestHide()
  second.events.get('pagehide')!()
  await new Promise(resolve=>setTimeout(resolve,0))
  expect(second.post).not.toHaveBeenCalledWith('fixed-synthetic-key\nhost.hide.commit\n3')
  await expect(second.window.uipilotPluginPanel.focusHostInput()).resolves.toBeUndefined()
  expect(first.post).toHaveBeenCalledWith('fixed-synthetic-key\nhost.hide.observed\n3')
  const failure=documentPort(async()=>'null',async()=>{throw new Error('windowFailed')})
  await expect(failure.window.uipilotPluginPanel.focusHostInput()).rejects.toMatchObject({name:'windowFailed'})
  const stale=documentPort(async()=>'null',async()=>{throw new Error('expiredDocument')})
  await expect(stale.window.uipilotPluginPanel.requestHide()).resolves.toBeUndefined()
})

it('settles routed history paste before the host may deliver the record', async () => {
  const order: string[] = []
  const {window} = documentPort(async () => 'null', async message => {
    if (message.startsWith('history.pasteObserved')) { order.push('observed'); return 'null' }
    expect(message).toBe('history.paste\n{"id":"2","routeSequence":"1"}')
    order.push('prepare')
    return '{"outcome":"admitted"}'
  })
  expect(await window.uipilotPluginPanel.clipboardHistory.paste({id:'2',routeSequence:'1'})).toEqual({outcome:'admitted'})
  order.push('caller resolved')
  await vi.waitFor(()=>expect(order).toEqual(['prepare','caller resolved','observed']))
})

it.each([['"dark"', '#07080a'], ['"light"', '#f7f7f8'], ['true', null], ['"unknown"', null]])(
  'uses the accepted initial theme %s while the first response is still pending',
  async (initial, background) => {
    const received = vi.fn()
    const take = vi.fn(async () => 'null')
    const {window, style, post} = documentPort(take, undefined, false, false, false, false, initial!)
    window.uipilotPluginPanel.onUpdate(received)
    await vi.waitFor(() => expect(take).toHaveBeenCalledOnce())
    if (background) expect(style.setProperty).toHaveBeenCalledWith('--uipilot-color-background', background)
    else expect(style.setProperty).not.toHaveBeenCalled()
    expect(received).not.toHaveBeenCalled()
    expect(post).toHaveBeenCalledTimes(2)
  },
)

it('retains the theme of a delivered update when the initial ready reply arrives late', async () => {
  let resolveReady!: (reply: string) => void
  const pending = new Promise<string>(resolve => { resolveReady = resolve })
  const take = vi.fn()
    .mockResolvedValueOnce(JSON.stringify({...update, theme:'dark'}))
    .mockResolvedValue('null')
  const {window, style} = documentPort(take, undefined, false, false, false, false, pending)
  const received = vi.fn()
  window.uipilotPluginPanel.onUpdate(received)
  await window.__UIPILOT_PANEL_TAKE__()
  resolveReady('"light"')
  await vi.waitFor(() => expect(take).toHaveBeenCalledTimes(2))
  expect(received).toHaveBeenCalledOnce()
  expect(style.setProperty).toHaveBeenCalledWith('--uipilot-color-background', '#07080a')
  expect(style.setProperty).not.toHaveBeenCalledWith('--uipilot-color-background', '#f7f7f8')
})

it('checks Panel shortcut eligibility at keydown and again after dispatch', async () => {
  let next: unknown = update
  const port = documentPort(async () => JSON.stringify(next))
  port.window.uipilotPluginPanel.onUpdate(() => {})
  await vi.waitFor(() => expect(port.post.mock.calls.some(([wire]) => wire.includes(update.requestId))).toBe(true))
  next = null
  const send = port.events.get('keydown') as unknown as (event: object) => void
  const key = {key:'f', metaKey:true, isTrusted:true}
  for (const extra of [{ctrlKey:true},{shiftKey:true},{altKey:true},{repeat:true},{isComposing:true},
    {keyCode:229},{metaKey:false},{isTrusted:false},{defaultPrevented:true}]) send({...key,...extra})
  port.modal.mockReturnValue(true)
  send(key)
  port.modal.mockReturnValue(false)
  const consumed = {...key, defaultPrevented:false}
  send(consumed)
  consumed.defaultPrevented = true
  await new Promise(resolve => setTimeout(resolve,10))
  const requests = () => port.post.mock.calls.filter(([wire]) => wire.endsWith('host.focus')).length
  expect(requests()).toBe(0)
  send(key)
  port.modal.mockReturnValue(true)
  await new Promise(resolve => setTimeout(resolve,10))
  expect(requests()).toBe(0)
  port.modal.mockReturnValue(false)
  send(key)
  port.hasFocus.mockReturnValue(false)
  await new Promise(resolve => setTimeout(resolve,10))
  expect(requests()).toBe(0)
  port.hasFocus.mockReturnValue(true)
  send(key)
  await vi.waitFor(() => expect(requests()).toBe(1))
  send(key)
  port.events.get('pagehide')!()
  await new Promise(resolve => setTimeout(resolve,10))
  expect(requests()).toBe(1)
})

it('allows Cmd+F after native ready acceptance even while the first update is pending', async () => {
  let accept!: (reply:string) => void
  const ready = new Promise<string>(resolve => { accept = resolve })
  const take = vi.fn(async () => 'null')
  const p = documentPort(take, undefined, false, false, false, false, ready)
  const send = p.events.get('keydown') as unknown as (event: object) => void
  const key = {key:'f', metaKey:true, isTrusted:true}
  p.window.uipilotPluginPanel.onUpdate(vi.fn())
  send(key)
  accept('true')
  await vi.waitFor(() => expect(take).toHaveBeenCalledOnce())
  const requests = () => p.post.mock.calls.filter(([wire]) => wire.endsWith('host.focus')).length
  expect(requests()).toBe(0)
  send(key)
  await vi.waitFor(() => expect(requests()).toBe(1))
})

it('only hides for an unclaimed Escape from the current focused Panel document', async () => {
  const p = documentPort(async () => 'null', async body => body === 'host.hide.admit' ? '"17"' : 'true')
  p.window.uipilotPluginPanel.onUpdate(vi.fn())
  await vi.waitFor(() => expect(p.post).toHaveBeenCalledWith('fixed-synthetic-key\ntake'))
  const keydown = p.capture.mock.calls.find(([name]) => name === 'keydown')![1]
  const key = {key:'Escape', isTrusted:true}
  for (const extra of [{repeat:true},{isComposing:true},{keyCode:229},{isTrusted:false},
    {ctrlKey:true},{metaKey:true},{shiftKey:true},{altKey:true}]) keydown({...key,...extra})
  p.modal.mockReturnValue(true)
  keydown(key)
  p.modal.mockReturnValue(false)
  const claimed = {...key, defaultPrevented:false}
  keydown(claimed)
  claimed.defaultPrevented = true
  keydown(key)
  p.hasFocus.mockReturnValue(false)
  await new Promise(resolve => setTimeout(resolve,10))
  const hides = () => p.post.mock.calls.filter(([body]) => body.endsWith('host.hide.admit')).length
  expect(hides()).toBe(0)
  p.hasFocus.mockReturnValue(true)
  keydown(key)
  await vi.waitFor(() => expect(p.post).toHaveBeenCalledWith('fixed-synthetic-key\nhost.hide.commit\n17'))
  keydown(key)
  p.events.get('pagehide')!()
  await new Promise(resolve => setTimeout(resolve,10))
  expect(hides()).toBe(1)
})
