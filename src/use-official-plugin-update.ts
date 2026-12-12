import { useEffect, useRef, useState } from 'react'
import { installationPermissionGrants } from './host-credential-permissions'
import { parseU64Decimal, type LauncherClient, type PublicPluginPrepareSummary } from './protocol'
import type { InstallOutcome } from './plugin-install-dialog'
import type { PluginUpdate } from './update-client'

interface Entry {
  candidate: PluginUpdate
  preview?: PublicPluginPrepareSummary
  reason?: string
}

const unchanged = new Set(['pluginInUse', 'runtimeNotReady', 'permissionDenied', 'installNotCommitted', 'nameConflict', 'invalidPackage'])
function code(error: unknown) {
  return error && typeof error === 'object' && 'code' in error ? String(error.code) : ''
}

// Tokens belong to one invocation of the dialog, never to a cached offer.
export function useOfficialPluginUpdate(client: LauncherClient, reload: (reportError: boolean) => Promise<void>) {
  const [entries, setEntries] = useState<Entry[] | null>(null)
  const [approved, setApproved] = useState<string[]>([])
  const [outcome, setOutcome] = useState<InstallOutcome | null>(null)
  const [busy, setBusy] = useState(false)
  const owner = useRef(0)
  const phase = useRef<'closed' | 'preparing' | 'preview' | 'committing' | 'result'>('closed')
  const revision = useRef('')
  const trigger = useRef<HTMLElement | null>(null)
  const tokens = useRef(new Set<string>())
  const cancel = (token: string) => {
    tokens.current.delete(token)
    void client.cancelPublicPlugin({ token }).catch(() => {})
  }
  useEffect(() => () => {
    ++owner.current
    for (const token of tokens.current) cancel(token)
  }, [client])

  function close() {
    if (phase.current === 'committing') return
    ++owner.current
    for (const token of tokens.current) cancel(token)
    phase.current = 'closed'
    setEntries(null)
    setApproved([])
    setOutcome(null)
    const origin = trigger.current
    const fallback = origin?.closest('.public-plugin-inventory')?.querySelector<HTMLInputElement>('.public-plugin-filter input')
    const epoch = owner.current
    requestAnimationFrame(() => {
      if (epoch !== owner.current) return
      if (origin?.isConnected && !origin.matches(':disabled')) origin.focus()
      else if (fallback?.isConnected) fallback.focus()
    })
  }

  async function prepare(candidates: PluginUpdate[], inventoryRevision: string, origin: HTMLElement) {
    if (phase.current !== 'closed' || !client.prepareOfficialPluginUpdate) return
    const epoch = ++owner.current
    trigger.current = origin
    revision.current = inventoryRevision
    phase.current = 'preparing'
    setEntries([])
    const items: Entry[] = []
    for (const candidate of candidates) {
      try {
        const { pluginId, candidateId, switchSource } = candidate
        const preview = await client.prepareOfficialPluginUpdate({ pluginId, candidateId, switchSource, expectedInventoryRevision: inventoryRevision })
        if (epoch !== owner.current) { cancel(preview.token); return }
        if (!preview.sourceVerified || preview.operation !== 'replace' || preview.pluginId !== pluginId ||
            preview.previousVersion !== candidate.currentVersion || preview.version !== candidate.version) {
          cancel(preview.token)
          items.push({ candidate, reason: '目标已变化，请重新检查。' })
          continue
        }
        tokens.current.add(preview.token)
        items.push({ candidate, preview })
      } catch {
        if (epoch !== owner.current) return
        items.push({ candidate, reason: '无法验证当前安装或缓存，请重新检查。' })
      }
    }
    phase.current = 'preview'
    setEntries(items)
  }

  async function commit() {
    if (!entries || phase.current !== 'preview' || !approved.length) return
    phase.current = 'committing'
    const epoch = owner.current
    setBusy(true)
    let success = 0
    let stopped = false
    const details: string[] = []
    for (const { candidate, preview, reason } of entries) {
      if (epoch !== owner.current) return
      if (!preview) { details.push(candidate.pluginId + ' · ' + reason); continue }
      const { token, name, permissions } = preview
      if (!approved.includes(token) || stopped) {
        cancel(token)
        details.push(name + (approved.includes(token) ? ' · 未执行' : ' · 未批准，已跳过'))
        continue
      }
      tokens.current.delete(token)
      try {
        const next = await client.commitPublicPlugin({ input: { token,
          permissionGrants: installationPermissionGrants(permissions), expectedInventoryRevision: revision.current } })
        const parsed = parseU64Decimal(next)
        if (!parsed || BigInt(parsed) <= BigInt(revision.current)) throw new Error('invalid revision')
        revision.current = parsed
        success++
        details.push(name + (candidate.switchSource && preview.previousVersion === preview.version
          ? ' · 已切换到官方来源'
          : ' · 已更新至 ' + preview.version))
      } catch (failure) {
        cancel(token)
        const error = code(failure)
        stopped = !unchanged.has(error)
        const message = error === 'pluginInUse' ? '延期，请关闭相关窗口、面板或结束计时后重试'
          : error === 'staleInventory' ? '清单已改变，请重新预览'
          : error === 'invalidToken' || error === 'expiredToken' ? '预览已过期，请重新确认'
          : stopped ? '待核对，请刷新清单' : '更新失败，已保留原版本'
        details.push(name + ' · ' + message)
      }
    }
    if (epoch !== owner.current) return
    let message = '已更新 ' + success + ' 个插件，共批准 ' + approved.length + ' 个。'
    try { await reload(false) } catch { message += ' 无法刷新当前列表，请手动刷新后核对。' }
    if (epoch !== owner.current) return
    setOutcome({ title: '插件更新结果', tone: success === approved.length ? 'success' : 'error', message, details })
    setBusy(false)
    phase.current = 'result'
  }

  return { entries, approved, setApproved, outcome, busy, prepare, close, commit }
}
