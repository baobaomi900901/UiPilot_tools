import { Button } from 'antd'
import { useLayoutEffect, useRef, useState } from 'react'
import type { FolderEffect, MacPluginManagementClient } from './macos-plugin-management-client'

type Status = 'active' | 'inactive' | 'unavailable'
export function HistoryFolderSettings({pluginId,revision,run,disabled,onIssue}:{
  pluginId:string; revision:string; run:NonNullable<MacPluginManagementClient['historyFolder']>; disabled:boolean; onIssue:(error:boolean)=>void
}) {
  const owner = useRef<object | null>(null)
  const pending = useRef(false)
  const blocked = useRef(disabled)
  useLayoutEffect(() => {blocked.current = disabled}, [disabled])
  const [busy,setBusy] = useState(false)
  const [status,setStatus] = useState<Status | null>(null)
  const [attempt,setAttempt] = useState(0)
  const [error,setError] = useState(false)
  useLayoutEffect(() => {
    onIssue(error)
    return () => onIssue(false)
  }, [error, onIssue])
  useLayoutEffect(() => {
    const current = {}
    owner.current = current
    setStatus(null)
    setError(false)
    void run({pluginId,expectedRevision:revision,effect:{action:'status'}}).then(reply => {
      if (owner.current === current && ['active','inactive','unavailable'].includes(reply.kind)) setStatus(reply.kind as Status)
    }).catch(() => {if (owner.current === current) setError(true)})
    return () => {owner.current = null}
  },[pluginId,revision,run,attempt])
  const change = async (action:'choose'|'revoke') => {
    const current = owner.current
    if (!current || disabled || pending.current) return
    pending.current = true
    setBusy(true)
    setError(false)
    const send = (effect:FolderEffect) => run({pluginId,expectedRevision:revision,effect})
    try {
      let reply = await send({action})
      if (reply.kind === 'selected') {
        if (owner.current !== current || blocked.current) {await send({action:'discard',receipt:reply.receipt}); return}
        reply = await send({action:'confirm',receipt:reply.receipt})
      }
      if (owner.current === current && (reply.kind === 'active' || reply.kind === 'inactive')) setStatus(reply.kind)
    } catch {
      if (owner.current === current) {setStatus(null); setError(true)}
    } finally {
      pending.current = false
      if (owner.current === current) setBusy(false)
    }
  }
  return <section aria-label="文件历史目录">
    <h3>文件历史目录</h3>
    <p>仅在本次 UiPilot 会话中，允许此插件记录所选目录内的文件引用。</p>
    <p role="status">{status === 'active' ? '已授权一个目录。' :
      status === 'inactive' ? '尚未授权目录。' : status === 'unavailable' ? '原目录已不可用，请重新选择或撤销授权。' : '目录授权状态待确认。'}</p>
    <div className="mac-plugin-form-actions">
      {error && <Button disabled={disabled || busy} onClick={() => setAttempt(value => value + 1)}>重新检查目录授权</Button>}
      <Button disabled={disabled || busy || !status} onClick={() => void change('choose')}>{status === 'active' ? '更换目录' : '选择目录'}</Button>
      {(status === 'active' || status === 'unavailable') && <Button disabled={disabled || busy} onClick={() => void change('revoke')}>撤销目录授权</Button>}
    </div>
  </section>
}
