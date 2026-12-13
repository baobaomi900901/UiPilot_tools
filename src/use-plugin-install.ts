import { useEffect, useRef, useState } from 'react'
import { installationPermissionGrants } from './host-credential-permissions'
import type { InstallOutcome } from './plugin-install-dialog'
import type { LauncherClient, PublicPluginPrepareSummary } from './protocol'

type SourceKind = 'archive' | 'developmentDirectory'
type InstallEntry =
  | { file: string; preview: PublicPluginPrepareSummary }
  | { file: string; reason: string }

interface Selection {
  entries: InstallEntry[]
  revision: string | null
}

function fileName(path: string) {
  return path.split(/[\\/]/).pop() || path
}

function errorCode(error: unknown) {
  return typeof error === 'object' && error !== null && 'code' in error ? error.code : null
}

export function publicPluginRecoveryError(error: unknown): string {
  switch (errorCode(error)) {
    case 'refreshTargetMismatch': return '所选目录不属于当前已安装插件，请重新选择。'
    case 'refreshVersionMismatch': return '版本不同；请返回列表使用选择开发目录或选择插件包更新。'
    case 'staleInventory': return '插件列表已改变，请刷新后重新选择。'
    case 'runtimeNotReady': return '插件未能就绪，请检查插件后重新选择。'
    case 'invalidToken': case 'expiredToken': return '本次确认已失效，请重新选择并确认。'
    case 'permissionDenied': case 'unsupportedPermission': return '无法确认插件权限，请核对后重新选择。'
    case 'nameConflict': return '插件启动键冲突，请核对当前命令后重试。'
    case 'dataCleanupPending': return '插件数据正在清理，请稍后重试。'
    case 'installNotCommitted': return '无法保存插件安装状态，请检查目录后重试。'
    case 'invalidPackage': case 'incompatibleApi': case 'incompatiblePlatform': return '插件包无效或与当前宿主不兼容，请检查后重新选择。'
    default: return '操作未完成，请刷新状态并查看诊断；状态未确认时请重启宿主后核对。'
  }
}

function batchResult(installed: number, details: string[]): InstallOutcome {
  return { title: '批量安装结果', message: `已安装 ${installed} 个，共选择 ${details.length} 个。`, details,
    tone: installed === details.length ? 'success' : 'error' }
}

// The host can report these errors before publishing a package. Any other failure
// may have happened after publication and requires a fresh inventory.
const packageFailures = new Set<unknown>(['runtimeNotReady', 'invalidToken', 'expiredToken', 'permissionDenied',
  'unsupportedPermission', 'nameConflict', 'dataCleanupPending', 'installNotCommitted', 'invalidPackage', 'incompatibleApi', 'incompatiblePlatform'])

export function usePluginInstall(client: LauncherClient, reload: (reportError: boolean) => Promise<void>) {
  const [selection, setSelection] = useState<Selection | null>(null)
  const [outcome, setOutcome] = useState<InstallOutcome | null>(null)
  const [busy, setBusy] = useState(false)
  const pending = useRef(false)
  const epoch = useRef(0)
  const tokens = useRef(new Set<string>())
  const origin = useRef<HTMLElement | null>(null)

  useEffect(() => () => {
    epoch.current++
    for (const token of tokens.current) void client.cancelPublicPlugin({ token }).catch(() => {})
    tokens.current.clear()
  }, [client])

  useEffect(() => {
    if (busy || selection || outcome || !origin.current) return
    if (origin.current.isConnected) origin.current.focus()
    origin.current = null
  }, [busy, selection, outcome])

  function release(token: string) {
    tokens.current.delete(token)
    return client.cancelPublicPlugin({ token })
  }

  async function choose(kind: SourceKind, trigger: HTMLElement) {
    if (pending.current || selection || outcome) return
    const owner = epoch.current
    pending.current = true
    origin.current = trigger
    setBusy(true)
    try {
      const selected = kind === 'archive' ? await client.selectPublicPluginArchive() : await client.selectPublicPluginDirectory()
      const paths = typeof selected === 'string' ? [selected] : selected
      if (owner !== epoch.current || !paths?.length) return
      if (paths.length > 32) {
        setOutcome({ title: '无法导入插件', message: '一次最多选择 32 个插件包，请重新选择。', tone: 'error' })
        return
      }
      let revision: string | null = null
      if (paths.length > 1) {
        try { revision = (await client.listPublicPlugins()).revision }
        catch {
          if (owner === epoch.current) {
            const details = paths.map(path => `${fileName(path)}：未执行`)
            const result = batchResult(0, details)
            setOutcome({ ...result, message: result.message + ' 无法读取插件列表，请刷新后重新选择。' })
          }
          return
        }
      }
      const seen = new Set<string>()
      const entries: InstallEntry[] = []
      for (const path of paths) {
        if (owner !== epoch.current) return
        const file = fileName(path)
        try {
          const preview = await client.preparePublicPlugin({ source: { kind, path } })
          if (owner !== epoch.current) { await release(preview.token).catch(() => {}); return }
          if (seen.has(preview.pluginId)) {
            await release(preview.token).catch(() => {})
            entries.push({ file, reason: '与前面的插件包具有相同的插件 ID' })
          } else {
            tokens.current.add(preview.token)
            seen.add(preview.pluginId)
            entries.push({ file, preview })
          }
        } catch (failure) {
          if (paths.length === 1) throw failure
          entries.push({ file, reason: publicPluginRecoveryError(failure) })
        }
      }
      if (owner !== epoch.current) return
      if (entries.every(entry => 'reason' in entry)) {
        setOutcome(batchResult(0, entries.map(entry => `${entry.file}：跳过，${entry.reason}`)))
      } else {
        setSelection({ entries, revision })
      }
    } catch (failure) {
      if (owner === epoch.current) setOutcome({ title: '无法导入插件', message: publicPluginRecoveryError(failure), tone: 'error' })
    } finally {
      if (owner === epoch.current) { pending.current = false; setBusy(false) }
    }
  }

  async function cancel() {
    if (pending.current) return
    if (outcome) { setOutcome(null); return }
    const owner = epoch.current
    pending.current = true
    setBusy(true)
    const results = await Promise.allSettled([...tokens.current].map(release))
    if (owner !== epoch.current) return
    if (results.some(result => result.status === 'rejected')) {
      setOutcome({ title: '无法取消确认', message: '请重新选择插件。旧确认不会自动执行。', tone: 'error' })
    }
    pending.current = false
    setSelection(null)
    setBusy(false)
  }

  async function confirm() {
    if (!selection || pending.current) return
    const owner = epoch.current
    pending.current = true
    setBusy(true)
    let revision = selection.revision
    let stop = false
    let installed = 0
    const details: string[] = []
    let singleResult: InstallOutcome | undefined
    for (const entry of selection.entries) {
      if (owner !== epoch.current) return
      if ('reason' in entry) { details.push(`${entry.file}：跳过，${entry.reason}`); continue }
      const { preview } = entry
      if (stop) {
        details.push(`${entry.file}：未执行`)
        await release(preview.token).catch(() => {})
        continue
      }
      tokens.current.delete(preview.token)
      try {
        const next = await client.commitPublicPlugin({ input: { token: preview.token,
          permissionGrants: installationPermissionGrants(preview.permissions),
          ...(revision === null ? {} : { expectedInventoryRevision: revision }) } })
        if (revision !== null) revision = next
        installed++
        const title = preview.isUpdate ? '插件已替换' : '插件已安装'
        details.push(`${entry.file}：${title} ${preview.version}`)
        singleResult = { title, message: `${preview.name} ${preview.version}。`, tone: 'success' }
      } catch (failure) {
        const code = errorCode(failure)
        const message = publicPluginRecoveryError(failure)
        stop = !packageFailures.has(code)
        details.push(`${entry.file}：${stop && code !== 'staleInventory' ? '待核对' : '失败'}，${message}`)
        singleResult = { title: preview.isUpdate ? '替换未完成' : '安装未完成', message, tone: 'error' }
        await release(preview.token).catch(() => {})
      }
    }
    if (owner !== epoch.current) return
    const result = selection.revision === null && singleResult ? singleResult : batchResult(installed, details)
    try { await reload(false) }
    catch { result.message += ' 无法刷新当前列表，请手动刷新后核对。' }
    if (owner !== epoch.current) return
    pending.current = false
    setOutcome(result)
    setSelection(null)
    setBusy(false)
  }

  return { selection, outcome, busy, choose, confirm, cancel }
}
