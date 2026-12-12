import type { LauncherClient, MacLanguageFeature, PluginPanelFocusHostInputEvent, PluginPanelStatusEvent, PluginShareView } from './protocol'

// CEF builds keep text in the host transfer. On a launcher with no plugin panels,
// an in-memory closure serves the only possible receiver and never crosses IPC.
export interface MacShare {
  view: PluginShareView
  takeLocal?: () => Promise<string>
  feedback?: PluginPanelStatusEvent
  focus?: PluginPanelFocusHostInputEvent
}

export async function prepareMacShare(client: LauncherClient, native: boolean,
  invocationId: string, feature: MacLanguageFeature, text: string, dark: boolean): Promise<MacShare> {
  if (native) {
    if (!client.beginMacShare) throw new Error('unavailable')
    const view = await client.beginMacShare({ invocationId, feature, text, dark })
    return { view }
  }

  async function translationAvailable() {
    const rows = await client.macPluginManagement?.listBuiltins?.()
    if (!rows?.some(row => row.enabled && row.feature === feature)) throw new Error('disabled')
    return feature === 'ocr' && rows.some(row => row.enabled && row.feature === 'translate')
  }
  const maxBytes = 8192
  const tooLong = new TextEncoder().encode(text).length > maxBytes
  const enabled = await translationAvailable()
  return {
    view: {
      transferId: 'local', sourceEpoch: invocationId, phase: 'choosing', target: null, targetLabel: null, error: null,
      receivers: enabled ? [{
        pluginId: '@builtin', pluginName: '内置翻译', receiverId: 'translate', commandId: 'translate', title: '翻译',
        maxBytes, disabledReason: tooLong ? '文字超过此接收者上限' : null,
      }] : [],
    },
    async takeLocal() {
      if (tooLong || !enabled || !await translationAvailable()) throw new Error('disabled')
      return text
    },
  }
}
