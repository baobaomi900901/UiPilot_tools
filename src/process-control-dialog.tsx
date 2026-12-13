import { Button } from 'antd'
import { useLayoutEffect, useRef } from 'react'
import type { ProcessConfirmation } from './protocol'

export function ProcessStopDialog({ target, force, members, pluginId, stopping = false, cancel, confirm }: {
  target: { name: string; pid: number; path?: string | null }
  members?: readonly { name: string; pid: number }[]
  force: boolean
  pluginId?: string
  stopping?: boolean
  cancel: () => void
  confirm: () => void
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  const cancelButton = useRef<HTMLButtonElement>(null)
  useLayoutEffect(() => {
    const element = dialog.current
    element?.showModal()
    cancelButton.current?.focus()
    return () => element?.close()
  }, [])
  const label = force ? '强制终止' : '终止'
  return <dialog ref={dialog} className="process-control-dialog" aria-labelledby="process-stop-heading"
    onKeyDown={event => event.stopPropagation()}
    onCancel={event => { event.preventDefault(); cancel() }}>
    <h2 id="process-stop-heading">{label}进程？</h2>
    <p>{pluginId ? `${pluginId} 请求${label} ` : `${label} `}<bdi>{target.name}</bdi>（{members ? `${members.length} 个进程` : `PID ${target.pid}`}）。</p>
    {target.path && <p className="process-stop-path"><bdi>{target.path}</bdi></p>}
    {members && <ul className="process-stop-members">{members.map(member =>
      <li key={member.pid}><bdi>{member.name}</bdi>（PID {member.pid}）</li>,
    )}</ul>}
    {force && <p>未保存的更改可能丢失。</p>}
    <div className="process-control-actions">
      <Button ref={cancelButton} disabled={stopping} onClick={cancel}>取消</Button>
      <Button type="primary" danger loading={stopping} onClick={confirm}>确认{label}</Button>
    </div>
  </dialog>
}

export function PluginProcessConfirmation({ target, pluginId, decide }: {
  target: ProcessConfirmation
  pluginId?: string
  decide: (confirmed: boolean) => void
}) {
  return <ProcessStopDialog target={target} force={target.force} pluginId={pluginId}
    cancel={() => decide(false)} confirm={() => decide(true)} />
}
