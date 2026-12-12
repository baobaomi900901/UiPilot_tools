// @vitest-environment jsdom
import { readFileSync } from 'node:fs'
import { expect, it, vi } from 'vitest'

const invoke = vi.hoisted(() => vi.fn(async (command: string, _args?: unknown): Promise<unknown> => {
  if (command === 'mac_shot_info') return { frame: 'frame.png', theme: 'dark', elements: false }
  if (command === 'mac_shot_frame') return new ArrayBuffer(0)
  if (command === 'mac_shot_select') return { x: 10, y: 10, width: 280, height: 180 }
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))
vi.mock('@tauri-apps/api/webview', () => ({ getCurrentWebview: () => ({ listen: vi.fn() }) }))
vi.mock('@tauri-apps/api/webviewWindow', () => ({ getCurrentWebviewWindow: () => ({ listen: vi.fn() }) }))

it('shades only the outside of a visible hover or selection on the frozen frame', () => {
  const markup = readFileSync('macos-screenshot.html', 'utf8')
  document.body.innerHTML = new DOMParser().parseFromString(markup, 'text/html').body.innerHTML
  const style = document.createElement('style')
  style.textContent = readFileSync('src/macos-screenshot.css', 'utf8')
  document.head.append(style)
  const capture = document.getElementById('capture')!
  const shade = document.getElementById('shade')!
  const selection = document.getElementById('selection')!
  try {
    expect(getComputedStyle(shade).visibility).toBe('hidden')
    expect(getComputedStyle(selection).display).toBe('none')
    selection.hidden = false
    for (const state of ['data-hover', 'data-selected']) {
      capture.setAttribute(state, '')
      expect(getComputedStyle(shade).visibility).toBe('hidden')
      expect(getComputedStyle(selection).boxShadow).toContain('150vmax')
      expect(getComputedStyle(selection).backgroundColor).toBe('rgba(0, 0, 0, 0)')
      capture.removeAttribute(state)
    }
    selection.hidden = true
    expect(getComputedStyle(selection).display).toBe('none')
    expect(getComputedStyle(shade).visibility).toBe('hidden')
    capture.setAttribute('data-selected-elsewhere', '')
    expect(getComputedStyle(shade).visibility).toBe('visible')
  } finally {
    style.remove()
  }
})

it('edits on the image, dismisses typing with ⌘Enter, and separates dragging the border from editing the content', async () => {
  const markup = readFileSync('macos-screenshot.html', 'utf8')
  document.body.innerHTML = new DOMParser().parseFromString(markup, 'text/html').body.innerHTML
  vi.spyOn(HTMLImageElement.prototype, 'naturalWidth', 'get').mockReturnValue(innerWidth)
  vi.spyOn(HTMLImageElement.prototype, 'naturalHeight', 'get').mockReturnValue(innerHeight)
  Object.defineProperty(HTMLImageElement.prototype, 'decode', { configurable: true, value: vi.fn(async () => {}) })
  Object.defineProperty(HTMLElement.prototype, 'setPointerCapture', { configurable: true, value: vi.fn() })
  const badge = document.getElementById('size')!
  Object.defineProperty(badge, 'offsetWidth', { value: 90 })
  Object.defineProperty(badge, 'offsetHeight', { value: 23 })
  const fillText = vi.fn()
  const context = {
    setTransform: vi.fn(), translate: vi.fn(), drawImage: vi.fn(), save: vi.fn(), beginPath: vi.fn(),
    rect: vi.fn(), clip: vi.fn(), restore: vi.fn(), fillText,
    measureText: (text: string) => ({ width: text.length * 12, fontBoundingBoxAscent: 14, fontBoundingBoxDescent: 4 }),
  }
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(context as unknown as CanvasRenderingContext2D)

  try {
    await import('./macos-screenshot')
    const capture = document.getElementById('capture')!
    const button = document.querySelector<HTMLButtonElement>('#text')!
    const layer = document.getElementById('text-layer')!
    const field = document.getElementById('text-editor')!
    const outline = document.getElementById('text-outline')!
    const pointer = (type: string, clientX: number, clientY: number) =>
      capture.dispatchEvent(new PointerEvent(type, { clientX, clientY, pointerId: 1, bubbles: true }))
    const key = (key: string, modifiers: KeyboardEventInit = {}) =>
      field.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true, ...modifiers }))

    await vi.waitFor(() => expect(document.activeElement).toBe(capture))
    pointer('pointerdown', 10, 10)
    pointer('pointermove', 290, 190)
    pointer('pointerup', 290, 190)
    await vi.waitFor(() => expect(button.disabled).toBe(false))
    const size = document.querySelector<HTMLOutputElement>('#size')!
    expect(size.value).toBe('280 × 180 pt')
    expect(size.closest('#toolbar')).toBeNull()
    expect([size.style.left, size.style.top]).toEqual(['296px', '10px'])

    button.click()
    expect([size.style.left, size.style.top]).toEqual(['296px', '10px'])
    pointer('pointerdown', 45, 50)
    await vi.waitFor(() => expect(document.activeElement).toBe(field))
    expect(layer.hidden).toBe(false)
    expect(field.getAttribute('contenteditable')).toBe('plaintext-only')
    expect(field.style.left).toBe('35px')
    expect(field.style.top).toBe('40px')
    field.innerText = '截图文字'
    key('Enter', { metaKey: true, isComposing: true })
    expect(layer.hidden).toBe(false)
    expect(key('Enter', { metaKey: true })).toBe(false)
    expect(layer.hidden).toBe(true)
    expect(button.getAttribute('aria-pressed')).toBe('false')
    expect(invoke).toHaveBeenLastCalledWith('mac_shot_typing', { active: false })
    await vi.waitFor(() => expect(fillText).toHaveBeenLastCalledWith('截图文字', 45, 66.25))

    pointer('pointermove', 55, 60)
    expect(outline.hidden).toBe(false)
    expect(capture.dataset.textHit).toBe('content')
    expect(outline.style.left).toBe('40px')
    pointer('pointermove', 42, 60)
    expect(capture.dataset.textHit).toBe('border')
    pointer('pointerdown', 42, 60)
    pointer('pointermove', 82, 80)
    pointer('pointerup', 82, 80)
    expect(layer.hidden).toBe(true)
    expect(outline.style.left).toBe('80px')
    await vi.waitFor(() => expect(fillText).toHaveBeenLastCalledWith('截图文字', 85, 86.25))

    pointer('pointerdown', 95, 80)
    await vi.waitFor(() => expect(document.activeElement).toBe(field))
    expect(field.textContent).toBe('截图文字')
    expect(field.style.left).toBe('75px')
    expect(outline.hidden).toBe(true)
    field.innerText = '修改后'
    key('Enter', { metaKey: true })
    await vi.waitFor(() => expect(fillText).toHaveBeenLastCalledWith('修改后', 85, 86.25))
  } finally {
    vi.restoreAllMocks()
  }
})
