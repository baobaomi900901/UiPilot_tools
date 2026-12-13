import { Button, Tooltip } from 'antd'
import { FolderOpen, RefreshCw, Upload } from 'lucide-react'
import type { ReactNode } from 'react'
import { PluginIcon } from './plugin-icon'
import { BuiltInResultIcon } from './builtin-result-icon'
import type { SwitchableBuiltinFeature } from './protocol'

export function BuiltinInventoryRow({ item, toggle, details }: {
  item: { feature: SwitchableBuiltinFeature; command: string; name: string; nameConflict?: true }
  toggle: ReactNode
  details?: ReactNode
}) {
  return <InventoryRow feature={item.feature} icon={<BuiltInResultIcon kind={item.feature} />}
    name={item.name} command={item.command} status={item.nameConflict ? '命令名冲突' : undefined}
    toggle={toggle} details={details} />
}

export function PluginInventoryHeader({ disabled, refreshDisabled, choosePackage, chooseDirectory, refresh }: {
  disabled: boolean; refreshDisabled: boolean
  choosePackage: (trigger: HTMLElement) => void; chooseDirectory: (trigger: HTMLElement) => void; refresh: () => void
}) {
  return <div className="plugin-inventory-header">
    <h2 id="public-plugin-title">插件</h2>
    <div className="public-install-actions">
      <Tooltip title="选择插件包"><Button aria-label="选择插件包" icon={<Upload aria-hidden size={16} strokeWidth={1.8} />} disabled={disabled} onClick={event => choosePackage(event.currentTarget)}><span className="public-install-label">选择插件包</span></Button></Tooltip>
      <Tooltip title="选择开发目录"><Button aria-label="选择开发目录" icon={<FolderOpen aria-hidden size={16} strokeWidth={1.8} />} disabled={disabled} onClick={event => chooseDirectory(event.currentTarget)}><span className="public-install-label">选择开发目录</span></Button></Tooltip>
      <Tooltip title="刷新"><Button aria-label="刷新" icon={<RefreshCw aria-hidden size={16} strokeWidth={1.8} />} disabled={refreshDisabled} onClick={refresh} /></Tooltip>
    </div>
  </div>
}

export function PluginInventoryRow({ name, iconUrl, commands, status, toggle, details, error }: {
  name: string; iconUrl?: string | null; commands: readonly { id: string; name: string }[]
  status?: string; toggle: ReactNode; details: ReactNode; error?: string | null
}) {
  return <InventoryRow icon={<PluginIcon iconUrl={iconUrl} size={28} />} name={name}
    command={commands[0] && `/${commands[0].name}`} commandCount={commands.length}
    commandTitle={commands.map(c => `${c.id}: /${c.name}`).join(' · ')}
    status={status} toggle={toggle} details={details} error={error} />
}

function InventoryRow({ feature, icon, name, command, commandCount = 1, commandTitle = command, status, toggle, details, error }: {
  feature?: SwitchableBuiltinFeature; icon: ReactNode; name: string
  command?: string; commandCount?: number; commandTitle?: string
  status?: string; toggle: ReactNode; details?: ReactNode; error?: string | null
}) {
  return <article className="plugin-item public-plugin-item" data-builtin-feature={feature} aria-label={feature && `内置功能：${name}`}>
    <div className="public-plugin-icon-cell" aria-hidden="true">{icon}</div>
    <div className="plugin-title-line public-plugin-name"><h3 title={name}>{name}</h3>
      {status && <span className="plugin-fault-label">{status}</span>}
    </div>
    <div className="public-plugin-command" title={commandTitle}>
      {command && <code>{command}</code>}
      {commandCount > 1 && <span className="public-plugin-command-count">+{commandCount - 1}</span>}
    </div>
    <div className="plugin-actions public-plugin-actions">{toggle}</div>
    {details}
    {error && <div className="plugin-row-error public-plugin-row-error" role="alert">{error}</div>}
  </article>
}
