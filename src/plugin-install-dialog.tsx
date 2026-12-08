import { Button, Modal } from 'antd'
import { useLayoutEffect, useRef, type ReactNode } from 'react'
import { PluginIcon } from './plugin-icon'

export type InstallOperation = 'install' | 'replace' | 'developmentRefresh' | 'batch'

const operations = {
  batch: { title: '批量安装插件', confirm: '确认批量安装' },
  install: { title: '安装插件', confirm: '确认安装' },
  replace: { title: '替换已安装插件', confirm: '确认替换' },
  developmentRefresh: { title: '重新载入开发目录', confirm: '确认重新载入' },
}

export interface InstallPackageInfo {
  name: string
  iconUrl?: string | null
  version: string
  previousVersion?: string | null
}

export interface InstallOutcome {
  title: string
  message: string
  details?: string[]
  tone: 'success' | 'error'
}

interface PluginInstallDialogProps {
  operation?: InstallOperation
  plugin?: InstallPackageInfo
  outcome?: InstallOutcome | null
  busy: boolean
  canConfirm?: boolean
  children: ReactNode
  onCommit: () => void
  onCancel: () => void
}

export function PluginInstallDialog({ operation = 'install', plugin, outcome, busy, canConfirm = true, children, onCommit, onCancel }: PluginInstallDialogProps) {
  const firstAction = useRef<HTMLButtonElement>(null)
  useLayoutEffect(() => { firstAction.current?.focus() }, [outcome])
  return <div onKeyDown={event => event.stopPropagation()} onKeyDownCapture={event => {
    if ((event.key === 'Enter' || event.key === 'Escape') && (event.repeat || event.nativeEvent.isComposing || event.nativeEvent.keyCode === 229)) {
      event.preventDefault()
      event.stopPropagation()
      return
    }
    if (event.key === 'Escape') {
      event.preventDefault()
      event.stopPropagation()
      if (!busy) onCancel()
    }
  }}>
    <Modal open centered className="public-plugin-confirmation plugin-install-dialog" title={outcome?.title ?? operations[operation].title}
      closable={!busy} mask={{ closable: false }} keyboard={false} onCancel={onCancel}
      focusable={{ trap: true, focusTriggerAfterClose: false }}
      footer={outcome ? <Button autoInsertSpace={false} type="primary" ref={firstAction} onClick={onCancel}>完成</Button> : <>
        <Button autoInsertSpace={false} ref={firstAction} aria-label="取消安装" disabled={busy} onClick={onCancel}>取消</Button>
        <Button type="primary" loading={busy} disabled={busy || !canConfirm} onClick={onCommit}>{operations[operation].confirm}</Button>
      </>}>
      {outcome ? <><p className={`plugin-install-${outcome.tone}`} role={outcome.tone === 'error' ? 'alert' : 'status'}>{outcome.message}</p>{outcome.details && <ul>{outcome.details.map((detail, i) => <li key={i}>{detail}</li>)}</ul>}</> : plugin ? <div aria-busy={busy}>
        <p className="plugin-install-name"><PluginIcon iconUrl={plugin.iconUrl} size={32} />{plugin.name}</p>
        {plugin.previousVersion && <p>当前版本：{plugin.previousVersion}</p>}
        <p>目标版本：{plugin.version}</p>
        {children}
      </div> : children}
    </Modal>
  </div>
}
