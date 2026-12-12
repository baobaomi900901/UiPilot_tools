import { installedMacPluginIcon } from './plugin-icon-url'
import { parsePublicPluginDiagnostics, parseNetworkCredentials, parsePublicSettingView, parseU64Decimal } from './protocol'
import type { OfficialPluginUpdateInput, PublicPluginDiagnosticReport, PluginNetworkCredential, PublicSettingDefinition } from './protocol'

export type MacPluginPermission = 'process.list' | 'process.terminate' | 'selection.read' | 'speech.speak' | 'credentials.baiduOcr' | 'credentials.deepseek' | 'ui.window' | 'timer.control' | 'notifications.publish' | 'files.openText' | 'clipboard.paste' | 'clipboard.history.paste' | 'clipboard.history.copy' | 'ui.panel' | 'clipboard.history.read' | 'url.open' | 'clipboard.write' | 'network.https' | 'credentials.youdaoTranslation'
export function macProviderPermissions(id: unknown, names: readonly string[]): boolean {
  const base = ['ui.panel', 'clipboard.write', 'network.https', 'credentials.baiduOcr']
  const expected = id === 'com.uipilot.ocr' ? base : id === 'com.uipilot.translate'
    ? [...base, 'selection.read', 'speech.speak', 'credentials.deepseek', 'credentials.youdaoTranslation'] : []
  return expected.length > 0 && expected.length === names.length && expected.every(name => names.includes(name))
}
export function isMacPluginPermission(v: unknown): v is MacPluginPermission { return v === 'process.list' || v === 'process.terminate' || v === 'selection.read' || v === 'speech.speak' || v === 'credentials.baiduOcr' || v === 'credentials.deepseek' || v === 'ui.window' || v === 'timer.control' || v === 'notifications.publish' || v === 'files.openText' || v === 'clipboard.paste' || v === 'clipboard.history.paste' || v === 'clipboard.history.copy' || v === 'ui.panel' || v === 'clipboard.history.read' || v === 'url.open' || v === 'clipboard.write' || v === 'network.https' || v === 'credentials.youdaoTranslation' }
export type OrdinarySetting = Exclude<PublicSettingDefinition, { type: 'secret' }>
export type SettingValues = Readonly<Record<string, string | number | boolean>>
export interface MacPluginRow {
  availableOutput?: 'mainResult' | 'panel' | 'window' | null
  iconUrl?: string
  fault?: 'runtimeUnavailable'
  cleanupPending?: true
  pluginId: string; name: string; description: string | null; version: string; enabled: boolean
  commands: readonly { hotkeyActive?: boolean; hotkey?: string; id: string; name: string; defaultName: string; nameOverride: string | null; favorite: boolean }[]
  permissions: readonly { permission: MacPluginPermission; granted: boolean }[]
  networkCredentials?: readonly PluginNetworkCredential[]
  httpsHosts?: readonly string[]
  secretFields?: readonly { key: string; label: string }[]
  settings: readonly OrdinarySetting[]; values: SettingValues
}
export interface MacPluginSnapshot { revision: string; plugins: readonly MacPluginRow[] }
export interface MacPluginPreview { token: string; expectedRevision: string; plugin: MacPluginRow; requiredPermissions: readonly MacPluginPermission[] }
export interface MacPluginBatch { previews: MacPluginPreview[]; rejected: { file: string; reason: string }[] }
export type MacBuiltinFeature = 'webSearch' | 'quicklinks' | 'screenshot' | 'kill' | 'ocr' | 'translate'
export interface MacBuiltinRow { feature: MacBuiltinFeature; name: string; command: string; enabled: boolean }
export type FolderEffect = {action:'status'|'choose'|'revoke'} | {action:'confirm'|'discard';receipt:string}
export type FolderReply = {kind:'active'|'inactive'|'unavailable'|'cancelled'} | {kind:'selected';receipt:string}
export interface MacPluginManagementClient {
  historyFolder?(input:{pluginId:string;expectedRevision:string;effect:FolderEffect}):Promise<FolderReply>
  diagnose?(pluginId: string): Promise<PublicPluginDiagnosticReport>
  copyDiagnostic?(report: PublicPluginDiagnosticReport): Promise<void>
  listBuiltins?(): Promise<readonly MacBuiltinRow[]>
  builtinEnabled?(input: { feature: MacBuiltinFeature; enabled: boolean }): Promise<readonly MacBuiltinRow[]>

  changeSecret?(input: { pluginId: string; key: string; expectedRevision: string; change: { operation: 'set'; value: string } | { operation: 'clear' } }): Promise<MacPluginSnapshot>
  secretStatus?(input: { pluginId: string; key: string; expectedRevision: string }): Promise<boolean>
  list(): Promise<MacPluginSnapshot>
  prepareOfficialUpdate?(input: OfficialPluginUpdateInput): Promise<MacPluginPreview>
  prepare(input: { kind: 'archive' | 'directory'; expectedRevision: string; refreshTarget?: string }): Promise<MacPluginPreview | MacPluginBatch | null>
  commit(input: { token: string; expectedRevision: string; approvedPermissions: readonly MacPluginPermission[] }): Promise<MacPluginSnapshot>
  cancel(input: { token: string }): Promise<void>
  enabled(input: { pluginId: string; enabled: boolean; expectedRevision: string }): Promise<MacPluginSnapshot>
  permission(input: { pluginId: string; permission: MacPluginPermission; granted: boolean; expectedRevision: string }): Promise<MacPluginSnapshot>
  settings(input: { pluginId: string; updates: SettingValues; expectedRevision: string }): Promise<MacPluginSnapshot>
  command(input: { shortcut?: {hotkey:string|null}; pluginId: string; commandId: string; nameOverride: string | null; favorite: boolean; expectedRevision: string }): Promise<MacPluginSnapshot>
  purge?(input: { pluginId: string; expectedRevision: string }): Promise<MacPluginSnapshot>
  remove(input: { pluginId: string; expectedRevision: string }): Promise<MacPluginSnapshot>
}
function record(v: unknown): v is Record<string, unknown> { return typeof v === 'object' && v !== null && !Array.isArray(v) }
function exact(v: Record<string, unknown>, keys: readonly string[]) { return Object.keys(v).length === keys.length && keys.every(k => Object.prototype.hasOwnProperty.call(v, k)) }
function text(v: unknown): v is string { return typeof v === 'string' && v.length > 0 && v.length <= 4096 }
function row(v: unknown, previewToken?: string): MacPluginRow | null {
  if (!record(v) || !exact(v, ['pluginId', ...('availableOutput' in v ? ['availableOutput'] : []), ...('fault' in v ? ['fault'] : []), ...('iconUrl' in v ? ['iconUrl'] : []), 'name', 'description', 'version', 'enabled', 'commands', 'permissions', 'settings', 'values', ...(Object.prototype.hasOwnProperty.call(v, 'networkCredentials') ? ['networkCredentials'] : []), ...(Object.prototype.hasOwnProperty.call(v, 'httpsHosts') ? ['httpsHosts'] : []), ...(Object.prototype.hasOwnProperty.call(v, 'secretFields') ? ['secretFields'] : []), ...(Object.prototype.hasOwnProperty.call(v, 'cleanupPending') ? ['cleanupPending'] : [])]) ||
      !text(v.pluginId) || !text(v.name) || !text(v.version) || !(v.description === null || typeof v.description === 'string') || typeof v.enabled !== 'boolean' ||
      !Array.isArray(v.commands) || v.commands.length < 1 || v.commands.length > 16 || !Array.isArray(v.permissions) || v.permissions.length > 8 ||
      !Array.isArray(v.settings) || v.settings.length > 128 || !record(v.values)) return null
  if ('availableOutput' in v && !(v.availableOutput === null || v.availableOutput === 'mainResult' ||
      v.availableOutput === 'panel' || v.availableOutput === 'window')) return null
  if ('fault' in v && (v.fault !== 'runtimeUnavailable' || v.enabled || previewToken !== undefined)) return null
  if (Object.prototype.hasOwnProperty.call(v, 'cleanupPending') && (v.cleanupPending !== true || v.enabled)) return null
  if ('iconUrl' in v) {
    if (previewToken === undefined) {
      if (!installedMacPluginIcon(v.iconUrl, v.pluginId)) return null
    } else if (!/^[a-f0-9]{64}$/.test(previewToken) ||
        v.iconUrl !== `uipilot-public-plugin://localhost/__uipilot_icon/prepared/public-prepare-${previewToken.slice(0, 16)}-${previewToken.slice(16, 32)}/icon.png`) return null
  }
  const commands = new Set<string>()
  for (const c of v.commands) {
    if (!record(c) || !exact(c, ['id', 'name', 'defaultName', 'nameOverride', 'favorite', ...(Object.prototype.hasOwnProperty.call(c,'hotkey') ? ['hotkey'] : []), ...('hotkeyActive' in c ? ['hotkeyActive'] : [])]) || ('hotkeyActive' in c && (typeof c.hotkeyActive !== 'boolean' || typeof c.hotkey !== 'string' || !v.enabled)) || (Object.prototype.hasOwnProperty.call(c,'hotkey') && (typeof c.hotkey !== 'string' || c.hotkey.length>96 || !c.hotkey.length)) || !text(c.id) || !text(c.name) || !text(c.defaultName) || !(c.nameOverride === null || text(c.nameOverride)) || c.name !== (c.nameOverride ?? c.defaultName) || typeof c.favorite !== 'boolean' || commands.has(c.id)) return null
    commands.add(c.id)
  }
  for (const p of v.permissions) if (!record(p) || !exact(p, ['permission', 'granted']) || !isMacPluginPermission(p.permission) || typeof p.granted !== 'boolean' || (v.cleanupPending && p.granted)) return null
  if (new Set(v.permissions.map(p => p.permission)).size !== v.permissions.length) return null
  const names = v.permissions.map(p => p.permission as MacPluginPermission)
  if (names.some(p => p === 'process.list' || p === 'process.terminate') &&
      (!names.includes('process.list') || names.some(p => p !== 'process.list' && p !== 'process.terminate' && p !== 'clipboard.write'))) return null
  if (names.includes('timer.control') && !(names.includes('notifications.publish') && names.includes('ui.window'))) return null
  if ((names.includes('files.openText') || (names.includes('notifications.publish') && names.length !== 1)) && !names.includes('ui.window')) return null
  if (names.includes('ui.window')) {
    const scopes = [
      ['ui.window', 'network.https'],
      ['ui.window', 'files.openText'],
      ['ui.window', 'notifications.publish', 'timer.control'],
    ]
    if (!scopes.some(scope => names.every(name => scope.includes(name)))) return null
  }
  if (v.permissions.some(p => p.permission === 'clipboard.history.paste') &&
      !['ui.panel','clipboard.history.read'].every(required => (v.permissions as {permission:string}[]).some(p => p.permission === required))) return null
  const provider = macProviderPermissions(v.pluginId, names)
  const ocrResult = (v.availableOutput === 'mainResult' || v.availableOutput === null) &&
    names.includes('credentials.baiduOcr') && names.includes('network.https') &&
    names.every(name => ['credentials.baiduOcr', 'network.https', 'clipboard.write'].includes(name)) &&
    Array.isArray(v.httpsHosts) && v.httpsHosts.length === 1 && v.httpsHosts[0] === 'aip.baidubce.com' &&
    v.networkCredentials === undefined
  if (!provider && !ocrResult && (names.includes('selection.read') || names.includes('credentials.baiduOcr') || names.includes('credentials.deepseek'))) return null
  if (!provider && v.permissions.length > 4) return null
  if (provider && (!Array.isArray(v.httpsHosts) || v.httpsHosts.length !== 1 || v.httpsHosts[0] !== (v.pluginId === 'com.uipilot.ocr' ? 'aip.baidubce.com' : 'openapi.youdao.com') || v.networkCredentials !== undefined)) return null
  if (!provider && v.permissions.length === 4 && !['ui.panel','clipboard.history.read','clipboard.history.copy','clipboard.history.paste'].every(key => (v.permissions as {permission:string}[]).some(p => p.permission === key))) return null
  if (v.permissions.some(p => p.permission === 'clipboard.paste') &&
      (!v.permissions.some(p => p.permission === 'clipboard.write') ||
       v.permissions.some(p => !['clipboard.write','url.open','clipboard.paste'].includes(p.permission)))) return null
  const hasNetwork = v.permissions.some(p => p.permission === 'network.https')
  if (hasNetwork !== Object.prototype.hasOwnProperty.call(v, 'httpsHosts')) return null
  if (hasNetwork && (!Array.isArray(v.httpsHosts) || !v.httpsHosts.length || v.httpsHosts.length > 8 ||
    new Set(v.httpsHosts).size !== v.httpsHosts.length || v.httpsHosts.some(host => typeof host !== 'string' ||
      host.length > 253 || !/^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.test(host)))) return null
  if (v.permissions.some(p => p.permission === 'credentials.youdaoTranslation') && (!hasNetwork || !Array.isArray(v.httpsHosts) || !v.httpsHosts.includes('openapi.youdao.com'))) return null
  if (Object.prototype.hasOwnProperty.call(v, 'networkCredentials') && (!Array.isArray(v.httpsHosts) || !Array.isArray(v.networkCredentials) ||
    !v.networkCredentials.length || !parseNetworkCredentials(v.networkCredentials, v.httpsHosts))) return null
  const keys = new Set<string>()
  for (const d of v.settings) {
    if (!record(d) || typeof d.key !== 'string' || keys.has(d.key) || d.type === 'secret' || !parsePublicSettingView({ definition: d, ...(Object.prototype.hasOwnProperty.call(v.values, d.key) ? { value: v.values[d.key] } : {}) })) return null
    keys.add(d.key)
  }
  if (Object.keys(v.values).some(k => !keys.has(k))) return null
  if (Object.prototype.hasOwnProperty.call(v, 'secretFields')) {
    if (!Array.isArray(v.secretFields) || keys.size + v.secretFields.length > 128) return null
    for (const f of v.secretFields) {
      if (!record(f) || !exact(f, ['key', 'label']) || !text(f.key) || !text(f.label) || keys.has(f.key)) return null
      keys.add(f.key)
    }
  }
  return v as unknown as MacPluginRow
}
export function parseMacPluginSnapshot(v: unknown): MacPluginSnapshot | null {
  if (!record(v) || !exact(v, ['revision', 'plugins']) || parseU64Decimal(v.revision) === null || !Array.isArray(v.plugins)) return null
  const ids = new Set<string>(); const plugins: MacPluginRow[] = []
  for (const item of v.plugins) { const p = row(item); if (!p || ids.has(p.pluginId)) return null; ids.add(p.pluginId); plugins.push(p) }
  return { revision: v.revision as string, plugins }
}
export function parseMacPluginPreview(v: unknown): MacPluginPreview | null {
  if (!record(v) || !exact(v, ['token', 'expectedRevision', 'plugin', 'requiredPermissions']) || !text(v.token) || parseU64Decimal(v.expectedRevision) === null ||
      !Array.isArray(v.requiredPermissions) || v.requiredPermissions.length > 8 || new Set(v.requiredPermissions).size !== v.requiredPermissions.length || v.requiredPermissions.some(p => !isMacPluginPermission(p))) return null
  const plugin = row(v.plugin, v.token)
  if (!plugin || v.requiredPermissions.some(p => !plugin.permissions.some(allowed => allowed.permission === p))) return null
  return { token: v.token, expectedRevision: v.expectedRevision as string, plugin, requiredPermissions: v.requiredPermissions as MacPluginPermission[] }
}
function parseInstallSelection(value: unknown): MacPluginPreview | MacPluginBatch | null {
  if (value === null) return null
  if (record(value) && exact(value, ['previews', 'rejected']) && Array.isArray(value.previews) && Array.isArray(value.rejected)) {
    const count = value.previews.length + value.rejected.length
    const previews = value.previews.map(parseMacPluginPreview)
    if (count >= 2 && count <= 32 && previews.every(p => p !== null) &&
        new Set(previews.map(p => p.plugin.pluginId)).size === previews.length &&
        new Set(previews.map(p => p.token)).size === previews.length &&
        value.rejected.every(r => record(r) && exact(r, ['file', 'reason']) && text(r.file) && text(r.reason))) {
      return { previews, rejected: value.rejected }
    }
  }
  const single = parseMacPluginPreview(value)
  if (single) return single
  throw 'pluginManagementUnavailable'
}
export function parseMacBuiltinRows(value: unknown): readonly MacBuiltinRow[] | null {
  if (!Array.isArray(value) || (value.length < 3 || value.length > 6)) return null
  const names = {
    webSearch: ['网页搜索', '/web-search'], quicklinks: ['快速链接', '/quicklinks'], screenshot: ['区域截图', '/screenshot'],
    kill: ['终止进程', '/kill'], ocr: ['文字识别', '/ocr'], translate: ['翻译', '/translate'],
  } as const
  const seen = new Set<string>()
  for (const item of value) {
    if (!record(item) || !exact(item, ['feature', 'name', 'command', 'enabled']) ||
        (item.feature !== 'webSearch' && item.feature !== 'quicklinks' && item.feature !== 'screenshot' && item.feature !== 'kill' && item.feature !== 'ocr' && item.feature !== 'translate') || seen.has(item.feature) ||
        item.name !== names[item.feature][0] || item.command !== names[item.feature][1] || typeof item.enabled !== 'boolean') return null
    seen.add(item.feature)
  }
  return seen.has('webSearch') && seen.has('quicklinks') && seen.has('kill') && seen.has('ocr') === seen.has('translate') ? value as MacBuiltinRow[] : null
}
export function createMacPluginManagementClient(invoke: (command: string, args?: Record<string, unknown>) => Promise<unknown>): MacPluginManagementClient {
  // Shared by mounted pages. A new inventory read waits for an earlier write,
  // including a write whose initiating page has already unmounted.
  let tail: Promise<unknown> = Promise.resolve()
  function call<T>(command: string, input: unknown, parse: (value: unknown) => T | Promise<T>): Promise<T> {
    const next = tail.then(() => invoke(command, input === undefined ? undefined : { input })).then(parse)
    tail = next.catch(() => undefined)
    return next
  }
  const snapshot = (v: unknown) => { const parsed = parseMacPluginSnapshot(v); if (!parsed) throw 'pluginManagementUnavailable'; return parsed }
  const builtins = (v: unknown) => { const parsed = parseMacBuiltinRows(v); if (!parsed) throw 'builtinManagementUnavailable'; return parsed }
  return {
    historyFolder: input => call('manage_macos_history_folder', input, value => {
      if (record(value)) {
        if (input.effect.action === 'choose' && exact(value,['kind','receipt']) && value.kind === 'selected' &&
            typeof value.receipt === 'string' && /^[a-f0-9]{32}$/.test(value.receipt)) return {kind:'selected',receipt:value.receipt}
        if (exact(value,['kind'])) {
          if (value.kind === 'cancelled' && ['choose','discard'].includes(input.effect.action)) return {kind:value.kind}
          if (value.kind === 'active' && ['status','confirm'].includes(input.effect.action)) return {kind:value.kind}
          if (value.kind === 'inactive' && ['status','revoke'].includes(input.effect.action)) return {kind:value.kind}
          if (value.kind === 'unavailable' && input.effect.action === 'status') return {kind:value.kind}
        }
      }
      throw 'pluginManagementUnavailable'
    }),
    diagnose: pluginId => call('get_macos_plugin_diagnostics', pluginId, value => {
      const report = parsePublicPluginDiagnostics(value)
      if (!report || report.pluginId !== pluginId || report.platform !== 'macos') throw 'pluginManagementUnavailable'
      return report
    }),
    copyDiagnostic: report => call('copy_macos_plugin_diagnostics', report, () => undefined),
    listBuiltins: () => call('list_macos_builtin_features', undefined, builtins),
    builtinEnabled: input => call('set_macos_builtin_enabled', input, builtins),
    changeSecret: input => call('change_macos_plugin_secret', input, snapshot),
    secretStatus: input => call('get_macos_plugin_secret_status', input, value => {
      if (typeof value !== 'boolean') throw 'pluginSecretStatusUnavailable'
      return value
    }),
    list: () => call('list_macos_plugins', undefined, snapshot),
    prepare: input => call('prepare_macos_plugin_install', input, parseInstallSelection),
    prepareOfficialUpdate: input => call('prepare_official_plugin_update', input, async value => {
      const preview = parseMacPluginPreview(value)
      if (preview && preview.expectedRevision === input.expectedInventoryRevision && preview.plugin.pluginId === input.pluginId) return preview
      // Still inside this client's serialized operation. Do not queue behind ourselves.
      if (record(value) && text(value.token)) {
        await invoke('cancel_macos_plugin_install', { input: { token: value.token } }).catch(() => {})
      }
      throw 'pluginManagementStale'
    }),
    commit: input => call('commit_macos_plugin_install', input, snapshot),
    cancel: input => call('cancel_macos_plugin_install', input, () => undefined),
    enabled: input => call('set_macos_plugin_enabled', input, snapshot),
    permission: input => call('set_macos_plugin_permission', input, snapshot),
    settings: input => call('save_macos_plugin_settings', input, snapshot),
    command: input => call('save_macos_plugin_command', input, snapshot),
    purge: input => call('purge_macos_plugin', input, snapshot),
    remove: input => call('remove_macos_plugin', input, snapshot),
  }
}
