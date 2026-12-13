import { PluginInstallDialog, type InstallOutcome } from './plugin-install-dialog'
import { OfficialPluginUpdates } from './official-plugin-updates'
import { createPortal } from 'react-dom'
import { TranslationSelectionHotkey } from './translation-selection-hotkey'
import { CredentialBindings, CLIPBOARD_HISTORY_NOTICE, permissionSummary } from './public-plugin-panel'
import { HistoryFolderSettings } from './macos-history-folder-settings'
import { BuiltinInventoryRow, PluginInventoryHeader, PluginInventoryRow } from './plugin-inventory-view'
import { HotkeyRecorderInput } from './hotkey-recorder-input'
import type { HotkeyRecordingPhase } from './launcher-core'
import { Button, Checkbox, Input, Modal, Select, Switch, type SwitchProps } from 'antd'
import { ArrowLeft, FolderOpen, RefreshCw, Star, Upload } from 'lucide-react'
import { useEffect, useLayoutEffect, useImperativeHandle, useRef, useState, type KeyboardEvent, type Ref } from 'react'
import type { MacBuiltinFeature, MacBuiltinRow, MacPluginPermission, MacPluginManagementClient, MacPluginBatch, MacPluginPreview, MacPluginRow, MacPluginSnapshot, OrdinarySetting, SettingValues } from './macos-plugin-management-client'
import { formatPublicPluginDiagnostics, type LauncherClient, type PublicPluginDiagnosticReport } from './protocol'
import './macos-plugin-management.css'

export interface MacPluginManagementStatus { message: string; tone: 'default' | 'success' | 'error' }
export interface MacPluginCommandTarget { pluginId: string; commandId: string }
export interface MacPluginManagementHandle { requestLeave: (action: () => void) => void; back: () => boolean; focusFilter: () => void }
const errors: Record<string, string> = {
  duplicatePluginId: '已选择相同插件 ID 的其他包。',
  tooManyPluginArchives: '每次最多选择 32 个插件包。',
  refreshTargetMismatch: '请选择当前已安装插件的开发目录。',
  refreshVersionMismatch: '重新载入要求所选目录与已安装版本相同。升级请使用“从开发目录更新”。',
  runtimeNotReady: '当前宿主无法确认此开发目录的 Runtime 已就绪，已保留原安装和配置。',
  builtinManagementUnavailable: '无法读取或保存内置功能，请刷新核对。',
  pluginManagementStale: '插件配置已变化，请刷新后核对并重试。',
  pluginManagementCommitUncertain: '保存结果尚未确认，请刷新核对；不会自动重复提交。',
  pluginManagementInvalidPackage: '无法导入此插件，请检查插件包是否完整。',
  incompatiblePlatform: '此插件未声明支持 macOS。请选择支持 macOS 的插件版本。',
  incompatibleApi: '此插件要求的宿主版本或插件 API 与当前 UiPilot 不兼容。',
  unsupportedPermission: '此插件申请了当前 Mac 宿主尚不支持的权限。',
  pluginManagementUnsupported: '此插件使用了当前 Mac 尚不支持的能力。',
  pluginManagementConsentRequired: '权限确认已失效，请重新选择插件。',
  pluginManagementCapacity: '插件或安装清单超过当前容量限制。',
  pluginShortcutUnavailable: '系统未能更改此快捷键，原配置已保留。',
  pluginShortcutUncertain: '系统快捷键状态尚未确认，请刷新后核对。',
  pluginManagementConflict: '启动命令与内置命令或已安装插件冲突。',
  pluginManagementInvalidCommand: '启动名称无效，请使用小写字母、数字或短横线，以字母开头，最多 32 个字符。',
  pluginCleanupPending: '插件数据尚未清理完成，请刷新后继续清理。',
  pluginSecretWriteUnavailable: '无法修改钥匙串中的密钥，请刷新后核对。',
  pluginSecretWriteMissingEntitlement: '当前 UiPilot 缺少访问此钥匙串所需的签名授权。请刷新并检查密钥状态。',
  pluginSecretWriteInteractionRequired: '钥匙串认证未完成。请确认钥匙串已解锁，再刷新并检查密钥状态。',
  pluginSecretWriteUncertain: '密钥修改结果尚未确认，请刷新并检查密钥状态。',
  pluginSecretStatusUnavailable: '无法确认钥匙串中的密钥状态。',
  pluginManagementInvalidSetting: '设置值无效，请核对后重新保存。',
  pluginManagementStorage: '无法读取或保存插件配置，请刷新核对。',
  pluginManagementBusy: '另一项插件管理操作尚未结束。',
}
function errorCode(error: unknown): string {
  return typeof error === 'string' ? error : typeof error === 'object' && error && 'code' in error ? String(error.code) : ''
}
function message(error: unknown) {
  return errors[errorCode(error)] ?? '插件管理暂不可用，请刷新后重试。'
}
function effectiveValue(d: OrdinarySetting, values: SettingValues) {
  return Object.prototype.hasOwnProperty.call(values, d.key) ? values[d.key] : d.default
}
function parseValue(d: OrdinarySetting, v: string | boolean): string | number | boolean {
  if (d.type === 'boolean' && typeof v === 'boolean') return v
  if (typeof v !== 'string') throw new Error()
  if (d.type === 'text' && !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f]/u.test(v)) return v
  if (d.type === 'select' && d.options.some(o => o.value === v)) return v
  if (d.type === 'number' && v.trim()) {
    const n = Number(v)
    if (Number.isFinite(n) && (d.min === undefined || n >= d.min) && (d.max === undefined || n <= d.max)) return n
  }
  throw new Error()
}
// A transient native `disabled` blurs a focused button in WKWebView. Keep the
// same control focusable while saving, but reject every new mutation. No later
// focus() is needed, so moving focus elsewhere during the write is respected.
function ConfigurationSwitch({ busy, disabled, onChange, ...props }: SwitchProps & { busy: boolean }) {
  return <Switch {...props} disabled={disabled} aria-disabled={!!disabled || busy} aria-busy={busy}
    onChange={(checked, event) => { if (!disabled && !busy) onChange?.(checked, event) }} />
}
const windowAvailability = '此宿主当前无法打开该插件的独立窗口。'
function fileWindow(row: MacPluginRow | undefined) {
  return row?.permissions.some(p => p.permission === 'ui.window') === true
}
function permissionLabel(permission: MacPluginPermission, row: MacPluginRow) {
  if (permission === 'clipboard.paste') return '将选中的主结果文本写入剪贴板，并粘贴到原窗口'
  if (permission === 'ui.window') return '显示插件独立窗口'
  if (permission === 'timer.control') return '控制计时器和到期闹铃'
  if (permission === 'notifications.publish') return '发送插件通知'
  if (permission === 'process.list') return '读取运行中进程的名称和 PID'
  if (permission === 'process.terminate') return '确认后终止选定进程'
  if (permission === 'files.openText') return '读取用户在文件选择器中选定的文本文件'
  if (permission === 'url.open') return '允许通过默认浏览器打开 HTTP 或 HTTPS 链接'
  if (permission === 'clipboard.history.paste') return '在插件面板按回车时，将选中的历史记录粘贴到原窗口'
  if (permission === 'clipboard.history.copy') return '将选中的历史文本或图片复制到系统剪贴板；文件引用另需目录授权'
  if (permission === 'credentials.baiduOcr') return '允许宿主使用已启用的百度 OCR 凭据'
  if (permission === 'credentials.deepseek') return '允许宿主使用已启用的 DeepSeek 凭据'
  if (permission === 'selection.read') return '读取启动器唤起前选中的文本'
  if (permission === 'speech.speak') return '使用系统语音朗读文本'
  if (permission === 'ui.panel') return '显示插件面板'
  if (permission === 'clipboard.history.read') return '收集并读取最近的文本、PNG 和 TIFF 图片；文件引用另需目录授权'
  if (permission === 'credentials.youdaoTranslation') return '允许宿主使用已启用的有道翻译凭据'
  return permission === 'network.https' ? `允许通过 HTTPS 访问 ${row.httpsHosts?.join('、') ?? ''}${row.networkCredentials?.map(c => `；将密钥 ${c.settingKey} 以 Bearer 方式发送至 ${c.host}（引用 ${c.id}）`).join('') ?? ''}${row.networkCredentials?.length ? '。目标服务将收到凭据，也可能在响应中返回凭据。' : ''}` : '允许写入剪贴板'
}
function InstallPermissions({ prepared, installed }: { prepared: MacPluginPreview; installed?: MacPluginRow }) {
  const target = prepared.plugin
  const oldPermissions = installed?.permissions ?? []
  const removed = oldPermissions.filter(old => !target.permissions.some(p => p.permission === old.permission))
  const oldHosts = installed?.httpsHosts ?? []
  const hosts = target.httpsHosts ?? []
  const oldBindings = installed?.networkCredentials ?? []
  const bindings = target.networkCredentials ?? []
  const label = (permission: MacPluginPermission) => permission === 'network.https' ? '允许宿主代理访问 HTTPS 服务' : permissionLabel(permission, target)
  const scope = (binding: typeof bindings[number]) => <><code>{binding.settingKey}</code> → <code>{binding.host}</code>（Bearer）</>
  return <>
    <h4>插件权限</h4>
    {!prepared.requiredPermissions.length && <p>本次无需确认新授权。</p>}
    {!target.permissions.length && <p>目标版本未声明额外权限。</p>}
    <ul>{target.permissions.map(({ permission }) => {
      const old = oldPermissions.find(p => p.permission === permission)
      const status = prepared.requiredPermissions.includes(permission) ? '确认后开启' : old ? (old.granted ? '保持开启' : '保持关闭') : '默认关闭，可在插件详情开启'
      return <li key={permission}>{label(permission)} · {status}</li>
    })}{removed.map(({ permission }) => <li key={permission}>{label(permission)} · 移除</li>)}</ul>
    {target.permissions.some(p => p.permission === 'clipboard.history.read') && <p>授权后，插件启用且权限有效期间，UiPilot 会在本机记录该插件可用的剪贴板历史。不会自动识别密码或敏感来源。</p>}
    {!!(hosts.length || oldHosts.length) && <>
      <h4>HTTPS 主机</h4>
      <ul>{hosts.map(host => <li key={host}><code>{host}</code> · {oldHosts.includes(host) ? '保留' : '新增'}</li>)}
        {oldHosts.filter(host => !hosts.includes(host)).map(host => <li key={host}><code>{host}</code> · 移除</li>)}</ul>
    </>}
    {!!(bindings.length || oldBindings.length) && <>
      <h4>凭据绑定</h4>
      <ul>{bindings.map(binding => {
        const old = oldBindings.find(b => b.id === binding.id)
        const changed = old && (old.host !== binding.host || old.settingKey !== binding.settingKey || old.type !== binding.type)
        return <li key={binding.id}><code>{binding.id}</code> · {changed ? <>变更前 {scope(old)}；变更后 {scope(binding)}</> : <>{old ? '保留' : '新增'} {scope(binding)}</>}</li>
      })}{oldBindings.filter(old => !bindings.some(b => b.id === old.id)).map(old => <li key={old.id}><code>{old.id}</code> · 移除 {scope(old)}</li>)}</ul>
      {!!bindings.length && <p>使用绑定时，目标服务将收到凭据，也可能在响应中返回凭据。</p>}
    </>}
    {installed && <p>插件包版本与保存的数据版本独立。替换或降级不会自动转换或恢复数据，请核对兼容性。</p>}
  </>
}
export function MacPluginManagement({ client, updateClient, selectionClient, onDetailChange, headerActions, ref, onStatusChange, initialTarget, onTargetHandled, commandShortcuts = false, onRecordingPhase, mainResults = false, panels = false, windows = false }: { updateClient?: LauncherClient; selectionClient?: LauncherClient; onDetailChange?: (name: string | null) => void; headerActions?: HTMLElement | null; panels?: boolean; windows?: boolean; commandShortcuts?: boolean; onRecordingPhase?: (phase:HotkeyRecordingPhase)=>void|Promise<void>; mainResults?: boolean; client?: MacPluginManagementClient; ref?: Ref<MacPluginManagementHandle>; onStatusChange?: (status: MacPluginManagementStatus) => void; initialTarget?: MacPluginCommandTarget; onTargetHandled?: () => void }) {
  function canRun(row: MacPluginRow) {
    // Older inventory responses identify their presentation through UI permissions.
    const mode = row.availableOutput === undefined
      ? fileWindow(row) ? 'window' : row.permissions.some(p => p.permission === 'ui.panel') ? 'panel' : 'mainResult'
      : row.availableOutput
    switch (mode) {
      case 'mainResult': return mainResults
      case 'panel': return panels
      case 'window': return windows
      default: return false
    }
  }
  const [builtins, setBuiltins] = useState<readonly MacBuiltinRow[]>([])
  const [snapshot, setSnapshot] = useState<MacPluginSnapshot | null>(null)
  const [selected, setSelected] = useState<string | null>(null)
  const [selectedCommand, setSelectedCommand] = useState<string | null>(null)
  const [commandDraft, setCommandDraft] = useState<string | null>(null)
  const [report, setReport] = useState<PublicPluginDiagnosticReport | null>(null)
  const detailOwner = useRef<string | null>(null)
  useLayoutEffect(() => {
    detailOwner.current = selected
    setReport(null)
    return () => { detailOwner.current = null }
  }, [selected, client])
  const [filter, setFilter] = useState('')
  const [filterFocusRequest, setFilterFocusRequest] = useState(0)
  const handledFilterFocus = useRef(0)
  const requestedTarget = useRef(initialTarget)
  useLayoutEffect(() => { if (initialTarget) requestedTarget.current = initialTarget }, [initialTarget])
  const handledTarget = useRef<MacPluginCommandTarget | undefined>(undefined)
  const [drafts, setDrafts] = useState<Map<string, string | boolean>>(new Map())
  const [settingsReview, setSettingsReview] = useState<{ reason: string; unread: boolean } | null>(null)
  const [busy, setBusy] = useState(false); const pending = useRef(false)
  const [notice, setNotice] = useState(''); const [error, setError] = useState('')
  const [folderIssue,setFolderIssue] = useState(false)
  const [needsReview, setNeedsReview] = useState(false)
  const [refreshPreview, setRefreshPreview] = useState(false)
  const [prepared, setPrepared] = useState<MacPluginPreview | null>(null)
  const [batch, setBatch] = useState<MacPluginBatch | null>(null)
  const batchRef = useRef<MacPluginBatch | null>(null)
  const preparedRef = useRef<MacPluginPreview | null>(null)
  const [officialDialog, setOfficialDialog] = useState(false)
  const [officialFeedback, setOfficialFeedback] = useState<MacPluginManagementStatus>({message: '', tone: 'default'})
  const [installOutcome, setInstallOutcome] = useState<InstallOutcome | null>(null)
  const installOrigin = useRef<HTMLElement | null>(null)
  const restoreInstallFocus = useRef(false)
  useLayoutEffect(() => {
    if (busy || prepared || installOutcome || !restoreInstallFocus.current) return
    restoreInstallFocus.current = false
    if (installOrigin.current?.isConnected) installOrigin.current.focus()
  }, [busy, prepared, installOutcome])
  const dismissInstallOutcome = () => {
    restoreInstallFocus.current = true
    setInstallOutcome(null)
  }
  const [leave, setLeave] = useState<(() => void) | null>(null)
  const [removeOpen, setRemoveOpen] = useState<{ pluginId: string; revision: string; all: boolean } | null>(null)
  const removeAll = !!removeOpen?.all
  const [consent,setConsent]=useState<{pluginId:string;revision:string;permission:MacPluginPermission;scope:string}|null>(null)
  const currentConsent=useRef<typeof consent>(null)
  const [secretEdit, setSecretEdit] = useState<{ pluginId: string; revision: string; key: string; label: string; mode: 'set' | 'clear'; value: string } | null>(null)
  const live = useRef(false)
  const generation = useRef(0)
  const section = useRef<HTMLElement | null>(null)
  const heading = useRef<HTMLHeadingElement | null>(null)
  const previousSelection = useRef<string | null>(null)
  const owns = (epoch: number) => live.current && generation.current === epoch
  const plugin = snapshot?.plugins.find(p => p.pluginId === selected)
  useLayoutEffect(() => {
    onDetailChange?.(plugin?.name ?? null)
    return () => onDetailChange?.(null)
  }, [plugin?.name, plugin?.pluginId, onDetailChange])
  const command = plugin?.commands.find(c => c.id === selectedCommand) ?? plugin?.commands[0]
  useLayoutEffect(()=>{
    currentConsent.current=consent && consent.pluginId===plugin?.pluginId && consent.revision===snapshot?.revision &&
      (!initialTarget || handledTarget.current===initialTarget) ? consent : null
    if(consent && !currentConsent.current) setConsent(null)
    return ()=>{currentConsent.current=null}
  },[consent,plugin,snapshot,initialTarget])
  const liveRemoval = useRef<typeof removeOpen>(null)
  useLayoutEffect(() => {
    liveRemoval.current = removeOpen && removeOpen.pluginId === plugin?.pluginId && removeOpen.revision === snapshot?.revision &&
      (!initialTarget || handledTarget.current === initialTarget) ? removeOpen : null
    return () => { liveRemoval.current = null }
  }, [removeOpen, plugin, snapshot, initialTarget])
  const liveSecretEdit = useRef<typeof secretEdit>(null)
  useLayoutEffect(() => {
    liveSecretEdit.current = secretEdit && secretEdit.pluginId === plugin?.pluginId &&
      secretEdit.revision === snapshot?.revision && (!initialTarget || handledTarget.current === initialTarget) ? secretEdit : null
    return () => { liveSecretEdit.current = null }
  }, [secretEdit, plugin, snapshot, initialTarget])
  let updates: SettingValues = {}; let invalid = false
  if (plugin) {
    try {
      updates = Object.fromEntries([...drafts].flatMap(([key, raw]) => {
        const definition = plugin.settings.find(d => d.key === key)
        if (!definition) throw new Error()
        const value = parseValue(definition, raw)
        return value === effectiveValue(definition, plugin.values) ? [] : [[key, value]]
      }))
    }
    catch { invalid = true }
  }
  const settingsDirty = invalid || Object.keys(updates).length > 0
  const dirty = !!settingsReview || settingsDirty || commandDraft !== null
  const clearDrafts = () => { setDrafts(new Map()); setCommandDraft(null); setSettingsReview(null) }
  useLayoutEffect(() => {
    if (selected) heading.current?.focus()
    else if (previousSelection.current) {
      const row = [...(section.current?.querySelectorAll<HTMLButtonElement>('[data-plugin-id]') ?? [])].find(item => item.dataset.pluginId === previousSelection.current)
      if (row) row.focus()
      else section.current?.querySelector<HTMLInputElement>('input[aria-label="搜索插件名称或启动命令"]')?.focus()
    }
    previousSelection.current = selected
  }, [selected])
  const begin = () => {
    if (pending.current || officialDialog || !client) return false
    pending.current = true
    setBusy(true)
    setError('')
    setNotice('')
    setOfficialFeedback({ message: '', tone: 'default' })
    return true
  }
  const finish = (epoch: number) => { if (generation.current === epoch) { pending.current = false; if (live.current) setBusy(false) } }
  const publish = (value: MacPluginSnapshot) => { setSnapshot(value); setSelected(current => value.plugins.some(p => p.pluginId === current) ? current : null); setNeedsReview(false); clearDrafts() }
  const reload = async (showNotice = true) => {
    if (!begin() || !client) return
    const epoch = generation.current
    try { const value = await client.list(); const features = await client.listBuiltins?.() ?? []; if (owns(epoch)) { publish(value); setBuiltins(features); if (showNotice) setNotice('已刷新') } }
    catch (e) { if (owns(epoch)) { setError(message(e)); setNeedsReview(true) } }
    finally { finish(epoch) }
  }
  useEffect(() => {
    generation.current++; live.current = true; pending.current = false; setBuiltins([]); setSnapshot(null); setSelected(null); clearDrafts(); setPrepared(null); setBatch(null); setInstallOutcome(null); setLeave(null); setRemoveOpen(null); setSecretEdit(null); setNeedsReview(false); void reload(false)
    return () => {
      generation.current++; live.current = false
      const previews = batchRef.current?.previews ?? (preparedRef.current ? [preparedRef.current] : [])
      preparedRef.current = null; batchRef.current = null
      for (const item of previews) void client?.cancel({ token: item.token }).catch(() => {})
    }
    // The client is a stable host-owned instance with a cross-mount operation queue.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client])
  const requestLeave = (action: () => void) => {
    if (installOutcome || officialDialog) return
    if (pending.current) { setNotice('正在处理，请稍候。'); return }
    if (consent) { setNotice('请先确认或取消授权。'); return }
    if (secretEdit) { setNotice('请先完成或取消密钥修改。'); return }
    if (preparedRef.current) { setNotice('请先完成或取消安装确认。'); return }
    if (dirty) setLeave(() => action)
    else action()
  }
  useImperativeHandle(ref, () => ({ requestLeave, focusFilter: () => {
    if (leave || removeOpen || secretEdit || officialDialog || installOutcome || preparedRef.current || pending.current) return
    requestLeave(() => { clearDrafts(); setSelected(null); setNotice(''); setFilterFocusRequest(value => value + 1) })
  }, back: () => {
    if (leave || removeOpen || secretEdit || officialDialog || installOutcome || preparedRef.current || pending.current) return true
    if (selected) { requestLeave(() => { clearDrafts(); setSelected(null) }); return true }
    return false
  } }))
  const mutate = async (operation: () => Promise<MacPluginSnapshot>, success: string, discardConflictingName = false, shortcut = false) => {
    if (needsReview || !begin()) return
    const epoch = generation.current
    try { const value = await operation(); if (owns(epoch)) { publish(value); setNotice(success) } }
    catch (e) { if (owns(epoch)) {
      if (errorCode(e) === 'runtimeNotReady') {
        setError('插件 Runtime 未就绪，插件仍已停用。')
      } else if (shortcut && errorCode(e) === 'pluginShortcutUnavailable') {
        setError(message(e))
      } else if (shortcut && errorCode(e) === 'pluginManagementConflict') {
        setError('此快捷键已被占用，原配置已保留。请录制其他组合键。')
      } else if (discardConflictingName && errorCode(e) === 'pluginManagementConflict') {
        setCommandDraft(null)
        setNeedsReview(false)
        setError('启动名称与内置命令或已安装插件冲突，已恢复原名称。')
      } else { setError(message(e)); setNeedsReview(true) }
    } }
    finally { finish(epoch) }
  }
  const saveOrRereadSettings = async (retryRead = false) => {
    if (!plugin || !snapshot || !client || (retryRead ? !settingsReview?.unread : !canSaveSettings) || !begin()) return
    const epoch = generation.current
    const owner = plugin.pluginId
    const target = requestedTarget.current
    const current = () => owns(epoch) && detailOwner.current === owner && requestedTarget.current === target
    let reason = settingsReview?.reason ?? ''
    try {
      if (!retryRead) {
        try {
          const value = await client.settings({ pluginId: owner, expectedRevision: snapshot.revision, updates })
          if (current()) { publish(value); setNotice('设置已保存。') }
          return
        } catch (e) {
          if (!current()) return
          reason = errorCode(e) === 'pluginManagementStale' ? '插件配置已变化。' : '保存未确认，落盘值可能已改变。'
        }
      }
      const value = await client.list()
      if (!current()) return
      const latest = value.plugins.find(p => p.pluginId === owner)
      if (!latest || latest.cleanupPending) {
        publish(value)
        setError(latest ? '插件已进入清理流程，请继续清理。' : '该插件已不在安装清单中。')
        return
      }
      setSnapshot(value)
      setNeedsReview(false)
      setSettingsReview({ reason, unread: false })
      setError(reason + '已重新读取；请核对草稿并取消修改后重新编辑。')
    } catch {
      if (current()) {
        setNeedsReview(true)
        setSettingsReview({ reason, unread: true })
        setError(reason + '无法刷新当前状态，请重新读取普通设置。')
      }
    } finally { finish(epoch) }
  }
  const choose = async (kind: 'archive' | 'directory', trigger: HTMLElement, expectedPluginId?: string, refresh = false) => {
    if (!snapshot || !client || needsReview || installOutcome || preparedRef.current || !begin()) return
    installOrigin.current = trigger
    restoreInstallFocus.current = true
    const reportFailure = (detail: string) => {
      if (refresh) setError(detail)
      else setInstallOutcome({ title: '无法导入插件', message: detail, tone: 'error' })
    }
    const epoch = generation.current
    try {
      const selection = await client.prepare({ kind, expectedRevision: snapshot.revision, ...(refresh ? { refreshTarget: expectedPluginId } : {}) })
      const group = selection && 'previews' in selection ? selection : null
      const p = selection && 'plugin' in selection ? selection : group?.previews[0] ?? null
      const previews = group?.previews ?? (p ? [p] : [])
      if (!owns(epoch) || previews.some(item => item.expectedRevision !== snapshot.revision)) {
        for (const item of previews) await client.cancel({ token: item.token })
        if (owns(epoch)) { setNeedsReview(true); reportFailure('插件清单已变化，请刷新后重试。') }
        return
      }
      if (group && !p) {
        setInstallOutcome({ title: '无法导入插件', message: '所选文件中没有可安装的插件包。', tone: 'error',
          details: group.rejected.map(r => r.file + '：' + message(r.reason)) })
        return
      }
      batchRef.current = group; setBatch(group)
      if (p && expectedPluginId && p.plugin.pluginId !== expectedPluginId) {
        await client.cancel({ token: p.token })
        if (owns(epoch)) reportFailure('所选目录的插件 ID 与当前插件不一致，请重新选择开发目录。')
        return
      }
      setRefreshPreview(refresh); preparedRef.current = p; setPrepared(p)
    } catch (e) {
      if (owns(epoch)) {
        reportFailure(message(e))
        if (!['refreshTargetMismatch','refreshVersionMismatch','incompatiblePlatform','incompatibleApi','unsupportedPermission','pluginManagementInvalidPackage','tooManyPluginArchives'].includes(errorCode(e))) setNeedsReview(true)
      }
    }
    finally { finish(epoch) }
  }
  const checkSecret = async (field: { key: string; label: string }) => {
    if (!plugin || !snapshot || !client?.secretStatus || needsReview || !begin()) return
    const epoch = generation.current
    try {
      const configured = await client.secretStatus({ pluginId: plugin.pluginId, key: field.key, expectedRevision: snapshot.revision })
      if (owns(epoch)) setNotice(`${field.label}：${configured ? '已配置' : '未配置'}。`)
    } catch (e) {
      if (owns(epoch)) { setError(message(e)); if (errorCode(e) === 'pluginManagementStale') setNeedsReview(true) }
    } finally { finish(epoch) }
  }
  const cancel = async () => {
    if (!prepared || !client || !begin()) return
    const epoch = generation.current
    const p = prepared; preparedRef.current = null
    const items = batchRef.current?.previews ?? [p]
    batchRef.current = null; setBatch(null)
    try { await Promise.all(items.map(item => client.cancel({ token: item.token }))) }
    catch (e) { if (owns(epoch)) setInstallOutcome({ title: '无法取消确认', message: message(e), tone: 'error' }) }
    finally { if (owns(epoch)) setPrepared(null); finish(epoch) }
  }
  const commit = async () => {
    if (!prepared || prepared.expectedRevision !== snapshot?.revision || !client || !begin()) return
    const epoch = generation.current
    const p = prepared; preparedRef.current = null
    try {
      if (batch) {
        const details = batch.rejected.map(r => r.file + '：' + message(r.reason))
        let revision = p.expectedRevision
        let completed = 0
        let stop = false
        for (const item of batch.previews) {
          if (!owns(epoch)) return
          if (stop) {
            details.push(item.plugin.name + '：未执行')
            await client.cancel({ token: item.token }).catch(() => {})
            continue
          }
          try {
            const value = await client.commit({ token: item.token, expectedRevision: revision, approvedPermissions: item.requiredPermissions })
            if (!owns(epoch)) return
            revision = value.revision; publish(value); completed++
            details.push(item.plugin.name + '：已安装 ' + item.plugin.version)
          } catch (e) {
            if (!owns(epoch)) return
            const reason = errorCode(e) === 'runtimeNotReady' ? '插件 Runtime 未就绪，安装未完成。' : message(e)
            details.push(item.plugin.name + '：' + reason)
            await client.cancel({ token: item.token }).catch(() => {})
            stop = !['runtimeNotReady', 'pluginManagementConflict', 'pluginCleanupPending'].includes(errorCode(e))
          }
        }
        if (owns(epoch)) {
          setNeedsReview(stop)
          setInstallOutcome({ title: '批量安装结果', message: `已安装 ${completed} 个，共选择 ${details.length} 个。`,
            details, tone: completed === details.length ? 'success' : 'error' })
        }
        return
      }
      const value = await client.commit({ token: p.token, expectedRevision: p.expectedRevision, approvedPermissions: p.requiredPermissions })
      if (owns(epoch)) {
        publish(value)
        if (refreshPreview) {
          setSelected(p.plugin.pluginId)
          setNotice('已重新载入开发目录，配置已保留。')
        } else {
          const availability = fileWindow(p.plugin) && !canRun(p.plugin) ? windowAvailability : !canRun(p.plugin) ? '当前暂不能运行。' : ''
          setInstallOutcome({
            title: installed ? '插件已替换' : '插件已安装',
            message: `${p.plugin.name} ${p.plugin.version}。配置已保存。${availability}`,
            tone: 'success',
          })
        }
      }
    } catch (e) {
      if (owns(epoch)) {
        const readinessFailed = errorCode(e) === 'runtimeNotReady'
        const detail = installed ? '插件 Runtime 未就绪，已保留原安装和配置。' : '插件 Runtime 未就绪，未安装插件。'
        if (refreshPreview) setError(message(e))
        else setInstallOutcome({ title: installed ? '替换未完成' : '安装未完成', message: readinessFailed ? detail : message(e), tone: 'error' })
        setNeedsReview(!readinessFailed)
      }
    }
    finally {
      if (owns(epoch)) { setPrepared(null); setBatch(null); batchRef.current = null }
      finish(epoch)
    }
  }
  const commandName = (commandDraft ?? command?.name ?? '').trim().replace(/^\//, '')
  const invalidCommand = !/^[a-z][a-z0-9-]{0,31}$/.test(commandName)
  const platformHint = mainResults || panels || windows ? '可从启动器运行已启用的插件命令。' : '当前 Mac 插件暂不能运行，启用及授权配置会保存。'
  const feedbackMessage = officialDialog || installOutcome || prepared ? '' : error || (folderIssue ? '无法确认目录授权，请选择“重新检查目录授权”。' : '') || (!client ? '插件管理暂不可用。' : '') ||
    (busy ? '正在处理…' : '') ||
    (commandDraft !== null && invalidCommand ? '启动名称无效：使用小写字母、数字或短横线，以字母开头，最多 32 个字符。' : '') ||
    (invalid ? '请检查设置值的类型、范围或选项。' : '') || (!selected && officialFeedback.message) || notice || (selected ? '' : platformHint)
  const feedbackTone: MacPluginManagementStatus['tone'] = error || folderIssue || !client || (!busy && ((commandDraft !== null && invalidCommand) || invalid))
    ? 'error' : !busy && !selected && officialFeedback.message ? officialFeedback.tone : !busy && (notice.includes('已保存') || notice.startsWith('插件已停用') || notice === '已刷新' || notice.endsWith('已启用。') || notice.endsWith('已停用，配置已保留。')) ? 'success' : 'default'
  useEffect(() => {
    onStatusChange?.({ message: feedbackMessage, tone: feedbackTone })
    return () => onStatusChange?.({ message: '', tone: 'default' })
  }, [feedbackMessage, feedbackTone, onStatusChange])
  useEffect(() => {
    if (!live.current || pending.current || officialDialog || installOutcome || prepared || needsReview || !snapshot || !initialTarget || handledTarget.current === initialTarget) return
    handledTarget.current = initialTarget
    clearDrafts()
    setRemoveOpen(null)
    setSecretEdit(null)
    const targetPlugin = snapshot.plugins.find(p => p.pluginId === initialTarget.pluginId)
    if (targetPlugin?.commands.some(c => c.id === initialTarget.commandId)) {
      setSelected(initialTarget.pluginId); setSelectedCommand(initialTarget.commandId)
      setNotice(''); setError('')
    } else {
      setSelected(null); setSelectedCommand(null)
      setError('该插件命令已不在安装清单中，请从列表重新选择。')
    }
    onTargetHandled?.()
  }, [snapshot, initialTarget, onTargetHandled, busy, needsReview, officialDialog, installOutcome, prepared])
  useLayoutEffect(() => {
    if (handledFilterFocus.current === filterFocusRequest || selected) return
    handledFilterFocus.current = filterFocusRequest
    const input = section.current?.querySelector<HTMLInputElement>('input[aria-label="搜索插件名称或启动命令"]')
    input?.focus()
    input?.setSelectionRange(input.value.length, input.value.length)
  }, [filterFocusRequest, selected])
  const configurationBlocked = officialDialog || !!settingsReview || needsReview || !snapshot || !client
  const disabled = busy || configurationBlocked
  const settingsHint = mainResults && plugin
    ? plugin.fault ? '插件运行故障，请恢复并启用后保存设置。' : !plugin.enabled ? '插件已停用，请先启用后保存设置。' : ''
    : ''
  const settingsReadonly = disabled || commandDraft !== null || !!settingsHint
  const canSaveSettings = !settingsReadonly && !invalid && settingsDirty
  const setPluginEnabled = (pluginId: string, enabled: boolean) => {
    if (!snapshot || !client || disabled || dirty) return
    void mutate(() => client.enabled({ pluginId, enabled, expectedRevision: snapshot.revision }),
      enabled ? (snapshot.plugins.some(p => p.pluginId === pluginId && fileWindow(p) && !canRun(p)) ? '启用配置已保存。' + windowAvailability : snapshot.plugins.some(p => p.pluginId === pluginId && canRun(p)) ? '插件命令已启用。' : '启用配置已保存；当前 Mac 插件暂不能运行。') : '插件已停用，命令和设置已保留。')
  }
  const setBuiltinEnabled = async (feature: MacBuiltinFeature, enabled: boolean) => {
    if (needsReview || !client?.builtinEnabled || !begin()) return
    const epoch = generation.current
    try {
      const value = await client.builtinEnabled({ feature, enabled })
      if (owns(epoch)) {
        setBuiltins(value)
        const name = value.find(item => item.feature === feature)?.name ?? '内置功能'
        setNotice(enabled ? `${name}已启用。` : `${name}已停用，配置已保留。`)
      }
    } catch { if (owns(epoch)) { setError(errors.builtinManagementUnavailable); setNeedsReview(true) } }
    finally { finish(epoch) }
  }
  const query = filter.trim().toLocaleLowerCase()
  const visibleBuiltins = builtins.filter(item => `${item.name} ${item.command}`.toLocaleLowerCase().includes(query))
  const list = snapshot?.plugins.filter(p => `${p.name} ${p.commands.map(c => '/' + c.name).join(' ')}`.toLocaleLowerCase().includes(query)) ?? []
  const hasMatches = visibleBuiltins.length > 0 || list.length > 0
  const previewCurrent = !!prepared && prepared.expectedRevision === snapshot?.revision
  const installed = previewCurrent ? snapshot?.plugins.find(p => p.pluginId === prepared.plugin.pluginId) : undefined
  const listKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (busy || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229 || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey) return
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return
    const rows = [...event.currentTarget.querySelectorAll<HTMLButtonElement>('button[data-plugin-id]:not(:disabled)')]
    const index = rows.findIndex(row => row === event.target)
    if (index < 0) return
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? rows.length - 1 : Math.max(0, Math.min(rows.length - 1, index + (event.key === 'ArrowDown' ? 1 : -1)))
    event.preventDefault(); event.stopPropagation(); rows[next]?.focus()
  }
  const separateGrant = (key: MacPluginPermission) =>
    key === 'network.https' || key === 'selection.read' || key.startsWith('credentials.')
  const grantControl = (p: MacPluginRow['permissions'][number]) => {
    if (!plugin || !snapshot || !client) return null
    const description = permissionLabel(p.permission, plugin)
    const state = p.granted ? '已开启' : '已关闭'
    const label = separateGrant(p.permission)
      ? (p.permission.startsWith('credentials.') ? permissionSummary(p.permission) : '')
      : `${description} · ${p.permission}`
    return <label key={p.permission} className="mac-plugin-switch">
      <span>{label ? `${label} · ${state}` : state}</span>
      <ConfigurationSwitch aria-label={description} checked={p.granted} busy={busy}
        disabled={configurationBlocked || dirty || !!plugin.cleanupPending} onChange={granted => {
          if (granted && (p.permission === 'network.https' || p.permission.startsWith('credentials.'))) {
            setConsent({ pluginId: plugin.pluginId, revision: snapshot.revision, permission: p.permission, scope: description })
          } else {
            void mutate(() => client.permission({ pluginId: plugin.pluginId, permission: p.permission, granted, expectedRevision: snapshot.revision }), '权限配置已保存。')
          }
        }} />
    </label>
  }
  const favoriteAction = command && plugin && snapshot && client ? (
    <Button data-command-favorite title={command.favorite ? '取消常用' : '设为常用'}
      aria-label={command.favorite ? '取消常用' : '设为常用'} aria-pressed={command.favorite}
      icon={<Star size={16} fill={command.favorite ? 'currentColor' : 'none'} />}
      disabled={disabled || dirty} onClick={() => void mutate(() => client.command({
        pluginId: plugin.pluginId, commandId: command.id, nameOverride: command.nameOverride,
        favorite: !command.favorite, expectedRevision: snapshot.revision,
      }), '常用配置已保存。')} />
  ) : null
  return <section ref={section} className={selected ? "mac-plugin-management" : "mac-plugin-management public-plugin-inventory"} aria-label="插件管理" aria-busy={busy}>
    {!selected ? <PluginInventoryHeader disabled={disabled} refreshDisabled={officialDialog || busy || !client}
      choosePackage={trigger => requestLeave(() => void choose('archive', trigger))}
      chooseDirectory={trigger => requestLeave(() => void choose('directory', trigger))}
      refresh={() => requestLeave(() => { clearDrafts(); void reload() })} /> : null}
    {!selected ? <>
      <div className="public-plugin-filter"><Input aria-label="搜索插件名称或启动命令" placeholder="搜索插件名称或启动命令" value={filter} onChange={e => setFilter(e.target.value)} allowClear disabled={busy && !snapshot} /></div>
      {snapshot && updateClient && client?.prepareOfficialUpdate && <OfficialPluginUpdates<MacPluginPreview>
        client={updateClient} showEmpty items={snapshot.plugins} revision={snapshot.revision} disabled={disabled || !!prepared || !!installOutcome}
        onStatusChange={setOfficialFeedback} onDialogChange={setOfficialDialog}
        driver={{
          prepare: client.prepareOfficialUpdate,
          matches: (preview, candidate, revision) => preview.expectedRevision === revision &&
            preview.plugin.pluginId === candidate.pluginId && preview.plugin.version === candidate.version,
          name: preview => preview.plugin.name,
          cancel: client.cancel,
          commit: async (preview, revision) => {
            const next = await client.commit({ token: preview.token, expectedRevision: revision, approvedPermissions: preview.requiredPermissions })
            return next.revision
          },
        }}
        permissions={preview => <InstallPermissions prepared={preview} installed={snapshot.plugins.find(p => p.pluginId === preview.plugin.pluginId)} />}
        reload={async () => {
          const epoch = generation.current
          try {
            const next = await client.list()
            if (owns(epoch)) publish(next)
          } catch (failure) {
            if (owns(epoch)) setNeedsReview(true)
            throw failure
          }
        }} />}
      {snapshot && !snapshot.plugins.length && <div className="plugin-list-state">未安装公开插件</div>}
      {snapshot && !hasMatches && <div className="plugin-list-state">未找到匹配插件</div>}
      {hasMatches && <div className="public-plugin-list" onKeyDown={listKeyDown}>
        {visibleBuiltins.map(item => <BuiltinInventoryRow key={item.feature} item={item}
          toggle={<ConfigurationSwitch size="small" aria-label={`启用内置功能：${item.name}`} checked={item.enabled} busy={busy}
            disabled={configurationBlocked} onChange={enabled => void setBuiltinEnabled(item.feature, enabled)} />} />)}
        {list.map(p => <PluginInventoryRow key={p.pluginId} name={p.name} iconUrl={p.iconUrl} commands={p.commands}
          status={p.cleanupPending ? '待清理' : p.fault ? '运行故障，已停用' : undefined}
          toggle={<ConfigurationSwitch size="small" aria-label={`启用插件：${p.name}`} checked={p.enabled} busy={busy} disabled={configurationBlocked || p.cleanupPending} onChange={enabled => setPluginEnabled(p.pluginId, enabled)} />}
          details={<Button type="link" size="small" className="public-plugin-detail-link mac-plugin-row" aria-label={`查看 ${p.name} 详情`} data-plugin-id={p.pluginId} disabled={busy || officialDialog}
            onClick={() => { setSelected(p.pluginId); setSelectedCommand(null); clearDrafts(); setNotice('') }}>详情</Button>} />)}
      </div>}
    </> : plugin && snapshot && client ? <section className="mac-plugin-detail public-plugin-detail" aria-label={plugin.name + ' 插件详情'}>
      {!onDetailChange && <header className="settings-header">
        <div className="settings-title-group"><Button type="text" size="small" aria-label="返回插件列表" icon={<ArrowLeft size={17} />} disabled={busy} onClick={() => requestLeave(() => { clearDrafts(); setSelected(null) })} />
        <h2 className="public-plugin-detail-title" ref={heading} tabIndex={-1}>{plugin.name}</h2></div>
      </header>}
      {command && !plugin.cleanupPending && (headerActions ? createPortal(favoriteAction, headerActions) : <div className="public-detail-local-favorite">{favoriteAction}</div>)}
      <dl className="public-plugin-detail-list">
      <dt className="public-detail-name-term">启动</dt><dd className="public-detail-name-value">
      {command && !plugin.cleanupPending ? <form className="public-command-row" aria-label="启动命令配置" noValidate onSubmit={e => {
        e.preventDefault()
        if (!disabled && !invalidCommand && commandDraft !== null && !settingsDirty) void mutate(() => client.command({ pluginId: plugin.pluginId, commandId: command.id, nameOverride: commandName === command.defaultName ? null : commandName, favorite: command.favorite, expectedRevision: snapshot.revision }), '启动名称已保存。', true)
      }}>

        {plugin.commands.length > 1 ? <div className="mac-plugin-field"><label htmlFor="mac-plugin-command">选择命令</label><Select id="mac-plugin-command" aria-label="选择命令" value={command.id} disabled={busy} options={plugin.commands.map(c => ({ value: c.id, label: `${c.id} · /${c.name}` }))} onChange={id => requestLeave(() => { clearDrafts(); setSelectedCommand(id) })} /></div> : null}
        <div className="public-detail-name-control"><Input id="mac-plugin-command-name" aria-label="启动名称" prefix="/" placeholder={command.defaultName} value={commandDraft ?? command.name} disabled={disabled || settingsDirty} aria-invalid={commandDraft !== null && invalidCommand} aria-describedby={commandDraft !== null && invalidCommand ? "launcher-status-message" : undefined} onChange={e => { setCommandDraft(e.target.value); setNotice(''); setError('') }} /><Button disabled={disabled || settingsDirty || (commandDraft ?? command.name) === command.defaultName} onClick={() => setCommandDraft(command.defaultName)} aria-label="恢复默认名称">初始化</Button>
        </div>
        {commandShortcuts ? <>
          <div className="public-command-hotkey">
            <HotkeyRecorderInput key={JSON.stringify([plugin.pluginId,command.id,snapshot.revision])} id="mac-plugin-command-shortcut" label="命令快捷键"
              platform="macos" allowDoubleTap={false} disabled={disabled || dirty} value={command.hotkey ?? ''} onRecordingPhase={onRecordingPhase}
              onCommit={hotkey => mutate(() => client.command({pluginId:plugin.pluginId,commandId:command.id,nameOverride:command.nameOverride,
                favorite:command.favorite,expectedRevision:snapshot.revision,shortcut:{hotkey}}),'命令快捷键已保存。',false,true)} />
            <Button aria-label="清除命令快捷键" disabled={!command.hotkey || disabled || dirty} onClick={()=>void mutate(()=>client.command({
              pluginId:plugin.pluginId,commandId:command.id,nameOverride:command.nameOverride,favorite:command.favorite,expectedRevision:snapshot.revision,shortcut:{hotkey:null}
            }),'已清除命令快捷键。',false,true)}>清除</Button>
          </div>
          <span className="public-command-feedback">{command.hotkeyActive ? '此命令快捷键已生效。' : command.hotkeyActive === false ? '系统无法注册此快捷键，请尝试其他组合。' : command.hotkey ? '已保存，当前宿主尚未注册此命令快捷键。' : '未设置命令快捷键'}</span>
        </> : null}
        <div hidden={commandDraft === null} className="mac-detail-command-actions"><Button type="primary" htmlType="submit" disabled={disabled || settingsDirty || commandDraft === null || invalidCommand}>保存启动名称</Button><Button disabled={busy || commandDraft === null} onClick={() => setCommandDraft(null)}>取消名称修改</Button></div>
      </form> : '无可用启动命令'}</dd>
      {plugin.pluginId === 'com.uipilot.translate' && selectionClient && !plugin.cleanupPending && <><dt>划词翻译快捷键</dt><dd><TranslationSelectionHotkey key={snapshot.revision} client={selectionClient} platform="macos" macPanelAvailable={panels} disabled={disabled || dirty} onRecordingPhase={onRecordingPhase} /></dd></>}
      <dt>版本号</dt><dd>{plugin.version}</dd>
      <dt>插件说明</dt><dd className="public-detail-description">{plugin.description || '暂无插件说明'}</dd>
      <dt>启用状态</dt><dd><label className="mac-plugin-switch"><span>{plugin.fault ? '重新启用' : '保存启用配置'}</span><ConfigurationSwitch aria-label={plugin.fault ? '重新启用' : '保存启用配置'} checked={plugin.enabled} busy={busy} disabled={configurationBlocked || dirty || !!plugin.cleanupPending} onChange={enabled => setPluginEnabled(plugin.pluginId, enabled)} /></label>
      {plugin.fault && <p>插件因连续运行故障已停用。再次启用时会检查 Runtime 是否就绪。</p>}
      <p className="mac-plugin-runtime-note">{fileWindow(plugin) && !canRun(plugin) ? windowAvailability : platformHint}</p></dd>
      <dt>权限列表</dt><dd>{plugin.permissions.length ? <section aria-label="插件权限">{plugin.permissions.map(p => separateGrant(p.permission)
          ? <div key={p.permission}>{permissionSummary(p.permission)} · {p.granted ? '已开启' : '已关闭'}</div>
          : grantControl(p))}
        {plugin.permissions.some(p => p.permission === 'clipboard.history.read') && <p className="public-clipboard-history-notice">{CLIPBOARD_HISTORY_NOTICE}</p>}
      </section> : '无额外权限'}</dd>
      {!!plugin.httpsHosts?.length && <><dt>网络 Host</dt><dd><ul className="public-plugin-detail-items">{plugin.httpsHosts.map(host => <li key={host}><code>{host}</code></li>)}</ul></dd></>}
      {plugin.permissions.some(p => p.permission === 'network.https') && <><dt>网络访问权限</dt><dd>{plugin.permissions.filter(p => p.permission === 'network.https').map(grantControl)}
        <CredentialBindings credentials={plugin.networkCredentials ?? []} /></dd></>}
      {plugin.permissions.some(p => p.permission === 'selection.read') && <><dt>读取选中文字</dt><dd>{plugin.permissions.filter(p => p.permission === 'selection.read').map(grantControl)}</dd></>}
      {plugin.permissions.some(p => p.permission.startsWith('credentials.')) && <><dt>主程序密钥</dt><dd>{plugin.permissions.filter(p => p.permission.startsWith('credentials.')).map(grantControl)}</dd></>}
      {!plugin.cleanupPending && plugin.secretFields?.length && client.secretStatus ? <><dt>凭据设置</dt><dd><section aria-label="密钥配置"><p className="public-secret-help">仅显示钥匙串配置状态。留空不会删除已存凭据。</p>
        {plugin.secretFields.map(field => <div key={field.key} className="mac-plugin-switch"><span>{field.label} <code>{field.key}</code></span>
          <div className="mac-plugin-form-actions">
            <Button aria-label={`检查密钥状态：${field.label}`} disabled={disabled} onClick={() => void checkSecret(field)}>检查状态</Button>
            {client.changeSecret ? <>
              <Button aria-label={`设置密钥：${field.label}`} disabled={disabled} onClick={() => requestLeave(() => setSecretEdit({ ...field, pluginId: plugin.pluginId, revision: snapshot.revision, mode: 'set', value: '' }))}>设置</Button>
              <Button danger aria-label={`清除密钥：${field.label}`} disabled={disabled} onClick={() => requestLeave(() => setSecretEdit({ ...field, pluginId: plugin.pluginId, revision: snapshot.revision, mode: 'clear', value: '' }))}>清除</Button>
            </> : null}
          </div>
        </div>)}
      </section></dd></> : null}
      <dt>插件所在目录</dt><dd className="public-detail-directory">由宿主管理，无独立插件目录</dd>
      <dt>插件 ID</dt><dd><code>{plugin.pluginId}</code></dd>
      </dl>
      {plugin.cleanupPending ? <p>插件已停用。继续清理后，安装、设置、私有存储和钥匙串密钥将一并移除。</p> : <>
      {mainResults && (!initialTarget || initialTarget.pluginId === plugin.pluginId) && client.historyFolder && plugin.enabled && !plugin.cleanupPending &&
        ['ui.panel','clipboard.history.read'].every(key => plugin.permissions.some(p => p.permission === key && p.granted)) &&
        <HistoryFolderSettings key={JSON.stringify([plugin.pluginId,snapshot.revision])} pluginId={plugin.pluginId}
          revision={snapshot.revision} run={client.historyFolder} disabled={disabled || dirty} onIssue={setFolderIssue} />}
      {plugin.settings.length || settingsReview ? <form className="public-ordinary-settings" aria-label="普通设置" noValidate onSubmit={e => { e.preventDefault(); void saveOrRereadSettings() }}>
        <h3>普通设置</h3>
        {settingsHint && <p>{settingsHint}</p>}
        {plugin.settings.map((d, index) => {
          const value = drafts.has(d.key) ? drafts.get(d.key)! : effectiveValue(d, plugin.values)
          const id = `mac-plugin-setting-${index}`
          let bad = false; if (drafts.has(d.key)) try { parseValue(d, drafts.get(d.key)!) } catch { bad = true }
          const change = (value: string | boolean) => { setDrafts(current => new Map(current).set(d.key, value)); setNotice('') }
          return <div className="public-ordinary-setting" key={d.key}><label htmlFor={id}>{d.label} <code>{d.key}</code></label>
            {value === undefined && !drafts.has(d.key) && <span className="public-settings-help">未设置</span>}
            {d.type === 'boolean' ? <Switch id={id} aria-label={d.label} checked={value === true} disabled={settingsReadonly} onChange={change} />
              : d.type === 'select' ? <Select id={id} aria-label={d.label} aria-invalid={bad} aria-describedby={bad ? "launcher-status-message" : undefined} value={value === undefined ? undefined : String(value)} placeholder="请选择" disabled={settingsReadonly} options={[...d.options]} onChange={change} />
              : d.type === 'text' ? <Input.TextArea id={id} aria-label={d.label} aria-invalid={bad} aria-describedby={bad ? "launcher-status-message" : undefined} value={value === undefined ? '' : String(value)} placeholder="输入文本" rows={2} disabled={settingsReadonly} onChange={e => change(e.target.value)} />
              : <Input id={id} aria-label={d.label} aria-invalid={bad} aria-describedby={bad ? "launcher-status-message" : undefined} value={value === undefined ? '' : String(value)} placeholder="输入数字" inputMode="decimal" disabled={settingsReadonly} onChange={e => change(e.target.value)} />}
            {d.type === 'number' && (d.min !== undefined || d.max !== undefined || d.step !== undefined) && <span className="public-settings-help">{[d.min !== undefined && `最小 ${d.min}`, d.max !== undefined && `最大 ${d.max}`, d.step !== undefined && `步长提示 ${d.step}`].filter(Boolean).join(' · ')}</span>}
          </div>
        })}
        <div className="public-settings-actions"><Button htmlType="submit" type="primary" disabled={!canSaveSettings}>保存设置</Button><Button disabled={busy || settingsReview?.unread || !drafts.size} onClick={() => { clearDrafts(); setError(''); setNotice('已取消修改') }}>取消修改</Button>{settingsReview?.unread && <Button disabled={busy} onClick={() => void saveOrRereadSettings(true)}>重新读取普通设置</Button>}</div>
      </form> : null}
      </>}
      <div className="public-plugin-recovery"><div className="public-recovery-actions">
      {!plugin.cleanupPending && <Button disabled={disabled} onClick={event => { const trigger = event.currentTarget; requestLeave(() => void choose('directory', trigger, plugin.pluginId, true)) }}>重新载入</Button>}
      {client.diagnose && client.copyDiagnostic && <Button disabled={busy} onClick={async () => {
          if (!begin()) return
          const epoch = generation.current
          try {
            const next = await client.diagnose!(plugin.pluginId)
            if (owns(epoch) && detailOwner.current === plugin.pluginId) setReport(next)
          } catch { if (owns(epoch)) { setReport(null); setError('无法读取诊断，请刷新后重试。') } }
          finally { finish(epoch) }
        }}>查看诊断</Button>}
      <Button danger disabled={disabled || (plugin.cleanupPending && !client.purge)} onClick={() => requestLeave(() => {
        clearDrafts(); setRemoveOpen({ pluginId: plugin.pluginId, revision: snapshot.revision, all: !!plugin.cleanupPending })
      })}>{plugin.cleanupPending ? '继续清理' : '移除插件'}</Button>
      <Button aria-label="刷新插件列表" icon={<RefreshCw size={16} />} disabled={busy || !client} onClick={() => settingsReview?.unread ? void saveOrRereadSettings(true) : requestLeave(() => { clearDrafts(); void reload() })}>刷新</Button>
      <Button icon={<FolderOpen size={16} />} disabled={disabled} onClick={event => { const trigger = event.currentTarget; requestLeave(() => void choose('directory', trigger, selected)) }}>从开发目录更新</Button>
      <Button type="primary" icon={<Upload size={16} />} disabled={disabled} onClick={event => { const trigger = event.currentTarget; requestLeave(() => void choose('archive', trigger)) }}>导入插件包</Button>
      </div>
      {report?.pluginId === plugin.pluginId && <section className="public-diagnostic-preview" aria-label="插件诊断">
          <p>{report.state === null ? '安装状态尚未确认。' : '诊断记录安装和启用配置。'}请核对插件标识和版本后复制。</p>
          <Input.TextArea readOnly aria-label="诊断 JSON 预览" value={formatPublicPluginDiagnostics(report)} rows={10} />
          <Button disabled={busy} onClick={async () => {
            if (!begin()) return
            const epoch = generation.current
            try { await client.copyDiagnostic!(report); if (owns(epoch)) setNotice('已复制预览中的诊断。') }
            catch { if (owns(epoch)) setError('无法复制诊断，请重试。') }
            finally { finish(epoch) }
          }}>复制此诊断</Button>
      </section>}</div>
    </section> : <p>插件已不在当前安装清单中，请返回列表。</p>}
    <Modal title="放弃未保存修改？" open={!!leave} onCancel={() => setLeave(null)} footer={<><Button onClick={() => setLeave(null)}>取消</Button><Button danger onClick={() => { const action = leave; setLeave(null); clearDrafts(); action?.() }}>放弃修改</Button></>}><p>尚未保存的修改将被放弃。</p></Modal>
    {(prepared || installOutcome) && <PluginInstallDialog outcome={installOutcome} operation={batch ? 'batch' : refreshPreview ? 'developmentRefresh' : installed ? 'replace' : 'install'}
      plugin={prepared && !batch ? { ...prepared.plugin, previousVersion: installed?.version } : undefined} busy={busy} canConfirm={previewCurrent}
      onCommit={() => void commit()} onCancel={installOutcome ? dismissInstallOutcome : () => void cancel()}>
      {!prepared ? null : !previewCurrent ? <p>插件清单已变化，请取消并重新选择。</p> : batch ? <>
        {batch.previews.map(item => {
          const previous = snapshot?.plugins.find(p => p.pluginId === item.plugin.pluginId)
          return <section key={item.token}><h4>{item.plugin.name} · {previous ? `替换 ${previous.version} → ` : '安装 '}{item.plugin.version}</h4>
            <InstallPermissions prepared={item} installed={previous} /></section>
        })}
        {batch.rejected.length > 0 && <><h4>将跳过</h4><ul>{batch.rejected.map((r, i) => <li key={i}>{r.file}：{message(r.reason)}</li>)}</ul></>}
      </> : <>
        {refreshPreview && <p>已核对插件标识和版本。提交前需要确认此目录的 Runtime 就绪。</p>}
        {fileWindow(prepared.plugin) && !canRun(prepared.plugin) ? <p>{windowAvailability}</p> : !canRun(prepared.plugin) && <p>当前 Mac 暂不能运行此插件。</p>}
        <InstallPermissions prepared={prepared} installed={installed} />
      </>}
    </PluginInstallDialog>}
    <Modal title="确认开启权限" open={!!consent} destroyOnHidden onCancel={()=>setConsent(null)} cancelText="取消" okText="确认开启" onOk={()=>{
      if(!client || !consent || currentConsent.current!==consent) return
      currentConsent.current=null
      setConsent(null)
      void mutate(()=>client.permission({pluginId:consent.pluginId,permission:consent.permission,granted:true,expectedRevision:consent.revision}),'权限配置已保存。')
    }}>
      <p>{plugin?.name}（{consent?.pluginId}）</p><p>{consent?.scope}</p>
      {consent?.permission==='credentials.youdaoTranslation' && <p>使用官方服务可能消耗 API 额度。授权后仍需在密钥配置中启用该服务。</p>}
    </Modal>
    <Modal title={secretEdit?.mode === 'clear' ? '清除密钥' : '设置密钥'} open={!!secretEdit} destroyOnHidden
      onCancel={() => setSecretEdit(null)} footer={<><Button onClick={() => setSecretEdit(null)}>取消</Button>
        <Button type="primary" danger={secretEdit?.mode === 'clear'}
          disabled={disabled || !secretEdit || (secretEdit.mode === 'set' && (!secretEdit.value || new TextEncoder().encode(secretEdit.value).length > 65536))}
          onClick={() => {
            if (!secretEdit || liveSecretEdit.current !== secretEdit || !plugin || !snapshot || !client?.changeSecret) return
            if (secretEdit.pluginId !== plugin.pluginId || secretEdit.revision !== snapshot.revision ||
              (initialTarget && handledTarget.current !== initialTarget)) {
              setSecretEdit(null); setError(errors.pluginManagementStale); return
            }
            const change = secretEdit.mode === 'set' ? { operation: 'set' as const, value: secretEdit.value } : { operation: 'clear' as const }
            const input = { pluginId: secretEdit.pluginId, key: secretEdit.key, expectedRevision: secretEdit.revision, change }
            const changeSecret = client.changeSecret
            liveSecretEdit.current = null
            setSecretEdit(null)
            void mutate(() => changeSecret(input), secretEdit.mode === 'clear' ? '密钥已清除。' : '密钥已保存。')
          }}>{secretEdit?.mode === 'clear' ? '确认清除' : '保存密钥'}</Button></>}>
      {secretEdit?.mode === 'set' ? <div className="mac-plugin-field"><label htmlFor="mac-plugin-secret">{secretEdit.label}</label>
        <Input id="mac-plugin-secret" type="password" autoComplete="new-password" value={secretEdit.value}
          onChange={event => { if (liveSecretEdit.current === secretEdit) setSecretEdit({ ...secretEdit, value: event.target.value }) }} />
        <small>最多 64 KiB，留空不会清除已保存的密钥。</small></div>
        : secretEdit ? <p>从钥匙串中清除「{secretEdit.label}」？</p> : null}
    </Modal>
    <Modal title={plugin?.cleanupPending ? '继续清理插件数据' : '移除插件'} open={!!removeOpen} onCancel={() => setRemoveOpen(null)}
      footer={<><Button onClick={() => setRemoveOpen(null)}>取消</Button><Button danger disabled={disabled || (removeAll && !client?.purge)} onClick={() => {
        if (!removeOpen || liveRemoval.current !== removeOpen || !client) return
        const remove = removeAll ? client.purge : client.remove
        if (!remove) return
        liveRemoval.current = null
        setRemoveOpen(null)
        void mutate(() => remove({ pluginId: removeOpen.pluginId, expectedRevision: removeOpen.revision }),
          removeAll ? '插件安装、设置、私有存储和密钥已移除。' : '安装和普通设置已移除，插件存储数据已保留。')
      }}>{removeAll ? '确认全部卸载' : '移除安装和设置'}</Button></>}>
      {client?.purge && !plugin?.cleanupPending ? <Checkbox checked={removeAll} onChange={event => { if (removeOpen && liveRemoval.current === removeOpen) setRemoveOpen({ ...removeOpen, all: event.target.checked }) }}>同时清除私有存储和钥匙串密钥</Checkbox> : null}
      <p>{removeAll ? `将移除 ${plugin?.name} 的安装、设置、私有存储和已记录的钥匙串密钥。此操作无法撤销。` :
        `移除 ${plugin?.name} 的安装和普通设置，保留插件存储数据和钥匙串密钥。再次安装时需要重新确认权限。`}</p>
    </Modal>
  </section>
}
