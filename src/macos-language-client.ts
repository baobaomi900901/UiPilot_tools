import { invoke } from '@tauri-apps/api/core'
import catalogue from '../docs/plugin-sdk/youdao-languages.json'

export const languages = catalogue.languages
const languageIds = new Set(languages.map(language => language.id))
const preferencesKey = 'uipilot.macos.translate.languages.v1'
const defaults = { from: 'auto', to: 'zh-CHS' }

export function readTranslationLanguages(): { from: string; to: string } {
  try {
    const stored = JSON.parse(window.localStorage.getItem(preferencesKey) ?? '{}')
    return {
      from: languageIds.has(stored?.from) ? stored.from : defaults.from,
      to: languageIds.has(stored?.to) ? stored.to : defaults.to,
    }
  } catch { return defaults }
}

export function rememberTranslationLanguages(from: string, to: string) {
  try { window.localStorage.setItem(preferencesKey, JSON.stringify({ from, to })) }
  catch { /* The active panel can still use the chosen pair when storage is unavailable. */ }
}
const serviceErrors: Record<string, string> = {
  invalidServiceRequest: '输入无效，请检查后重试。',
  invalidImage: '请选择有效的 PNG、JPEG 或 BMP 图片。',
  imageTooLarge: '图片最多 8 MiB，最长边 4096 像素，最多 1600 万像素，标准化后最多 3 MiB。',
  expiredRequest: '本次操作已失效，请重新打开命令。',
  featureDisabled: '此功能已在设置中关闭。',
  credentialNotConfigured: '请先在设置的服务凭据中配置服务密钥。',
  credentialUnavailable: '无法读取服务密钥，请在「设置 → 密钥配置」中点击「授权密钥」。',
  credentialDisabled: '服务密钥已停用，请在设置中启用。',
  networkTimeout: '服务请求超时，请重试。',
  networkFailure: '无法连接服务，请检查网络后重试。',
  networkLimitExceeded: '服务请求过于频繁，请稍后重试。',
  networkResponseInvalid: '服务返回了无效结果，请重试。',
  networkResponseTooLarge: '服务返回的结果过大。',
  providerAuthentication: '服务认证失败，请在设置中检查密钥。',
  providerQuota: '服务配额已用尽，请检查服务账户。',
  providerLanguageUnsupported: '服务不支持所选语言组合。',
  providerFailure: '服务未能完成请求，请稍后重试。',
  textTooLong: '原文不能超过 8192 字节。',
  clipboardWriteFailed: '无法写入剪贴板，请重试。',
  clipboardWriteUnconfirmed: '无法确认复制结果，请检查剪贴板。',
}

export function serviceError(cause: unknown) {
  const code = typeof cause === 'object' && cause && 'code' in cause ? cause.code : cause
  return typeof code === 'string' && Object.prototype.hasOwnProperty.call(serviceErrors, code) ? serviceErrors[code] : '操作失败，请重试。'
}

export async function readOcrImage(file: File): Promise<string> {
  if (file.size > 8 * 1024 * 1024) throw 'imageTooLarge'
  if (!file.size || !['image/png', 'image/jpeg', 'image/bmp', 'image/x-ms-bmp'].includes(file.type)) throw 'invalidImage'
  return new Promise((resolve, reject) => {
    const reader = new FileReader()
    reader.onerror = () => reject('invalidImage')
    reader.onload = () => typeof reader.result === 'string' ? resolve(reader.result) : reject('invalidImage')
    reader.readAsDataURL(file)
  })
}

export function recognizeImage(invocationId: string, dataUrl: string) {
  return invoke<{ text: string; lines: string[] }>('mac_builtin_ocr', {
    invocationId, image: dataUrl.slice(dataUrl.indexOf(',') + 1),
  })
}

export async function translateText(invocationId: string, text: string, from: string, to: string) {
  if (new TextEncoder().encode(text).length > 8192) throw 'textTooLong'
  return invoke<{ text: string; sourceLanguage?: string | null }>('mac_builtin_translate', { invocationId, text, from, to })
}

export function clipboardImage(data: DataTransfer): File | undefined {
  const item = Array.from(data.items ?? []).find(item => item.kind === 'file' && item.type.startsWith('image/'))
  return item?.getAsFile() ?? Array.from(data.files ?? []).find(file => file.type.startsWith('image/'))
}

export function copyLanguageText(invocationId: string, feature: 'ocr' | 'translate', text: string) {
  return invoke<void>('mac_builtin_language_copy', { invocationId, feature, text })
}
