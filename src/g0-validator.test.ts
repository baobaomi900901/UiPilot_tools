// @vitest-environment jsdom
import { expect, test, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { readFileSync } from 'node:fs'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }))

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
    const search = root.querySelector<HTMLInputElement>('input[type=search]')!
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


test('overlay keeps the native locked outline when the pointer moves', async () => {
  vi.resetModules()
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener() {} }))
  window.history.replaceState({}, '', '/g0-overlay.html')
  const root = document.createElement('main'); root.id = 'g0'; document.body.append(root)
  let publish: ((event: any) => void) | undefined
  vi.mocked(listen).mockImplementation(async (_name, handler) => { publish = handler; return () => {} })
  const invokeMock = vi.mocked(invoke).mockReset()
  invokeMock.mockImplementation(async command => {
    if (command === 'g0_overlay_info') return { display: { bounds: { x: 0, y: 0, width: 100, height: 100 } }, image: 'frame.png', view: {} }
    throw new Error(`Unexpected command ${command}`)
  })
  try {
    await import('./g0-validator')
    await Promise.resolve(); await Promise.resolve()
    expect(publish).toBeDefined()
    publish!({ payload: { kind: 'ax_locked', rect: { x: 10, y: 20, width: 30, height: 22 }, status: '已锁定' } })
    const selection = root.querySelector<HTMLElement>('.g0-selection')!
    expect(selection.hidden).toBe(false); expect(selection.dataset.kind).toBe('ax_locked')
    root.dispatchEvent(new Event('pointermove', { bubbles: true }))
    expect(selection.hidden).toBe(false); expect(selection.style.left).toBe('10px')
    expect(invokeMock.mock.calls.some(([name]) => name === 'g0_pointer')).toBe(false)
    const css = readFileSync('src/g0-validator.css', 'utf8')
    expect(css).toMatch(/\[data-kind=ax_locked\]\{[^}]*border-color:var\(--uipilot-ui-icon-green\)[^}]*border-style:dashed/)
  } finally {
    root.remove(); window.history.replaceState({}, '', '/'); vi.unstubAllGlobals()
  }
})

test('Finder comparison is opt-in and accompanies only the freeze request', async () => {
  vi.resetModules()
  vi.useFakeTimers()
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener() {} }))
  const root = document.createElement('main')
  root.id = 'g0'
  document.body.append(root)
  const mock = vi.mocked(invoke).mockReset()
  mock.mockImplementation(async command => {
    if (command === 'g0_status') return { active: false, busy: false, handshake: { trusted: true }, events: [] }
    if (command === 'g0_begin') return undefined
    throw new Error(`Unexpected command ${command}`)
  })
  try {
    await import('./g0-validator')
    await vi.advanceTimersByTimeAsync(0)
    const option = root.querySelector<HTMLInputElement>('input[type=checkbox]')!
    const begin = [...root.querySelectorAll('button')].find(button => button.textContent?.includes('冻结屏幕'))!
    expect(option.checked).toBe(false)
    option.checked = true
    begin.click()
    await vi.advanceTimersByTimeAsync(0)
    expect(mock).toHaveBeenCalledWith('g0_begin', { comparison: true })
  } finally {
    vi.clearAllTimers(); vi.useRealTimers(); vi.unstubAllGlobals(); root.remove()
  }
})
