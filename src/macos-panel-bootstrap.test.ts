import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import { expect, it, vi } from 'vitest'

const script = readFileSync(new URL('../src-tauri/macos-plugin-panel/bootstrap.js', import.meta.url), 'utf8')
const update = { sessionEpoch: '7', requestId: 'public-request-0000000000000001', data: { note: '示例' } }

function documentPort(take: () => Promise<string>, ack = async (_payload: string) => 'true') {
  const post = vi.fn(async (message: string) => {
    expect(message.startsWith('fixed-synthetic-key\n')).toBe(true)
    const payload = message.slice(message.indexOf('\n') + 1)
    return payload === 'take' ? take() : payload === 'ready' ? 'true' : ack(payload)
  })
  const events = new Map<string, () => void>()
  const window = {
    webkit: { messageHandlers: { uipilotPanel: { postMessage: post } } },
    addEventListener: (key: string, fn: () => void) => events.set(key, fn),
  } as unknown as {
    __UIPILOT_PANEL_TAKE__(): Promise<void>
    __UIPILOT_PANEL_HISTORY_CHANGED__(): Promise<void>
    uipilotPluginPanel: {
      clipboardHistory: {list(input?: {query?: string}): Promise<{ revision: string, entries: unknown[] }>, onChanged(handler: (snapshot: {revision:string}) => void): () => void}
      onUpdate(callback: (value: typeof update) => Promise<void> | void): () => void
      onReady(callback: (value: unknown) => void): void
    }
  }
  runInNewContext(`(${script})('fixed-synthetic-key')`, { window })
  return { window, events, post }
}

it('delivers one frozen update to its own document and acknowledges only after its handler finishes', async () => {
  let finish!: () => void
  const work = new Promise<void>(resolve => { finish = resolve })
  const { window, post } = documentPort(async () => JSON.stringify(update))
  const ready = vi.fn()
  const received = vi.fn(async payload => { expect(Object.isFrozen(payload.data)).toBe(true); await work })
  expect(Object.keys(window.uipilotPluginPanel).sort()).toEqual(['clipboardHistory', 'onReady', 'onUpdate'])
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
