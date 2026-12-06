// @vitest-environment jsdom
import { readFileSync } from 'node:fs'
import { expect, it, vi } from 'vitest'

const invoke = vi.hoisted(() => vi.fn(async (command: string, _args?: unknown): Promise<unknown> => {
  if (command === 'mac_pin_edit_info') return {
    theme: 'light',
    image: { left: 63, top: 36, right: 159, bottom: 100 },
    toolbar: { left: 0, top: 100, right: 344, bottom: 186 },
    viewport: { width: 344, height: 186 },
  }
  if (command === 'mac_pin_edit_output') return true
  if (command === 'mac_pin_edit_frame') return new ArrayBuffer(0)
}))
vi.mock('@tauri-apps/api/core', () => ({ invoke }))
vi.mock('@tauri-apps/api/webview', () => ({
  getCurrentWebview: () => ({ label: 'mac-pin-editor-test-1', listen: vi.fn() }),
}))

it('reuses the annotation tools on the pin and sends only the marked PNG at the original pixel size', async () => {
  document.body.innerHTML = new DOMParser().parseFromString(readFileSync('macos-screenshot.html', 'utf8'), 'text/html').body.innerHTML
  vi.spyOn(HTMLImageElement.prototype, 'naturalWidth', 'get').mockReturnValue(192)
  vi.spyOn(HTMLImageElement.prototype, 'naturalHeight', 'get').mockReturnValue(128)
  Object.defineProperty(HTMLImageElement.prototype, 'decode', { configurable: true, value: vi.fn(async () => {}) })
  Object.defineProperty(HTMLElement.prototype, 'setPointerCapture', { configurable: true, value: vi.fn() })
  vi.stubGlobal('URL', Object.assign(class extends URL {}, {
    createObjectURL: () => 'blob:pin', revokeObjectURL: vi.fn(),
  }))
  vi.stubGlobal('innerWidth', 0)
  vi.stubGlobal('innerHeight', 0)
  const badge = document.getElementById('size')!
  Object.defineProperty(badge, 'offsetWidth', { value: 84 })
  Object.defineProperty(badge, 'offsetHeight', { value: 23 })
  const fillRect = vi.fn()
  const context = {
    setTransform: vi.fn(), translate: vi.fn(), drawImage: vi.fn(), save: vi.fn(), beginPath: vi.fn(),
    rect: vi.fn(), clip: vi.fn(), restore: vi.fn(), fillRect,
  }
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(context as unknown as CanvasRenderingContext2D)
  const pngBytes = new Uint8Array([137, 80, 78, 71])
  vi.spyOn(HTMLCanvasElement.prototype, 'toBlob').mockImplementation(callback => {
    const blob = new Blob()
    Object.defineProperty(blob, 'arrayBuffer', { value: async () => pngBytes.buffer })
    callback(blob)
  })

  try {
    await import('./macos-screenshot')
    const capture = document.getElementById('capture')!
    const image = document.querySelector<HTMLImageElement>('#frame')!
    const apply = document.querySelector<HTMLButtonElement>('#apply')!
    const canvas = document.querySelector<HTMLCanvasElement>('#edits')!
    await vi.waitFor(() => expect(document.activeElement).toBe(apply))
    expect(document.documentElement.dataset.colorScheme).toBe('light')
    expect(document.getElementById('copy')?.hidden).toBe(false)
    expect(apply.parentElement?.lastElementChild).toBe(apply)
    expect(apply.querySelector('svg')).not.toBeNull()
    expect(apply.getAttribute('aria-label')).toBe('应用标注')
    expect(image.style.left).toBe('63px')
    expect(image.style.top).toBe('36px')
    expect(document.getElementById('toolbar')?.style.top).toBe('105px')
    const size = document.querySelector<HTMLOutputElement>('#size')!
    expect(size.value).toBe('96 × 64 pt')
    expect(size.closest('#toolbar')).toBeNull()
    expect(size.style.left).toBe('63px')
    expect(size.style.top).toBe('7px')
    await vi.waitFor(() => expect(invoke).toHaveBeenLastCalledWith('mac_pin_edit_ready', { loaded: true, chrome: { toolbar: null, size: null, status: null } }))
    expect(capture.hasAttribute('data-pin-editor')).toBe(true)
    vi.stubGlobal('innerWidth', 344)
    vi.stubGlobal('innerHeight', 186)
    document.getElementById('text')!.click()
    expect(document.getElementById('tool-options')!.hidden).toBe(false)
    expect([size.style.left, size.style.top]).toEqual(['63px', '7px'])
    document.getElementById('rectangle')!.click()
    const x = parseFloat(image.style.left), y = parseFloat(image.style.top)
    const factor = parseFloat(image.style.width) / 192
    const pointer = (type: string, dx: number, dy: number) =>
      capture.dispatchEvent(new PointerEvent(type, {
        clientX: x + dx * factor, clientY: y + dy * factor, pointerId: 1, bubbles: true,
      }))
    pointer('pointerdown', 12, 16)
    pointer('pointermove', 52, 56)
    pointer('pointerup', 52, 56)
    await vi.waitFor(() => expect(fillRect).toHaveBeenLastCalledWith(12, 16, 40, 40))
    expect([canvas.width, canvas.height]).toEqual([192, 128])

    apply.click()
    await vi.waitFor(() => expect(invoke).toHaveBeenLastCalledWith('mac_pin_edit_output', new Uint8Array([3, ...pngBytes])))
    expect(invoke.mock.calls.map(([command]) => command).filter(command => command !== 'mac_pin_edit_chrome')).toEqual([
      'mac_pin_edit_info', 'mac_pin_edit_frame', 'mac_pin_edit_ready', 'mac_pin_edit_output',
    ])
  } finally {
    vi.restoreAllMocks()
    vi.unstubAllGlobals()
  }
})
