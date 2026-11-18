// @vitest-environment jsdom
import { expect, test, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

test('clearing session events ignores an older dashboard poll', async () => {
  vi.useFakeTimers()
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener() {} }))
  const root = document.createElement('main')
  root.id = 'g0'
  document.body.append(root)
  const initial = {
    active: false,
    busy: false,
    handshake: { trusted: true },
    events: [{ event: 'publication' }],
    view: { status: '验证完成' },
  }
  let calls = 0
  let resolveOldPoll!: (value: typeof initial) => void
  const oldPoll = new Promise<typeof initial>(resolve => { resolveOldPoll = resolve })
  const invokeMock = vi.mocked(invoke)
  invokeMock.mockImplementation(async command => {
    if (command === 'g0_clear_logs') return undefined
    if (command !== 'g0_status') throw new Error(`Unexpected command ${command}`)
    calls += 1
    if (calls === 1) return initial
    if (calls === 2) return oldPoll
    return { ...initial, events: [] }
  })

  try {
    await import('./g0-validator')
    await vi.advanceTimersByTimeAsync(0)
    const text = root.querySelector('textarea')!
    const buttons = [...root.querySelectorAll('button')]
    const clear = buttons.find(button => button.textContent === '清空日志')!
    const freeze = buttons.find(button => button.textContent?.includes('冻结屏幕'))!
    expect(text.value).toContain('publication')
    await vi.advanceTimersByTimeAsync(400)
    expect(calls).toBe(2)

    clear.click()
    await vi.advanceTimersByTimeAsync(0)
    resolveOldPoll(initial)
    await vi.advanceTimersByTimeAsync(0)
    expect(invokeMock).toHaveBeenCalledWith('g0_clear_logs')
    expect(text.value).toBe('')
    expect(clear.disabled).toBe(true)
    expect(freeze.disabled).toBe(false)
    expect(root.querySelector('footer')?.textContent).toBe('日志已清空。')
  } finally {
    vi.clearAllTimers()
    vi.useRealTimers()
    vi.unstubAllGlobals()
    root.remove()
  }
})
