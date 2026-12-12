import { useCallback, useEffect, useRef, useState } from 'react'
import type { LauncherClient } from './protocol'

export interface UpdateCandidate {
  version: string
  candidateId: string
  notes: string
  status: 'available' | 'ready' | 'downloading' | 'incompatible' | 'failed'
  progress: number | null
  later: boolean
}
export interface PluginUpdate extends UpdateCandidate {
  pluginId: string
  currentVersion: string
  minimumHostVersion: string
  switchSource: boolean
}
export interface UpdateState {
  revision: number
  currentVersion: string
  automatic: boolean
  busy: boolean
  message: string
  appError?: string | null
  pluginError?: string | null
  app: UpdateCandidate | null
  plugins: PluginUpdate[]
  /** Higher versions offered alongside a ready package. Empty pluginId denotes UiPilot. */
  newer?: PluginUpdate[]
}
export interface UpdateAction {
  action: 'check' | 'download' | 'later' | 'install' | 'automatic'
  candidateId?: string
  enabled?: boolean
}

export function useUpdates(client: LauncherClient, enabled = true) {
  const [state, setState] = useState<UpdateState | null>(null)
  const [error, setError] = useState('')
  const active = useRef(new Set<string>())
  useEffect(() => {
    if (!enabled || !client.updateStatus) return
    let current = true
    let release: (() => void) | undefined
    const read = async () => {
      try {
        const next = await client.updateStatus?.()
        if (current && next) setState(prev => prev && prev.revision > next.revision ? prev : next)
      } catch {
        if (current) setError('无法读取更新状态')
      }
    }
    void read()
    void client.listenUpdates?.(read).then(stop => {
      if (!current) stop()
      else { release = stop; void read() }
    }).catch(() => { if (current) setError('无法接收更新提醒') })
    return () => { current = false; release?.() }
  }, [client, enabled])
  const act = useCallback(async (action: UpdateAction['action'], candidateId?: string, enabled?: boolean) => {
    const key = action + (candidateId ?? '')
    if (!client.updateAction || active.current.has(key)) return
    active.current.add(key)
    setError('')
    try {
      await client.updateAction({ action, candidateId, enabled })
    } catch (e) {
      setError(typeof e === 'string' ? e : '操作失败，请重试')
    } finally {
      active.current.delete(key)
      const next = await client.updateStatus?.().catch(() => null)
      if (next) setState(prev => prev && prev.revision > next.revision ? prev : next)
    }
  }, [client])
  return {state, act, error}
}
