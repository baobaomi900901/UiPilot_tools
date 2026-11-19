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
    const copy = buttons.find(button => button.textContent === '复制日志')!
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
    expect(copy.disabled).toBe(true)
    expect(freeze.disabled).toBe(false)
    expect(root.querySelector('footer')?.textContent).toBe('日志已清空。')
  } finally {
    vi.clearAllTimers()
    vi.useRealTimers()
    vi.unstubAllGlobals()
    root.remove()
  }
})

test('copy requests the complete host log and reports clipboard success or failure', async () => {
  vi.resetModules()
  vi.useFakeTimers()
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener() {} }))
  const root = document.createElement('main')
  root.id = 'g0'
  document.body.append(root)
  const events = [{ event: 'fallback' }, { event: 'child_exit' }]
  const invokeMock = vi.mocked(invoke).mockReset()
  invokeMock.mockImplementation(async command => {
    if (command === 'g0_status') return { active: false, busy: false, handshake: null, events }
    if (command === 'g0_copy_logs') return undefined
    throw new Error(`Unexpected command ${command}`)
  })

  try {
    await import('./g0-validator')
    const copy = [...root.querySelectorAll('button')].find(button => button.textContent === '复制日志')!
    const text = root.querySelector('textarea')!
    const footer = root.querySelector('footer')!
    await vi.advanceTimersByTimeAsync(0)
    expect(copy.disabled).toBe(false)
    const search = root.querySelector('input')!
    search.value = 'child_exit'
    search.dispatchEvent(new Event('input'))

    copy.click()
    expect(copy.disabled).toBe(true)
    expect(invokeMock).toHaveBeenLastCalledWith('g0_copy_logs')
    await vi.advanceTimersByTimeAsync(0)
    expect(footer.textContent).toBe('日志已复制。')
    expect(copy.disabled).toBe(false)
    expect(text.value).toBe(JSON.stringify(events, null, 2))

    invokeMock.mockRejectedValueOnce(new Error('clipboard busy'))
    copy.click()
    await vi.advanceTimersByTimeAsync(0)
    expect(footer.textContent).toBe('无法复制日志，请重试。')
    expect(copy.disabled).toBe(false)
  } finally {
    vi.clearAllTimers()
    vi.useRealTimers()
    vi.unstubAllGlobals()
    root.remove()
  }
})
