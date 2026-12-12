import { expect, it, vi } from 'vitest'
import { createMacPluginManagementClient, parseMacPluginSnapshot, parseMacPluginPreview, parseMacBuiltinRows } from './macos-plugin-management-client'
import { parseHostCapabilities, previewCapabilities, settingsTabAvailable, resultAvailable } from './host-capabilities'
const plugin = { pluginId: 'com.test.plugin', name: 'Test', description: null, version: '1.0.0', enabled: false, commands: [{ id: 'default', name: 'test', defaultName: 'test', nameOverride: null, favorite: false }], permissions: [{ permission: 'clipboard.write', granted: false }], settings: [{ type: 'text', key: 'greeting', label: 'Text', default: 'Hello' }], values: { greeting: '你好' } }
const snapshot = { revision: '9007199254740993', plugins: [plugin] }
it('keeps management independent from execution and privilege settings', () => {
  const host = { ...previewCapabilities, platform: 'macos' as const, plugins: false, pluginManagement: true }
  expect(settingsTabAvailable(host, 'plugins')).toBe(true)
  expect(settingsTabAvailable(host, 'permissions')).toBe(false)
  expect(resultAvailable(host, { kind: 'windowActivation' } as never, {} as never)).toBe(false)
  expect(parseHostCapabilities({ ...host, pluginManagement: 'yes' })).toBeNull()
  expect(parseHostCapabilities(previewCapabilities)).not.toBeNull()
})

it.each(['macPluginPanels', 'macPluginWindows'] as const)('requires an explicit Mac host declaration for %s', (capability) => {
  const host = { ...previewCapabilities, platform: 'macos' as const, plugins: false, pluginManagement: true }
  expect(parseHostCapabilities(host)).not.toBeNull()
  expect(parseHostCapabilities({ ...host, [capability]: true })).not.toBeNull()
  for (const invalid of [
    { ...host, [capability]: 'true' },
    { ...host, [capability]: true, platform: 'windows' },
    { ...host, [capability]: true, plugins: true },
    { ...host, [capability]: true, pluginManagement: false },
  ]) expect(parseHostCapabilities(invalid)).toBeNull()
})
it('validates bounded management replies without coercing revisions or exposing secrets', () => {
  expect(parseMacPluginSnapshot(snapshot)).toEqual(snapshot)
  for (const bad of [ { ...snapshot, revision: 1 }, { ...snapshot, revision: '18446744073709551616' }, { ...snapshot, plugins: [plugin, plugin] }, { ...snapshot, extra: true }, { ...snapshot, plugins: [{ ...plugin, values: { secret: 'hidden' } }] }, { ...snapshot, plugins: [{ ...plugin, settings: [{ type: 'secret', key: 'token', label: 'Token' }], values: {} }] } ]) expect(parseMacPluginSnapshot(bad)).toBeNull()
  expect(parseMacPluginPreview({ token: 'opaque', expectedRevision: snapshot.revision, plugin, requiredPermissions: ['clipboard.write'] })).not.toBeNull()
  expect(parseMacPluginPreview({ token: 'opaque', expectedRevision: '1', plugin, requiredPermissions: ['network.https'] })).toBeNull()
})
it('serializes mutations and new page reads even after a failed write, never sends a file path', async () => {
  let reject!: (e: unknown) => void
  const write = new Promise<unknown>((_, fail) => { reject = fail })
  const invoke = vi.fn(async (command: string) => command === 'set_macos_plugin_enabled' ? write : snapshot)
  const client = createMacPluginManagementClient(invoke)
  const mutation = client.enabled({ pluginId: plugin.pluginId, enabled: true, expectedRevision: snapshot.revision })
  const read = client.list()
  await Promise.resolve()
  expect(invoke).toHaveBeenCalledTimes(1)
  reject('pluginManagementCommitUncertain')
  await expect(mutation).rejects.toBe('pluginManagementCommitUncertain')
  expect(await read).toEqual(snapshot)
  expect(invoke.mock.calls.map(c => c[0])).toEqual(['set_macos_plugin_enabled', 'list_macos_plugins'])
  const chooser = vi.fn(async () => null)
  await createMacPluginManagementClient(chooser).prepare({ kind: 'archive', expectedRevision: '1' })
  expect(chooser).toHaveBeenCalledWith('prepare_macos_plugin_install', { input: { kind: 'archive', expectedRevision: '1' } })
})

it('rejects mismatched command names and untyped favorites, and sends stable ID preference transactions', async () => {
  for (const c of [
    { ...plugin.commands[0], name: 'different' },
    { ...plugin.commands[0], favorite: 'yes' },
    { ...plugin.commands[0], nameOverride: 7 },
  ]) expect(parseMacPluginSnapshot({ ...snapshot, plugins: [{ ...plugin, commands: [c] }] })).toBeNull()
  const invoke = vi.fn(async () => snapshot)
  const input = { pluginId: plugin.pluginId, commandId: 'default', nameOverride: 'renamed', favorite: true, expectedRevision: snapshot.revision }
  expect(await createMacPluginManagementClient(invoke).command(input)).toEqual(snapshot)
  expect(invoke).toHaveBeenCalledWith('save_macos_plugin_command', { input })
})

const builtins = [
  { feature: 'webSearch', name: '网页搜索', command: '/web-search', enabled: true },
  { feature: 'quicklinks', name: '快速链接', command: '/quicklinks', enabled: false },
  { feature: 'kill', name: '终止进程', command: '/kill', enabled: true },
]
it('requires the three fixed Mac builtin rows and accepts screenshot where supported', () => {
  expect(parseMacBuiltinRows(builtins)).toEqual(builtins)
  const withScreenshot = [...builtins, { feature: 'screenshot', name: '区域截图', command: '/screenshot', enabled: true }]
  expect(parseMacBuiltinRows(withScreenshot)).toEqual(withScreenshot)
  for (const invalid of [[], builtins.slice(0, 2), [builtins[0], builtins[0], builtins[2]], [...builtins, builtins[0]],
    [{ ...builtins[0], enabled: 'yes' }, ...builtins.slice(1)], [{ ...builtins[0], feature: 'screenshot' }, ...builtins.slice(1)],
    [{ ...builtins[0], command: '/injected' }, ...builtins.slice(1)], [{ ...builtins[0], path: '/tmp' }, ...builtins.slice(1)],
  ]) expect(parseMacBuiltinRows(invalid)).toBeNull()
})
it('queues builtin reads behind in-flight writes across page lifetimes', async () => {
  let finish!: (value: unknown) => void
  const pending = new Promise(resolve => { finish = resolve })
  const invoke = vi.fn(async (name: string) => name === 'set_macos_builtin_enabled' ? pending : builtins)
  const client = createMacPluginManagementClient(invoke)
  const write = client.builtinEnabled!({ feature: 'webSearch', enabled: false })
  const read = client.listBuiltins!()
  await Promise.resolve(); expect(invoke).toHaveBeenCalledTimes(1)
  finish(builtins); await write; expect(await read).toEqual(builtins)
  expect(invoke.mock.calls.map(c => c[0])).toEqual(['set_macos_builtin_enabled', 'list_macos_builtin_features'])
})

it('accepts secret labels alone and requires a boolean presence reply', async () => {
  const field = { key: 'token', label: 'Token' }
  const secretRow = { ...plugin, secretFields: [field] }
  expect(parseMacPluginSnapshot({ ...snapshot, plugins: [secretRow] })).not.toBeNull()
  for (const row of [
    { ...secretRow, secretFields: [{ ...field, value: 'plaintext' }] },
    { ...secretRow, secretFields: [{ ...field, key: 'greeting' }] },
    { ...secretRow, values: { token: 'plaintext' } },
  ]) expect(parseMacPluginSnapshot({ ...snapshot, plugins: [row] })).toBeNull()
  const invoke = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce('false')
  const client = createMacPluginManagementClient(invoke)
  const input = { pluginId: plugin.pluginId, key: 'token', expectedRevision: snapshot.revision }
  expect(await client.secretStatus!(input)).toBe(false)
  expect(invoke).toHaveBeenCalledWith('get_macos_plugin_secret_status', { input })
  await expect(client.secretStatus!(input)).rejects.toBe('pluginSecretStatusUnavailable')
})

it('only accepts a cleanup receipt with disabled configuration and no remaining grants', () => {
  const pending = { ...plugin, cleanupPending: true }
  expect(parseMacPluginSnapshot({ ...snapshot, plugins: [pending] })).not.toBeNull()
  for (const p of [
    { ...pending, cleanupPending: 'true' }, { ...pending, enabled: true },
    { ...pending, permissions: [{ permission: 'clipboard.write', granted: true }] },
  ]) expect(parseMacPluginSnapshot({ ...snapshot, plugins: [p] })).toBeNull()
})

it('requires an exact nonempty network host scope for candidate package consent', () => {
  const p = { ...plugin, permissions: [{ permission: 'network.https', granted: false }], httpsHosts: ['api.example.com'] }
  const preview = { token: 'review', expectedRevision: '1', plugin: p, requiredPermissions: ['network.https'] }
  expect(parseMacPluginPreview(preview)?.plugin.httpsHosts).toEqual(['api.example.com'])
  for (const httpsHosts of [undefined, [], ['api.example.com', 'api.example.com'], ['https://api.example.com'], ['*.example.com']]) {
    expect(parseMacPluginPreview({ ...preview, plugin: { ...p, httpsHosts } })).toBeNull()
  }
  expect(parseMacPluginPreview({ ...preview, requiredPermissions: ['network.https', 'network.https'] })).toBeNull()
})
it('round-trips the signed read-only history consent without granting copy or paste', () => {
  const permissions = [
    { permission: 'ui.panel', granted: false },
    { permission: 'clipboard.history.read', granted: false },
  ]
  const history = { ...plugin, permissions }
  const requiredPermissions = permissions.map(p => p.permission)
  expect(parseMacPluginPreview({ token: 'history', expectedRevision: '1', plugin: history, requiredPermissions })?.requiredPermissions).toEqual(requiredPermissions)
  const copy = { permission: 'clipboard.history.copy', granted: false }
  expect(parseMacPluginPreview({ token: 'upgrade', expectedRevision: '2', plugin: { ...history, permissions: [...permissions, copy] }, requiredPermissions: [copy.permission] })?.requiredPermissions).toEqual([copy.permission])
  expect(parseMacPluginSnapshot({ revision: '1', plugins: [history] })?.plugins[0].permissions).toEqual(permissions)
})

it('validates folder receipts and rejects sensitive or out-of-order replies', async () => {
  const invoke = vi.fn()
  const folder = createMacPluginManagementClient(invoke).historyFolder!
  const input = {pluginId:'com.test.history',expectedRevision:'7'}
  const receipt='a'.repeat(32)
  invoke.mockResolvedValueOnce({kind:'selected',receipt})
  await expect(folder({...input,effect:{action:'choose'}})).resolves.toEqual({kind:'selected',receipt})
  expect(invoke).toHaveBeenCalledWith('manage_macos_history_folder',{input:{...input,effect:{action:'choose'}}})
  for(const reply of [{kind:'active',path:'/example'},{kind:'selected',receipt},{kind:'cancelled'}]) {
    invoke.mockResolvedValueOnce(reply)
    await expect(folder({...input,effect:{action:'status'}})).rejects.toBe('pluginManagementUnavailable')
  }
})

it('accepts independent routed paste consent and the four-permission history Panel', () => {
  const permissions = ['ui.panel','clipboard.history.read','clipboard.history.copy','clipboard.history.paste']
    .map(permission => ({permission,granted:false}))
  const full = {...plugin,permissions}
  expect(parseMacPluginSnapshot({...snapshot,plugins:[full]})?.plugins[0].permissions).toEqual(permissions)
  expect(parseMacPluginPreview({token:'t',expectedRevision:'2',plugin:full,requiredPermissions:['clipboard.history.paste']})?.requiredPermissions).toEqual(['clipboard.history.paste'])
  expect(parseMacPluginSnapshot({...snapshot,plugins:[{...full,permissions:permissions.slice(2)}]})).toBeNull()
  expect(parseMacPluginSnapshot({...snapshot,plugins:[{...full,permissions:[...permissions.slice(0,3),{permission:'url.open',granted:true}]}]})).toBeNull()
})

it('requires clipboard.write for main-result paste and previews its separate upgrade consent', () => {
  const permissions = ['clipboard.write','url.open','clipboard.paste'].map(permission => ({permission, granted:false}))
  const candidate = {...plugin, permissions}
  const preview = {token:'result-paste',expectedRevision:'2',plugin:candidate,requiredPermissions:['clipboard.paste']}
  expect(parseMacPluginPreview(preview)?.requiredPermissions).toEqual(['clipboard.paste'])
  expect(parseMacPluginPreview({...preview,plugin:{...candidate,permissions:permissions.slice(1)}})).toBeNull()
  expect(parseMacPluginPreview({...preview,plugin:{...candidate,permissions:[permissions[0],permissions[2],{permission:'ui.panel',granted:false}]}})).toBeNull()
})

it('accepts exactly the signed file Window permission pair in either order', () => {
  const window = {...plugin, permissions:['files.openText','ui.window'].map(permission => ({permission,granted:false}))}
  const preview = {token:'window',expectedRevision:'7',plugin:window,requiredPermissions:['ui.window','files.openText']}
  expect(parseMacPluginPreview(preview)?.requiredPermissions).toEqual(preview.requiredPermissions)
  expect(parseMacPluginPreview({...preview,plugin:{...window,permissions:window.permissions.slice(0,1)}})).toBeNull()
  expect(parseMacPluginPreview({...preview,plugin:{...window,permissions:[...window.permissions,{permission:'network.https',granted:false}]}})).toBeNull()
})

it.each([{permissions: ['notifications.publish']}, {permissions: ['ui.panel']}, {permissions: ['ui.window']}, {permissions: ['ui.window', 'notifications.publish']}, {permissions: ['ui.window', 'timer.control', 'notifications.publish']}])('accepts the basic Mac surface permission set %j', ({permissions}) => {
  const candidate = { ...plugin, permissions: permissions.map(permission => ({ permission, granted: false })) }
  expect(parseMacPluginPreview({ token: 'surface', expectedRevision: '7', plugin: candidate, requiredPermissions: permissions })?.plugin.permissions).toEqual(candidate.permissions)
  expect(parseMacPluginSnapshot({ revision: '7', plugins: [candidate] })?.plugins).toHaveLength(1)
})

it.each([{permissions: ['ui.window', 'timer.control']}, {permissions: ['notifications.publish', 'timer.control']}, {permissions: ['ui.window', 'ui.panel']}, {permissions: ['ui.window', 'clipboard.write']}, {permissions: ['ui.window', 'notifications.publish', 'files.openText']}])('rejects unsupported Mac surface permission combinations %j', ({permissions}) => {
  const candidate = { ...plugin, permissions: permissions.map(permission => ({ permission, granted: false })) }
  expect(parseMacPluginSnapshot({ revision: '7', plugins: [candidate] })).toBeNull()
})

it('accepts the persisted disabled runtime fault only in installed rows', () => {
  const fault = { ...plugin, enabled: false, fault: 'runtimeUnavailable' }
  expect(parseMacPluginSnapshot({ ...snapshot, plugins: [fault] })?.plugins[0].fault).toBe(fault.fault)
  for (const invalid of [{...fault, enabled:true}, {...fault, fault:'unknown'}]) {
    expect(parseMacPluginSnapshot({...snapshot, plugins:[invalid]})).toBeNull()
  }
  expect(parseMacPluginPreview({token:'opaque', expectedRevision:'1', plugin:fault, requiredPermissions:[]})).toBeNull()
})

it.each([
  ['com.uipilot.ocr','aip.baidubce.com',['ui.panel','clipboard.write','credentials.baiduOcr','network.https']],
  ['com.uipilot.translate','openapi.youdao.com',['ui.panel','clipboard.write','credentials.baiduOcr','network.https','speech.speak','selection.read','credentials.youdaoTranslation','credentials.deepseek']],
] as const)('parses the installed provider %s with its exact scope', (pluginId,host,names) => {
  const row = {...plugin,pluginId,httpsHosts:[host],permissions:names.map(permission=>({permission,granted:!permission.startsWith('credentials.')}))}
  const parse = (patch: object) => parseMacPluginSnapshot({...snapshot,plugins:[{...row,...patch}]})
  expect(parse({})?.plugins[0].permissions).toEqual(row.permissions)
  expect(parse({httpsHosts:[host,'unexpected.example']})).toBeNull()
  expect(parse({pluginId:'com.test.other'})).toBeNull()
  expect(parse({permissions:row.permissions.filter(p=>p.permission !== 'ui.panel')})).toBeNull()
})

it('lists a network Window with its approved hosts, excluding unrelated Window privileges', () => {
  const permissions=['ui.window','network.https'].map(permission => ({permission,granted:false}))
  const candidate={...plugin,permissions,httpsHosts:['api.example.com']}
  const preview={token:'scoped',expectedRevision:'1',plugin:candidate,requiredPermissions:['network.https']}
  expect(parseMacPluginPreview(preview)?.plugin.httpsHosts).toEqual(candidate.httpsHosts)
  expect(parseMacPluginPreview({...preview,plugin:{...candidate,
    permissions:[...permissions,{permission:'notifications.publish',granted:false}]}})).toBeNull()
})

it('shows the installed OCR MainResult in import and inventory with its approved service', () => {
  const candidate = {...plugin, availableOutput: 'mainResult', httpsHosts: ['aip.baidubce.com'],
    permissions: ['clipboard.write','credentials.baiduOcr','network.https'].map(permission => ({permission,granted:false}))}
  const parse = (patch: object) => parseMacPluginSnapshot({...snapshot,plugins:[{...candidate,...patch}]})
  expect(parse({})?.plugins[0].availableOutput).toBe('mainResult')
  expect(parseMacPluginPreview({token:'ocr',expectedRevision:'1',plugin:candidate,requiredPermissions:[]})?.plugin.permissions).toEqual(candidate.permissions)
  expect(parse({availableOutput:null})?.plugins[0].availableOutput).toBeNull()
  expect(parse({availableOutput:'window'})).toBeNull()
  expect(parse({httpsHosts:['unlisted.example']})).toBeNull()
})

it('accepts an explicit Mac update capability only for the managed Mac inventory', () => {
  const mac = { ...previewCapabilities, platform: 'macos', plugins: false, pluginManagement: true }
  expect(parseHostCapabilities({ ...mac, officialUpdates: true })?.officialUpdates).toBe(true)
  expect(parseHostCapabilities({ ...previewCapabilities, officialUpdates: true })?.officialUpdates).toBe(true)
  expect(parseHostCapabilities(mac)?.officialUpdates).toBeUndefined()
  for (const input of [{ ...mac, officialUpdates: 'true' }, { ...mac, officialUpdates: true, pluginManagement: false },
    { ...mac, officialUpdates: true, plugins: true }]) expect(parseHostCapabilities(input)).toBeNull()
})

it('uses the Mac preview contract for official updates and cancels malformed or substituted previews', async () => {
  const input = { pluginId: plugin.pluginId, candidateId: 'candidate', expectedInventoryRevision: snapshot.revision, switchSource: true }
  const preview = { token: 'receipt', expectedRevision: snapshot.revision, plugin, requiredPermissions: ['clipboard.write'] }
  const invoke = vi.fn().mockResolvedValue(undefined).mockResolvedValueOnce(preview)
  const client = createMacPluginManagementClient(invoke)
  expect(await client.prepareOfficialUpdate!(input)).toEqual(preview)
  expect(invoke).toHaveBeenCalledWith('prepare_official_plugin_update', { input })
  for (const invalid of [{ ...preview, expectedRevision: '1' }, { ...preview, plugin: { ...plugin, pluginId: 'other' } },
    { ...preview, requiredPermissions: ['network.https'] }]) {
    invoke.mockResolvedValueOnce(invalid)
    await expect(client.prepareOfficialUpdate!(input)).rejects.toBe('pluginManagementStale')
    expect(invoke).toHaveBeenLastCalledWith('cancel_macos_plugin_install', { input: { token: preview.token } })
  }
})
