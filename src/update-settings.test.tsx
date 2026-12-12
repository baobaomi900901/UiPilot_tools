// @vitest-environment jsdom
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { UpdateSettings, UpdateNotice } from './update-settings'
import { useUpdates, type UpdateState } from './update-client'
import type { LauncherClient } from './protocol'

it('reports each failed channel without hiding a verified installer', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  const container = document.body.appendChild(document.createElement('div'))
  const root = createRoot(container)
  const state: UpdateState = {
    revision: 2, automatic: true, busy: false, currentVersion: '1.0.0', plugins: [], message: '',
    app: { version: '1.2.3', candidateId: 'one', notes: '', status: 'ready', progress: null, later: false },
    appError: null, pluginError: '检查更新失败',
  }
  const render = () => act(async () => root.render(<UpdateSettings updates={{ state, act: vi.fn(), error: '' }} />))
  try {
    await render()
    expect(container.textContent).toContain('官方插件检查更新失败')
    expect(container.textContent).toContain('安装并重启')
    expect(container.textContent).not.toContain('主程序检查更新失败')
    state.appError = '下载更新失败'
    await render()
    expect(container.textContent).toContain('主程序下载更新失败')
    expect(container.textContent).toContain('官方插件检查更新失败')
  } finally {
    await act(async () => root.unmount())
    container.remove()
    vi.unstubAllGlobals()
  }
})

it('keeps the verified installer available while downloading or retrying a newer version', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  const container = document.body.appendChild(document.createElement('div'))
  const root = createRoot(container)
  const action = vi.fn().mockResolvedValue(undefined)
  const open = vi.fn()
  const state: UpdateState = {
    revision: 1, automatic: false, busy: false, currentVersion: '1.0.0', plugins: [], message: '',
    app: { version: '1.2.3', candidateId: 'one', notes: '', status: 'ready', progress: null, later: false },
    newer: [{
      version: '1.3.0', candidateId: 'two', notes: '', status: 'available', progress: null, later: false,
      pluginId: '', currentVersion: '', minimumHostVersion: '', switchSource: false,
    }],
  }
  const updates = {state, act: action, error: ''}
  const render = () => act(async () => root.render(<>
    <UpdateSettings updates={updates} /><UpdateNotice updates={updates} open={open} />
  </>))
  const button = (label: string) => [...container.querySelectorAll('button')].find(b => b.textContent === label)
  try {
    await render()
    expect(button('安装并重启')?.disabled).toBe(false)
    expect(container.textContent).toContain('v1.3.0')
    await act(async () => button('下载更新')!.click())
    expect(action).toHaveBeenCalledWith('download', 'two')
    state.busy = true
    state.newer![0].status = 'downloading'
    state.newer![0].progress = 41
    await render()
    expect(container.textContent).toContain('v1.3.0 · 41%')
    expect(button('安装并重启')?.disabled).toBe(false)
    state.busy = false
    state.newer![0].status = 'failed'
    updates.error = '下载失败'
    await render()
    expect(button('安装并重启')?.disabled).toBe(false)
    expect(button('查看更新错误')!.hasAttribute('role')).toBe(false)
    await act(async () => button('查看更新错误')!.click())
    expect(open).toHaveBeenCalledWith('general')
    await act(async () => button('重试下载')!.click())
    expect(action).toHaveBeenLastCalledWith('download', 'two')
  } finally {
    await act(async () => root.unmount())
    container.remove()
    vi.unstubAllGlobals()
  }
})

it('only confirms the displayed ready package, treating notes as plain text', async () => {
  const state: UpdateState = {
    revision: 1, automatic: true, busy: false, currentVersion: '1.0.0', plugins: [], message: '',
    app: { version: '1.2.3', candidateId: 'one', notes: '<b>修复</b>', status: 'ready', progress: null, later: false }
  }
  const updateAction = vi.fn().mockResolvedValue(undefined)
  const client = { updateStatus: async () => state, updateAction } as unknown as LauncherClient
  function View() { return <UpdateSettings updates={useUpdates(client)} /> }
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} })
  vi.stubGlobal('matchMedia', () => ({matches:false, addEventListener() {}, removeEventListener() {}}))
  const root = createRoot(document.body.appendChild(document.createElement('div')))
  const click = async (label:string) => act(async () => {
    const btn = [...document.querySelectorAll('button')].find(b => b.textContent?.replace(/\s/g,'') === label)
    expect(btn).toBeTruthy()
    btn!.click()
  })
  await act(async () => root.render(<View />))
  await click('安装并重启')
  expect(updateAction).not.toHaveBeenCalled()
  expect(document.body.textContent).toContain('<b>修复</b>')
  await click('稍后')
  expect(updateAction).toHaveBeenCalledWith(expect.objectContaining({action:'later',candidateId:'one'}))
  await vi.waitFor(() => expect(document.activeElement?.textContent === '安装并重启').toBe(true), {timeout:300})
  await act(async () => root.unmount())
  vi.unstubAllGlobals()
})

it('ignores stale snapshots and only offers verified packages without stealing input focus', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  const root = createRoot(document.body.appendChild(document.createElement('div')))
  const ready: UpdateState = {
    revision: 2, automatic: true, busy: false, currentVersion: '1.0.0', plugins: [], message: '',
    app: { version: '1.2.3', candidateId: 'one', notes: '', status: 'ready', progress: null, later: false },
  }
  let current: UpdateState = { ...ready, revision: 1, app: { ...ready.app!, status: 'downloading' } }
  let notify = () => {}
  const stop = vi.fn()
  const client = {
    updateStatus: vi.fn(async () => current),
    listenUpdates: vi.fn(async (handler: () => void) => { notify = handler; return stop }),
  } as unknown as LauncherClient
  function View({enabled}: {enabled: boolean}) {
    return <><input /><UpdateNotice updates={useUpdates(client, enabled)} open={() => {}} /></>
  }
  await act(async () => root.render(<View enabled={false} />))
  expect(client.updateStatus).not.toHaveBeenCalled()
  expect(client.listenUpdates).not.toHaveBeenCalled()
  await act(async () => root.render(<View enabled />))
  expect(document.body.textContent).not.toContain('已下载')
  const input = document.querySelector('input')!
  input.focus()
  current = ready
  await act(async () => notify())
  expect(document.body.textContent).toContain('v1.2.3 已下载')
  expect(document.activeElement).toBe(input)
  expect(document.querySelector('[role=dialog]')).toBeNull()
  current = { ...ready, revision: 3, app: { ...ready.app!, later: true } }
  await act(async () => notify())
  current = ready
  await act(async () => notify())
  expect(document.body.textContent).not.toContain('已下载')
  await act(async () => root.unmount())
  expect(stop).toHaveBeenCalledOnce()
  vi.unstubAllGlobals()
})

it('confirms the displayed Mac installer only once, with offline notes and no Windows instructions', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} })
  vi.stubGlobal('matchMedia', () => ({matches:false, addEventListener() {}, removeEventListener() {}}))
  const container = document.body.appendChild(document.createElement('div'))
  const root = createRoot(container)
  const action = vi.fn().mockResolvedValue(undefined)
  const state: UpdateState = {
    revision: 1, automatic: true, busy: false, currentVersion: '1.0.0', plugins: [], message: '',
    app: { version: '1.2.0', candidateId: 'mac-local', notes: '离线安装\n<b>新版</b>', status: 'ready', progress: null, later: false },
  }
  const updates = { state, act: action, error: '' }
  try {
    await act(async () => root.render(<UpdateSettings platform="macos" updates={updates} />))
    await act(async () => container.querySelector<HTMLButtonElement>('.update-row .ant-btn-primary')!.click())
    expect(action).not.toHaveBeenCalled()
    const dialog = document.querySelector('[role=dialog]')!
    expect(dialog.textContent).toContain('macOS')
    expect(dialog.textContent).not.toContain('Windows')
    expect(dialog.querySelector('.update-notes')!.textContent).toContain('<b>新版</b>')
    expect(dialog.querySelector('.update-notes b')).toBeNull()
    const confirm = dialog.querySelector<HTMLButtonElement>('.ant-btn-primary')!
    await act(async () => { confirm.click(); confirm.click() })
    expect(action).toHaveBeenCalledExactlyOnceWith('install', 'mac-local')
  } finally {
    await act(async () => root.unmount())
    container.remove()
    vi.unstubAllGlobals()
  }
})

it('invalidates the open Mac confirmation when a higher ready version takes its place', async () => {
  vi.stubGlobal('IS_REACT_ACT_ENVIRONMENT', true)
  vi.stubGlobal('ResizeObserver', class { observe() {} unobserve() {} disconnect() {} })
  vi.stubGlobal('matchMedia', () => ({matches:false, addEventListener() {}, removeEventListener() {}}))
  const container = document.body.appendChild(document.createElement('div'))
  const root = createRoot(container)
  const action = vi.fn().mockResolvedValue(undefined)
  const state: UpdateState = {
    revision: 1, automatic: true, busy: false, currentVersion: '1.0.0', plugins: [], message: '',
    app: { version: '1.2.0', candidateId: 'mac-local', notes: '', status: 'ready', progress: null, later: false },
  }
  const render = () => act(async () => root.render(<UpdateNotice platform="macos" updates={{state, act:action, error:''}} open={vi.fn()} />))
  try {
    await render()
    await act(async () => container.querySelector<HTMLButtonElement>('.update-notice button')!.click())
    const staleConfirmation = document.querySelector<HTMLButtonElement>('[role=dialog] .ant-btn-primary')!
    expect(staleConfirmation).not.toBeNull()
    state.app = { ...state.app!, version:'1.3.0', candidateId:'mac-newer' }
    await render()
    expect(container.textContent).toContain('v1.3.0')
    expect(document.querySelector('[role=dialog]')).toBeNull()
    await act(async () => staleConfirmation.click())
    expect(action).not.toHaveBeenCalled()
  } finally {
    await act(async () => root.unmount())
    container.remove()
    vi.unstubAllGlobals()
  }
})
