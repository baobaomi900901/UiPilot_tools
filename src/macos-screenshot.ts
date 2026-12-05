import { invoke } from '@tauri-apps/api/core'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import './ui-theme.css'
import './macos-screenshot.css'

type Point = { x: number; y: number }
type Region = { left: number; top: number; right: number; bottom: number }
type Pixels = { width: number; height: number }
type ElementRegion = {
  sequence: number | null
  region: Region
  pixels: Pixels | null
  kind: 'verified' | 'finderPreview' | 'frozenRectangle'
}

const capture = document.querySelector<HTMLElement>('#capture')!
const frame = document.querySelector<HTMLImageElement>('#frame')!
const selection = document.querySelector<HTMLElement>('#selection')!
const toolbar = document.querySelector<HTMLElement>('#toolbar')!
const size = document.querySelector<HTMLOutputElement>('#size')!
const copy = document.querySelector<HTMLButtonElement>('#copy')!
const save = document.querySelector<HTMLButtonElement>('#save')!
const cancel = document.querySelector<HTMLButtonElement>('#cancel')!
const hint = document.querySelector<HTMLElement>('#hint')!
const status = document.querySelector<HTMLElement>('#status')!

let drag: { pointer: number; start: Point; element?: ElementRegion; moved: boolean } | undefined
let hover: ElementRegion | undefined
let probeInFlight = false
let paintedFinder: number | null = null
let selecting = false
let revision = 0
let ready = false
let exporting = false
let hintText = hint.textContent ?? ''
const finderHint = '访达控件预览 · 单击固定矩形或拖框 · Esc 取消'
const visualHint = '访达控件预览 · 拖动选择区域 · Esc 取消'
const clamp = (value: number, max: number) => Math.max(0, Math.min(value, max))
const point = (event: PointerEvent) => ({ x: clamp(event.clientX, innerWidth), y: clamp(event.clientY, innerHeight) })
const region = (a: Point, b: Point): Region => ({
  left: Math.min(a.x, b.x), top: Math.min(a.y, b.y),
  right: Math.max(a.x, b.x), bottom: Math.max(a.y, b.y),
})
const errorMessage = (error: unknown) => typeof error === 'string' ? error : '截图操作未完成，请重试。'

function clear() {
  revision += 1
  drag = undefined
  selection.hidden = toolbar.hidden = true
  hover = undefined
  paintedFinder = null
  delete capture.dataset.rectangle
  delete capture.dataset.selected
  delete capture.dataset.hover
  delete capture.dataset.preview
  hint.textContent = hintText
  hint.hidden = false
  status.textContent = ''
}

function draw(rect: Region, hovering = false) {
  const { left, top, right, bottom } = rect
  Object.assign(selection.style, { left: `${left}px`, top: `${top}px`, width: `${right - left}px`, height: `${bottom - top}px` })
  if (hovering) capture.dataset.hover = ''
  else {
    delete capture.dataset.hover
    capture.dataset.selected = ''
  }
  selection.hidden = false
}

const contains = (rect: Region, p: Point) =>
  p.x >= rect.left && p.x < rect.right && p.y >= rect.top && p.y < rect.bottom

function dismissHover() {
  if (!hover) return
  hover = undefined
  paintedFinder = null
  selection.hidden = true
  delete capture.dataset.hover
  delete capture.dataset.preview
  hint.textContent = hintText
}

function acknowledgeFinderPaint(sequence: number, owner: number) {
  requestAnimationFrame(() => requestAnimationFrame(async () => {
    if (owner !== revision || hover?.sequence !== sequence || hover.kind !== 'finderPreview'
      || selection.hidden || !capture.hasAttribute('data-preview')) return
    try {
      const accepted = await invoke<boolean>('mac_shot_preview_painted', { sequence })
      if (accepted && owner === revision && hover?.sequence === sequence) {
        paintedFinder = sequence
        hint.textContent = finderHint
      }
    } catch {
      if (owner === revision) paintedFinder = null
    }
  }))
}

async function probeHover() {
  if (!ready || drag || selecting || exporting || !toolbar.hidden || probeInFlight) return
  const owner = revision
  probeInFlight = true
  try {
    const hit = await invoke<ElementRegion | null>('mac_shot_probe', { lock: null })
    if (owner !== revision || drag || selecting) return
    if (!hit) {
      dismissHover()
      return
    }
    const prior = hover
    hover = hit
    const finder = hit.kind === 'finderPreview'
    if (prior?.sequence !== hit.sequence) paintedFinder = null
    capture.toggleAttribute('data-preview', finder)
    hint.textContent = finder ? (paintedFinder !== null ? finderHint : visualHint) : hintText
    if (!(prior?.kind === hit.kind
      && prior.region.left === hit.region.left && prior.region.top === hit.region.top
      && prior.region.right === hit.region.right && prior.region.bottom === hit.region.bottom)) {
      draw(hit.region, true)
    }
    if (finder && hit.sequence !== null && hit.sequence !== paintedFinder) {
      acknowledgeFinderPaint(hit.sequence, owner)
    }
  } catch {
    if (owner === revision) dismissHover()
  } finally {
    probeInFlight = false
  }
}

function showActions(rect: Region, pixels: Pixels, isFrozenRectangle = false) {
  draw(rect)
  capture.toggleAttribute('data-rectangle', isFrozenRectangle)
  size.value = `${pixels.width} × ${pixels.height}`
  hint.hidden = true
  toolbar.hidden = false
  toolbar.style.left = `${Math.max(8, Math.min(rect.right - toolbar.offsetWidth, innerWidth - toolbar.offsetWidth - 8))}px`
  const below = rect.bottom + 8
  toolbar.style.top = `${below + toolbar.offsetHeight <= innerHeight - 8 ? below : Math.max(8, rect.top - toolbar.offsetHeight - 8)}px`
  copy.focus({ preventScroll: true })
}

capture.addEventListener('pointerdown', event => {
  if (!ready || exporting || selecting || drag || event.button !== 0 || (event.target as HTMLElement).closest('#toolbar')) return
  event.preventDefault()
  const start = point(event)
  const element = hover && hover.sequence !== null && contains(hover.region, start)
    && (hover.kind === 'verified' || paintedFinder === hover.sequence) ? hover : undefined
  clear()
  drag = { pointer: event.pointerId, start, element, moved: false }
  capture.setPointerCapture(event.pointerId)
  draw(element?.region ?? region(start, start))
  capture.toggleAttribute('data-rectangle', element?.kind === 'finderPreview')
})
capture.addEventListener('pointermove', event => {
  const current = point(event)
  if (drag && event.pointerId === drag.pointer) {
    if (!drag.element || Math.hypot(current.x - drag.start.x, current.y - drag.start.y) >= 3) drag.moved = true
    if (drag.moved) {
      delete capture.dataset.rectangle
      draw(region(drag.start, current))
    }
  } else if (hover && !contains(hover.region, current)) {
    revision += 1
    dismissHover()
  }
})
capture.addEventListener('pointerleave', () => {
  if (drag || selecting || !toolbar.hidden) return
  revision += 1
  dismissHover()
})
capture.addEventListener('pointercancel', event => {
  if (event.pointerId === drag?.pointer) clear()
})
capture.addEventListener('lostpointercapture', event => {
  if (event.pointerId === drag?.pointer) clear()
})
capture.addEventListener('pointerup', async event => {
  if (!drag || event.pointerId !== drag.pointer) return
  const end = point(event)
  const { start, moved, element } = drag
  const rect = region(start, end)
  drag = undefined
  const lock = !moved && element && contains(element.region, end)
    && Math.hypot(end.x - start.x, end.y - start.y) < 3 ? element.sequence ?? undefined : undefined
  if (lock === undefined && (rect.right - rect.left < 1 || rect.bottom - rect.top < 1)) { clear(); return }
  if (lock === undefined) {
    delete capture.dataset.rectangle
    draw(rect)
  }
  const owner = ++revision
  selecting = true
  try {
    if (lock !== undefined) {
      const hit = await invoke<ElementRegion | null>('mac_shot_probe', { lock })
      if (owner !== revision) return
      if (hit?.pixels) showActions(hit.region, hit.pixels, hit.kind === 'frozenRectangle')
      else {
        clear()
        status.textContent = '控件范围已变化，请重试或拖动选择区域。'
      }
    } else {
      const pixels = await invoke<Pixels>('mac_shot_select', { region: rect })
      if (owner === revision) showActions(rect, pixels)
    }
  } catch (error) {
    if (owner !== revision) return
    clear()
    status.textContent = errorMessage(error)
  } finally {
    selecting = false
  }
})

function close() {
  if (!exporting) void invoke('mac_shot_cancel').catch(error => { status.textContent = errorMessage(error) })
}

async function output(action: 'copy' | 'save') {
  if (toolbar.hidden || exporting) return
  exporting = true
  const buttons = [copy, save, cancel]
  buttons.forEach(button => { button.disabled = true })
  status.textContent = ''
  try {
    await invoke('mac_shot_output', { action })
  } catch (error) {
    status.textContent = errorMessage(error)
    exporting = false
    buttons.forEach(button => { button.disabled = false })
    ;(action === 'copy' ? copy : save).focus({ preventScroll: true })
  }
}

copy.addEventListener('click', () => void output('copy'))
save.addEventListener('click', () => void output('save'))
cancel.addEventListener('click', close)
document.addEventListener('keydown', event => {
  if (event.key === 'Escape') {
    event.preventDefault()
    close()
  } else if (event.metaKey && !event.altKey && !event.ctrlKey && !event.shiftKey && !toolbar.hidden) {
    const key = event.key.toLowerCase()
    if (key !== 'c' && key !== 's') return
    event.preventDefault()
    if (!event.repeat) void output(key === 'c' ? 'copy' : 'save')
  }
})

async function initialize() {
  const info = await invoke<{ frame: string; theme: 'light' | 'dark' | 'system'; elements: boolean }>('mac_shot_info')
  document.documentElement.dataset.colorScheme = info.theme === 'system'
    ? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light') : info.theme
  const overlay = getCurrentWebviewWindow()
  await overlay.listen('mac-shot://clear', () => { if (!drag && !exporting) clear() })
  frame.src = info.frame
  try {
    await frame.decode()
  } catch {
    await invoke('mac_shot_ready', { report: { status: 'decodeFailed' } })
    return
  }
  await new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))
  await invoke('mac_shot_ready', { report: { status: 'ready', width: innerWidth, height: innerHeight } })
  ready = true
  capture.focus({ preventScroll: true })
  if (info.elements) {
    hintText = '单击可选控件或拖动选择区域 · Esc 取消'
    hint.textContent = hintText
    void probeHover()
    window.setInterval(() => void probeHover(), 100)
  }
}

void initialize().catch(error => {
  status.textContent = errorMessage(error)
  void invoke('mac_shot_ready', { report: { status: 'initializationFailed' } }).catch(() => {})
})
