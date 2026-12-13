// @vitest-environment jsdom
import { act, createRef } from 'react'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { ProcessControlPage, type ProcessControlPageHandle } from './process-control-page'
import type { LauncherProcessList } from './protocol'

it('navigates a Windows process group and confirms exactly the selected level', async () => {
  vi.stubGlobal('matchMedia', vi.fn(() => ({
    matches: false, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {},
  })))
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  const prototype = HTMLDialogElement.prototype
  const methods = ['showModal', 'close'] as const
  const original = methods.map(name => Object.getOwnPropertyDescriptor(prototype, name))
  methods.forEach(name => Object.defineProperty(prototype, name, {
    configurable: true,
    value(this: HTMLDialogElement) { this.open = name === 'showModal' },
  }))
  const container = document.createElement('div')
  document.body.append(container)
  const root = createRoot(container)
  const ref = createRef<ProcessControlPageHandle>()
  const stopLauncherProcess = vi.fn(async () => ({ stopped: 1, failed: 0, remaining: 0 }))
  const rows: LauncherProcessList['rows'] = [
    ...Array.from({ length: 7 }, (_, id) => ({
      id, pid: 410 + id, name: 'Weixin.exe', path: 'C:\\Weixin\\Weixin.exe', groupId: 0,
      category: id === 0 ? 'application' as const : 'background' as const,
    })),
    { id: 7, pid: 700, name: 'Alpha.exe', path: null, category: 'application' },
    { id: 8, pid: 800, name: 'ZBackground.exe', path: null, category: 'background' },
    { id: 9, pid: 900, name: 'ZWindows.exe', path: null, category: 'windows' },
  ]
  const client = { listLauncherProcesses: vi.fn(async () => ({ revision: '1', rows })), stopLauncherProcess }
  const options = () => [...container.querySelectorAll<HTMLElement>('.process-control-list [role="option"]')]
  const dialog = () => container.querySelector<HTMLDialogElement>('dialog[open]')
  const key = (value: string) => act(() => {
    document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', { key: value, bubbles: true, cancelable: true }))
  })
  const button = (label: string) => [...dialog()!.querySelectorAll('button')].find(b => b.textContent?.replace(/\s/g, '') === label)!
  try {
    await act(async () => root.render(<ProcessControlPage platform="windows" ref={ref}
      client={client} source={{ requestId: 'r', resultId: 'kill', query: '' }}
      commandTag={null} close={vi.fn()} onStatus={vi.fn()} />))
    expect([...container.querySelectorAll('.process-control-section-heading')].map(node => node.textContent))
      .toEqual(['应用 (2)', '后台进程 (1)', 'Windows 进程 (1)'])
    expect(options().map(row => row.id)).toEqual(['kill-process-0', 'kill-process-7', 'kill-process-8', 'kill-process-9'])
    const sort = container.querySelector<HTMLButtonElement>('button[aria-label="名称降序"]')!
    act(() => sort.click())
    expect(options().map(row => row.id)).toEqual(['kill-process-7', 'kill-process-0', 'kill-process-8', 'kill-process-9'])
    act(() => sort.click())
    expect(options()[0].textContent).toContain('7 个进程')
    key('ArrowDown')
    key('ArrowRight')
    expect(options()).toHaveLength(7)
    expect(container.querySelector('.process-control-section-heading')).toBeNull()
    expect(document.activeElement).toBe(options()[0])
    key('ArrowDown')
    key('Enter')
    expect(dialog()?.textContent).toContain('PID 411')
    act(() => button('取消').click())
    await vi.waitFor(() => expect(document.activeElement).toBe(options()[1]))
    key('ArrowLeft')
    expect(options()).toHaveLength(4)
    expect(document.activeElement).toBe(options()[0])
    key('Enter')
    expect(dialog()?.textContent).toContain('7 个进程')
    expect(stopLauncherProcess).not.toHaveBeenCalled()
    await act(async () => button('确认终止').click())
    expect(stopLauncherProcess).toHaveBeenCalledWith({ revision: '1', id: 0, force: false, group: true })
  } finally {
    act(() => root.unmount())
    container.remove()
    methods.forEach((name, index) => {
      if (original[index]) Object.defineProperty(prototype, name, original[index])
      else Reflect.deleteProperty(prototype, name)
    })
    vi.unstubAllGlobals()
  }
})
