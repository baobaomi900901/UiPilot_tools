import { invoke } from '@tauri-apps/api/core'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { Copy, Grid2X2, Pin, Redo2, Save, Square, Type, Undo2, X } from 'lucide-react'
import {
  ShotEditor, clamp, contains, pixelBounds, regionBetween as region, renderEdits, resizeRegion,
  strokeLimit, textAt, type Edit, type Pixels, type Point, type Region, type Tool,
} from './macos-shot-editor'
import './ui-theme.css'
import './macos-screenshot.css'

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
const pin = document.querySelector<HTMLButtonElement>('#pin')!
const undo = document.querySelector<HTMLButtonElement>('#undo')!
const redo = document.querySelector<HTMLButtonElement>('#redo')!
const canvas = document.querySelector<HTMLCanvasElement>('#edits')!
const brushCursor = document.querySelector<HTMLElement>('#brush-cursor')!
const textInput = document.querySelector<HTMLTextAreaElement>('#text-editor')!
const brush = document.querySelector<HTMLSelectElement>('#brush')!
const fontSize = document.querySelector<HTMLSelectElement>('#font-size')!
const color = document.querySelector<HTMLSelectElement>('#color')!
const tools = ['mosaic', 'text', 'rectangle'] as const
const toolsBox = document.querySelector<HTMLElement>('#tool-options')!
const toolbarControls = toolbar.querySelectorAll<HTMLButtonElement | HTMLSelectElement>('button, select')
const icons = { mosaic: Grid2X2, text: Type, rectangle: Square, undo: Undo2, redo: Redo2, cancel: X, pin: Pin, save: Save, copy: Copy }
for (const [id, icon] of Object.entries(icons)) {
  document.getElementById(id)!.innerHTML = renderToStaticMarkup(createElement(icon, { size: 17, 'aria-hidden': true }))
}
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
let editor: ShotEditor | undefined
let tool: Tool | undefined
let editableFrame: HTMLImageElement | undefined
let paintRequest = 0
let textDraft: { edit: Extract<Edit, { kind: 'text' }>; index?: number } | undefined
let resizeDrag: { pointer: number; start: Point; region: Region; edge: string } | undefined
let markDrag: { pointer: number; start: Point; edit: Exclude<Edit, { kind: 'text' }> } | undefined
let hintText = hint.textContent ?? ''
const finderHint = '访达控件预览 · 单击固定矩形或拖框 · Esc 取消'
const visualHint = '访达控件预览 · 拖动选择区域 · Esc 取消'
const point = (event: PointerEvent) => ({ x: clamp(event.clientX, innerWidth), y: clamp(event.clientY, innerHeight) })
const physical = ({ x, y }: Point) => ({ x: Math.floor(x * frame.naturalWidth / innerWidth), y: Math.floor(y * frame.naturalHeight / innerHeight) })
const scale = () => frame.naturalWidth / innerWidth
const errorMessage = (error: unknown) => typeof error === 'string' ? error : '截图操作未完成，请重试。'

function clear() {
  revision += 1
  drag = resizeDrag = markDrag = undefined
  editor = undefined
  tool = undefined
  if (textDraft) finishText(false)
  brushCursor.hidden = canvas.hidden = selection.hidden = toolbar.hidden = true
  canvas.width = canvas.height = 1
  delete capture.dataset.editing
  hover = undefined
  paintedFinder = null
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
  capture.toggleAttribute('data-hover', hovering)
  capture.toggleAttribute('data-selected', !hovering)
  selection.hidden = false
}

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

function arrangeToolbar(rect: Region) {
  const margin = 8
  toolbar.style.left = `${Math.max(margin, Math.min(rect.right - toolbar.offsetWidth, innerWidth - toolbar.offsetWidth - margin))}px`
  const below = rect.bottom + margin
  toolbar.style.top = `${below + toolbar.offsetHeight <= innerHeight - margin ? below : Math.max(margin, rect.top - toolbar.offsetHeight - margin)}px`
}

function refresh() {
  if (!editor) return
  const { region: bounds, pixels } = editor.current
  draw(bounds)
  size.value = `${pixels.width} × ${pixels.height}`
  for (const name of tools) {
    const button = document.getElementById(name) as HTMLButtonElement
    button.setAttribute('aria-pressed', String(tool === name))
    button.disabled = !editableFrame || exporting
  }
  if (tool !== 'mosaic') brushCursor.hidden = true
  toolsBox.hidden = tool === undefined
  document.getElementById('mosaic-options')!.hidden = tool !== 'mosaic'
  document.getElementById('text-options')!.hidden = tool !== 'text'
  document.getElementById('color-options')!.hidden = tool !== 'text' && tool !== 'rectangle'
  undo.disabled = exporting || !editor.canUndo
  redo.disabled = exporting || !editor.canRedo
  arrangeToolbar(bounds)
  schedulePaint()
}

function showActions(rect: Region, pixels: Pixels) {
  editor = new ShotEditor(rect, pixels)
  capture.setAttribute('data-editing', '')
  hint.hidden = true
  toolbar.hidden = false
  refresh()
  copy.focus({ preventScroll: true })
}

function paint() {
  if (!editor || !editableFrame) return
  const { pixels, edits } = editor.current
  let marks = markDrag ? [...edits, markDrag.edit] : edits
  if (textDraft?.index !== undefined) marks = marks.filter((_, index) => index !== textDraft?.index)
  if (!marks.length) { canvas.hidden = true; return }
  const sx = innerWidth / frame.naturalWidth, sy = innerHeight / frame.naturalHeight
  Object.assign(canvas.style, { left: `${pixels.x * sx}px`, top: `${pixels.y * sy}px`,
    width: `${pixels.width * sx}px`, height: `${pixels.height * sy}px` })
  renderEdits(canvas, editableFrame, pixels, marks)
  canvas.hidden = false
}

function schedulePaint() {
  if (paintRequest) return
  paintRequest = requestAnimationFrame(() => {
    paintRequest = 0
    try { paint() } catch { status.textContent = '无法预览标注，请重试。' }
  })
}

function commitMark(edit: Edit, index?: number) {
  if (!editor?.add(edit, index)) status.textContent = '标注已达到上限，请先撤销一项。'
  refresh()
}

async function beginText(at: Point) {
  if (!editor || textDraft) return
  const owner = editor
  const clip = pixelBounds(owner.current.pixels)
  const origin = physical(at)
  const index = textAt(canvas, owner.current.edits, origin)
  const previous = owner.current.edits[index]
  const edit: Extract<Edit, { kind: 'text' }> = previous?.kind === 'text' ? { ...previous } :
    { kind: 'text', clip, origin, content: '', fontSize: Number(fontSize.value) * scale(), color: color.value }
  selecting = true
  try { await invoke('mac_shot_typing', { active: true }) }
  catch (error) { status.textContent = errorMessage(error); return }
  finally { selecting = false }
  if (editor !== owner) { void invoke('mac_shot_typing', { active: false }).catch(() => {}); return }
  textDraft = { edit, index: index < 0 ? undefined : index }
  textInput.value = edit.content
  fontSize.value = String(Math.round(edit.fontSize / scale()))
  color.value = edit.color
  textInput.hidden = false
  layoutText()
  textInput.focus({ preventScroll: true })
  textInput.select()
  schedulePaint()
}

function layoutText() {
  if (!textDraft) return
  const { edit } = textDraft
  const x = edit.origin.x * innerWidth / frame.naturalWidth
  const y = edit.origin.y * innerHeight / frame.naturalHeight
  Object.assign(textInput.style, { left: `${Math.min(x, innerWidth - 90)}px`, top: `${Math.min(y, innerHeight - 28)}px`,
    width: `${Math.max(84, Math.min(230, innerWidth - x - 8))}px`,
    fontSize: `${edit.fontSize / scale()}px`, color: edit.color })
}

function finishText(saveText: boolean) {
  if (!textDraft) return
  const { edit, index } = textDraft
  textDraft = undefined
  textInput.hidden = true
  void invoke('mac_shot_typing', { active: false }).catch(() => {})
  const content = textInput.value
  if (saveText && content.trim()) commitMark({ ...edit, content }, index)
  else schedulePaint()
  capture.focus({ preventScroll: true })
}

async function changeSelection(bounds: Region, restore?: boolean) {
  const owner = editor
  if (!owner || selecting) return
  selecting = true
  try {
    const pixels = await invoke<Pixels>('mac_shot_select', { region: bounds })
    if (editor !== owner) return
    if (restore === undefined) owner.resize(bounds, pixels)
    else owner.restore(restore, pixels)
  } catch (error) {
    status.textContent = errorMessage(error)
  } finally {
    selecting = false
    if (editor === owner) refresh()
  }
}

function history(forward: boolean) {
  const target = editor?.target(forward)
  if (target && ready && !exporting && !textDraft && !markDrag && !resizeDrag) void changeSelection(target.region, forward)
}

function editPointerDown(event: PointerEvent) {
  if (!editor) return false
  if (textDraft) { finishText(true); return true }
  const current = point(event)
  const edge = (event.target as HTMLElement).dataset.edge
  if (edge) {
    resizeDrag = { pointer: event.pointerId, start: current, region: editor.current.region, edge }
    capture.setPointerCapture(event.pointerId)
    return true
  }
  if (!tool || !editableFrame || !contains(editor.current.region, current)) return false
  if (tool === 'text') { void beginText(current); return true }
  const clip = pixelBounds(editor.current.pixels)
  const start = physical(current)
  const edit: Exclude<Edit, { kind: 'text' }> = tool === 'rectangle'
    ? { kind: 'rectangle', clip, bounds: region(start, start), color: color.value }
    : { kind: 'mosaic', clip, points: [start], radius: Math.max(2, Math.round(Number(brush.value) * scale())) }
  markDrag = { pointer: event.pointerId, start, edit }
  capture.setPointerCapture(event.pointerId)
  schedulePaint()
  return true
}

function editPointerMove(event: PointerEvent) {
  const current = point(event)
  if (event.pointerId === resizeDrag?.pointer) {
    const { region: original, edge, start } = resizeDrag
    draw(resizeRegion(original, edge, { x: current.x - start.x, y: current.y - start.y }, innerWidth, innerHeight))
    return
  }
  if (event.pointerId !== markDrag?.pointer) return
  const p = physical(current)
  const { edit, start } = markDrag
  if (edit.kind === 'rectangle') markDrag.edit = { ...edit, bounds: region(start, p) }
  else {
    const last = edit.points[edit.points.length - 1]
    const value = contains(edit.clip, p) ? p : null
    if (edit.points.length < strokeLimit && (last?.x !== value?.x || last?.y !== value?.y))
      (edit.points as (Point | null)[]).push(value)
  }
  schedulePaint()
}

capture.addEventListener('pointerdown', event => {
  if (!ready || exporting || selecting || drag || resizeDrag || markDrag || event.button !== 0
    || (event.target as HTMLElement).closest('#toolbar, #text-editor')) return
  event.preventDefault()
  if (editPointerDown(event)) return
  const start = point(event)
  const element = hover && hover.sequence !== null && contains(hover.region, start)
    && (hover.kind === 'verified' || paintedFinder === hover.sequence) ? hover : undefined
  clear()
  drag = { pointer: event.pointerId, start, element, moved: false }
  capture.setPointerCapture(event.pointerId)
  draw(element?.region ?? region(start, start))
})
capture.addEventListener('pointermove', event => {
  const cursorPoint = point(event)
  const overToolbar = (event.target as Element).closest('#toolbar, #text-editor')
  brushCursor.hidden = tool !== 'mosaic' || exporting || !!resizeDrag || !!overToolbar
    || !editor || !contains(editor.current.region, cursorPoint)
  if (!brushCursor.hidden) {
    const radius = Number(brush.value)
    Object.assign(brushCursor.style, { left: `${cursorPoint.x}px`, top: `${cursorPoint.y}px`,
      width: `${2 * radius}px`, height: `${2 * radius}px` })
  }
  if (resizeDrag || markDrag) { editPointerMove(event); return }
  const current = point(event)
  if (drag && event.pointerId === drag.pointer) {
    if (!drag.element || Math.hypot(current.x - drag.start.x, current.y - drag.start.y) >= 3) drag.moved = true
    if (drag.moved) draw(region(drag.start, current))
  } else if (hover && !contains(hover.region, current)) {
    revision += 1
    dismissHover()
  }
})
capture.addEventListener('pointerleave', () => {
  brushCursor.hidden = true
  if (drag || selecting || !toolbar.hidden) return
  revision += 1
  dismissHover()
})
function cancelPointer(event: PointerEvent) {
  if (event.pointerId === drag?.pointer) clear()
  if (event.pointerId === resizeDrag?.pointer || event.pointerId === markDrag?.pointer) {
    resizeDrag = markDrag = undefined
    refresh()
  }
}
capture.addEventListener('pointercancel', cancelPointer)
capture.addEventListener('lostpointercapture', cancelPointer)
capture.addEventListener('pointerup', async event => {
  if (resizeDrag?.pointer === event.pointerId) {
    const { region: original, edge, start } = resizeDrag
    resizeDrag = undefined
    const end = point(event)
    await changeSelection(resizeRegion(original, edge, { x: end.x - start.x, y: end.y - start.y }, innerWidth, innerHeight))
    return
  }
  if (markDrag?.pointer === event.pointerId) {
    editPointerMove(event)
    const { edit } = markDrag
    markDrag = undefined
    if (edit.kind === 'mosaic' || (edit.bounds.right - edit.bounds.left >= 2 && edit.bounds.bottom - edit.bounds.top >= 2))
      commitMark(edit)
    else schedulePaint()
    return
  }
  if (!drag || event.pointerId !== drag.pointer) return
  const end = point(event)
  const { start, moved, element } = drag
  const rect = region(start, end)
  drag = undefined
  const lock = !moved && element && contains(element.region, end)
    && Math.hypot(end.x - start.x, end.y - start.y) < 3 ? element.sequence ?? undefined : undefined
  if (lock === undefined && (rect.right - rect.left < 1 || rect.bottom - rect.top < 1)) { clear(); return }
  if (lock === undefined) draw(rect)
  const owner = ++revision
  selecting = true
  try {
    if (lock !== undefined) {
      const hit = await invoke<ElementRegion | null>('mac_shot_probe', { lock })
      if (owner !== revision) return
      if (hit?.pixels) showActions(hit.region, hit.pixels)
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

type Output = 'copy' | 'save' | 'pin'

async function output(action: Output) {
  if (!editor || exporting || selecting || markDrag || resizeDrag) return
  finishText(true)
  exporting = true
  toolbarControls.forEach(control => { control.disabled = true })
  status.textContent = ''
  brushCursor.hidden = true
  try {
    if (editor.current.edits.length) {
      paint()
      const png = await new Promise<Blob>((resolve, reject) =>
        canvas.toBlob(blob => blob ? resolve(blob) : reject('无法编码标注截图。'), 'image/png'))
      if (png.size > 80 * 1024 * 1024) throw '标注截图过大，请缩小选区。'
      const bytes = new Uint8Array(png.size + 1)
      bytes[0] = { copy: 0, save: 1, pin: 2 }[action]
      bytes.set(new Uint8Array(await png.arrayBuffer()), 1)
      await invoke('mac_shot_output_edited', bytes)
    } else {
      await invoke('mac_shot_output', { action })
    }
  } catch (error) {
    status.textContent = errorMessage(error)
    exporting = false
    toolbarControls.forEach(control => { control.disabled = false })
    refresh()
    ;({ copy, save, pin }[action]).focus({ preventScroll: true })
  }
}

for (const name of tools) document.getElementById(name)!.addEventListener('click', () => {
  finishText(true)
  tool = tool === name ? undefined : name
  refresh()
})
undo.addEventListener('click', () => { finishText(true); history(false) })
redo.addEventListener('click', () => { finishText(true); history(true) })
copy.addEventListener('click', () => void output('copy'))
save.addEventListener('click', () => void output('save'))
pin.addEventListener('click', () => void output('pin'))
for (const option of [fontSize, color]) option.addEventListener('change', () => {
  if (!textDraft) return
  textDraft.edit.fontSize = Number(fontSize.value) * scale()
  textDraft.edit.color = color.value
  layoutText()
  textInput.focus({ preventScroll: true })
})
cancel.addEventListener('click', close)
document.addEventListener('keydown', event => {
  if (event.isComposing || event.keyCode === 229) return
  if (textDraft && (event.target === textInput || event.key === 'Escape')) {
    if (event.key === 'Escape' || (event.key === 'Enter' && event.metaKey)) {
      event.preventDefault()
      finishText(event.key !== 'Escape')
    }
    return
  }
  if (event.key === 'Escape') {
    event.preventDefault()
    close()
  } else if (event.metaKey && !event.altKey && !event.ctrlKey && editor) {
    const key = event.key.toLowerCase()
    if (!['c', 's', 'z'].includes(key)) return
    event.preventDefault()
    if (event.repeat) return
    if (key === 'z') history(event.shiftKey)
    else if (!event.shiftKey) void output(key === 'c' ? 'copy' : 'save')
  } else if (editor && !exporting && !event.metaKey && !event.ctrlKey && !event.altKey
    && (event.target === capture || event.target instanceof HTMLButtonElement)) {
    const amount = event.shiftKey ? 10 : 1
    const delta = { ArrowLeft: { x: -amount, y: 0 }, ArrowRight: { x: amount, y: 0 },
      ArrowUp: { x: 0, y: -amount }, ArrowDown: { x: 0, y: amount } }[event.key]
    if (delta) {
      event.preventDefault()
      const edge = (event.target as HTMLElement).dataset.edge ?? 'move'
      void changeSelection(resizeRegion(editor.current.region, edge, delta, innerWidth, innerHeight))
    }
  }
})

async function initialize() {
  const info = await invoke<{ frame: string; theme: 'light' | 'dark' | 'system'; elements: boolean }>('mac_shot_info')
  document.documentElement.dataset.colorScheme = info.theme === 'system'
    ? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light') : info.theme
  const overlay = getCurrentWebviewWindow()
  await Promise.all([
    overlay.listen('mac-shot://clear', () => { if (!drag && !exporting) clear() }),
    overlay.listen<boolean>('mac-shot://history', ({ payload }) => { if (typeof payload === 'boolean') history(payload) }),
  ])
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
  void loadEditableFrame()
  if (info.elements) {
    hintText = '单击可选控件或拖动选择区域 · Esc 取消'
    hint.textContent = hintText
    void probeHover()
    window.setInterval(() => void probeHover(), 100)
  }
}

async function loadEditableFrame() {
  try {
    const bytes = await invoke<ArrayBuffer>('mac_shot_frame')
    const url = URL.createObjectURL(new Blob([bytes], { type: 'image/png' }))
    try {
      const image = new Image()
      image.src = url
      await image.decode()
      if (image.naturalWidth !== frame.naturalWidth || image.naturalHeight !== frame.naturalHeight) return
      editableFrame = image
      refresh()
    } finally { URL.revokeObjectURL(url) }
  } catch {
    status.textContent = '无法载入标注画布，仍可复制、保存或贴图。'
  }
}

void initialize().catch(error => {
  status.textContent = errorMessage(error)
  void invoke('mac_shot_ready', { report: { status: 'initializationFailed' } }).catch(() => {})
})
