// @vitest-environment jsdom
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { expect, it, vi } from 'vitest'
import { UpdateSettings, UpdateNotice } from './update-settings'
import { useUpdates, type UpdateState } from './update-client'
import type { LauncherClient } from './protocol'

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
