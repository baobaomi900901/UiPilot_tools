import { useEffect, useState } from 'react'
import type { LauncherClient } from './protocol'

interface EnableResult { pluginId: string; enabled: boolean; ok: boolean }
interface EnableOperations {
  pending: Map<string, boolean>
  listeners: Set<(result?: EnableResult) => void>
}

// The native operation outlives the settings page. A new visit observes the
// same pending switches; a completed operation refreshes only mounted lists.
const clients = new WeakMap<LauncherClient, EnableOperations>()

export function usePluginEnable(client: LauncherClient, settled: (result: EnableResult) => void) {
  let operations = clients.get(client)
  if (!operations) {
    operations = { pending: new Map(), listeners: new Set() }
    clients.set(client, operations)
  }
  const state = operations
  const [pending, setPending] = useState(() => new Map(state.pending))
  const [errors, setErrors] = useState<Record<string, boolean>>({})
  useEffect(() => {
    const changed = (result?: EnableResult) => {
      setPending(new Map(state.pending))
      if (result) {
        setErrors(previous => ({ ...previous, [result.pluginId]: !result.ok }))
        settled(result)
      }
    }
    changed()
    state.listeners.add(changed)
    return () => { state.listeners.delete(changed) }
  }, [state, settled])

  async function toggle(pluginId: string, enabled: boolean) {
    if (state.pending.has(pluginId)) return
    state.pending.set(pluginId, enabled)
    for (const notify of state.listeners) notify()
    let ok = false
    try {
      await client.setPublicPluginEnabled({ pluginId, enabled })
      ok = true
    } catch {
      // Restore the confirmed value and reconcile with the host on failure.
    } finally {
      state.pending.delete(pluginId)
      for (const notify of state.listeners) notify({ pluginId, enabled, ok })
    }
  }

  return { pending, errors, toggle }
}
