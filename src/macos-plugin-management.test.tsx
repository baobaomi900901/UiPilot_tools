// @vitest-environment jsdom
import { act, createRef } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { MacPluginManagement, type MacPluginManagementHandle } from './macos-plugin-management'
import type { MacPluginManagementClient, MacPluginRow, MacPluginSnapshot } from './macos-plugin-management-client'
const row: MacPluginRow = { pluginId: 'com.test.settings', name: '设置示例', description: '普通设置', version: '1.0.0', enabled: false, commands: [{ id: 'default', name: 'settings-demo', defaultName: 'settings-demo', nameOverride: null, favorite: false }], permissions: [{ permission: 'clipboard.write', granted: false }], settings: [{ type: 'text', key: 'greeting', label: '问候', default: '你好' }, { type: 'number', key: 'count', label: '数量', min: 1, max: 5 }], values: { greeting: '你好', count: 2 } }
const snapshot: MacPluginSnapshot = { revision: '12', plugins: [row] }
function fixture() { return { list: vi.fn(async () => snapshot), prepare: vi.fn(async () => ({ token: 'token-1', expectedRevision: '12', plugin: { ...row, version: '1.0.1' }, requiredPermissions: ['clipboard.write' as const] })), commit: vi.fn(async () => ({ ...snapshot, revision: '13' })), cancel: vi.fn(async () => {}), enabled: vi.fn<MacPluginManagementClient['enabled']>(async () => snapshot), permission: vi.fn<MacPluginManagementClient['permission']>(async () => snapshot), settings: vi.fn(async () => ({ ...snapshot, revision: '13' })), command: vi.fn<MacPluginManagementClient['command']>(async () => snapshot), remove: vi.fn(async () => ({ revision: '13', plugins: [] })) } satisfies MacPluginManagementClient }
let root: Root, host: HTMLDivElement
beforeEach(() => { Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true, ResizeObserver: class { observe() {} unobserve() {} disconnect() {} } }); window.matchMedia = vi.fn().mockImplementation(() => ({ matches: false, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {} })); host = document.createElement('div'); document.body.append(host); root = createRoot(host) })
afterEach(async () => { await act(async () => root.unmount()); host.remove(); document.body.innerHTML = '' })
function button(name: string) { return [...document.querySelectorAll<HTMLButtonElement>('button')].find(b => b.getAttribute('aria-label') === name || b.textContent?.replace(/\s/g, '') === name.replace(/\s/g, ''))! }
async function click(name: string) { await act(async () => button(name).click()) }
async function select() { await act(async () => host.querySelector<HTMLButtonElement>('.mac-plugin-row')!.click()) }
async function input(label: string, value: string) { await act(async () => { const e = host.querySelector<HTMLInputElement | HTMLTextAreaElement>(`input[aria-label="${label}"],textarea[aria-label="${label}"]`)!; Object.getOwnPropertyDescriptor(e instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype, 'value')!.set!.call(e, value); e.dispatchEvent(new Event('input', { bubbles: true })) }) }
async function render(client = fixture(), ref = createRef<MacPluginManagementHandle>()) { const onStatusChange = vi.fn(); await act(async () => root.render(<MacPluginManagement client={client} ref={ref} onStatusChange={onStatusChange} />)); return { client, ref, onStatusChange } }
it('lists inactive installed packages without executing them and saves ordinary settings while disabled', async () => {
  const { client, onStatusChange } = await render(); expect(host.querySelector('.mac-plugin-runtime-note')).toBeNull()
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: expect.stringContaining('当前 Mac 插件暂不能运行'), tone: 'default' })
  await select(); expect(host.textContent).toContain('当前 Mac 插件暂不能运行')
  await input('问候', '中文 😀'); await click('保存设置')
  expect(client.settings).toHaveBeenCalledWith({ pluginId: row.pluginId, expectedRevision: '12', updates: { greeting: '中文 😀' } })
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '设置已保存。', tone: 'success' })
  expect(host.textContent).not.toContain('设置已保存。')
  await input('问候', '新的草稿')
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '', tone: 'default' })
  expect(client.enabled).not.toHaveBeenCalled()
})
it('requires explicit installation confirmation with exactly the prepared permission set and revision', async () => {
  const { client, onStatusChange } = await render(); await click('选择插件包')
  expect(client.prepare).toHaveBeenCalledWith({ kind: 'archive', expectedRevision: '12' })
  expect(client.commit).not.toHaveBeenCalled(); expect(document.body.textContent).toContain('替换已安装插件')
  expect(document.body.textContent).toContain('当前版本：1.0.0')
  expect(document.body.textContent).toContain('目标版本：1.0.1')
  await click('确认替换')
  expect(client.commit).toHaveBeenCalledWith({ token: 'token-1', expectedRevision: '12', approvedPermissions: ['clipboard.write'] })
  expect(document.querySelector('[role=dialog]')?.textContent).toContain('插件已替换')
  expect(document.querySelector('[role=dialog] [role=status]')?.textContent).toContain('配置已保存。当前暂不能运行。')
  expect(onStatusChange.mock.lastCall?.[0].message).toBe('')
  await click('完成')
})
it.each([
  [false, '确认安装', '插件已安装'],
  [true, '确认替换', '插件已替换'],
] as const)('preserves the plugin list and picker focus (already installed: %s, action: %s)', async (alreadyInstalled, confirm, outcome) => {
  const client = fixture()
  if (!alreadyInstalled) client.list.mockResolvedValueOnce({ revision: '12', plugins: [] })
  client.commit.mockResolvedValueOnce({ revision: '13', plugins: [{ ...row, version: '1.0.1' }] })
  await render(client)
  const picker = button('选择插件包')
  await click('选择插件包')
  const dialog = document.querySelector('[role=dialog]')
  await click(confirm)
  expect(document.querySelector('[role=dialog]')).toBe(dialog)
  expect(dialog?.textContent).toContain(outcome)
  await click('完成')
  expect(document.activeElement).toBe(picker)
  expect(host.querySelectorAll('.public-plugin-item')).toHaveLength(1)
  await click('查看 设置示例 详情')
  expect(host.querySelector('.public-plugin-detail-list')?.textContent).toContain('版本号1.0.1')
})

it('discards an unrelated directory preview and lets the user select the current plugin again', async () => {
  const { client, onStatusChange } = await render()
  await select()
  client.prepare.mockResolvedValueOnce({ token: 'wrong', expectedRevision: '12',
    plugin: { ...row, pluginId: 'com.test.other' }, requiredPermissions: [] })
  await click('从开发目录更新')
  expect(client.cancel).toHaveBeenCalledWith({ token: 'wrong' })
  expect(client.commit).not.toHaveBeenCalled()
  expect(document.querySelector('[role=dialog] [role=alert]')?.textContent).toContain('插件 ID')
  expect(onStatusChange.mock.lastCall?.[0].message).toBe('')
  await click('完成')
  await click('从开发目录更新')
  expect(client.prepare).toHaveBeenCalledWith({ kind: 'directory', expectedRevision: '12' })
  await click('确认替换')
  expect(client.commit).toHaveBeenCalledOnce()
})
it('moves focus only among visible plugin rows and preserves input method and modifier keys', async () => {
  const client = fixture()
  client.list.mockResolvedValueOnce({ ...snapshot, plugins: [row, { ...row, pluginId: 'com.test.second', name: '第二个插件' }, { ...row, pluginId: 'com.test.third', name: '第三个插件' }] })
  await render(client)
  const rows = () => [...host.querySelectorAll<HTMLButtonElement>('.mac-plugin-row')]
  const key = async (name: string, options: KeyboardEventInit = {}) => {
    const event = new KeyboardEvent('keydown', { key: name, bubbles: true, cancelable: true, ...options })
    await act(async () => { document.activeElement!.dispatchEvent(event) })
    return event
  }
  rows()[0].focus()
  expect((await key('ArrowDown')).defaultPrevented).toBe(true)
  expect(document.activeElement).toBe(rows()[1])
  expect((await key('ArrowUp', { isComposing: true })).defaultPrevented).toBe(false)
  expect((await key('ArrowUp', { keyCode: 229 })).defaultPrevented).toBe(false)
  expect((await key('ArrowUp', { metaKey: true })).defaultPrevented).toBe(false)
  expect(document.activeElement).toBe(rows()[1])
  await key('End'); expect(document.activeElement).toBe(rows()[2])
  await key('ArrowDown'); expect(document.activeElement).toBe(rows()[2])
  await key('Home'); expect(document.activeElement).toBe(rows()[0])
  await input('搜索插件名称或启动命令', '第二个')
  rows()[0].focus(); await key('ArrowDown'); expect(document.activeElement).toBe(rows()[0])
  expect(rows()).toHaveLength(1)
  await act(async () => rows()[0].click())
  expect(host.querySelector('h2[tabindex="-1"]')?.textContent).toBe('第二个插件')
  await click('返回插件列表'); expect(document.activeElement).toBe(rows()[0])
  expect(client.enabled).not.toHaveBeenCalled(); expect(client.commit).not.toHaveBeenCalled()
})
it('labels a new install without implying an existing version and cancels without writing', async () => {
  const client = fixture(); client.list.mockResolvedValueOnce({ revision: '12', plugins: [] })
  await render(client); await click('选择插件包')
  expect(document.body.textContent).not.toContain('当前版本：')
  expect(button('确认安装')).toBeDefined()
  await click('取消'); expect(client.commit).not.toHaveBeenCalled()
  expect(host.textContent).toContain('未安装公开插件')
})
it('cancels install tokens explicitly and cancels a late chooser result after unmount', async () => {
  const client = fixture(); await render(client); await click('选择开发目录'); await click('取消')
  expect(client.cancel).toHaveBeenCalledWith({ token: 'token-1' })
  let resolve!: (v: Awaited<ReturnType<typeof client.prepare>>) => void
  client.prepare.mockImplementationOnce(() => new Promise(r => { resolve = r }))
  await click('选择插件包'); await act(async () => root.render(null))
  await act(async () => resolve({ token: 'late', expectedRevision: '12', plugin: row, requiredPermissions: [] }))
  expect(client.cancel).toHaveBeenCalledWith({ token: 'late' }); expect(client.commit).not.toHaveBeenCalled()
})
it('preserves dirty inputs and selection when leaving is cancelled, then leaves only after discard', async () => {
  const { ref } = await render(); await select(); await input('问候', '草稿')
  const leave = vi.fn(); await act(async () => ref.current!.requestLeave(leave)); await click('取消')
  expect(leave).not.toHaveBeenCalled(); expect(host.querySelector<HTMLInputElement>('[aria-label="问候"]')!.value).toBe('草稿')
  await act(async () => ref.current!.requestLeave(leave)); await click('放弃修改'); expect(leave).toHaveBeenCalledOnce()
})
it('rejects invalid ordinary values locally and prevents stale writes from being retried', async () => {
  const client = fixture(); client.settings.mockRejectedValueOnce('pluginManagementStale'); const { onStatusChange } = await render(client); await select()
  await input('数量', '9'); expect(button('保存设置').disabled).toBe(true); expect(client.settings).not.toHaveBeenCalled()
  await input('数量', '3'); await click('保存设置'); expect(onStatusChange).toHaveBeenLastCalledWith({ message: '插件配置已变化。已重新读取；请核对草稿并取消修改后重新编辑。', tone: 'error' })
  expect(button('保存设置').disabled).toBe(true); expect(host.querySelector<HTMLInputElement>('[aria-label="数量"]')!.value).toBe('3')
  expect(client.settings).toHaveBeenCalledOnce()
})
it('guards double submissions and only publishes confirmed permission configuration', async () => {
  const client = fixture(); let resolve!: (s: MacPluginSnapshot) => void
  client.permission.mockImplementationOnce(() => new Promise(r => { resolve = r }))
  await render(client); await select()
  const toggle = button('允许写入剪贴板'); await act(async () => { toggle.click(); toggle.click() })
  expect(client.permission).toHaveBeenCalledOnce()
  expect(client.permission).toHaveBeenCalledWith({ pluginId: row.pluginId, permission: 'clipboard.write', granted: true, expectedRevision: '12' })
  await act(async () => resolve({ ...snapshot, revision: '13', plugins: [{ ...row, permissions: [{ permission: 'clipboard.write', granted: true }] }] }))
  expect(button('允许写入剪贴板').getAttribute('aria-checked')).toBe('true')
})
it('describes storage retention accurately and removes only after confirmation', async () => {
  const { client } = await render(); await select(); await click('移除插件')
  expect(document.body.textContent).toContain('安装和普通设置，保留插件存储数据')
  expect(client.remove).not.toHaveBeenCalled(); await click('取消'); expect(client.remove).not.toHaveBeenCalled()
  await click('移除插件'); await click('移除安装和设置')
  expect(client.remove).toHaveBeenCalledWith({ pluginId: row.pluginId, expectedRevision: '12' })
  expect(host.textContent).toContain('未安装公开插件')
})
it('keeps optional constructor unset and saves multiline text without flattening it', async () => {
  const client = fixture(); client.list.mockResolvedValueOnce({ ...snapshot, plugins: [{ ...row, settings: [{ type: 'text', key: 'constructor', label: '可选文本' }], values: {} }] })
  await render(client); await select()
  expect(host.querySelector<HTMLTextAreaElement>('[aria-label="可选文本"]')!.value).toBe('')
  await input('可选文本', '中文\n第二行'); await click('保存设置')
  expect(client.settings).toHaveBeenCalledWith({ pluginId: row.pluginId, expectedRevision: '12', updates: { constructor: '中文\n第二行' } })
})
it('does not allow a late read from an old client session to replace the new inventory', async () => {
  const old = fixture(); let resolve!: (s: MacPluginSnapshot) => void
  old.list.mockImplementationOnce(() => new Promise(r => { resolve = r }))
  await render(old)
  const next = fixture(); next.list.mockResolvedValueOnce({ revision: '20', plugins: [] })
  await render(next)
  await act(async () => resolve(snapshot))
  expect(host.textContent).toContain('未安装公开插件')
  expect(host.querySelector('.mac-plugin-row')).toBeNull()
})
it('Escape cancels install confirmation and preserves a dirty draft when cancelling discard', async () => {
  const { client, ref } = await render(); await click('选择插件包')
  const escape = async () => { await act(async () => { document.querySelector<HTMLElement>('.ant-modal-wrap')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', keyCode: 27, bubbles: true })) }) }
  await escape(); expect(client.cancel).toHaveBeenCalledWith({ token: 'token-1' }); expect(client.commit).not.toHaveBeenCalled()
  await select(); await input('问候', '草稿'); const leave = vi.fn()
  await act(async () => ref.current!.requestLeave(leave)); await escape()
  expect(leave).not.toHaveBeenCalled(); expect(host.querySelector<HTMLTextAreaElement>('[aria-label="问候"]')!.value).toBe('草稿')
})

async function chooseCommand(id: string) {
  await act(async () => host.querySelector('[aria-label="选择命令"]')!.dispatchEvent(new MouseEvent('mousedown', { bubbles: true })))
  const option = [...document.querySelectorAll<HTMLElement>('.ant-select-item-option')].find(o => o.textContent?.startsWith(`${id} ·`))!
  expect(option).toBeDefined()
  await act(async () => option.click())
}
it('keeps command favorites independent and saves rename by stable ID with the current revision', async () => {
  const client = fixture()
  let current = { ...snapshot, plugins: [{ ...row, commands: [
    { id: 'lower', name: 'demo-lower', defaultName: 'demo-lower', nameOverride: null as string | null, favorite: false },
    { id: 'upper', name: 'demo-upper', defaultName: 'demo-upper', nameOverride: null as string | null, favorite: true },
  ] }] }
  client.list.mockImplementation(async () => current)
  client.command.mockImplementation(async input => {
    current = { ...current, revision: String(Number(current.revision) + 1), plugins: current.plugins.map(p => ({ ...p, commands: p.commands.map(c => c.id === input.commandId ? { ...c, name: input.nameOverride ?? c.defaultName, nameOverride: input.nameOverride, favorite: input.favorite } : c) })) }
    return current
  })
  await render(client); await select()
  expect(button('设为常用').getAttribute('aria-pressed')).toBe('false')
  await chooseCommand('upper')
  expect(button('取消常用').getAttribute('aria-pressed')).toBe('true')
  await input('启动名称', '/mac-upper'); await click('保存启动名称')
  expect(client.command).toHaveBeenLastCalledWith({ pluginId: row.pluginId, commandId: 'upper', nameOverride: 'mac-upper', favorite: true, expectedRevision: '12' })
  expect(button('取消常用').getAttribute('aria-pressed')).toBe('true')
  await click('取消常用')
  expect(client.command).toHaveBeenLastCalledWith({ pluginId: row.pluginId, commandId: 'upper', nameOverride: 'mac-upper', favorite: false, expectedRevision: '13' })
  await chooseCommand('lower')
  expect(host.querySelector<HTMLInputElement>('[aria-label="启动名称"]')!.value).toBe('demo-lower')
  expect(button('设为常用').getAttribute('aria-pressed')).toBe('false')
  await chooseCommand('upper'); await click('恢复默认名称'); await click('保存启动名称')
  expect(client.command).toHaveBeenLastCalledWith({ pluginId: row.pluginId, commandId: 'upper', nameOverride: null, favorite: false, expectedRevision: '14' })
})
it.each(['pluginManagementConflict', { code: 'pluginManagementConflict' }])('discards a conflicting name and restores editing without retrying: %j', async (conflict) => {
  const client = fixture(); const { onStatusChange } = await render(client); await select()
  await input('启动名称', 'Two Words'); expect(button('保存启动名称').disabled).toBe(true)
  expect(button('设为常用').disabled).toBe(true)
  await click('返回插件列表'); await click('取消')
  expect(host.querySelector<HTMLInputElement>('[aria-label="启动名称"]')!.value).toBe('Two Words')
  await input('启动名称', 'find')
  client.command.mockRejectedValueOnce(conflict)
  await click('保存启动名称')
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '启动名称与内置命令或已安装插件冲突，已恢复原名称。', tone: 'error' })
  expect(host.textContent).not.toContain('已恢复原名称。')
  expect(button('保存启动名称').disabled).toBe(true)
  expect(host.querySelector<HTMLInputElement>('[aria-label="启动名称"]')!.value).toBe('settings-demo')
  expect(button('取消名称修改').disabled).toBe(true)
  expect(button('设为常用').disabled).toBe(false)
  expect(client.command).toHaveBeenCalledOnce()
  await input('启动名称', 'another-name')
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '', tone: 'default' })
  expect(button('保存启动名称').disabled).toBe(false)
  await click('取消名称修改'); await click('返回插件列表')
  expect(host.querySelector('.mac-plugin-row')).not.toBeNull()
  expect(client.command).toHaveBeenCalledOnce()
})


it.each(['missing-plugin', 'missing-command'] as const)('rejects a stale initial command destination: %s', async (kind) => {
  const client = fixture(); const handled = vi.fn(); const status = vi.fn()
  await act(async () => root.render(<MacPluginManagement client={client} initialTarget={{ pluginId: kind === 'missing-plugin' ? 'com.test.missing' : row.pluginId, commandId: 'gone' }} onTargetHandled={handled} onStatusChange={status} />))
  expect(host.querySelector('.mac-plugin-detail')).toBeNull()
  expect(status).toHaveBeenLastCalledWith({ message: '该插件命令已不在安装清单中，请从列表重新选择。', tone: 'error' })
  expect(handled).toHaveBeenCalledOnce()
  expect(client.command).not.toHaveBeenCalled()
})
it('guards the filter shortcut while editing and restores focus only after discard', async () => {
  const { ref } = await render(); await select(); await input('问候', '草稿')
  await act(async () => ref.current!.focusFilter())
  expect(document.body.textContent).toContain('放弃未保存修改？')
  await click('取消')
  expect(host.querySelector<HTMLTextAreaElement>('[aria-label="问候"]')!.value).toBe('草稿')
  await act(async () => ref.current!.focusFilter()); await click('放弃修改')
  expect(host.querySelector('.mac-plugin-detail')).toBeNull()
  expect(document.activeElement).toBe(host.querySelector('[aria-label="搜索插件名称或启动命令"]'))
})

it('does not reopen a command from a late inventory response after leaving the page', async () => {
  const client = fixture(); const handled = vi.fn()
  let resolve!: (value: MacPluginSnapshot) => void
  client.list.mockImplementationOnce(() => new Promise(r => { resolve = r }))
  await act(async () => root.render(<MacPluginManagement client={client} initialTarget={{ pluginId: row.pluginId, commandId: 'default' }} onTargetHandled={handled} />))
  await act(async () => root.render(null))
  await act(async () => resolve(snapshot))
  expect(handled).not.toHaveBeenCalled()
  expect(host.textContent).toBe('')
})
it('does not steal focus from an installation confirmation with the filter shortcut', async () => {
  const { client, ref } = await render(); await click('选择插件包')
  const confirm = button('确认替换'); confirm.focus()
  await act(async () => ref.current!.focusFilter())
  expect(document.activeElement).toBe(confirm)
  expect(client.cancel).not.toHaveBeenCalled()
  expect(client.commit).not.toHaveBeenCalled()
})

it('toggles a whole package from the list without opening details or rewriting command and permission configuration', async () => {
  const client = fixture()
  const configured: MacPluginRow = { ...row, enabled: true, commands: [
    { id: 'upper', name: 'mac-upper', defaultName: 'demo-upper', nameOverride: 'mac-upper', favorite: true },
    { id: 'lower', name: 'demo-lower', defaultName: 'demo-lower', nameOverride: null, favorite: false },
  ], values: { greeting: 'Mac test', count: 3 } }
  let current: MacPluginSnapshot = { revision: '12', plugins: [configured] }
  let resolve!: (value: MacPluginSnapshot) => void
  client.list.mockImplementation(async () => current)
  client.enabled.mockImplementationOnce(() => new Promise(r => { resolve = r }))
  const { onStatusChange } = await render(client)
  const toggle = button('启用插件：设置示例')
  expect(toggle).toBeDefined()
  expect(toggle.closest('button[data-plugin-id]')).toBeNull()
  toggle.focus()
  await act(async () => { toggle.click(); toggle.click() })
  expect(client.enabled).toHaveBeenCalledExactlyOnceWith({ pluginId: row.pluginId, enabled: false, expectedRevision: '12' })
  expect(toggle.getAttribute('aria-checked')).toBe('true')
  expect(toggle.disabled).toBe(false)
  expect(toggle.getAttribute('aria-disabled')).toBe('true')
  expect(document.activeElement).toBe(toggle)
  current = { revision: '13', plugins: [{ ...configured, enabled: false }] }
  await act(async () => resolve(current))
  expect(toggle.getAttribute('aria-checked')).toBe('false')
  expect(host.querySelector('.mac-plugin-detail')).toBeNull()
  const command = toggle.closest('article')?.querySelector('.public-plugin-command')
  expect(command?.textContent).toBe('/mac-upper+1')
  expect(command?.getAttribute('title')).toBe('upper: /mac-upper · lower: /demo-lower')
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '插件已停用，命令和设置已保留。', tone: 'success' })
  expect(client.command).not.toHaveBeenCalled()
  expect(client.permission).not.toHaveBeenCalled()
  expect(client.settings).not.toHaveBeenCalled()
  client.enabled.mockImplementationOnce(async () => ({ revision: '14', plugins: [configured] }))
  await click('启用插件：设置示例')
  expect(client.enabled).toHaveBeenLastCalledWith({ pluginId: row.pluginId, enabled: true, expectedRevision: '13' })
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '启用配置已保存；当前 Mac 插件暂不能运行。', tone: 'success' })
  await select()
  expect(button('保存启用配置').getAttribute('aria-checked')).toBe('true')
  expect(button('允许写入剪贴板').getAttribute('aria-checked')).toBe('false')
  expect(button('取消常用').getAttribute('aria-pressed')).toBe('true')
  expect(host.querySelector<HTMLInputElement>('[aria-label="启动名称"]')!.value).toBe('mac-upper')
  expect(host.querySelector<HTMLTextAreaElement>('[aria-label="问候"]')!.value).toBe('Mac test')
})

it('does not optimistically disable a package or repeat a stale list toggle before refresh', async () => {
  const client = fixture()
  client.list.mockResolvedValue({ ...snapshot, plugins: [{ ...row, enabled: true }] })
  client.enabled.mockRejectedValueOnce('pluginManagementStale')
  const { onStatusChange } = await render(client)
  expect(button('启用插件：设置示例')).toBeDefined()
  await click('启用插件：设置示例')
  const toggle = button('启用插件：设置示例')
  expect(toggle.getAttribute('aria-checked')).toBe('true')
  expect(toggle.disabled).toBe(true)
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '插件配置已变化，请刷新后核对并重试。', tone: 'error' })
  await act(async () => toggle.click())
  expect(client.enabled).toHaveBeenCalledOnce()
  client.list.mockResolvedValueOnce({ revision: '14', plugins: [{ ...row, enabled: false }] })
  await click('刷新')
  expect(toggle.getAttribute('aria-checked')).toBe('false')
  expect(toggle.disabled).toBe(false)
  expect(client.enabled).toHaveBeenCalledOnce()
})


it.each(['list', 'detail', 'permission'] as const)('keeps the %s switch focusable during saving, then accepts a second activation', async mode => {
  const client = fixture()
  let current: MacPluginSnapshot = snapshot
  let complete!: () => void
  client.list.mockImplementation(async () => current)
  client.enabled.mockImplementation(input => new Promise(resolve => {
    complete = () => {
      current = { revision: String(Number(current.revision) + 1), plugins: current.plugins.map(p => ({ ...p, enabled: input.enabled })) }
      resolve(current)
    }
  }))
  client.permission.mockImplementation(input => new Promise(resolve => {
    complete = () => {
      current = { revision: String(Number(current.revision) + 1), plugins: current.plugins.map(p => ({ ...p, permissions: [{ permission: input.permission, granted: input.granted }] })) }
      resolve(current)
    }
  }))
  await render(client)
  if (mode !== 'list') await select()
  const toggle = button(mode === 'list' ? '启用插件：设置示例' : mode === 'detail' ? '保存启用配置' : '允许写入剪贴板')
  const operation = mode === 'permission' ? client.permission : client.enabled
  toggle.focus()
  for (const checked of ['true', 'false']) {
    await act(async () => { toggle.click(); toggle.click() })
    // jsdom does not blur newly disabled buttons like WKWebView. Check the
    // native disabled property too, so the real-browser regression is covered.
    expect(toggle.disabled).toBe(false)
    expect(toggle.getAttribute('aria-disabled')).toBe('true')
    expect(document.activeElement).toBe(toggle)
    expect(operation).toHaveBeenCalledTimes(checked === 'true' ? 1 : 2)
    await act(async () => complete())
    expect(toggle.getAttribute('aria-disabled')).toBe('false')
    expect(toggle.getAttribute('aria-checked')).toBe(checked)
    expect(document.activeElement).toBe(toggle)
  }
})

it('does not move focus back to a saved list switch after the user moves to the filter', async () => {
  const client = fixture()
  let resolve!: (value: MacPluginSnapshot) => void
  client.enabled.mockImplementationOnce(() => new Promise(r => { resolve = r }))
  await render(client)
  const toggle = button('启用插件：设置示例')
  toggle.focus()
  await act(async () => toggle.click())
  const filter = host.querySelector<HTMLInputElement>('input[aria-label="搜索插件名称或启动命令"]')!
  filter.focus()
  await act(async () => resolve({ revision: '13', plugins: [{ ...row, enabled: true }] }))
  expect(document.activeElement).toBe(filter)
  expect(toggle.getAttribute('aria-checked')).toBe('true')
})

it('manages supported Mac builtins separately, filters them, and keeps toggle focus after persistence', async () => {
  let items = [
    { feature: 'webSearch' as const, name: '网页搜索', command: '/web-search', enabled: true },
    { feature: 'quicklinks' as const, name: '快速链接', command: '/quicklinks', enabled: true },
    { feature: 'screenshot' as const, name: '区域截图', command: '/screenshot', enabled: true },
    { feature: 'kill' as const, name: '终止进程', command: '/kill', enabled: true },
  ]
  const client = { ...fixture(), listBuiltins: vi.fn(async () => items), builtinEnabled: vi.fn(async (input: { feature: string; enabled: boolean }) => {
    items = items.map(item => item.feature === input.feature ? { ...item, enabled: input.enabled } : item); return items
  }) }
  const { onStatusChange } = await render(client)
  const toggle = button('启用内置功能：网页搜索')
  for (const item of items) {
    const entry = host.querySelector(`[data-builtin-feature="${item.feature}"]`)!
    const [icon, name, command, actions] = entry.children
    expect(icon.querySelector(`[data-result-icon-kind="${item.feature}"]`)).not.toBeNull()
    expect(name.querySelector('h3')?.textContent).toBe(item.name)
    expect(command.querySelector('code')?.textContent).toBe(item.command)
    expect(actions.querySelector('[role="switch"]')?.getAttribute('aria-checked')).toBe('true')
  }
  expect(toggle).toBeDefined()
  toggle.focus(); await act(async () => toggle.click())
  expect(document.activeElement).toBe(toggle)
  expect(toggle.getAttribute('aria-checked')).toBe('false')
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '网页搜索已停用，配置已保留。', tone: 'success' })
  expect(client.enabled).not.toHaveBeenCalled()
  await act(async () => toggle.click())
  expect(toggle.getAttribute('aria-checked')).toBe('true')
  await input('搜索插件名称或启动命令', '/quicklinks')
  expect(button('启用内置功能：网页搜索')).toBeUndefined()
  expect(button('启用内置功能：快速链接')).toBeDefined()
  expect(host.querySelector('[data-builtin-feature="kill"]')).toBeNull()
  await input('搜索插件名称或启动命令', '/KILL')
  expect(host.querySelector('[data-builtin-feature="kill"] h3')?.textContent).toBe('终止进程')
  await click('启用内置功能：终止进程')
  expect(client.builtinEnabled).toHaveBeenLastCalledWith({ feature: 'kill', enabled: false })
  expect(button('启用内置功能：终止进程').getAttribute('aria-checked')).toBe('false')
  expect(host.textContent).not.toContain('没有匹配的插件')
})

it('does not optimistically toggle or repeat a failed builtin write until an explicit refresh', async () => {
  const items = [{ feature: 'webSearch' as const, name: '网页搜索', command: '/web-search', enabled: true }, { feature: 'quicklinks' as const, name: '快速链接', command: '/quicklinks', enabled: true }]
  let fail!: (reason: unknown) => void
  const client = { ...fixture(), listBuiltins: vi.fn(async () => items), builtinEnabled: vi.fn(() => new Promise<typeof items>((_, reject) => { fail = reject })) }
  const { onStatusChange } = await render(client)
  const toggle = button('启用内置功能：快速链接'); toggle.focus()
  await act(async () => { toggle.click(); toggle.click() })
  expect(client.builtinEnabled).toHaveBeenCalledTimes(1)
  expect(toggle.getAttribute('aria-checked')).toBe('true')
  expect(toggle.disabled).toBe(false); expect(toggle.getAttribute('aria-disabled')).toBe('true')
  await act(async () => fail('disk failure'))
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '无法读取或保存内置功能，请刷新核对。', tone: 'error' })
  expect(toggle.disabled).toBe(true)
  await click('刷新')
  expect(button('启用内置功能：快速链接').disabled).toBe(false)
  expect(client.builtinEnabled).toHaveBeenCalledTimes(1)
})

it('checks a declared secret only on explicit request and distinguishes an unavailable status', async () => {
  const client = Object.assign(fixture(), { secretStatus: vi.fn().mockRejectedValueOnce('pluginSecretStatusUnavailable').mockResolvedValueOnce(false) })
  client.list.mockResolvedValueOnce({ ...snapshot, plugins: [{ ...row, secretFields: [{ key: 'token', label: '访问令牌' }] }] })
  const { onStatusChange } = await render(client)
  await select()
  expect(client.secretStatus).not.toHaveBeenCalled()
  await click('检查密钥状态：访问令牌')
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '无法确认钥匙串中的密钥状态。', tone: 'error' })
  await click('检查密钥状态：访问令牌')
  expect(client.secretStatus).toHaveBeenCalledWith({ pluginId: row.pluginId, key: 'token', expectedRevision: snapshot.revision })
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '访问令牌：未配置。', tone: 'default' })
})

it.each([
  ['pluginSecretWriteMissingEntitlement', '当前 UiPilot 缺少访问此钥匙串所需的签名授权。请刷新并检查密钥状态。'],
  ['pluginSecretWriteInteractionRequired', '钥匙串认证未完成。请确认钥匙串已解锁，再刷新并检查密钥状态。'],
  ['pluginSecretWriteUncertain', '密钥修改结果尚未确认，请刷新并检查密钥状态。'],
])('shows the bounded %s reason and requires refresh before rechecking', async (code, message) => {
  const installed = { ...snapshot, plugins: [{ ...row, secretFields: [{ key: 'token', label: '令牌' }] }] }
  const client = Object.assign(fixture(), {
    secretStatus: vi.fn(async () => false),
    changeSecret: vi.fn().mockRejectedValue({ code, message: 'sensitive-native-detail' }),
  })
  client.list.mockResolvedValue(installed)
  const { onStatusChange } = await render(client)
  await select()
  await click('设置密钥：令牌')
  const editor = document.querySelector<HTMLInputElement>('#mac-plugin-secret')!
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(editor, 'synthetic-test')
    editor.dispatchEvent(new Event('input', { bubbles: true }))
  })
  await click('保存密钥')
  expect(onStatusChange).toHaveBeenLastCalledWith({ message, tone: 'error' })
  expect(client.secretStatus).not.toHaveBeenCalled()
  expect(button('检查密钥状态：令牌').disabled).toBe(true)
  await click('刷新插件列表')
  await click('检查密钥状态：令牌')
  expect(onStatusChange).toHaveBeenLastCalledWith({ message: '令牌：未配置。', tone: 'default' })
})

it('sends a new masked value only on save and clears only after confirmation', async () => {
  const updated = { ...snapshot, revision: '13', plugins: [{ ...row, secretFields: [{ key: 'token', label: '令牌' }] }] }
  const client = Object.assign(fixture(), {
    secretStatus: vi.fn(async () => false), changeSecret: vi.fn(async () => updated),
  })
  client.list.mockResolvedValueOnce({ ...updated, revision: '12' })
  await render(client)
  await select()
  await click('设置密钥：令牌')
  expect(button('保存密钥').disabled).toBe(true)
  const editor = document.querySelector<HTMLInputElement>('#mac-plugin-secret')!
  expect(editor.type).toBe('password')
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(editor, 'synthetic-test')
    editor.dispatchEvent(new Event('input', { bubbles: true }))
  })
  expect(client.changeSecret).not.toHaveBeenCalled()
  await click('保存密钥')
  expect(client.changeSecret).toHaveBeenCalledWith({ pluginId: row.pluginId, key: 'token', expectedRevision: '12', change: { operation: 'set', value: 'synthetic-test' } })
  await click('清除密钥：令牌')
  expect(client.changeSecret).toHaveBeenCalledTimes(1)
  await click('确认清除')
  expect(client.changeSecret).toHaveBeenLastCalledWith({ pluginId: row.pluginId, key: 'token', expectedRevision: '13', change: { operation: 'clear' } })
  expect(document.body.textContent).not.toContain('synthetic-test')
})

it.each(['设置密钥：令牌', '清除密钥：令牌'])('discards the original %s dialog before opening another plugin with the same secret key', async action => {
  const first = { ...row, secretFields: [{ key: 'token', label: '令牌' }] }
  const other = { ...first, name: '另一个插件', pluginId: 'com.test.second' }
  const client = Object.assign(fixture(), { secretStatus: vi.fn(), changeSecret: vi.fn() })
  client.list.mockResolvedValueOnce({ ...snapshot, plugins: [first, other] })
  await render(client)
  await select()
  await click(action)
  if (action.startsWith('设置')) {
    const editor = document.querySelector<HTMLInputElement>('#mac-plugin-secret')!
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(editor, 'original-owner-only')
      editor.dispatchEvent(new Event('input', { bubbles: true }))
    })
  }
  await act(async () => root.render(<MacPluginManagement client={client} initialTarget={{ pluginId: other.pluginId, commandId: 'default' }} />))
  expect(host.querySelector('.mac-plugin-detail h2')?.textContent).toBe(other.name)
  // Ant Design may keep a closing shell mounted for its animation.
  const staleSubmit = button(action.startsWith('设置') ? '保存密钥' : '确认清除')
  if (staleSubmit) await act(async () => staleSubmit.click())
  expect(client.changeSecret).not.toHaveBeenCalled()
  await click('设置密钥：令牌')
  expect(document.querySelector<HTMLInputElement>('#mac-plugin-secret')?.value).toBe('')
})

it('requires an explicit full uninstall choice and discards its confirmation when a new command opens', async () => {
  const other = { ...row, pluginId: 'com.test.other', name: '另一个插件' }
  const client = Object.assign(fixture(), { purge: vi.fn(async () => ({ revision: '13', plugins: [] })) })
  client.list.mockResolvedValueOnce({ ...snapshot, plugins: [row, other] })
  await render(client); await select(); await click('移除插件')
  const checkbox = () => document.querySelector<HTMLInputElement>('input[type="checkbox"]')!
  expect(checkbox().checked).toBe(false)
  await act(async () => checkbox().click())
  const original = button('确认全部卸载')
  await act(async () => root.render(<MacPluginManagement client={client} initialTarget={{ pluginId: other.pluginId, commandId: 'default' }} />))
  await act(async () => original.click())
  expect(client.purge).not.toHaveBeenCalled()
  expect(client.remove).not.toHaveBeenCalled()
  await click('移除插件')
  expect(checkbox().checked).toBe(false)
  await act(async () => checkbox().click())
  const confirm = button('确认全部卸载')
  await act(async () => { confirm.click(); confirm.click() })
  expect(client.purge).toHaveBeenCalledTimes(1)
  expect(client.purge).toHaveBeenCalledWith({ pluginId: other.pluginId, expectedRevision: '12' })
})
it('shows a pending cleanup after refresh and offers only an explicit full cleanup retry', async () => {
  const client = Object.assign(fixture(), { purge: vi.fn(async () => ({ revision: '14', plugins: [] })) })
  client.list.mockResolvedValueOnce({ revision: '13', plugins: [{ ...row, cleanupPending: true }] })
  await render(client)
  expect(host.textContent).toContain('待清理')
  expect(button('启用插件：设置示例').disabled).toBe(true)
  await select()
  expect(button('保存启动名称')).toBeUndefined()
  expect(client.purge).not.toHaveBeenCalled()
  await click('继续清理')
  expect(document.querySelector('input[type="checkbox"]')).toBeNull()
  await click('确认全部卸载')
  expect(client.purge).toHaveBeenCalledWith({ pluginId: row.pluginId, expectedRevision: '13' })
  expect(client.remove).not.toHaveBeenCalled()
})

it('displays every requested HTTPS host before the user grants network access', async () => {
  const client = fixture()
  const plugin: MacPluginRow = { ...row, httpsHosts: ['api.example.com', 'new.example.com'], networkCredentials: [{ id: 'service', settingKey: 'api-token', host: 'new.example.com', type: 'bearer' }], permissions: [{ permission: 'network.https', granted: false }] }
  const prepare: MacPluginManagementClient['prepare'] = async () => ({ token: 'scope', expectedRevision: '12', plugin, requiredPermissions: ['network.https'] })
  await act(async () => root.render(<MacPluginManagement client={{ ...client, prepare }} />))
  await click('选择插件包')
  const scopes = [...document.querySelectorAll('[role="dialog"] li')].map(item => item.textContent)
  expect(scopes).toEqual(expect.arrayContaining(['api.example.com · 新增', 'new.example.com · 新增', 'service · 新增 api-token → new.example.com（Bearer）']))
  expect(client.commit).not.toHaveBeenCalled()
  await click('确认替换')
  expect(client.commit).toHaveBeenCalledWith({ token: 'scope', expectedRevision: '12', approvedPermissions: ['network.https'] })
})

it.each([
  ['选择插件包','incompatiblePlatform','未声明支持 macOS'],
  ['选择开发目录','incompatibleApi','宿主版本或插件 API'],
  ['选择插件包','unsupportedPermission','尚不支持的权限'],
  ['选择开发目录','pluginManagementInvalidPackage','检查插件包是否完整'],
])('keeps the picker usable after %s reports %s', async (action, code, detail) => {
  const {client,onStatusChange}=await render()
  client.prepare.mockRejectedValueOnce(code)
  await click(action)
  expect(document.querySelector('[role=dialog] [role=alert]')?.textContent).toContain(detail)
  expect(onStatusChange.mock.lastCall?.[0].message).toBe('')
  await click('完成')
  expect(client.commit).not.toHaveBeenCalled()
  await click(action)
  expect(button('确认替换')).toBeDefined()
})

it('copies the exact diagnostic preview after the inventory revision changes', async () => {
  const report = { schemaVersion: 1, hostVersion: '0.19.0', platform: 'macos', pluginId: row.pluginId,
    state: { status: 'installed', packageVersion: row.version, generation: '1', inventoryRevision: '12', enabled: false, fault: null }, lastOperation: null } as const
  const client = { ...fixture(), diagnose: vi.fn(async () => report), copyDiagnostic: vi.fn(async () => {}) }
  await render(client); await select(); await click('查看诊断')
  const preview = host.querySelector<HTMLTextAreaElement>('[aria-label="诊断 JSON 预览"]')!
  expect(preview.value).toBe(JSON.stringify(report, null, 2))
  await input('问候', 'private-value'); await click('保存设置'); await click('复制此诊断')
  expect(client.copyDiagnostic).toHaveBeenCalledWith(report)
  expect(client.diagnose).toHaveBeenCalledTimes(1)
  expect(preview.value).not.toContain('private-value')
})

it.each([
  [false, '确认安装', '插件 Runtime 未就绪，未安装插件。'],
  [true, '确认替换', '插件 Runtime 未就绪，已保留原安装和配置。'],
] as const)('reports readiness failure for a normal archive (installed=%s)', async (installed, confirm, message) => {
  const client = fixture()
  if (!installed) client.list.mockResolvedValueOnce({ revision: '12', plugins: [] })
  client.commit.mockRejectedValue('runtimeNotReady')
  const { onStatusChange } = await render(client)
  await click('选择插件包')
  await click(confirm)
  expect(document.querySelector('[role=dialog] [role=alert]')?.textContent).toBe(message)
  expect(onStatusChange.mock.lastCall?.[0].message).toBe('')
  await click('完成')
  expect(button('选择插件包').disabled).toBe(false)
})

it('binds same-version reloading to the selected plugin and keeps the detail usable after readiness refusal', async () => {
  const client = fixture()
  client.prepare.mockResolvedValue({token:'token-1', expectedRevision:'12', plugin:row, requiredPermissions:[]})
  client.commit.mockRejectedValue('runtimeNotReady')
  const {onStatusChange} = await render(client)
  await select(); await click('重新载入')
  expect(client.prepare).toHaveBeenCalledWith({kind:'directory', expectedRevision:'12', refreshTarget:row.pluginId})
  await click('确认重新载入')
  expect(onStatusChange.mock.lastCall?.[0].message).toContain('已保留原安装')
  expect(button('重新载入').disabled).toBe(false)
})

it('shows a suspended command shortcut and clears only the selected command at its captured revision',async()=>{
  const client=fixture()
  const upper={...row.commands[0],id:'upper',hotkey:'Meta+K'}
  const lower={...row.commands[0],id:'lower',hotkey:'Meta+L'}
  const configured={...snapshot,plugins:[{...row,commands:[upper,lower]}]}
  client.list.mockResolvedValue(configured)
  client.command.mockResolvedValue({...configured,revision:'13',plugins:[{...row,commands:[{...upper,hotkey:undefined},lower]}]})
  await act(async()=>root.render(<MacPluginManagement client={client} commandShortcuts />))
  await select()
  expect(host.textContent).toContain('当前宿主尚未注册此命令快捷键')
  client.command.mockRejectedValueOnce('pluginShortcutUnavailable')
  await click('清除命令快捷键')
  expect(button('清除命令快捷键').disabled).toBe(false)
  expect(host.textContent).toContain('当前宿主尚未注册此命令快捷键')
  await click('清除命令快捷键')
  expect(client.command).toHaveBeenLastCalledWith({pluginId:row.pluginId,commandId:'upper',expectedRevision:'12',favorite:false,nameOverride:null,shortcut:{hotkey:null}})
  expect(host.textContent).toContain('未设置命令快捷键')
})

it('describes read-only history consent as collecting text and PNG', async () => {
  const client = fixture()
  client.list.mockResolvedValue({ ...snapshot, plugins: [{ ...row, permissions: [
    { permission: 'ui.panel', granted: true },
    { permission: 'clipboard.history.read', granted: true },
  ] }] })
  await render(client)
  await select()
  expect(host.textContent).toContain('显示插件面板')
  expect(host.textContent).toContain('收集并读取最近的文本、PNG 和 TIFF 图片')
  expect(host.textContent).not.toContain('允许写入剪贴板')
})

it('labels history copy as an explicit clipboard write independent from capture', async () => {
  const client = fixture()
  client.list.mockResolvedValue({ ...snapshot, plugins: [{ ...row, permissions: [
    { permission: 'clipboard.history.read', granted: true },
    { permission: 'clipboard.history.copy', granted: false },
  ] }] })
  await render(client)
  await select()
  expect(host.textContent).toContain('收集并读取最近的文本、PNG 和 TIFF 图片')
  expect(host.textContent).toContain('将选中的历史文本或图片复制到系统剪贴板')
})

it('shows active history Panel permissions when the installed renderer is available', async () => {
  const client = fixture()
  client.list.mockResolvedValue({ ...snapshot, plugins: [{ ...row, enabled: true, permissions: [
    { permission: 'ui.panel', granted: true }, { permission: 'clipboard.history.read', granted: true },
    { permission: 'clipboard.history.copy', granted: true },
  ] }] })
  await act(async () => root.render(<MacPluginManagement client={client} panels mainResults />))
  await select()
  const section = host.querySelector('[aria-label="插件权限"]')!
  expect(section.textContent).toContain('将选中的历史文本或图片复制到系统剪贴板')
  expect(section.textContent).not.toContain('运行可用后生效')
})

it('binds history folder selection to the visible eligible detail and preserves cancellation', async () => {
  const client=fixture()
  const eligible:MacPluginRow={...row,enabled:true,permissions:[{permission:'ui.panel',granted:true},{permission:'clipboard.history.read',granted:true}]}
  client.list.mockResolvedValue({...snapshot,plugins:[eligible]})
  const folder=vi.fn<NonNullable<MacPluginManagementClient['historyFolder']>>()
  const api={...client,historyFolder:folder}
  await act(async()=>root.render(<MacPluginManagement client={api} />))
  await select()
  expect(folder).not.toHaveBeenCalled()
  folder.mockResolvedValueOnce({kind:'inactive'})
  await act(async()=>root.render(<MacPluginManagement client={api} mainResults />))
  const original={pluginId:row.pluginId,expectedRevision:snapshot.revision}
  expect(folder).toHaveBeenLastCalledWith({...original,effect:{action:'status'}})
  const receipt='b'.repeat(32)
  folder.mockResolvedValueOnce({kind:'selected',receipt}).mockResolvedValueOnce({kind:'active'})
  await click('选择目录')
  expect(folder).toHaveBeenLastCalledWith({...original,effect:{action:'confirm',receipt}})
  folder.mockResolvedValueOnce({kind:'cancelled'})
  await click('更换目录')
  expect(host.textContent).toContain('已授权一个目录。')
  folder.mockResolvedValueOnce({kind:'inactive'})
  await click('撤销目录授权')
  expect(host.textContent).toContain('尚未授权目录。')
  let selected!:()=>void
  folder.mockImplementationOnce(()=>new Promise(resolve=>{selected=()=>resolve({kind:'selected',receipt})})).mockResolvedValueOnce({kind:'cancelled'})
  await click('选择目录')
  await act(async()=>root.render(<MacPluginManagement client={api}/>))
  await act(async()=>selected())
  expect(folder).toHaveBeenLastCalledWith({...original,effect:{action:'discard',receipt}})
})

it('rechecks a cold collector and discards a selection after navigation to another installed plugin', async () => {
  const client=fixture()
  const eligible:MacPluginRow={...row,enabled:true,permissions:[{permission:'ui.panel',granted:true},{permission:'clipboard.history.read',granted:true}]}
  const second={...eligible,pluginId:'com.test.second',name:'第二个插件'}
  client.list.mockResolvedValue({...snapshot,plugins:[eligible,second]})
  let selected!:()=>void
  const receipt='c'.repeat(32)
  const folder=vi.fn<NonNullable<MacPluginManagementClient['historyFolder']>>().mockRejectedValueOnce('pluginManagementStale')
    .mockImplementation(async ({effect})=>{
      if (effect.action==='choose') return new Promise(resolve=>{selected=()=>resolve({kind:'selected',receipt})})
      return effect.action==='discard'?{kind:'cancelled'}:{kind:'inactive'}
    })
  const api={...client,historyFolder:folder}
  await act(async()=>root.render(<MacPluginManagement client={api} mainResults />))
  await select()
  await click('重新检查目录授权')
  expect(host.textContent).toContain('尚未授权目录。')
  await click('选择目录')
  await act(async()=>root.render(<MacPluginManagement client={api} mainResults initialTarget={{pluginId:second.pluginId,commandId:'default'}} />))
  await act(async()=>selected())
  expect(folder).toHaveBeenLastCalledWith({pluginId:row.pluginId,expectedRevision:'12',effect:{action:'discard',receipt}})
  expect(folder.mock.calls.some(([input])=>input.effect.action==='confirm')).toBe(false)
})

it.each([true, false])('shows the native Window availability in settings and the install preview (available=%s)', async available => {
  const workbench: MacPluginRow = {...row,availableOutput:available ? 'window' : null,name:'JSON 工作台',permissions:[
    {permission:'ui.window',granted:true},{permission:'files.openText',granted:true}]}
  const api: MacPluginManagementClient = {...fixture(),list: async () => ({revision:'12',plugins:[workbench]}),
    prepare: async () => ({token:'workbench',expectedRevision:'12',plugin:workbench,requiredPermissions:['ui.window','files.openText']})}
  await act(async()=>root.render(<MacPluginManagement client={api} mainResults windows />))
  await select()
  expect(host.textContent?.includes('此宿主当前无法打开该插件的独立窗口。')).toBe(!available)
  expect(button('读取用户在文件选择器中选定的文本文件')).toBeDefined()
  await click('导入插件包')
  const dialog = document.querySelector('[role=dialog]')!
  expect(dialog.textContent?.includes('此宿主当前无法打开该插件的独立窗口。')).toBe(!available)
  expect(dialog.textContent).toContain('读取用户在文件选择器中选定的文本文件')
})

it('describes a persistent runtime fault and preserves the disabled switch after failed recovery', async () => {
  const client = fixture()
  client.list.mockResolvedValue({ ...snapshot, plugins: [{ ...row, fault: 'runtimeUnavailable' }] })
  client.enabled.mockRejectedValue('runtimeNotReady')
  const { onStatusChange } = await render(client)
  expect(host.textContent).toContain('运行故障，已停用')
  await select()
  await click('重新启用')
  expect(client.enabled).toHaveBeenCalledWith({pluginId: row.pluginId, enabled: true, expectedRevision: '12'})
  expect(onStatusChange.mock.lastCall?.[0].message).toBe('插件 Runtime 未就绪，插件仍已停用。')
  expect(button('重新启用').getAttribute('aria-checked')).toBe('false')
})

it('compares parsed ordinary settings and only submits changed values', async () => {
  const { client } = await render()
  await select()
  await input('问候', '草稿')
  await input('问候', '你好')
  await input('数量', '2.00')
  expect(button('保存设置').disabled).toBe(true)
  await click('取消修改')
  expect(host.querySelector<HTMLInputElement>('[aria-label="数量"]')?.value).toBe('2')
  await input('数量', '2.00')
  await input('问候', '新值')
  await click('保存设置')
  expect(client.settings).toHaveBeenCalledWith({ pluginId: row.pluginId, expectedRevision: '12', updates: { greeting: '新值' } })
})

it.each([false, true])('keeps signed inactive ordinary settings read-only (fault=%s)', async fault => {
  const client = fixture()
  client.list.mockResolvedValue({ ...snapshot, plugins: [{ ...row, fault: fault ? 'runtimeUnavailable' : undefined }] })
  await act(async () => root.render(<MacPluginManagement client={client} mainResults />))
  await select()
  expect(host.querySelector<HTMLTextAreaElement>('[aria-label="问候"]')?.disabled).toBe(true)
  expect(host.textContent).toContain(fault ? '插件运行故障，请恢复并启用后保存设置。' : '插件已停用，请先启用后保存设置。')
  expect(button('保存设置').disabled).toBe(true)
})

it('allows other configuration and leaving after reverting settings while retaining the typed value', async () => {
  await render()
  await select()
  await input('问候', '草稿')
  await input('问候', '你好')
  await input('数量', '2.00')
  expect(host.querySelector<HTMLInputElement>('[aria-label="数量"]')?.value).toBe('2.00')
  expect(button('取消修改').disabled).toBe(false)
  expect(button('设为常用').disabled).toBe(false)
  expect(host.querySelector<HTMLInputElement>('[aria-label="启动名称"]')?.disabled).toBe(false)
  await click('返回插件列表')
  expect(host.querySelector('.mac-plugin-row')).not.toBeNull()
  expect(document.body.textContent).not.toContain('放弃未保存修改？')
})

it.each(['3', '无效'])('guards leaving and other configuration with outstanding setting %s', async value => {
  await render()
  await select()
  await input('数量', value)
  expect(button('设为常用').disabled).toBe(true)
  await click('返回插件列表')
  expect(document.body.textContent).toContain('放弃未保存修改？')
  await click('取消')
  expect(host.querySelector<HTMLInputElement>('[aria-label="数量"]')?.value).toBe(value)
})

it.each(['重新读取普通设置', '刷新插件列表'])('rereads an uncertain save via %s without rewriting or discarding the draft', async retry => {
  const client = fixture()
  client.settings.mockRejectedValueOnce('pluginManagementCommitUncertain')
  await render(client)
  await select()
  client.list.mockRejectedValueOnce(new Error())
  await input('数量', '3.0')
  await click('保存设置')
  expect(button('取消修改').disabled).toBe(true)
  expect(button('保存设置').disabled).toBe(true)
  client.list.mockResolvedValueOnce({ revision: '14', plugins: [{ ...row, values: { ...row.values, count: 4 } }] })
  await click(retry)
  expect(document.body.textContent).not.toContain('放弃未保存修改？')
  const field = host.querySelector<HTMLInputElement>('[aria-label="数量"]')!
  expect(field.value).toBe('3.0')
  expect(field.disabled).toBe(true)
  await click('取消修改')
  expect(field.value).toBe('4')
  expect(field.disabled).toBe(false)
  expect(client.settings).toHaveBeenCalledOnce()
  expect(client.list).toHaveBeenCalledTimes(3)
})

it('ignores late recovery of a previous management client', async () => {
  const client = fixture()
  client.settings.mockRejectedValueOnce('pluginManagementCommitUncertain')
  await render(client)
  await select()
  let release!: (snapshot: MacPluginSnapshot) => void
  client.list.mockImplementationOnce(() => new Promise(resolve => { release = resolve }))
  await input('数量', '3')
  await click('保存设置')
  const next = fixture()
  await render(next)
  await select()
  await act(async () => release({ revision: '15', plugins: [] }))
  expect(host.querySelector<HTMLInputElement>('[aria-label="数量"]')?.value).toBe('2')
  expect(client.settings).toHaveBeenCalledOnce()
})

it('retires the failed draft when rereading finds pending cleanup for the same plugin', async () => {
  const client = { ...fixture(), purge: vi.fn(async () => snapshot) }
  client.settings.mockRejectedValueOnce('pluginManagementStale')
  await render(client)
  await select()
  client.list.mockResolvedValueOnce({ revision: '13', plugins: [{ ...row, cleanupPending: true }] })
  await input('数量', '3')
  await click('保存设置')
  expect(host.querySelector('form[aria-label="普通设置"]')).toBeNull()
  expect(button('继续清理').disabled).toBe(false)
  await click('继续清理')
  expect(document.body.textContent).toContain('继续清理插件数据')
  expect(document.body.textContent).not.toContain('放弃未保存修改？')
  expect(client.purge).not.toHaveBeenCalled()
  expect(client.settings).toHaveBeenCalledOnce()
})
it.each([true, false])('shows retained clipboard consent on same-version reload (granted=%s)', async granted => {
  const installed = { ...row, permissions: [{ permission: 'clipboard.write' as const, granted }] }
  const client = { ...fixture(), list: async () => ({ ...snapshot, plugins: [installed] }),
    prepare: vi.fn<MacPluginManagementClient['prepare']>(async () => ({ token: 'reload', expectedRevision: '12', plugin: row, requiredPermissions: [] })) }
  await act(async () => root.render(<MacPluginManagement client={client} />))
  await select()
  await click('重新载入')
  const dialog = document.querySelector('[role=dialog]')!
  expect(dialog.textContent).toContain('本次无需确认新授权')
  expect(dialog.textContent).toContain('允许写入剪贴板 · 保持' + (granted ? '开启' : '关闭'))
  expect(dialog.textContent).toContain('替换或降级不会自动转换或恢复数据')
  await click('取消')
  expect(client.commit).not.toHaveBeenCalled()
})
it('shows newly requested and default-off permissions at first install', async () => {
  const target: MacPluginRow = { ...row, permissions: [...row.permissions, { permission: 'credentials.youdaoTranslation', granted: false }] }
  const client = { ...fixture(), list: async () => ({ ...snapshot, plugins: [] }),
    prepare: vi.fn<MacPluginManagementClient['prepare']>(async () => ({ token: 'install', expectedRevision: '12', plugin: target, requiredPermissions: ['clipboard.write'] })) }
  await act(async () => root.render(<MacPluginManagement client={client} />))
  await click('选择插件包')
  const dialog = document.querySelector('[role=dialog]')!
  expect(dialog.textContent).toContain('允许写入剪贴板 · 确认后开启')
  expect(dialog.textContent).toContain('允许宿主使用已启用的有道翻译凭据 · 默认关闭')
  expect(dialog.textContent).not.toContain('替换或降级')
  await click('确认安装')
  expect(client.commit).toHaveBeenCalledWith({ token: 'install', expectedRevision: '12', approvedPermissions: ['clipboard.write'] })
})
it('explains a disabled network grant reopening, changed Bearer scope and removals', async () => {
  const bind = (id: string, settingKey: string, host: string) => ({ id, settingKey, host, type: 'bearer' as const })
  const installed: MacPluginRow = { ...row, permissions: [...row.permissions, { permission: 'network.https', granted: false }],
    httpsHosts: ['keep.test','old.test'], networkCredentials: [bind('auth','oldKey','old.test'), bind('expired','unused','keep.test')] }
  const target: MacPluginRow = { ...installed, permissions: [{ permission: 'network.https', granted: false }],
    httpsHosts: ['keep.test','new.test'], networkCredentials: [bind('auth','newKey','new.test')] }
  const client = { ...fixture(), list: async () => ({ ...snapshot, plugins: [installed] }),
    prepare: vi.fn<MacPluginManagementClient['prepare']>(async () => ({ token: 'scope', expectedRevision: '12', plugin: target, requiredPermissions: ['network.https'] })) }
  await act(async () => root.render(<MacPluginManagement client={client} mainResults />))
  await click('选择插件包')
  const items = [...document.querySelectorAll('[role=dialog] li')].map(li => li.textContent)
  expect(items).toEqual(expect.arrayContaining(['允许宿主代理访问 HTTPS 服务 · 确认后开启','允许写入剪贴板 · 移除',
    'keep.test · 保留','new.test · 新增','old.test · 移除','auth · 变更前 oldKey → old.test（Bearer）；变更后 newKey → new.test（Bearer）','expired · 移除 unused → keep.test（Bearer）']))
})
it('discards a prepared permission preview from another revision', async () => {
  const client = fixture()
  client.prepare.mockResolvedValueOnce({ token: 'stale', expectedRevision: '11', plugin: row, requiredPermissions: [] })
  await render(client)
  await click('选择插件包')
  expect(client.cancel).toHaveBeenCalledWith({ token: 'stale' })
  expect(document.querySelector('[role=dialog] [role=alert]')?.textContent).toContain('插件清单已变化')
  expect(button('确认替换')).toBeUndefined()
})
it('uses the shared list toolbar and opens details after searching a secondary slash command', async () => {
  const client = fixture()
  client.list.mockResolvedValue({ ...snapshot, plugins: [{ ...row, commands: [...row.commands, { ...row.commands[0], id: 'second', name: 'second' }] }] })
  await render(client)
  expect([...host.querySelectorAll('.public-install-actions button')].map(b => b.getAttribute('aria-label'))).toEqual(['选择插件包','选择开发目录','刷新'])
  await input('搜索插件名称或启动命令', '/missing')
  expect(host.textContent).toContain('未找到匹配插件')
  await input('搜索插件名称或启动命令', ' /SECOND ')
  expect(host.querySelector('.public-plugin-item .public-plugin-command')?.textContent).toBe('/settings-demo+1')
  await click('查看 设置示例 详情')
  expect(host.querySelector('.public-plugin-detail-list')?.textContent).toContain('版本号1.0.0')
  await click('返回插件列表')
  expect(document.activeElement).toBe(button('查看 设置示例 详情'))
})


it.each([{surface: 'ui.panel', panels: true, windows: false}, {surface: 'ui.window', panels: false, windows: true}])('uses current presenter readiness in the $surface settings and import preview', async ({surface, panels, windows}) => {
  const plugin: MacPluginRow = {...row, permissions: [{permission: surface as 'ui.panel' | 'ui.window', granted: true}]}
  const api: MacPluginManagementClient = {...fixture(), list: async () => ({revision: '12', plugins: [plugin]}),
    prepare: async () => ({token: 'ready', expectedRevision: '12', plugin, requiredPermissions: [surface as 'ui.panel' | 'ui.window']})}
  await act(async () => root.render(<MacPluginManagement client={api} panels={panels} windows={windows} />))
  await select()
  expect(host.textContent).not.toContain('运行可用后生效')
  expect(host.textContent).not.toContain('此宿主当前无法打开该插件的独立窗口。')
  await click('导入插件包')
  const dialog = document.querySelector('[role=dialog]')!
  expect(dialog.textContent).not.toContain('当前 Mac 暂不能运行此插件')
  expect(dialog.textContent).not.toContain('此宿主当前无法打开该插件的独立窗口。')
})

it('shows translation selection, approved hosts and credential bindings in installed detail', async () => {
  const plugin: MacPluginRow = { ...row, pluginId: 'com.uipilot.translate',
    permissions: [{ permission: 'network.https', granted: true }, { permission: 'selection.read', granted: false }],
    httpsHosts: ['api.example.com'], networkCredentials: [{ id: 'account', host: 'api.example.com', settingKey: 'apiKey', type: 'bearer' }] }
  const client = { ...fixture(), list: vi.fn(async () => ({ ...snapshot, plugins: [plugin] })) }
  const getTranslationSelectionSettings = vi.fn(async () => ({ hotkey: null, status: 'unset' }))
  await act(async () => root.render(<MacPluginManagement client={client} panels selectionClient={{getTranslationSelectionSettings} as unknown as import('./protocol').LauncherClient}/>))
  await select()
  const terms = [...host.querySelectorAll('.public-plugin-detail-list dt')].map(node => node.textContent)
  expect(terms).toContain('划词翻译快捷键')
  expect(terms).toContain('网络访问权限')
  expect(terms).toContain('读取选中文字')
  expect(host.querySelector('.public-credential-bindings')?.textContent).toContain('account · apiKey → api.example.com · Bearer')
  expect(getTranslationSelectionSettings).toHaveBeenCalledOnce()
  expect(host.querySelector('.public-recovery-actions')).not.toBeNull()
})

it('reviews the whole selection once and commits valid packages using successive inventory revisions', async () => {
  const client = fixture()
  const first = { token: 'first', expectedRevision: '12', plugin: row, requiredPermissions: ['clipboard.write' as const] }
  const second = { ...first, token: 'second', plugin: { ...row, name: '新插件', pluginId: 'com.test.new' }, requiredPermissions: [] }
  const prepare: MacPluginManagementClient['prepare'] = async ({ expectedRevision }) => ({
    previews: [first, second].map(p => ({ ...p, expectedRevision })), rejected: [{ file: 'windows.uipilot-plugin', reason: 'incompatiblePlatform' }],
  })
  await act(async () => root.render(<MacPluginManagement client={{ ...client, prepare }} />))
  await click('选择插件包')
  const dialog = () => document.querySelector('[role=dialog]')!
  expect(dialog().textContent).toContain('替换 1.0.0')
  expect(dialog().textContent).toContain('新插件')
  expect(dialog().textContent).toContain('未声明支持 macOS')
  expect(client.commit).not.toHaveBeenCalled()
  await click('确认批量安装')
  expect(client.commit.mock.calls).toEqual([
    [{ token: 'first', expectedRevision: '12', approvedPermissions: ['clipboard.write'] }],
    [{ token: 'second', expectedRevision: '13', approvedPermissions: [] }],
  ])
  expect(dialog().textContent).toContain('已安装 2 个，共选择 3 个')
  await click('完成')
  await click('选择插件包')
  await click('取消安装')
  expect(client.cancel.mock.calls).toEqual([[{ token: 'first' }], [{ token: 'second' }]])
})

it.each([
  ['runtimeNotReady', 2, '已安装 1 个'],
  ['pluginManagementCommitUncertain', 1, '未执行'],
])('handles batch commit failure %s without retrying the failed item', async (failure, calls, result) => {
  const client = fixture()
  const previews = ['first', 'second'].map(token => ({
    token, expectedRevision: '12', requiredPermissions: [],
    plugin: { ...row, pluginId: 'com.test.' + token, name: token },
  }))
  client.commit.mockRejectedValueOnce(failure)
  await act(async () => root.render(<MacPluginManagement client={{ ...client, prepare: async () => ({ previews, rejected: [] }) }} />))
  await click('选择插件包')
  await click('确认批量安装')
  expect(client.commit).toHaveBeenCalledTimes(calls as number)
  expect(document.querySelector('[role=dialog]')?.textContent).toContain(result)
})

function macUpdatesFixture() {
  const plugins = ['notes', 'pomodoro', 'clipboard-history'].map(name => ({...row, pluginId:'com.uipilot.' + name, name}))
  const inventory = {revision:'12', plugins}
  const state = {
    revision:1, automatic:true, busy:false, currentVersion:'1.0.0', app:null, message:'', pluginError:'', appError:'',
    plugins: plugins.map(({pluginId,name,version}) => ({
      pluginId, candidateId:name, currentVersion:version, version:name === 'notes' ? version : '1.0.1',
      switchSource:name === 'notes', minimumHostVersion:'0.1.0', status:'ready' as const, notes:'<b>安装说明</b>', progress:null, later:false,
    })),
  }
  const prepareOfficialUpdate = vi.fn<NonNullable<MacPluginManagementClient['prepareOfficialUpdate']>>(async input => ({
    plugin:{...plugins.find(p => p.pluginId === input.pluginId)!, version:state.plugins.find(p => p.pluginId === input.pluginId)!.version},
    expectedRevision:input.expectedInventoryRevision, token:input.candidateId,
    requiredPermissions:input.switchSource ? [] : ['clipboard.write'],
  }))
  const commit = vi.fn<MacPluginManagementClient['commit']>(async ({expectedRevision}) => ({...inventory, revision:String(Number(expectedRevision) + 1)}))
  const client = {...fixture(), list:vi.fn(async () => inventory), prepareOfficialUpdate, commit}
  const updateClient = {updateStatus:vi.fn(async () => state), updateAction:vi.fn(async () => {})} as unknown as import('./protocol').LauncherClient
  const onStatusChange = vi.fn()
  const ref = createRef<MacPluginManagementHandle>()
  const mount = () => act(async () => root.render(<MacPluginManagement client={client} ref={ref} updateClient={updateClient} onStatusChange={onStatusChange} />))
  const approve = (name: string) => act(async () => document.querySelector<HTMLInputElement>(`[aria-label="批准更新 ${name}"]`)!.click())
  return {client, state, updateClient, onStatusChange, ref, mount, approve}
}

it('reviews official Mac permissions, handles same-version binding and defers busy plugins without dropping later approvals', async () => {
  const {client, ref, mount, approve} = macUpdatesFixture()
  client.commit.mockResolvedValueOnce({...snapshot, revision:'13'}).mockRejectedValueOnce('pluginInUse')
  await mount()
  expect(host.textContent).not.toContain('1.0.0 → 1.0.0')
  await click('查看更新')
  expect(client.prepareOfficialUpdate).toHaveBeenNthCalledWith(1, {
    pluginId:'com.uipilot.notes', candidateId:'notes', expectedInventoryRevision:'12', switchSource:true,
  })
  expect(client.prepare).not.toHaveBeenCalled()
  expect(button('确认更新').disabled).toBe(true)
  const dialog = document.querySelector('[role=dialog]')!
  expect(dialog.textContent).toContain('<b>安装说明</b>')
  expect(dialog.textContent).toContain('同意切换到官方版本')
  expect(dialog.textContent).toContain('确认后开启')
  expect(dialog.querySelector('.official-update-scroll')).not.toBeNull()
  const leave = vi.fn()
  await act(async () => ref.current!.requestLeave(leave))
  expect(leave).not.toHaveBeenCalled()
  await approve('notes')
  await approve('pomodoro')
  await approve('clipboard-history')
  await click('确认更新')
  expect(client.commit.mock.calls.map(([args]) => args)).toEqual([
    {token:'notes', expectedRevision:'12', approvedPermissions:[]},
    {token:'pomodoro', expectedRevision:'13', approvedPermissions:['clipboard.write']},
    {token:'clipboard-history', expectedRevision:'13', approvedPermissions:['clipboard.write']},
  ])
  expect(client.cancel).toHaveBeenCalledWith({ token:'pomodoro' })
  expect(client.list).toHaveBeenCalledTimes(2)
  expect(dialog.textContent).toContain('已切换到官方来源')
  expect(dialog.textContent).toContain('延期')
  expect(dialog.textContent).toContain('已更新 2 个插件')
  await click('完成')
  await vi.waitFor(() => expect(document.activeElement).toBe(button('查看更新')))
})

it('skips unchecked Mac entries and stops on a stale revision before applying later approvals', async () => {
  const {client, mount, approve} = macUpdatesFixture()
  client.commit.mockRejectedValueOnce('pluginManagementStale')
  await mount()
  await click('查看更新')
  await approve('pomodoro')
  await approve('clipboard-history')
  await click('确认更新')
  expect(client.commit).toHaveBeenCalledOnce()
  expect(client.cancel.mock.calls).toHaveLength(3)
  const text = document.querySelector('[role=dialog]')!.textContent
  expect(text).toContain('未批准，已跳过')
  expect(text).toContain('清单已改变')
  expect(text).toContain('未执行')
})

it('keeps the Mac plugin check available without candidates and reports plugin failures in the footer only', async () => {
  const {state, updateClient, mount, onStatusChange} = macUpdatesFixture()
  state.plugins = []
  state.appError = '检查主程序失败'
  state.pluginError = '下载失败'
  await mount()
  await click('检查更新')
  expect(updateClient.updateAction).toHaveBeenCalledWith(expect.objectContaining({action:'check'}))
  expect(onStatusChange).toHaveBeenLastCalledWith({message:'官方插件下载失败', tone:'error'})
  expect(host.textContent).not.toContain('下载失败')
})

it('cancels a late Mac preview after Escape without starting the next plugin and restores focus', async () => {
  const {client, mount} = macUpdatesFixture()
  let resolve!: (value: import('./macos-plugin-management-client').MacPluginPreview) => void
  client.prepareOfficialUpdate.mockReturnValueOnce(new Promise(done => { resolve = done }))
  await mount()
  await click('查看更新')
  const dialog = document.querySelector('[role=dialog]')!
  await act(async () => {
    dialog.dispatchEvent(new KeyboardEvent('keydown', {key:'Escape', bubbles:true, cancelable:true}))
  })
  await act(async () => resolve({token:'late', expectedRevision:'12', plugin:row, requiredPermissions:[]}))
  expect(client.cancel).toHaveBeenCalledExactlyOnceWith({token:'late'})
  expect(client.prepareOfficialUpdate).toHaveBeenCalledOnce()
  expect(client.commit).not.toHaveBeenCalled()
  await vi.waitFor(() => expect(document.activeElement === button('查看更新')).toBe(true))
})

it('keeps the other Mac plugin approvals available after a platform failure and rejects a changed target', async () => {
  const {client, mount, approve} = macUpdatesFixture()
  client.prepareOfficialUpdate.mockRejectedValueOnce('incompatiblePlatform').mockResolvedValueOnce({
    token:'substitution', expectedRevision:'12', plugin:row, requiredPermissions:[],
  })
  await mount()
  await click('查看更新')
  const text = document.querySelector('[role=dialog]')!.textContent
  expect(text).toContain('不支持当前平台')
  expect(text).toContain('目标已变化')
  expect(client.cancel).toHaveBeenCalledWith({token:'substitution'})
  expect(document.querySelectorAll('[aria-label^="批准更新"]')).toHaveLength(1)
  await approve('clipboard-history')
  await click('确认更新')
  expect(client.commit).toHaveBeenCalledExactlyOnceWith({token:'clipboard-history', expectedRevision:'12', approvedPermissions:['clipboard.write']})
})
