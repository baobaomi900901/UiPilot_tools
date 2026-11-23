import { readFileSync } from 'node:fs'
import { runInNewContext } from 'node:vm'
import { expect, it, vi } from 'vitest'

const script = readFileSync(new URL('../src-tauri/macos-plugin-panel/bootstrap.js', import.meta.url), 'utf8')
const update = { sessionEpoch: '7', requestId: 'public-request-0000000000000001', data: { note: '示例' } }

function documentPort(take: () => Promise<string>) {
  const post = vi.fn(async (message: string) => {
    expect(message.startsWith('fixed-synthetic-key\n')).toBe(true)
    return message === 'fixed-synthetic-key\ntake' ? take() : 'true'
  })
  const events = new Map<string, () => void>()
  const window = {
    webkit: { messageHandlers: { uipilotPanel: { postMessage: post } } },
    addEventListener: (key: string, fn: () => void) => events.set(key, fn),
  } as unknown as {
    __UIPILOT_PANEL_TAKE__(): Promise<void>
    uipilotPluginPanel: {
      onUpdate(callback: (value: typeof update) => Promise<void> | void): void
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
  expect(Object.keys(window.uipilotPluginPanel).sort()).toEqual(['onReady', 'onUpdate'])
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
