// @vitest-environment jsdom
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import { afterEach, beforeAll, expect, it, vi } from 'vitest'
import { invoke } from '@tauri-apps/api/core'
import { MacLanguagePage, type MacLanguagePageProps } from './macos-language-page'
import { readOcrImage, serviceError, translateText } from './macos-language-client'
import type { PluginShareView } from './protocol'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
const request = vi.mocked(invoke)

beforeAll(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true, ResizeObserver: class { observe() {} disconnect() {} unobserve() {} } })
  Object.defineProperty(window, 'matchMedia', { configurable: true, value: () => ({ matches: false, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {} }) })
})
const cleanups: (() => Promise<void>)[] = []
afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) await cleanup()
  vi.useRealTimers()
  vi.restoreAllMocks()
  window.localStorage.clear()
  request.mockReset()
})
async function mount(options: Partial<MacLanguagePageProps>) {
  const props: MacLanguagePageProps = { feature: 'ocr', invocationId: '42', initialText: '', onShare: vi.fn(),
    selectShareReceiver: vi.fn(), endShare: vi.fn(), onClose: vi.fn(), ...options }
  const host = document.body.appendChild(document.createElement('main'))
  const root = createRoot(host)
  await act(async () => root.render(<MacLanguagePage {...props} />))
  cleanups.push(async () => { await act(async () => root.unmount()); host.remove() })
  const element = <T extends HTMLElement>(label: string) => host.querySelector<T>('[aria-label="' + label + '"]')!
  const showShare = (share?: PluginShareView) => act(async () => root.render(<MacLanguagePage {...props} share={share} />))
  return { host, element, props, showShare }
}
function edit(field: HTMLTextAreaElement | HTMLInputElement, value: string) {
  Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), 'value')!.set!.call(field, value)
  field.dispatchEvent(new Event('input', { bubbles: true }))
}
const key = (element: Element, text: string, options: KeyboardEventInit = {}) =>
  element.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true, cancelable: true, key: text, ...options }))
function pasteImage(field: Element, image: File) {
  const event = new Event('paste', { bubbles: true, cancelable: true })
  Object.defineProperty(event, 'clipboardData', { value: { items: [], files: [image] } })
  field.dispatchEvent(event)
}
function pending<T>() {
  let finish!: (value: T) => void
  const promise = new Promise<T>(resolve => { finish = resolve })
  return { promise, finish }
}
const wait = async (assertion: () => void) => {
  await act(async () => { await vi.waitFor(assertion) })
}

function checkPreviews(host: HTMLElement, encoded: string) {
  const src = 'data:image/png;base64,' + encoded
  expect(host.querySelector<HTMLImageElement>('.panel-input-row img')?.src).toBe(src)
  expect(host.querySelector<HTMLImageElement>('.mac-language-preview img')?.src).toBe(src)
}

it('keeps both local previews through OCR timeout and retry, and ignores text only in the header', async () => {
  const retry = pending<{ text: string }>()
  request.mockRejectedValueOnce('networkTimeout').mockReturnValueOnce(retry.promise)
  const { host, element } = await mount({})
  const header = element<HTMLInputElement>('待识别图片')
  const editor = element<HTMLTextAreaElement>('编辑识别结果')
  const choose = vi.spyOn(host.querySelector<HTMLInputElement>('input[type=file]')!, 'click').mockImplementation(() => {})
  await act(async () => { key(header, 'Enter') })
  expect(choose).toHaveBeenCalledOnce()
  await act(async () => pasteImage(header, new File(['1'], 'image.png', { type: 'image/png' })))
  await wait(() => expect(request).toHaveBeenCalledOnce())
  expect(host.querySelector('[role=status]')?.textContent).toContain('超时')
  checkPreviews(host, 'MQ==')
  expect(header.value).toBe('')
  await act(async () => edit(header, '忽略'))
  expect(header.value).toBe('')
  for (const field of [header, editor]) {
    const paste = new Event('paste', { bubbles: true, cancelable: true })
    Object.defineProperty(paste, 'clipboardData', { value: { items: [], files: [] } })
    field.dispatchEvent(paste)
    expect(paste.defaultPrevented).toBe(field === header)
  }
  await act(async () => { key(header, 'Enter') })
  await wait(() => expect(request).toHaveBeenCalledTimes(2))
  checkPreviews(host, 'MQ==')
  await act(async () => retry.finish({ text: '已识别' }))
  expect(editor.value).toBe('已识别')
  checkPreviews(host, 'MQ==')
})

it('replaces both OCR previews before the response and discards a response after Backspace', async () => {
  const next = pending<{ text: string }>()
  request.mockResolvedValueOnce({ text: '旧结果' }).mockReturnValueOnce(next.promise)
  const { host, element, props } = await mount({ initialImage: new File(['1'], 'image.png', { type: 'image/png' }) })
  await wait(() => expect(request).toHaveBeenCalledOnce())
  const header = element<HTMLInputElement>('待识别图片')
  const editor = element<HTMLTextAreaElement>('编辑识别结果')
  expect(editor.value).toBe('旧结果')
  checkPreviews(host, 'MQ==')
  await act(async () => pasteImage(header, new File(['2'], 'image.png', { type: 'image/png' })))
  await wait(() => expect(request).toHaveBeenCalledTimes(2))
  checkPreviews(host, 'Mg==')
  expect(editor.value).toBe('')
  await act(async () => { key(header, 'Backspace') })
  await act(async () => { key(header, 'Backspace', { repeat: true }) })
  await act(async () => next.finish({ text: '过期结果' }))
  expect(host.querySelector('.panel-input-row img, .mac-language-preview img')).toBeNull()
  expect(editor.value).toBe('')
  expect(editor.readOnly).toBe(false)
  expect(props.onClose).not.toHaveBeenCalled()
  await act(async () => { key(header, 'Backspace') })
  expect(props.onClose).toHaveBeenCalledOnce()
})

it('recognizes pasted images, ignores superseded OCR and sends or copies the complete edited result', async () => {
  const old = pending<{ text: string; lines: string[] }>()
  request.mockImplementationOnce(() => old.promise).mockResolvedValueOnce({ text: '识别内容', lines: ['识别内容'] })
  const { element, props } = await mount({ initialImage: new File(['1'], 'one.png', { type: 'image/png' }) })
  await wait(() => expect(request).toHaveBeenCalledWith('mac_builtin_ocr', { invocationId: '42', image: 'MQ==' }))
  const editor = element<HTMLTextAreaElement>('编辑识别结果')
  await act(async () => pasteImage(editor, new File(['2'], 'two.png', { type: 'image/png' })))
  await wait(() => expect(request).toHaveBeenCalledWith('mac_builtin_ocr', { invocationId: '42', image: 'Mg==' }))
  await act(async () => old.finish({ text: '过期内容', lines: [] }))
  expect(editor.value).toBe('识别内容')
  const corrected = ' 改正后的文字\n第二行🙂 '
  await act(async () => edit(editor, corrected))
  await act(async () => element('分享识别结果').click())
  await act(async () => { editor.focus(); key(editor, 'k', { metaKey: true }) })
  const menuCopy = Array.from(document.querySelectorAll<HTMLButtonElement>('[role=dialog] button')).find(button => button.textContent?.includes('复制识别结果'))!
  await act(async () => menuCopy.click())
  expect(props.onShare).toHaveBeenCalledExactlyOnceWith(corrected)
  expect(request).toHaveBeenCalledWith('mac_builtin_language_copy', { invocationId: '42', feature: 'ocr', text: corrected })
  expect(props.onClose).not.toHaveBeenCalled()
})

it('restores focus after the menu and replaces direct translation with a disabled share for empty OCR', async () => {
  const { host, element, props } = await mount({})
  expect(element('翻译识别结果')).toBeNull()
  expect(element<HTMLButtonElement>('分享识别结果').disabled).toBe(true)
  const header = element('待识别图片')
  expect(document.activeElement).toBe(header)
  await act(async () => key(header, 'k', { metaKey: true }))
  const menu = document.querySelector<HTMLElement>('[role=dialog]')!
  expect(menu.textContent).toContain('选择图片')
  expect(menu.textContent).not.toContain('翻译识别结果')
  expect(shareAction().getAttribute('aria-disabled')).toBe('true')
  await act(async () => key(document.activeElement!, 'Escape'))
  expect(document.activeElement).toBe(header)
  expect(props.onClose).not.toHaveBeenCalled()
  await act(async () => key(header, 'Backspace'))
  expect(props.onClose).toHaveBeenCalledOnce()
  expect(host.querySelectorAll('.os-scrollbar').length).toBeGreaterThan(0)
})

function shareAction() {
  return Array.from(document.querySelectorAll<HTMLButtonElement>('.uipilot-context-action'))
    .find(button => button.textContent?.startsWith('分享'))!
}

function chooser(count = 3): PluginShareView {
  return { transferId: '7', sourceEpoch: '42', phase: 'choosing', target: null, targetLabel: null, error: null,
    receivers: Array.from({ length: count }, (_, i) => ({
      pluginId: 'p' + i, pluginName: 'Receiver ' + i, receiverId: 'draft' + i, commandId: 'default', title: '草稿 ' + i,
      maxBytes: 16384, disabledReason: i === 0 ? '文字过长' : null,
    })) }
}

it('validates the full UTF-8 payload for both share entry points', async () => {
  const { element, props } = await mount({})
  const editor = element<HTMLTextAreaElement>('编辑识别结果')
  const limit = '🙂'.repeat(4096)
  for (const value of [' \n\t ', 'a\0b', limit + 'a', '\ud800']) {
    await act(async () => edit(editor, value))
    expect(element<HTMLButtonElement>('分享识别结果').disabled).toBe(true)
    await act(async () => key(editor, 'k', { metaKey: true }))
    expect(shareAction().getAttribute('aria-disabled')).toBe('true')
    await act(async () => key(document.activeElement!, 'Escape'))
  }
  await act(async () => edit(editor, limit))
  await act(async () => element('分享识别结果').click())
  expect(props.onShare).toHaveBeenCalledExactlyOnceWith(limit)
})

it('keeps OCR mounted and restores the selection after a cancelled or failed share', async () => {
  const { host, element, props, showShare } = await mount({})
  const editor = element<HTMLTextAreaElement>('编辑识别结果')
  await act(async () => { editor.focus(); edit(editor, ' 编辑全文\n第二行 ') })
  editor.setSelectionRange(1, 4, 'backward')
  await act(async () => key(editor, 'k', { metaKey: true }))
  await act(async () => shareAction().click())
  expect(props.onShare).toHaveBeenCalledExactlyOnceWith(editor.value)
  await showShare({ ...chooser(), phase: 'opening' })
  expect(host.textContent).toContain('正在加载接收者')
  expect(editor.closest('[inert]')).toBeTruthy()
  await showShare(chooser())
  const search = element<HTMLInputElement>('搜索分享接收者')
  expect(document.activeElement).toBe(search)
  await act(async () => {
    key(search, 'k', { ctrlKey: true })
    key(search, 'Escape', { isComposing: true })
    pasteImage(search, new File(['image'], 'unused.png', { type: 'image/png' }))
  })
  expect(props.endShare).not.toHaveBeenCalled()
  await act(async () => key(search, 'Escape'))
  expect(props.endShare).toHaveBeenCalledOnce()
  await showShare()
  expect(document.activeElement).toBe(editor)
  expect([editor.selectionStart, editor.selectionEnd, editor.selectionDirection]).toEqual([1, 4, 'backward'])
  await act(async () => element('分享识别结果').click())
  await showShare({ ...chooser(), phase: 'error', error: '无法打开接收者' })
  expect(host.querySelector('[role=alert]')?.textContent).toBe('无法打开接收者')
  await act(async () => key(document.activeElement!, 'k', { metaKey: true }))
  expect(props.endShare).toHaveBeenCalledTimes(2)
  await showShare()
  expect(document.activeElement).toBe(editor)
  expect(editor.value).toBe(' 编辑全文\n第二行 ')
  expect(props.onClose).not.toHaveBeenCalled()
  expect(request).not.toHaveBeenCalled()
})

it('filters receivers locally, separates search and result Enter, and ignores composition and duplicate submissions', async () => {
  const { host, element, props, showShare } = await mount({})
  await showShare(chooser())
  const search = element<HTMLInputElement>('搜索分享接收者')
  await act(async () => edit(search, 'none'))
  expect(host.querySelector('[role=dialog] [role=status]')?.textContent).toContain('没有匹配')
  await act(async () => edit(search, 'receiver 2'))
  expect(host.querySelectorAll('[role=option]')).toHaveLength(1)
  await act(async () => {
    search.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }))
    key(search, 'ArrowDown')
    search.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }))
    key(search, 'Enter')
    search.dispatchEvent(new KeyboardEvent('keyup', { key: 'Enter', bubbles: true }))
  })
  expect(document.activeElement).toBe(search)
  await act(async () => key(search, 'Enter'))
  const choice = host.querySelector<HTMLButtonElement>('[role=option]')!
  expect(document.activeElement).toBe(choice)
  await act(async () => key(choice, 'Enter', { repeat: true }))
  expect(props.selectShareReceiver).not.toHaveBeenCalled()
  await act(async () => { key(choice, 'Enter'); choice.click(); key(choice, 'Enter') })
  expect(props.selectShareReceiver).toHaveBeenCalledExactlyOnceWith('p2', 'draft2')
})

it('wraps keyboard focus in a long receiver list, skips unavailable rows and handles no receivers', async () => {
  const { host, element, props, showShare } = await mount({})
  await showShare(chooser(80))
  const search = element<HTMLInputElement>('搜索分享接收者')
  const rows = host.querySelectorAll<HTMLButtonElement>('[role=option]')
  expect(host.querySelector('[role=dialog] .os-theme-uipilot')).toBeTruthy()
  expect(rows[0].disabled).toBe(true)
  rows[79].scrollIntoView = vi.fn()
  await act(async () => key(search, 'ArrowUp'))
  expect(document.activeElement).toBe(rows[79])
  expect(rows[79].scrollIntoView).toHaveBeenCalledWith({ block: 'nearest' })
  await act(async () => key(rows[79], 'ArrowDown'))
  expect(document.activeElement).toBe(rows[1])
  await act(async () => key(rows[1], 'Tab'))
  expect(document.activeElement).toBe(search)
  await act(async () => key(search, 'Tab', { shiftKey: true }))
  expect(document.activeElement).toBe(rows[1])
  await act(async () => key(rows[1], 'f', { metaKey: true }))
  expect(document.activeElement).toBe(search)
  await act(async () => key(search, 'ArrowDown'))
  await act(async () => key(document.activeElement!, 'Enter'))
  expect(props.selectShareReceiver).toHaveBeenCalledExactlyOnceWith('p1', 'draft1')
  await showShare({ ...chooser(0), transferId: '8' })
  expect(host.querySelector('[role=dialog] [role=status]')?.textContent).toContain('没有兼容的接收者')
})

it('only shares the current translation from either column or toolbar, invalidating it on edit', async () => {
  request.mockResolvedValueOnce({ text: ' 你好\n', sourceLanguage: 'en' })
  const { element, props } = await mount({ feature: 'translate', initialText: 'Hello', autoTranslate: true })
  await wait(() => expect(request).toHaveBeenCalledOnce())
  const source = element<HTMLTextAreaElement>('翻译原文')
  const button = element<HTMLButtonElement>('分享译文')
  await act(async () => button.click())
  for (const target of [source, element('译文')]) {
    await act(async () => { target.focus(); key(target, 'k', { metaKey: true }) })
    await act(async () => shareAction().click())
  }
  expect(vi.mocked(props.onShare).mock.calls).toEqual([[' 你好\n'], [' 你好\n'], [' 你好\n']])
  await act(async () => edit(source, 'changed'))
  expect(button.disabled).toBe(true)
  await act(async () => key(source, 'k', { metaKey: true }))
  expect(shareAction().getAttribute('aria-disabled')).toBe('true')
})

it('translates the selected text, swaps detected languages, and copies the resulting translation', async () => {
  request.mockResolvedValueOnce({ text: '你好', sourceLanguage: 'en' }).mockResolvedValueOnce({ text: 'Hello again', sourceLanguage: 'zh-CHS' })
  const { element } = await mount({ feature: 'translate', initialText: 'Hello', autoTranslate: true })
  await wait(() => expect(request).toHaveBeenCalledWith('mac_builtin_translate', { invocationId: '42', text: 'Hello', from: 'auto', to: 'zh-CHS' }))
  expect(element('译文').textContent).toBe('你好')
  await act(async () => element('交换语言与文本').click())
  await wait(() => expect(request).toHaveBeenCalledWith('mac_builtin_translate', { invocationId: '42', text: '你好', from: 'zh-CHS', to: 'en' }))
  expect(element<HTMLTextAreaElement>('翻译原文').value).toBe('你好')
  await act(async () => element('复制译文').click())
  expect(request).toHaveBeenCalledWith('mac_builtin_language_copy', { invocationId: '42', feature: 'translate', text: 'Hello again' })
})

it('ignores old translations and limits Enter to the source field outside IME', async () => {
  const old = pending<{ text: string }>()
  request.mockReturnValueOnce(old.promise).mockResolvedValueOnce({ text: '新译文', sourceLanguage: 'en' })
  const { element } = await mount({ feature: 'translate', initialText: 'old', autoTranslate: true })
  await wait(() => expect(request).toHaveBeenCalledOnce())
  const field = element<HTMLTextAreaElement>('翻译原文')
  await act(async () => edit(field, 'latest'))
  await act(async () => { key(field, 'Enter', { isComposing: true }); key(element('译文'), 'Enter') })
  expect(request).toHaveBeenCalledOnce()
  await act(async () => { expect(key(field, 'Enter')).toBe(true) })
  expect(request).toHaveBeenCalledOnce()
  await act(async () => key(field, 'Enter', { metaKey: true }))
  await wait(() => expect(request).toHaveBeenCalledTimes(2))
  await act(async () => old.finish({ text: '旧译文' }))
  expect(element('译文').textContent).toBe('新译文')
})

it('rejects oversized or unsupported input before IPC and displays only known errors', async () => {
  await expect(translateText('42', '语'.repeat(2731), 'auto', 'en')).rejects.toBe('textTooLong')
  await expect(readOcrImage(new File([new Uint8Array(8 * 1024 * 1024 + 1)], 'large.png', { type: 'image/png' }))).rejects.toBe('imageTooLarge')
  await expect(readOcrImage(new File(['data'], 'file.svg', { type: 'image/svg+xml' }))).rejects.toBe('invalidImage')
  expect(request).not.toHaveBeenCalled()
  expect(serviceError('credentialNotConfigured')).toContain('服务密钥')
  expect(serviceError({ code: 'networkTimeout' })).toContain('超时')
  expect(serviceError('unexpected-provider-content')).toBe('操作失败，请重试。')
})

it('plays the requested local voice and stops it when the source changes', async () => {
  const voice = { lang: 'zh-CN', localService: true }
  const speech = { getVoices: () => [voice], speak: vi.fn(), cancel: vi.fn() }
  vi.stubGlobal('speechSynthesis', speech)
  vi.stubGlobal('SpeechSynthesisUtterance', class { constructor(readonly text: string) {} })
  try {
    request.mockResolvedValueOnce({ text: '你好', sourceLanguage: 'en' })
    const { element } = await mount({ feature: 'translate', initialText: 'Hello', autoTranslate: true })
    await wait(() => expect(request).toHaveBeenCalledOnce())
    expect(speech.speak).not.toHaveBeenCalled()
    await act(async () => element('朗读译文').click())
    expect(speech.speak).toHaveBeenCalledWith(expect.objectContaining({ text: '你好', lang: 'zh-CN', voice }))
    expect(element('停止朗读译文')).toBeTruthy()
    await act(async () => edit(element('翻译原文'), 'new'))
    expect(speech.cancel).toHaveBeenCalledOnce()
    expect(element('译文').textContent).toBe('')
  } finally { vi.unstubAllGlobals() }
})

it('lets the user retry after a missing key and clears the image before removing the command tag', async () => {
  request.mockRejectedValueOnce('credentialNotConfigured').mockResolvedValueOnce({ text: '重试结果', lines: ['重试结果'] })
  const { host, props, element } = await mount({ initialImage: new File(['BMP'], 'sample.bmp', { type: 'image/x-ms-bmp' }) })
  await wait(() => expect(request).toHaveBeenCalledOnce())
  expect(host.querySelector('[role=status]')?.textContent).toContain('服务密钥')
  const header = element('待识别图片')
  await act(async () => key(header, 'Enter'))
  await wait(() => expect(request).toHaveBeenCalledTimes(2))
  expect(element<HTMLTextAreaElement>('编辑识别结果').value).toBe('重试结果')
  await act(async () => key(header, 'Backspace'))
  expect(props.onClose).not.toHaveBeenCalled()
  expect(element<HTMLInputElement>('待识别图片').value).toBe('')
  await act(async () => key(header, 'Backspace'))
  expect(props.onClose).toHaveBeenCalledOnce()
})

async function choose(button: HTMLElement, query: string) {
  await act(async () => button.click())
  const input = document.querySelector<HTMLInputElement>('[role=dialog] input')!
  expect(document.activeElement).toBe(input)
  await act(async () => edit(input, query))
  await act(async () => key(input, 'Enter'))
  expect(document.activeElement).toBe(button)
}

it('keeps command input independent until Enter and places editing and actions in separate columns', async () => {
  vi.useFakeTimers()
  request.mockResolvedValueOnce({ text: '译文内容', sourceLanguage: 'en' })
  const { element, host } = await mount({ feature: 'translate', initialText: 'first' })
  const command = element<HTMLInputElement>('翻译命令输入')
  const source = element<HTMLTextAreaElement>('翻译原文')
  expect(document.activeElement).toBe(command)
  expect(host.querySelectorAll('.mac-language-translate .mac-language-scroll')).toHaveLength(2)
  expect(element('原文').contains(element('复制原文'))).toBe(true)
  expect(element('翻译结果').contains(element('翻译源'))).toBe(true)
  await act(async () => edit(command, 'second'))
  await act(async () => { await vi.advanceTimersByTimeAsync(600) })
  expect(source.value).toBe('first')
  expect(request).not.toHaveBeenCalled()
  await act(async () => key(command, 'Enter'))
  await act(async () => { await vi.advanceTimersByTimeAsync(0) })
  expect(source.value).toBe('second')
  expect(request).toHaveBeenCalledExactlyOnceWith('mac_builtin_translate', expect.objectContaining({ text: 'second' }))
  expect(element('译文').textContent).toBe('译文内容')
  expect(host.textContent).toContain('识别为 英语')
})

it('waits for composition to finish and debounces body input for 500 ms', async () => {
  vi.useFakeTimers()
  request.mockResolvedValueOnce({ text: 'test' })
  const { element } = await mount({ feature: 'translate' })
  const source = element<HTMLTextAreaElement>('翻译原文')
  await act(async () => {
    source.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }))
    edit(source, '测试')
    key(source, 'Enter', { metaKey: true })
    await vi.advanceTimersByTimeAsync(600)
  })
  expect(request).not.toHaveBeenCalled()
  await act(async () => {
    source.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }))
    await vi.advanceTimersByTimeAsync(499)
  })
  expect(request).not.toHaveBeenCalled()
  await act(async () => { await vi.advanceTimersByTimeAsync(1) })
  expect(request).toHaveBeenCalledOnce()
})

it('dismisses the provider picker without leaving translation and preserves the source on errors', async () => {
  request.mockRejectedValueOnce('networkTimeout')
  const { element, props } = await mount({ feature: 'translate', initialText: 'Hello', autoTranslate: true })
  await wait(() => expect(request).toHaveBeenCalledOnce())
  expect(element('翻译结果').textContent).toContain('超时')
  expect(element<HTMLTextAreaElement>('翻译原文').value).toBe('Hello')
  const provider = element('翻译源')
  await act(async () => provider.click())
  await act(async () => key(document.activeElement!, 'Escape'))
  expect(document.activeElement).toBe(provider)
  expect(props.onClose).not.toHaveBeenCalled()
})

it('restores the last chosen languages before a new selection starts automatic translation', async () => {
  const first = await mount({ feature: 'translate' })
  await choose(first.element('源语言'), '日语')
  await choose(first.element('目标语言'), 'English')
  await cleanups.pop()!()
  request.mockResolvedValueOnce({ text: 'A notebook', sourceLanguage: 'ja' })
  const next = await mount({ feature: 'translate', invocationId: '43', initialText: 'ノート', autoTranslate: true })
  await wait(() => expect(request).toHaveBeenCalledExactlyOnceWith('mac_builtin_translate', {
    invocationId: '43', text: 'ノート', from: 'ja', to: 'en',
  }))
  expect(next.element('目标语言').textContent).toBe('英语')
  expect(Object.values(window.localStorage)).toEqual([JSON.stringify({ from: 'ja', to: 'en' })])
})

it('falls back for an unknown saved language and keeps translating if preference storage is unavailable', async () => {
  const read = vi.spyOn(Storage.prototype, 'getItem').mockReturnValue('{"from":"removed-language","to":"fr"}')
  const first = await mount({ feature: 'translate' })
  expect(first.element('源语言').textContent).toBe('自动检测')
  expect(first.element('目标语言').textContent).toBe('法语')
  await cleanups.pop()!()
  read.mockImplementation(() => { throw new Error('Storage unavailable') })
  vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('Storage unavailable') })
  const next = await mount({ feature: 'translate', initialText: 'Hello' })
  expect(next.element('目标语言').textContent).toBe('简体中文')
  request.mockResolvedValueOnce({ text: 'Hallo', sourceLanguage: 'en' })
  await choose(next.element('目标语言'), 'German')
  await wait(() => expect(request).toHaveBeenCalledWith('mac_builtin_translate', { invocationId: '42', text: 'Hello', from: 'auto', to: 'de' }))
})

it('distinguishes the built-in receiver from a plugin using the same display name', async () => {
  const { host, showShare } = await mount({})
  const view = chooser()
  const row = { ...view.receivers[1], pluginName: '内置翻译', title: '翻译', receiverId: 'translate' }
  await showShare({ ...view, receivers: [{ ...row, pluginId: '@builtin' }, row] })
  const badges = Array.from(host.querySelectorAll('.mac-share-kind'), badge => badge.textContent)
  expect(badges).toEqual(['内置', '插件'])
})

it('uses launcher command labels, icons and selection styles without a permanent byte count', async () => {
  const { host, showShare, element } = await mount({})
  const view = chooser()
  const iconUrl = 'uipilot-public-plugin://localhost/__uipilot_icon/installed/org.example.notes/7/icon.png'
  await showShare({ ...view, receivers: [
    { ...view.receivers[1], pluginId: '@builtin', receiverId: 'translate', title: '翻译', pluginName: '内置翻译' },
    { ...view.receivers[1], pluginId: 'org.example.notes', commandName: 'mynotes', iconUrl },
    { ...view.receivers[0], iconUrl, commandName: 'other' },
  ] })
  const rows = host.querySelectorAll('[role=option]')
  expect(rows[0].querySelector('.result-icon [data-result-icon-kind=translate]')).toBeTruthy()
  expect(rows[0].querySelector('.result-title')?.textContent).toBe('/translate')
  expect(rows[0].querySelector('.result-subtitle')?.textContent).toBe('翻译文字')
  expect(rows[1].querySelector('.result-title')?.textContent).toBe('/mynotes')
  expect(rows[1].querySelector('.result-subtitle')?.textContent).toContain('草稿 1')
  expect(rows[1].querySelector('.plugin-icon-image')?.getAttribute('src')).toBe(iconUrl)
  expect(rows[2].querySelector('.plugin-icon-image')).toBeNull()
  expect(rows[2].querySelector('.plugin-icon-fallback:not([hidden])')).toBeTruthy()
  expect(rows[2].textContent).toContain('文字过长')
  expect(host.querySelector('[role=listbox]')?.textContent).not.toContain('字节')
  const input = element<HTMLInputElement>('搜索分享接收者')
  await act(async () => edit(input, '/trans'))
  await act(async () => key(input, 'ArrowDown'))
  expect(document.activeElement?.matches('.result-row.is-selected')).toBe(true)
  await act(async () => edit(input, 'MYNOTES'))
  expect(host.querySelector('[role=option] .result-title')?.textContent).toBe('/mynotes')
})
