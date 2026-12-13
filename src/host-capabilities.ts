import { installedMacPluginIcon } from './plugin-icon-url'
import type { LauncherResultActivation, ResultItem } from './protocol'

const flags = ['plugins', 'files', 'screenshot', 'messages', 'credentials', 'builtinFeatures',
  'commandHotkeys', 'autostart', 'doubleTap', 'webSearch', 'loginItems'] as const

export type HostCapabilities = Readonly<{
  version: 1
  platform: 'windows' | 'macos'
  pluginManagement?: boolean
  macPluginPermissions?: boolean
  macPluginCommandShortcutSettings?: boolean
  macSelectionShortcutSettings?: boolean
  macPluginMainResults?: boolean
  macPluginShare?: boolean
  macPluginPanels?: boolean
  macPluginWindows?: boolean
  macScreenshotWindows?: boolean
  quicklinks?: boolean
  officialUpdates?: boolean
} & Record<typeof flags[number], boolean>>

// Standalone clients (browser preview and test fixtures) model the full Windows host.
export const previewCapabilities: HostCapabilities = Object.freeze({
  version: 1, platform: 'windows', quicklinks: true, plugins: true, files: true, screenshot: true,
  messages: true, credentials: true, builtinFeatures: true, commandHotkeys: true,
  autostart: true, doubleTap: true, webSearch: true, loginItems: false,
})

export function parseHostCapabilities(value: unknown): HostCapabilities | null {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return null
  const snapshot = value as Record<string, unknown>
  if (snapshot.version !== 1 || (snapshot.platform !== 'macos' && snapshot.platform !== 'windows') ||
      flags.some(key => !Object.prototype.hasOwnProperty.call(snapshot, key) || typeof snapshot[key] !== 'boolean')) return null
  if (snapshot.pluginManagement !== undefined && typeof snapshot.pluginManagement !== 'boolean') return null
  if (snapshot.macPluginMainResults !== undefined && typeof snapshot.macPluginMainResults !== 'boolean') return null
  if (snapshot.macPluginMainResults === true && (snapshot.platform !== 'macos' || snapshot.plugins !== false || snapshot.pluginManagement !== true)) return null
  if (snapshot.macPluginShare !== undefined && (typeof snapshot.macPluginShare !== 'boolean' ||
      (snapshot.macPluginShare && (snapshot.platform !== 'macos' || snapshot.macPluginPanels !== true)))) return null
  const presentationFlags = ['macPluginPanels', 'macPluginWindows'] as const
  if (presentationFlags.some(key => snapshot[key] !== undefined && typeof snapshot[key] !== 'boolean')) return null
  if (presentationFlags.some(key => snapshot[key] === true) &&
      (snapshot.platform !== 'macos' || snapshot.plugins !== false || snapshot.pluginManagement !== true)) return null
  if (snapshot.macPluginPermissions !== undefined && (typeof snapshot.macPluginPermissions !== 'boolean' ||
      (snapshot.macPluginPermissions && (snapshot.platform!=='macos' || snapshot.pluginManagement!==true)))) return null
  if (snapshot.macPluginCommandShortcutSettings !== undefined && (typeof snapshot.macPluginCommandShortcutSettings !== 'boolean' ||
      (snapshot.macPluginCommandShortcutSettings && (snapshot.platform !== 'macos' || snapshot.pluginManagement !== true)))) return null
  if (snapshot.macSelectionShortcutSettings !== undefined && (typeof snapshot.macSelectionShortcutSettings !== 'boolean' ||
      (snapshot.macSelectionShortcutSettings && snapshot.platform !== 'macos'))) return null
  if (snapshot.macScreenshotWindows !== undefined && (typeof snapshot.macScreenshotWindows !== 'boolean' ||
      (snapshot.macScreenshotWindows && (snapshot.platform !== 'macos' || snapshot.screenshot !== true)))) return null
  if (snapshot.quicklinks !== undefined && typeof snapshot.quicklinks !== 'boolean') return null
  if (snapshot.officialUpdates !== undefined && (typeof snapshot.officialUpdates !== 'boolean' ||
      (snapshot.officialUpdates && snapshot.platform === 'macos' && (snapshot.pluginManagement !== true || snapshot.plugins !== false)))) return null
  return Object.freeze({ ...snapshot }) as HostCapabilities
}

export function settingsTabAvailable(host: HostCapabilities, tab: string): boolean {
  switch (tab) {
    case 'general': return true
    case 'permissions': return host.plugins || host.macPluginPermissions === true
    case 'plugins': return host.plugins || host.pluginManagement === true
    case 'credentials': return host.credentials
    case 'messages': return host.messages
    default: return false
  }
}

export function resultAvailable(host: HostCapabilities, activation: LauncherResultActivation, item: ResultItem, mainResultPluginId?: string): boolean {
  if (activation.kind === 'openMacLanguage') {
    return host.platform === 'macos' && item.title === '/' + activation.feature &&
      !item.actions && !item.pluginIconUrl && item.iconKind === activation.feature &&
      item.favorite?.target.kind === 'builtin' && item.favorite.target.feature === activation.feature
  }
  if (activation.kind === 'openProcessControl') {
    return (host.platform === 'windows' || host.platform === 'macos') &&
      item.title === '/kill' && item.iconKind === 'kill' && !item.actions && !item.pluginIconUrl &&
      item.favorite?.target.kind === 'builtin' && item.favorite.target.feature === 'kill'
  }
  if (activation.kind === 'unavailablePlugin') return host.platform === 'macos' && host.pluginManagement === true && !host.plugins && !item.actions && (!item.pluginIconUrl || installedMacPluginIcon(item.pluginIconUrl, activation.pluginId)) && !item.iconKind && item.hasDefaultAction === false
  if (host.platform === 'macos' && host.pluginManagement === true && !host.plugins &&
      ((activation.kind === 'panelActivation' && host.macPluginPanels === true) ||
       (activation.kind === 'windowActivation' && host.macPluginWindows === true))) {
    return !item.actions && !item.iconKind && item.hasDefaultAction === false &&
      (!item.pluginIconUrl || installedMacPluginIcon(item.pluginIconUrl, activation.pluginId)) &&
      (!item.favorite || item.favorite.target.kind === 'publicPlugin')
  }
  if (host.platform === 'macos' && host.macPluginMainResults && item.pluginIconUrl && mainResultPluginId &&
      installedMacPluginIcon(item.pluginIconUrl, mainResultPluginId) && !item.favorite && !item.iconKind &&
      (activation.kind === 'executeResult' || (activation.kind === 'informational' && !item.actions && item.hasDefaultAction === false))) return true
  if (host.platform === 'macos' && host.macPluginMainResults && item.actions && activation.kind === 'executeResult' && !item.favorite && !item.iconKind && !item.pluginIconUrl) return true
  if (host.platform === 'macos' && host.macPluginMainResults && !item.actions && !item.iconKind) {
    if (activation.kind === 'mainResultActivation' && (!item.pluginIconUrl || installedMacPluginIcon(item.pluginIconUrl, activation.pluginId)) && item.hasDefaultAction === false &&
        (!item.favorite || item.favorite.target.kind === 'publicPlugin')) return true
    if (activation.kind === 'informational' && !item.pluginIconUrl && item.hasDefaultAction === false && !item.favorite) return true
  }
  if (!host.plugins && (item.actions || item.pluginIconUrl || item.favorite?.target?.kind === 'publicPlugin')) return false
  if (host.platform === 'macos' && host.quicklinks === true) {
    if (activation.kind === 'openQuicklinks' && item.title === '/quicklinks' && item.iconKind === 'quicklinks' && item.hasDefaultAction === false &&
        item.favorite?.target.kind === 'builtin' && item.favorite.target.feature === 'quicklinks') return true
    if (activation.kind === 'completion' && !item.iconKind && !item.favorite && item.hasDefaultAction === false &&
        /^\/[a-z][a-z0-9-]{0,31}$/.test(item.title) && activation.completionText === `${item.title} `) return true
  }
  if (host.platform === 'macos' && host.webSearch && item.iconKind === 'webSearch' &&
      activation.kind === 'completion' && activation.completionText === '/web-search ' && item.title === '/web-search' &&
      item.hasDefaultAction === false && item.favorite?.target.kind === 'builtin' && item.favorite.target.feature === 'webSearch') return true
  if (host.webSearch && !item.favorite && item.iconKind === 'webSearch' && activation.kind === 'executeResult') return true
  if (host.platform === 'macos' && activation.kind === 'openScreenshot')
    return host.screenshot && item.title === '/screenshot' && item.iconKind === 'screenshot' &&
      item.favorite?.target.kind === 'builtin' && item.favorite.target.feature === 'screenshot'
  // Mac supports query values before the full reusable built-in command system.
  if (host.platform === 'macos' && !item.favorite && (
    (['calculator', 'unit', 'date', 'timeZone', 'currency'].includes(item.iconKind ?? '') &&
      (activation.kind === 'executeResult' || activation.kind === 'informational'))
  )) return true
  if (!host.builtinFeatures && (item.iconKind || item.favorite?.target?.kind === 'builtin')) {
    if (activation.kind !== 'openFind' || !host.files || item.iconKind !== 'find' ||
        (item.favorite && (item.favorite.target?.kind !== 'builtin' || item.favorite.target.feature !== 'find'))) return false
  }
  switch (activation.kind) {
    case 'openFind': return host.files
    case 'openScreenshot': return host.screenshot
    case 'openQuicklinks':
    case 'builtinActivation':
    case 'completion':
    case 'informational': return host.builtinFeatures
    case 'pluginCompletion':
    case 'mainResultActivation':
    case 'panelActivation':
    case 'windowActivation': return host.plugins
    case 'executeResult': return true
  }
}
