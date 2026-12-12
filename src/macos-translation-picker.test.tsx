// @vitest-environment jsdom
import { act, type ComponentProps } from 'react'
import { createRoot } from 'react-dom/client'
import { afterEach, beforeAll, expect, it, vi } from 'vitest'
import { TranslationPicker } from './macos-translation-picker'
import { languages } from './macos-language-client'

beforeAll(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true, ResizeObserver: class { observe() {} disconnect() {} unobserve() {} } })
  Object.defineProperty(window, 'matchMedia', { configurable: true, value: () => ({ matches: false, addListener() {}, removeListener() {}, addEventListener() {}, removeEventListener() {} }) })
})
let cleanup: () => void
afterEach(() => { cleanup(); vi.restoreAllMocks() })

function mount(kind: ComponentProps<typeof TranslationPicker>['kind'], value: string) {
  const host = document.body.appendChild(document.createElement('main'))
  const root = createRoot(host)
  cleanup = () => { act(() => root.unmount()); host.remove() }
  const onClose = vi.fn(), onSelect = vi.fn(), shellKey = vi.fn()
  act(() => root.render(<div onKeyDown={shellKey}>
    <TranslationPicker kind={kind} value={value} onClose={onClose} onSelect={onSelect} />
  </div>))
  const input = host.querySelector<HTMLInputElement>('[role=combobox]')!
  const search = (text: string) => act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(input, text)
    input.dispatchEvent(new Event('input', { bubbles: true }))
  })
  const key = (name: string, options: KeyboardEventInit = {}) => act(() => {
    document.activeElement!.dispatchEvent(new KeyboardEvent('keydown', { key: name, bubbles: true, cancelable: true, ...options }))
  })
  const active = () => document.getElementById(input.getAttribute('aria-activedescendant') ?? '')
  const rows = () => Array.from(host.querySelectorAll<HTMLButtonElement>('[role=option]'))
  return { host, input, rows, active, search, key, onClose, onSelect, shellKey }
}

it('keeps the current source checked while navigating the full scrolling language list', () => {
  const { host, input, rows, active, key, onSelect, shellKey } = mount('source', 'en')
  expect(document.activeElement).toBe(input)
  expect(input.getAttribute('aria-label')).toBe('搜索语言名称或代码')
  expect(host.querySelector('.os-theme-uipilot')).toBeTruthy()
  expect(rows()).toHaveLength(languages.length + 1)
  expect(active()?.textContent).toBe('自动检测')
  expect(host.querySelector('[aria-selected=true]')?.textContent).toBe('英语')
  const last = rows()[languages.length]
  last.scrollIntoView = vi.fn()
  key('ArrowUp')
  expect(active()).toBe(last)
  expect(last.scrollIntoView).toHaveBeenCalledWith({ block: 'nearest' })
  key('ArrowDown')
  expect(active()).toBe(rows()[0])
  key('Enter')
  expect(onSelect).toHaveBeenCalledExactlyOnceWith('auto')
  expect(shellKey).not.toHaveBeenCalled()
})

it('filters by Chinese name, English name or code and labels manual detection only for sources', () => {
  const { search, active, rows, key, onSelect } = mount('source', 'auto')
  search('阿姆哈拉语')
  expect(active()?.textContent).toBe('阿姆哈拉语 · 需手动选择')
  search('  CHinese ')
  expect(rows().map(row => row.textContent)).toEqual(['简体中文', '繁体中文'])
  key('ArrowDown')
  expect(active()?.textContent).toBe('繁体中文')
  search('zh-chs')
  expect(active()?.textContent).toBe('简体中文')
  key('Enter')
  expect(onSelect).toHaveBeenCalledExactlyOnceWith('zh-CHS')
})

it('excludes auto from targets, ignores empty results, and synchronizes pointer and keyboard selection', () => {
  const { host, input, search, rows, active, key, onSelect } = mount('target', 'zh-CHS')
  expect(rows()).toHaveLength(languages.length)
  expect(host.textContent).not.toContain('需手动选择')
  search('auto')
  expect(host.textContent).toContain('没有匹配项')
  expect(input.hasAttribute('aria-activedescendant')).toBe(false)
  key('ArrowDown')
  key('Enter')
  expect(onSelect).not.toHaveBeenCalled()
  search('中文')
  const second = rows()[1]
  act(() => { second.dispatchEvent(new Event('pointermove', { bubbles: true })) })
  expect(active()).toBe(second)
  act(() => second.click())
  expect(onSelect).toHaveBeenCalledExactlyOnceWith('zh-CHT')
})

it('searches the provider and confines focus and Escape to the dialog', () => {
  const { host, input, search, active, key, onClose, onSelect, shellKey } = mount('provider', 'youdao')
  expect(input.getAttribute('aria-label')).toBe('搜索翻译源')
  search('test')
  expect(active()).toBeNull()
  search('YouDao')
  expect(active()?.textContent).toBe('有道翻译')
  key('Tab', { shiftKey: true })
  expect(document.activeElement).toBe(host.querySelector('[aria-label=关闭选择面板]'))
  key('f', { metaKey: true })
  expect(document.activeElement).toBe(input)
  key('Escape')
  expect(onClose).toHaveBeenCalledOnce()
  expect(onSelect).not.toHaveBeenCalled()
  expect(shellKey).not.toHaveBeenCalled()
})

it('leaves composition and its final WebKit keydown to the IME', () => {
  const { input, key, onSelect, onClose, shellKey } = mount('provider', 'youdao')
  key('Escape', { isComposing: true })
  input.dispatchEvent(new CompositionEvent('compositionstart', { bubbles: true }))
  key('Enter')
  input.dispatchEvent(new CompositionEvent('compositionend', { bubbles: true }))
  key('Enter')
  input.dispatchEvent(new KeyboardEvent('keyup', { key: 'Enter', bubbles: true }))
  key('Enter', { repeat: true })
  expect(onSelect).not.toHaveBeenCalled()
  expect(onClose).not.toHaveBeenCalled()
  key('Enter')
  expect(onSelect).toHaveBeenCalledExactlyOnceWith('youdao')
  expect(shellKey).not.toHaveBeenCalled()
})
