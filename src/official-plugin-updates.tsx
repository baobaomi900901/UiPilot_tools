import { Button, Checkbox } from 'antd'
import { useEffect, useLayoutEffect, useState, type ReactNode } from 'react'
import type { LauncherClient } from './protocol'
import type { PluginManagementStatus } from './public-plugin-panel'
import { PluginInstallDialog } from './plugin-install-dialog'
import { useOfficialPluginUpdate, type OfficialUpdateDriver } from './use-official-plugin-update'
import { useUpdates, type PluginUpdate } from './update-client'
import './official-plugins.css'

function PluginDownload({ item, newer, disabled, onDownload }: {
  item: PluginUpdate
  newer: boolean
  disabled: boolean
  onDownload: (candidateId: string) => void
}) {
  const version = newer ? ' v' + item.version : ''
  if (item.status === 'incompatible') return <span>{newer && 'v' + item.version + ' '}需要 UiPilot {item.minimumHostVersion} 或更高版本</span>
  if (item.status === 'downloading') return <span>正在下载{version}{item.progress == null ? '' : ' · ' + item.progress + '%'}</span>
  const label = item.status === 'failed' ? '重试下载' : newer ? '下载' : item.switchSource ? '切换到官方版本' : '下载更新'
  return <Button disabled={disabled} size="small" onClick={() => onDownload(item.candidateId)}>{label}{version}</Button>
}

const updateFeedback = {
  check: { pending: '正在检查更新', done: '已检查更新' },
  download: { pending: '正在下载插件更新', done: '已下载插件更新' },
  later: { pending: '正在推迟更新提醒', done: '已推迟更新提醒' },
}

export function OfficialPluginUpdates<T extends { token: string }>({
  client, items, revision, driver, permissions, reload, disabled, onStatusChange, onDialogChange, showEmpty = false,
}: {
  client: LauncherClient
  items: readonly { pluginId: string; name: string; version: string }[]
  revision: string
  driver: OfficialUpdateDriver<T>
  permissions: (preview: T) => ReactNode
  onDialogChange?: (open: boolean) => void
  reload: (reportError: boolean) => Promise<void>
  disabled: boolean
  showEmpty?: boolean
  onStatusChange?: (status: PluginManagementStatus) => void
}) {
  const { state, act, error } = useUpdates(client)
  const update = useOfficialPluginUpdate(driver, reload)
  const dialogOpen = !!update.entries
  useLayoutEffect(() => {
    onDialogChange?.(dialogOpen)
    return () => onDialogChange?.(false)
  }, [dialogOpen, onDialogChange])
  const [activity, setActivity] = useState<{ action: keyof typeof updateFeedback; pending: boolean }>()
  const feedback = activity && updateFeedback[activity.action]
  const report = !activity?.pending && activity?.action === 'check' && state?.message
  const pluginError = activity && !activity.pending && activity.action !== 'later' && state?.pluginError
  const failure = error || (pluginError && '官方插件' + pluginError)
  const message = failure || report || (activity?.pending ? feedback?.pending : feedback?.done) || ''
  const tone = failure ? 'error' : report || activity?.pending || !activity ? 'default' : 'success'
  useEffect(() => {
    onStatusChange?.({ message, tone })
  }, [onStatusChange, message, tone])
  useEffect(() => () => onStatusChange?.({ message: '', tone: 'default' }), [onStatusChange])
  const run = async (action: keyof typeof updateFeedback, candidateId?: string) => {
    setActivity({ action, pending: true })
    await act(action, candidateId)
    setActivity({ action, pending: false })
  }
  const download = (id: string) => void run('download', id)
  const candidates = (state?.plugins ?? []).filter(item => items.some(plugin =>
    plugin.pluginId === item.pluginId && plugin.version === item.currentVersion))
  const ready = candidates.filter(item => item.status === 'ready')
  if ((!state || (!showEmpty && !candidates.length)) && !update.entries) return null
  const locked = disabled || !!update.entries
  const networkBusy = locked || activity?.pending || !!state?.busy
  return <section className="official-update-list" aria-label="官方插件更新">
    <div className="official-update-line">
      <strong>官方插件更新 · {ready.length} 个已就绪</strong>
      <Button size="small" disabled={networkBusy} onClick={() => void run('check')}>检查更新</Button>
      <Button size="small" type="primary" disabled={locked || !ready.length}
        onClick={event => void update.prepare(ready, revision, event.currentTarget)}>查看更新</Button>
    </div>
    {candidates.map(item => {
      const newer = item.status === 'ready' && state?.newer?.find(next => next.pluginId === item.pluginId)
      return <div className="official-update-line" key={item.candidateId}>
        <span>{items.find(plugin => plugin.pluginId === item.pluginId)?.name} · {item.switchSource && item.currentVersion === item.version
          ? 'v' + item.version
          : item.currentVersion + ' → ' + item.version}</span>
        {item.status === 'ready' ? <>
          <span>{item.switchSource ? '待确认切换来源' : '已就绪'}</span>
          {!item.later && <Button size="small" type="text" disabled={locked || activity?.pending} onClick={() => void run('later', item.candidateId)}>稍后</Button>}
          {newer && <PluginDownload item={newer} newer disabled={networkBusy} onDownload={download} />}
        </> : <PluginDownload item={item} newer={false} disabled={networkBusy} onDownload={download} />}
      </div>
    })}
    {update.entries && <PluginInstallDialog operation="official" outcome={update.outcome}
      busy={update.busy} canConfirm={update.approved.length > 0} onCancel={update.close} onCommit={() => void update.commit()}>
      {!update.entries.length && <span role="status">正在核对插件和权限…</span>}
      {update.entries.map(({ candidate, preview, reason }) => {
        if (!preview) return <p key={candidate.candidateId}>{candidate.pluginId} · {reason}</p>
        const name = driver.name(preview)
        return <section className="official-update-entry" key={candidate.candidateId}>
          <strong>{name} · {candidate.switchSource && candidate.currentVersion === candidate.version
            ? 'v' + candidate.version + ' · 切换到官方来源'
            : candidate.currentVersion + ' → ' + candidate.version}</strong>
          {candidate.switchSource && <p>确认后，后续更新将来自官方目录。若插件内容不同，将替换为已验证的官方包。</p>}
          <p className="official-update-notes">{candidate.notes}</p>
          {permissions(preview)}
          <Checkbox disabled={update.busy} aria-label={`批准更新 ${name}`} checked={update.approved.includes(preview.token)}
            onChange={event => {
              const checked = event.target.checked
              update.setApproved(tokens => checked ? [...tokens, preview.token] : tokens.filter(token => token !== preview.token))
            }}>
            {candidate.switchSource ? '同意切换到官方版本并确认以上权限' : '同意更新并确认以上权限'}
          </Checkbox>
        </section>
      })}
    </PluginInstallDialog>}
  </section>
}
