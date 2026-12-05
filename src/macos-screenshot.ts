import { invoke } from '@tauri-apps/api/core'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import './ui-theme.css'
import './macos-screenshot.css'

type Point = { x: number; y: number }
type Region = { left: number; top: number; right: number; bottom: number }
type Pixels = { width: number; height: number }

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

let drag: { pointer: number; start: Point } | undefined
let revision = 0
let ready = false
let exporting = false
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
  delete capture.dataset.selected
  hint.hidden = false
  status.textContent = ''
}

function draw(rect: Region) {
  const { left, top, right, bottom } = rect
  Object.assign(selection.style, { left: `${left}px`, top: `${top}px`, width: `${right - left}px`, height: `${bottom - top}px` })
  capture.dataset.selected = ''
  selection.hidden = false
}

capture.addEventListener('pointerdown', event => {
  if (!ready || exporting || drag || event.button !== 0 || (event.target as HTMLElement).closest('#toolbar')) return
  event.preventDefault()
  clear()
  drag = { pointer: event.pointerId, start: point(event) }
  capture.setPointerCapture(event.pointerId)
  draw(region(drag.start, drag.start))
})
capture.addEventListener('pointermove', event => {
  if (event.pointerId === drag?.pointer) draw(region(drag.start, point(event)))
})
capture.addEventListener('pointercancel', event => {
  if (event.pointerId === drag?.pointer) clear()
})
capture.addEventListener('lostpointercapture', event => {
  if (event.pointerId === drag?.pointer) clear()
})
capture.addEventListener('pointerup', async event => {
  if (event.pointerId !== drag?.pointer) return
  const rect = region(drag.start, point(event))
  drag = undefined
  if (rect.right - rect.left < 1 || rect.bottom - rect.top < 1) { clear(); return }
  draw(rect)
  const owner = ++revision
  try {
    const pixels = await invoke<Pixels>('mac_shot_select', { region: rect })
    if (owner !== revision) return
    size.value = `${pixels.width} × ${pixels.height}`
    hint.hidden = true
    toolbar.hidden = false
    toolbar.style.left = `${Math.max(8, Math.min(rect.right - toolbar.offsetWidth, innerWidth - toolbar.offsetWidth - 8))}px`
    const below = rect.bottom + 8
    toolbar.style.top = `${below + toolbar.offsetHeight <= innerHeight - 8 ? below : Math.max(8, rect.top - toolbar.offsetHeight - 8)}px`
    copy.focus({ preventScroll: true })
  } catch (error) {
    if (owner !== revision) return
    clear()
    status.textContent = errorMessage(error)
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
  const info = await invoke<{ frame: string; theme: 'light' | 'dark' | 'system' }>('mac_shot_info')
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
}

void initialize().catch(error => {
  status.textContent = errorMessage(error)
  void invoke('mac_shot_ready', { report: { status: 'initializationFailed' } }).catch(() => {})
})
