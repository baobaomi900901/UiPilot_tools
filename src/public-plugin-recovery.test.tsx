// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'
import { PublicPluginPanel, PublicPluginRecovery } from './public-plugin-panel'
import type { LauncherClient, PublicPluginDiagnosticReport, PublicPluginInventoryItem, PublicPluginPrepareSummary } from './protocol'

const plugin: PublicPluginInventoryItem = { pluginId: 'com.example.recovery', name: 'Recovery', version: '1.0.0', description: null, source: 'localPackage', installationDirectory: null, commands: [], enabled: true, fault: null, generation: 1, iconUrl: null, network: null, permissions: [], settings: [] }
const prepared: PublicPluginPrepareSummary = { token: 'one-use', pluginId: plugin.pluginId, name: 'Recovery', version: '1.0.0', permissions: [], isUpdate: true, operation: 'developmentRefresh', previousVersion: '1.0.0', sourceVerified: false, iconUrl: null, network: null }
const report: PublicPluginDiagnosticReport = { schemaVersion: 1, hostVersion: '0.7.0', platform: 'windows', pluginId: plugin.pluginId, state: null, lastOperation: null }
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (error: unknown) => void; const promise = new Promise<T>((a,b) => { resolve=a; reject=b }); return { promise, resolve, reject } }
let root: Root, host: HTMLDivElement
function buttons(text: string) { return [...document.querySelectorAll<HTMLButtonElement>('button')].filter(b => b.textContent?.replace(/\s/g, '') === text) }
async function click(text: string) { await act(async () => buttons(text)[0]!.click()) }
function clientFixture() { return { selectPublicPluginDirectory: vi.fn(async () => 'synthetic/package'), preparePublicPlugin: vi.fn(async () => prepared), commitPublicPlugin: vi.fn(async () => {}), cancelPublicPlugin: vi.fn(async () => {}), setPublicPluginEnabled: vi.fn(async () => {}), getPublicPluginDiagnostics: vi.fn(async () => report), copyPublicPluginDiagnostics: vi.fn(async () => {}) } }
async function mount(client: ReturnType<typeof clientFixture>, reload = vi.fn(async () => {}), item = plugin) { await act(async () => root.render(<PublicPluginRecovery key={item.pluginId} client={client as unknown as LauncherClient} plugin={item} inventoryRevision="2" reload={reload} />)); return reload }
beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true, ResizeObserver: class { observe() {} unobserve() {} disconnect() {} } })
  window.matchMedia = vi.fn().mockImplementation(() => ({ matches: false, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {} }))
  host = document.createElement('div'); document.body.append(host); root=createRoot(host)
})
afterEach(async () => { await act(async () => root.unmount()); host.remove() })
describe('plugin enable feedback', () => {
  it('keeps a pending enable across visits, prevents duplicate requests and restores the host value on failure', async () => {
    const client = { ...clientFixture(), listPublicPlugins: vi.fn(async () => ({
      revision: '1', hotkeyRevision: '0', items: [{ ...plugin, enabled: false }],
    })) }
    const enable = deferred<void>()
    client.setPublicPluginEnabled.mockReturnValueOnce(enable.promise)
    const renderList = () => act(async () => root.render(<PublicPluginPanel client={client as unknown as LauncherClient} />))
    const getSwitch = () => host.querySelector<HTMLButtonElement>('[aria-label="启用 Recovery"]')!
    await renderList()
    await act(async () => getSwitch().click())
    await act(async () => root.render(null))
    await renderList()
    expect(getSwitch().getAttribute('aria-busy')).toBe('true')
    expect(getSwitch().getAttribute('aria-checked')).toBe('true')
    await act(async () => getSwitch().click())
    expect(client.setPublicPluginEnabled).toHaveBeenCalledOnce()
    await act(async () => enable.reject(new Error('runtime unavailable')))
    expect(getSwitch().getAttribute('aria-busy')).toBe('false')
    expect(getSwitch().getAttribute('aria-checked')).toBe('false')
    expect(host.querySelector('.public-plugin-row-error')).not.toBeNull()
    expect(client.listPublicPlugins).toHaveBeenCalledTimes(3)
  })
})

describe('official plugin updates', () => {
  function fixture() {
    const items = ['notes', 'pomodoro', 'clipboard-history'].map(name => ({ ...plugin, name, pluginId: 'com.uipilot.' + name }))
    const plugins = items.map(item => ({
      pluginId: item.pluginId, candidateId: item.name, version: '2.0.0', currentVersion: item.version,
      notes: '<b>更新说明</b>', status: 'ready', switchSource: false, minimumHostVersion: '0.2.0',
    }))
    return {
      ...clientFixture(), listPublicPlugins: vi.fn(async () => ({ items, revision: '7', hotkeyRevision: '0' })),
      updateStatus: vi.fn(async () => ({ plugins, revision: 1 })),
      prepareOfficialPluginUpdate: vi.fn(async ({ pluginId, candidateId }: {pluginId: string; candidateId: string}): Promise<PublicPluginPrepareSummary> => ({
        ...prepared, pluginId, name: candidateId, token: candidateId, sourceVerified: true, operation: 'replace',
        version: '2.0.0', permissions: ['network.https'],
        network: { httpsHosts: ['api.example.com'], addedHttpsHosts: ['api.example.com'], requiresNetworkConsent: true,
          credentials: [{ id: 'access', settingKey: 'token', type: 'bearer', host: 'api.example.com' }], addedCredentialIds: ['access'] },
      })),
      commitPublicPlugin: vi.fn(async () => '8'),
    }
  }
  const render = async (client: ReturnType<typeof fixture>) => {
    await act(async () => root.render(<PublicPluginPanel client={client as unknown as LauncherClient} />))
    await click('查看更新')
  }
  const approve = async (...ids: string[]) => {
    for (const id of ids) await act(async () => document.querySelector<HTMLInputElement>(`[aria-label="批准更新 ${id}"]`)!.click())
  }
  it('reports checks and failures only in the host footer and clears it when leaving', async () => {
    const check = deferred<void>()
    const client = { ...fixture(), updateAction: vi.fn(() => check.promise) }
    const onStatusChange = vi.fn()
    await act(async () => root.render(<PublicPluginPanel client={client as unknown as LauncherClient} onStatusChange={onStatusChange} />))
    await click('检查更新')
    expect(onStatusChange).toHaveBeenLastCalledWith({ message: '正在检查更新', tone: 'default' })
    await act(async () => check.reject('无法连接更新服务'))
    expect(onStatusChange).toHaveBeenLastCalledWith({ message: '无法连接更新服务', tone: 'error' })
    expect(host.textContent).not.toContain('无法连接更新服务')
    await act(async () => root.render(null))
    expect(onStatusChange).toHaveBeenLastCalledWith({ message: '', tone: 'default' })
  })
  it('reports only the plugin channel after checking from the plugin tab', async () => {
    const { client, plugins } = sameVersionFixture()
    const onStatusChange = vi.fn()
    const result = { plugins, revision: 4, message: '', appError: '检查更新失败', pluginError: '' }
    client.updateStatus.mockResolvedValue(result)
    await act(async () => root.render(<PublicPluginPanel client={{ ...client, updateAction: vi.fn(async () => {}) } as unknown as LauncherClient} onStatusChange={onStatusChange} />))
    await click('检查更新')
    expect(onStatusChange).toHaveBeenLastCalledWith({ message: '已检查更新', tone: 'success' })
    const failure = { ...result, revision: 5, pluginError: '下载更新失败' }
    client.updateStatus.mockResolvedValue(failure)
    await click('检查更新')
    expect(onStatusChange).toHaveBeenLastCalledWith({ message: '官方插件下载更新失败', tone: 'error' })
  })
  it('surfaces a partial check result in the footer without replaying earlier background notices', async () => {
    const { client, plugins } = sameVersionFixture()
    const onStatusChange = vi.fn()
    const result = { plugins, revision: 4, message: '主程序清单不可用' }
    client.updateStatus.mockResolvedValue(result)
    await act(async () => root.render(<PublicPluginPanel client={{ ...client, updateAction: vi.fn(async () => {}) } as unknown as LauncherClient} onStatusChange={onStatusChange} />))
    expect(onStatusChange).toHaveBeenLastCalledWith({ message: '', tone: 'default' })
    await click('检查更新')
    expect(onStatusChange).toHaveBeenLastCalledWith({ message: result.message, tone: 'default' })
    expect(host.textContent).not.toContain(result.message)
  })
  it('downloads the newer candidate explicitly and keeps the previous verified preview on failure', async () => {
    const { client, plugins } = sameVersionFixture()
    const newer = [{ ...plugins[0], candidateId: 'notes-next', version: '2.1.0', status: 'available' }]
    const status = { plugins, newer, revision: 3 }
    client.updateStatus.mockResolvedValue(status)
    const updateAction = vi.fn(async () => {
      newer[0].status = 'failed'
      throw '下载失败'
    })
    const onStatusChange = vi.fn()
    await act(async () => root.render(<PublicPluginPanel client={{ ...client, updateAction } as unknown as LauncherClient} onStatusChange={onStatusChange} />))
    expect(updateAction).not.toHaveBeenCalled()
    await click('下载v2.1.0')
    expect(updateAction).toHaveBeenCalledWith(expect.objectContaining({ action: 'download', candidateId: 'notes-next' }))
    expect(onStatusChange).toHaveBeenLastCalledWith({ message: '下载失败', tone: 'error' })
    expect(host.textContent).not.toContain('下载失败')
    expect(buttons('重试下载v2.1.0')).toHaveLength(1)
    await click('查看更新')
    expect(client.prepareOfficialPluginUpdate).toHaveBeenCalledWith(expect.objectContaining({ candidateId: 'notes' }))
    expect(client.commitPublicPlugin).not.toHaveBeenCalled()
  })
  it.each([
    ['downloading', '正在下载 v2.1.0 · 36%'],
    ['incompatible', 'v2.1.0 需要 UiPilot 1.2.0 或更高版本'],
  ])('keeps the ready package visible while a newer version is %s', async (status, message) => {
    const { client, plugins } = sameVersionFixture()
    const newer = [{ ...plugins[0], candidateId: 'notes-next', version: '2.1.0', status, progress: 36, minimumHostVersion: '1.2.0' }]
    const next = { plugins, newer, revision: 3 }
    client.updateStatus.mockResolvedValue(next)
    await act(async () => root.render(<PublicPluginPanel client={client as unknown as LauncherClient} />))
    expect(host.textContent).toContain(message)
    expect(buttons('下载v2.1.0')).toHaveLength(0)
    expect(buttons('稍后')).toHaveLength(1)
    expect(buttons('查看更新')[0].disabled).toBe(false)
  })
  it('requires individual scope approval, uses the preceding revision and stops on unknown outcomes', async () => {
    const client = fixture()
    client.commitPublicPlugin.mockResolvedValueOnce('8').mockRejectedValueOnce(new Error('network'))
    await render(client)
    expect(buttons('确认更新')[0].disabled).toBe(true)
    const dialog = document.querySelector('[role=dialog]')!
    expect(dialog.textContent).toContain('<b>更新说明</b>')
    expect(dialog.textContent).toContain('api.example.com')
    expect(dialog.textContent).toContain('token')
    await approve('notes', 'pomodoro', 'clipboard-history')
    await click('确认更新')
    expect(client.commitPublicPlugin).toHaveBeenNthCalledWith(1, { input: { token: 'notes', permissionGrants: ['network.https'], expectedInventoryRevision: '7' } })
    expect(client.commitPublicPlugin).toHaveBeenNthCalledWith(2, { input: { token: 'pomodoro', permissionGrants: ['network.https'], expectedInventoryRevision: '8' } })
    expect(client.commitPublicPlugin).toHaveBeenCalledTimes(2)
    expect(dialog.textContent).toContain('待核对')
    expect(dialog.textContent).toContain('未执行')
    expect(client.cancelPublicPlugin).toHaveBeenCalledWith({ token: 'clipboard-history' })
  })
  it('skips unapproved items and continues after a deferral', async () => {
    const client = fixture()
    client.commitPublicPlugin.mockRejectedValueOnce({code: 'pluginInUse'})
    await render(client)
    await approve('notes', 'clipboard-history')
    await click('确认更新')
    expect(client.commitPublicPlugin).toHaveBeenCalledTimes(2)
    expect(client.cancelPublicPlugin).toHaveBeenCalledWith({token: 'pomodoro'})
    expect(document.querySelector('[role=dialog]')!.textContent).toContain('延期')
  })
  function sameVersionFixture() {
    const client = fixture()
    const plugins = [{ pluginId: 'com.uipilot.notes', candidateId: 'notes', currentVersion: '1.0.0', version: '1.0.0',
      switchSource: true, notes: '', status: 'ready', minimumHostVersion: '0.2.0' }]
    client.updateStatus.mockResolvedValue({ plugins, revision: 2 })
    client.prepareOfficialPluginUpdate.mockResolvedValue({ ...prepared, pluginId: plugins[0].pluginId,
      name: 'notes', token: 'notes', sourceVerified: true, operation: 'replace', previousVersion: '1.0.0', version: '1.0.0' })
    return { client, plugins }
  }
  it('reports the new official source after an approved same-version switch', async () => {
    const { client } = sameVersionFixture()
    await render(client)
    await approve('notes')
    await click('确认更新')
    expect(document.querySelector('[role=dialog]')!.textContent).toContain('已切换到官方来源')
  })
  it('requires an explicit switch for an unbound same-version installation', async () => {
    const { client, plugins } = sameVersionFixture()
    await render(client)
    expect(document.body.textContent).not.toContain('1.0.0 → 1.0.0')
    expect(client.prepareOfficialPluginUpdate).toHaveBeenCalledWith({
      pluginId: plugins[0].pluginId, candidateId: 'notes', switchSource: true, expectedInventoryRevision: '7',
    })
    expect(document.querySelector('[role=dialog]')!.textContent).toContain('同意切换到官方版本')
    expect(client.commitPublicPlugin).not.toHaveBeenCalled()
    await click('取消')
    expect(client.cancelPublicPlugin).toHaveBeenCalledWith({ token: 'notes' })
    expect(client.commitPublicPlugin).not.toHaveBeenCalled()
  })
  it('does not dispatch the next item after leaving during commit', async () => {
    const client = fixture()
    const first = deferred<string>()
    client.commitPublicPlugin.mockReturnValueOnce(first.promise)
    await render(client)
    await approve('notes', 'pomodoro', 'clipboard-history')
    await act(async () => {
      const confirm = buttons('确认更新')[0]
      confirm.click()
      confirm.click()
    })
    await act(async () => root.render(null))
    await act(async () => first.resolve('8'))
    expect(client.commitPublicPlugin).toHaveBeenCalledOnce()
    expect(client.cancelPublicPlugin).toHaveBeenCalledTimes(2)
    expect(client.cancelPublicPlugin).not.toHaveBeenCalledWith({token: 'notes'})
  })
  it('preserves the committed item when a stale revision stops the batch and refresh fails', async () => {
    const client = fixture()
    await render(client)
    await approve('notes', 'pomodoro', 'clipboard-history')
    client.commitPublicPlugin.mockResolvedValueOnce('8').mockRejectedValueOnce({code: 'staleInventory'})
    client.listPublicPlugins.mockRejectedValueOnce(new Error('inventory'))
    await click('确认更新')
    expect(client.commitPublicPlugin).toHaveBeenCalledTimes(2)
    const text = document.querySelector('[role=dialog]')!.textContent
    expect(text).toContain('notes · 已更新')
    expect(text).toContain('清单已改变')
    expect(text).toContain('未执行')
    expect(text).toContain('无法刷新当前列表')
  })
  it('releases previews returned after cancellation', async () => {
    const client = fixture()
    const late = deferred<PublicPluginPrepareSummary>()
    client.prepareOfficialPluginUpdate.mockReturnValueOnce(late.promise)
    await render(client)
    await click('取消')
    await act(async () => late.resolve(prepared))
    expect(client.cancelPublicPlugin).toHaveBeenCalledWith({ token: prepared.token })
    expect(client.prepareOfficialPluginUpdate).toHaveBeenCalledOnce()
  })
})

describe('public plugin list commit feedback', () => {
  function batchClient(paths: string[]) {
    return {
      ...clientFixture(),
      listPublicPlugins: vi.fn(async () => ({ revision: '42', items: [] })),
      selectPublicPluginArchive: vi.fn(async () => paths),
      preparePublicPlugin: vi.fn(async ({ source }: { source: { path: string } }) => {
        const file = source.path
        if (file === 'broken') throw { code: 'invalidPackage' }
        return { ...prepared, token: file, pluginId: file.split('.')[0], name: file, operation: 'install' as const,
          isUpdate: false, previousVersion: null, permissions: ['ui.panel', 'credentials.baiduOcr'] as const }
      }),
      commitPublicPlugin: vi.fn(async (_request: unknown) => '43'),
    }
  }

  async function chooseBatch(client: ReturnType<typeof batchClient>) {
    await act(async () => root.render(<PublicPluginPanel client={client as unknown as LauncherClient} />))
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="选择插件包"]')!.click())
  }

  it('previews multiple archives once, skips duplicate IDs and damaged files, and carries forward the exact revision', async () => {
    const client = batchClient(['one.zip', 'broken', 'one.v2', 'two.zip'])
    client.commitPublicPlugin.mockResolvedValueOnce('9007199254740993').mockResolvedValueOnce('9007199254740994')
    await chooseBatch(client)
    const dialog = document.querySelector('[role=dialog]')!
    expect(dialog.textContent).toContain('批量安装插件')
    expect(dialog.textContent).toContain('将跳过')
    expect(dialog.textContent).toContain('主程序密钥授权默认关闭')
    expect(client.commitPublicPlugin).not.toHaveBeenCalled()
    expect(client.cancelPublicPlugin).toHaveBeenCalledWith({ token: 'one.v2' })
    await click('确认批量安装')
    expect(client.commitPublicPlugin.mock.calls.map(([request]) => request)).toEqual([
      { input: { token: 'one.zip', expectedInventoryRevision: '42', permissionGrants: ['ui.panel'] } },
      { input: { token: 'two.zip', expectedInventoryRevision: '9007199254740993', permissionGrants: ['ui.panel'] } },
    ])
    expect(dialog.textContent).toContain('已安装 2 个，共选择 4 个')
  })

  it.each(['runtimeNotReady', 'installNotCommitted'])('continues after %s and stops on an inventory change', async (code) => {
    const client = batchClient(['one', 'two', 'three'])
    client.commitPublicPlugin.mockRejectedValueOnce({ code }).mockRejectedValueOnce({ code: 'staleInventory' })
    await chooseBatch(client)
    await click('确认批量安装')
    expect(client.commitPublicPlugin).toHaveBeenCalledTimes(2)
    expect(client.cancelPublicPlugin).toHaveBeenCalledWith({ token: 'three' })
    expect(document.querySelector('[role=dialog]')?.textContent).toContain('未执行')
  })

  it('shows an all-rejected result without providing a commit action', async () => {
    const client = batchClient(['a', 'b'])
    client.preparePublicPlugin.mockRejectedValue({ code: 'invalidPackage' })
    await chooseBatch(client)
    const dialog = document.querySelector('[role=dialog]')!
    expect(dialog.textContent).toContain('已安装 0 个，共选择 2 个')
    expect(dialog.querySelectorAll('li')).toHaveLength(2)
    expect(buttons('确认批量安装')).toHaveLength(0)
    expect(client.commitPublicPlugin).not.toHaveBeenCalled()
  })

  it('opens the single-package confirmation for one selected archive and returns focus when the picker is cancelled', async () => {
    const client = batchClient([])
    await chooseBatch(client)
    const origin = host.querySelector<HTMLButtonElement>('[aria-label="选择插件包"]')!
    expect(document.querySelector('[role=dialog]')).toBeNull()
    expect(document.activeElement).toBe(origin)
    client.selectPublicPluginArchive.mockResolvedValueOnce(['one'])
    await act(async () => origin.click())
    expect(buttons('确认安装')).toHaveLength(1)
    await click('确认安装')
    expect(client.commitPublicPlugin).toHaveBeenCalledExactlyOnceWith({ input: { token: 'one', permissionGrants: ['ui.panel'] } })
  })

  it('reports an uncertain commit once and preserves that result if reloading fails', async () => {
    const client = batchClient(['first', 'unknown', 'last'])
    await chooseBatch(client)
    client.listPublicPlugins.mockRejectedValueOnce(new Error('offline'))
    client.commitPublicPlugin.mockResolvedValueOnce('43').mockRejectedValueOnce(new Error('connection lost'))
    await click('确认批量安装')
    const dialog = document.querySelector('[role=dialog]')!
    expect(dialog.textContent).toContain('已安装 1 个，共选择 3 个')
    expect(dialog.textContent).toContain('无法刷新')
    expect(dialog.querySelectorAll('li')).toHaveLength(3)
    expect(dialog.textContent).toContain('unknown：待核对')
    expect(dialog.textContent).toContain('last：未执行')
    expect(client.commitPublicPlugin).toHaveBeenCalledTimes(2)
  })

  it('lists every selected file as unexecuted if the initial batch revision cannot be read', async () => {
    const client = batchClient(['one', 'two'])
    await act(async () => root.render(<PublicPluginPanel client={client as unknown as LauncherClient} />))
    client.listPublicPlugins.mockRejectedValueOnce(new Error('unavailable'))
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="选择插件包"]')!.click())
    const dialog = document.querySelector('[role=dialog]')!
    expect(dialog.textContent).toContain('已安装 0 个，共选择 2 个')
    expect(dialog.textContent).toContain('one：未执行')
    expect(dialog.textContent).toContain('two：未执行')
    expect(client.preparePublicPlugin).not.toHaveBeenCalled()
  })

  it('cancels a late preview when the panel closes during preparation', async () => {
    const client = batchClient(['ready', 'late', 'last'])
    const prepare = client.preparePublicPlugin.getMockImplementation()!
    const pending = deferred<Awaited<ReturnType<typeof prepare>>>()
    client.preparePublicPlugin.mockImplementation(input => input.source.path === 'late' ? pending.promise : prepare(input))
    await chooseBatch(client)
    await act(async () => root.render(null))
    expect(client.cancelPublicPlugin).toHaveBeenCalledWith({ token: 'ready' })
    await act(async () => pending.resolve(await prepare({ source: { path: 'late' } })))
    expect(client.cancelPublicPlugin).toHaveBeenCalledWith({ token: 'late' })
    expect(client.preparePublicPlugin).toHaveBeenCalledTimes(2)
  })

  it('stops dispatching when the panel closes during a commit', async () => {
    const client = batchClient(['first', 'last'])
    const commit = deferred<string>()
    client.commitPublicPlugin.mockReturnValueOnce(commit.promise)
    await chooseBatch(client)
    const confirm = buttons('确认批量安装')[0]
    await act(async () => { confirm.click(); confirm.click() })
    await act(async () => root.render(null))
    expect(client.cancelPublicPlugin.mock.calls).toEqual([[{ token: 'last' }]])
    await act(async () => commit.resolve('43'))
    expect(client.commitPublicPlugin).toHaveBeenCalledTimes(1)
  })

  it('releases all 32 previews on cancellation and rejects 33 files before preparing any', async () => {
    const paths = Array.from({ length: 32 }, (_, i) => String(i))
    const client = batchClient(paths)
    await chooseBatch(client)
    await click('取消')
    expect(client.cancelPublicPlugin).toHaveBeenCalledTimes(32)
    paths.push('33')
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="选择插件包"]')!.click())
    expect(document.querySelector('[role=dialog]')?.textContent).toContain('32')
    expect(client.preparePublicPlugin).toHaveBeenCalledTimes(32)
    expect(client.commitPublicPlugin).not.toHaveBeenCalled()
  })
  it('holds the same dialog across commit, ignores repeated confirmation and restores focus on dismissal', async () => {
    const client = { ...clientFixture(), listPublicPlugins: vi.fn(async () => ({ revision: '2', hotkeyRevision: '0', items: [] })) }
    client.preparePublicPlugin.mockResolvedValue({ ...prepared, operation: 'replace' })
    const pending = deferred<void>()
    client.commitPublicPlugin.mockReturnValueOnce(pending.promise)
    await act(async () => root.render(<PublicPluginPanel client={client as unknown as LauncherClient} />))
    const origin = host.querySelector<HTMLButtonElement>('[aria-label="选择开发目录"]')!
    await act(async () => origin.click())
    const dialog = document.querySelector('[role=dialog]')!
    const confirm = buttons('确认替换')[0]
    await act(async () => { confirm.click(); confirm.click() })
    expect(client.commitPublicPlugin).toHaveBeenCalledOnce()
    expect(dialog.querySelector('[aria-busy=true]')).toBeTruthy()
    await act(async () => dialog.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true })))
    expect(client.cancelPublicPlugin).not.toHaveBeenCalled()
    expect(document.querySelector('[role=dialog]')).toBe(dialog)
    await act(async () => pending.resolve())
    expect(document.querySelector('[role=dialog]')).toBe(dialog)
    expect(dialog.textContent).toContain('插件已替换')
    expect(host.textContent).not.toContain('插件已替换')
    expect(document.activeElement).toBe(buttons('完成')[0])
    await click('完成')
    expect(document.activeElement).toBe(origin)
    expect(document.querySelector('[role=dialog]')).toBeNull()
  })
  it.each([false, true])('leaves service permissions for explicit detail consent on install/update (update=%s)', async (isUpdate) => {
    const client = { ...clientFixture(), listPublicPlugins: vi.fn(async () => ({ revision: '2', hotkeyRevision: '0', items: [] })) }
    client.preparePublicPlugin.mockResolvedValue({ ...prepared, isUpdate, operation: isUpdate ? 'replace' : 'install', previousVersion: isUpdate ? '0.9.0' : null, permissions: ['ui.panel', 'credentials.youdaoTranslation', 'credentials.baiduOcr', 'credentials.deepseek'] })
    await act(async () => root.render(<PublicPluginPanel client={client as unknown as LauncherClient} />))
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="选择开发目录"]')!.click())
    expect(document.querySelector('[role=dialog]')?.textContent).toContain('主程序密钥授权默认关闭')
    await click(isUpdate ? '确认替换' : '确认安装')
    expect(client.commitPublicPlugin).toHaveBeenCalledExactlyOnceWith({ input: { token: prepared.token, permissionGrants: ['ui.panel'] } })
  })
  it.each([false, true])('keeps safe failure after successful inventory reload (update=%s) and consumes confirmation', async (isUpdate) => {
    const client = {
      ...clientFixture(),
      listPublicPlugins: vi.fn(async () => ({ revision: '2', items: [] })),
    }
    client.preparePublicPlugin.mockResolvedValue({ ...prepared, isUpdate, operation: isUpdate ? 'replace' : 'install', previousVersion: isUpdate ? '0.9.0' : null })
    client.commitPublicPlugin.mockRejectedValueOnce({ code: 'runtimeNotReady', message: 'PRIVATE_SENTINEL' })
    await act(async () => root.render(<PublicPluginPanel client={client as unknown as LauncherClient} />))
    await act(async () => host.querySelector<HTMLButtonElement>('button[aria-label="选择开发目录"]')!.click())
    await click(isUpdate ? '确认替换' : '确认安装')
    expect(client.commitPublicPlugin).toHaveBeenCalledOnce()
    expect(client.listPublicPlugins).toHaveBeenCalledTimes(2)
    expect(document.querySelector('[role=dialog] button[aria-label="取消安装"]')).toBeNull()
    expect(document.querySelector('[role=dialog] [role=alert]')?.textContent).toContain('未能就绪')
    expect(host.textContent).not.toContain('未能就绪')
    await click('完成')
    expect(host.textContent).not.toContain('PRIVATE_SENTINEL')
    const select = host.querySelector<HTMLButtonElement>('button[aria-label="选择开发目录"]')!
    expect(select.disabled).toBe(false)
    await act(async () => select.click())
    expect(client.preparePublicPlugin).toHaveBeenCalledTimes(2)
    expect(document.querySelector('[role=dialog]')).not.toBeNull()
  })
})

describe('public plugin recovery', () => {
  it('does not automatically grant host credentials when refreshing a development plugin', async () => {
    const client = clientFixture()
    client.preparePublicPlugin.mockResolvedValue({ ...prepared, permissions: ['network.https', 'credentials.youdaoTranslation', 'credentials.baiduOcr', 'credentials.deepseek'] })
    await mount(client); await click('重新载入'); await click('确认重新载入')
    expect(client.commitPublicPlugin).toHaveBeenCalledExactlyOnceWith({ input: { token: prepared.token, permissionGrants: ['network.https'] } })
  })
  it('does not automatically grant host credentials when refreshing a development plugin', async () => {
    const client = clientFixture()
    client.preparePublicPlugin.mockResolvedValue({ ...prepared, permissions: ['network.https', 'credentials.youdaoTranslation', 'credentials.baiduOcr', 'credentials.deepseek'] })
    await mount(client); await click('重新载入'); await click('确认重新载入')
    expect(client.commitPublicPlugin).toHaveBeenCalledExactlyOnceWith({ input: { token: prepared.token, permissionGrants: ['network.https'] } })
  })
  it('binds refresh target and consumes confirmation after a failed one-use commit', async () => {
    const client=clientFixture(); client.commitPublicPlugin.mockRejectedValueOnce({ code: 'runtimeNotReady', message: 'PRIVATE_SENTINEL' }); const reload=await mount(client)
    await click('重新载入')
    expect(client.preparePublicPlugin).toHaveBeenCalledWith({ source: { kind: 'developmentDirectory', path: 'synthetic/package' }, refreshTarget: { pluginId: plugin.pluginId, expectedInventoryRevision: '2' } })
    expect(document.querySelector('[role=dialog]')?.textContent).toContain('当前版本：1.0.0目标版本：1.0.0')
    await click('确认重新载入')
    expect(client.commitPublicPlugin).toHaveBeenCalledOnce(); expect(reload).toHaveBeenCalledOnce()
    expect(document.querySelector('[role=dialog] button[aria-label="取消安装"]')).toBeNull(); expect(host.textContent).toContain('未能就绪'); expect(host.textContent).not.toContain('PRIVATE_SENTINEL')
  })
  it('distinguishes mutation success from inventory failure and blocks duplicate mutation', async () => {
    const client=clientFixture(); const commit=deferred<void>(); client.commitPublicPlugin.mockReturnValueOnce(commit.promise); const reload=vi.fn(async () => { throw new Error('inventory') }); await mount(client,reload)
    await click('重新载入'); const confirm=buttons('确认重新载入')[0]!
    await act(async () => { confirm.click(); confirm.click() }); expect(client.commitPublicPlugin).toHaveBeenCalledOnce()
    await act(async () => commit.resolve())
    expect(host.textContent).toContain('操作已完成。无法刷新'); expect(document.querySelector('[role=dialog] button[aria-label="取消安装"]')).toBeNull()
  })
  it('copies the displayed snapshot exactly without refetching', async () => {
    const client=clientFixture(); await mount(client); await click('查看诊断')
    expect(host.querySelector<HTMLTextAreaElement>('textarea')?.value).toBe(JSON.stringify(report,null,2))
    await click('复制此诊断'); expect(client.getPublicPluginDiagnostics).toHaveBeenCalledOnce(); expect(client.copyPublicPluginDiagnostics).toHaveBeenCalledWith({ report }); expect(host.textContent).toContain('状态未确认')
  })
  it.each([true, false])('deletes only after confirmation with retainData=%s', async (retainData) => {
    const client = { ...clientFixture(), uninstallPublicPlugin: vi.fn(async () => {}) }
    const removed = vi.fn(), reload = vi.fn(async () => {})
    await act(async () => root.render(<PublicPluginRecovery client={client as unknown as LauncherClient} plugin={plugin} inventoryRevision="2" reload={reload} onRemoved={removed} />))
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="删除插件"]')!.click())
    expect(client.uninstallPublicPlugin).not.toHaveBeenCalled()
    expect(document.querySelector<HTMLInputElement>('[role="dialog"] input[type="checkbox"]')!.checked).toBe(true)
    await act(async () => [...document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button')].find(b => b.textContent === '取 消' || b.textContent === '取消')!.click())
    expect(client.uninstallPublicPlugin).not.toHaveBeenCalled()
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="删除插件"]')!.click())
    if (!retainData) await act(async () => document.querySelector<HTMLInputElement>('[role="dialog"] input[type="checkbox"]')!.click())
    await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="确认删除插件"]')!.click())
    expect(client.uninstallPublicPlugin).toHaveBeenCalledWith({ pluginId: plugin.pluginId, retainData })
    expect(removed).toHaveBeenCalledOnce()
  })
  it('keeps safe deletion failure feedback visible inside the confirmation', async () => {
    const client = { ...clientFixture(), uninstallPublicPlugin: vi.fn(async () => { throw new Error('PRIVATE_SENTINEL') }) }
    const removed = vi.fn()
    await act(async () => root.render(<PublicPluginRecovery client={client as unknown as LauncherClient} plugin={plugin} inventoryRevision="2" reload={async () => {}} onRemoved={removed} />))
    await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="删除插件"]')!.click())
    await act(async () => document.querySelector<HTMLInputElement>('[role="dialog"] input[type="checkbox"]')!.click())
    await act(async () => document.querySelector<HTMLButtonElement>('[aria-label="确认删除插件"]')!.click())
    const dialog = document.querySelector('[role="dialog"]')!
    expect(dialog.querySelector('[role="alert"]')?.textContent).toContain('无法删除插件')
    expect(dialog.textContent).not.toContain('PRIVATE_SENTINEL')
    expect(dialog.querySelector<HTMLInputElement>('input[type="checkbox"]')!.checked).toBe(false)
    expect(client.uninstallPublicPlugin).toHaveBeenCalledOnce()
    expect(removed).not.toHaveBeenCalled()
  })
  it('rejects old detail completions and cancels an orphaned prepared token', async () => {
    const client=clientFixture(); const diagnosis=deferred<PublicPluginDiagnosticReport>(); client.getPublicPluginDiagnostics.mockReturnValueOnce(diagnosis.promise); await mount(client); await click('查看诊断')
    await mount(client,undefined,{...plugin,pluginId:'com.example.other'})
    await act(async () => diagnosis.resolve(report)); expect(host.querySelector('textarea')).toBeNull()
    const preparation=deferred<PublicPluginPrepareSummary>(); client.preparePublicPlugin.mockReturnValueOnce(preparation.promise)
    await click('重新载入'); await mount(client,undefined,plugin)
    await act(async () => preparation.resolve(prepared)); expect(client.cancelPublicPlugin).toHaveBeenCalledWith({token:'one-use'}); expect(document.querySelector('[role=dialog] button[aria-label="取消安装"]')).toBeNull()
  })
  it('offers explicit re-enable only for disabled plugins', async () => {
    const client=clientFixture(); await mount(client); expect(buttons('重新启用')).toHaveLength(0)
    await mount(client,undefined,{...plugin,enabled:false,fault:'runtimeUnavailable'}); await click('重新启用'); expect(client.setPublicPluginEnabled).toHaveBeenCalledWith({pluginId:plugin.pluginId,enabled:true})
  })
})
