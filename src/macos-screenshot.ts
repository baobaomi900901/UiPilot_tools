import { invoke } from '@tauri-apps/api/core'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { createElement } from 'react'
import { renderToStaticMarkup } from 'react-dom/server'
import { Check, Copy, Grid2X2, Pin, Redo2, Save, Square, Type, Undo2, X } from 'lucide-react'
import {
  ShotEditor, clamp, contains, intersection, measureTextEdit, moveText, pixelBounds, regionBetween as region,
  renderEdits, resizeRegion, strokeLimit, textAt, textFontFamily, textLimit, textLineHeight, textOutline,
  type Edit, type Pixels, type Point, type Region, type TextEdit, type TextHit, type Tool,
} from './macos-shot-editor'
import './ui-theme.css'
import './macos-screenshot.css'

type ElementRegion = {
  sequence: number | null
  region: Region
  pixels: Pixels | null
  kind: 'verified' | 'finderPreview' | 'frozenRectangle' | 'window'
  span?: Region
}

const capture = document.querySelector<HTMLElement>('#capture')!
const frame = document.querySelector<HTMLImageElement>('#frame')!
const combinedFrame = document.querySelector<HTMLImageElement>('#combined-frame')!
const selection = document.querySelector<HTMLElement>('#selection')!
const toolbar = document.querySelector<HTMLElement>('#toolbar')!
const size = document.querySelector<HTMLOutputElement>('#size')!
const view = getCurrentWebview()
const pinned = view.label?.startsWith('mac-pin-editor-') === true
const apply = document.querySelector<HTMLButtonElement>('#apply')!
const copy = document.querySelector<HTMLButtonElement>('#copy')!
const save = document.querySelector<HTMLButtonElement>('#save')!
const cancel = document.querySelector<HTMLButtonElement>('#cancel')!
const pin = document.querySelector<HTMLButtonElement>('#pin')!
const undo = document.querySelector<HTMLButtonElement>('#undo')!
const redo = document.querySelector<HTMLButtonElement>('#redo')!
const canvas = document.querySelector<HTMLCanvasElement>('#edits')!
const brushCursor = document.querySelector<HTMLElement>('#brush-cursor')!
const textLayer = document.querySelector<HTMLElement>('#text-layer')!
const textInput = document.querySelector<HTMLElement>('#text-editor')!
const textOutlineNode = document.querySelector<HTMLElement>('#text-outline')!
const brush = document.querySelector<HTMLSelectElement>('#brush')!
const fontSize = document.querySelector<HTMLSelectElement>('#font-size')!
const color = document.querySelector<HTMLSelectElement>('#color')!
const tools = ['mosaic', 'text', 'rectangle'] as const
const toolsBox = document.querySelector<HTMLElement>('#tool-options')!
const toolbarControls = toolbar.querySelectorAll<HTMLButtonElement | HTMLSelectElement>('button, select')
const icons = { mosaic: Grid2X2, text: Type, rectangle: Square, undo: Undo2, redo: Redo2, cancel: X, pin: Pin, save: Save, copy: Copy, apply: Check }
for (const [id, icon] of Object.entries(icons)) {
  document.getElementById(id)!.innerHTML = renderToStaticMarkup(createElement(icon, { size: 17, 'aria-hidden': true }))
}
const hint = document.querySelector<HTMLElement>('#hint')!
const status = document.querySelector<HTMLElement>('#status')!

let drag: { pointer: number; start: Point; element?: ElementRegion; moved: boolean } | undefined
let hover: ElementRegion | undefined
let probeInFlight = false
let windowMode = false
let multiDisplay = false
let spanBounds: Region | undefined
let frameBeforeSpan: HTMLImageElement | undefined
let spanPreviewPending = false
let spanPreviewActive = false
let paintedFinder: number | null = null
let selecting = false
let revision = 0
let ready = false
let exporting = false
let editor: ShotEditor | undefined
let tool: Tool | undefined
let editableFrame: HTMLImageElement | undefined
let pinBounds: Region | undefined
let pinToolbar: Region | undefined
let pinViewport: { width: number; height: number } | undefined
let chromePaint = 0
let paintRequest = 0
let textDraft: { edit: TextEdit; index?: number } | undefined
let textDrag: { pointer: number; start: Point; hit: TextHit; edit: TextEdit } | undefined
let resizeDrag: { pointer: number; start: Point; region: Region; edge: string } | undefined
let markDrag: { pointer: number; start: Point; edit: Exclude<Edit, { kind: 'text' }> } | undefined
let hintText = hint.textContent ?? ''
const finderHint = '访达控件预览 · 单击固定矩形或拖框 · Esc 取消'
const visualHint = '访达控件预览 · 拖动选择区域 · Esc 取消'
const point = (event: PointerEvent) => ({ x: clamp(event.clientX, innerWidth), y: clamp(event.clientY, innerHeight) })
const frameBounds = () => spanBounds ?? pinBounds ?? { left: 0, top: 0, right: innerWidth, bottom: innerHeight }
const scale = () => {
  const bounds = frameBounds()
  return (spanBounds ? editableFrame?.naturalWidth ?? 0 : frame.naturalWidth) / (bounds.right - bounds.left)
}
const verticalScale = () => {
  const bounds = frameBounds()
  return (spanBounds ? editableFrame?.naturalHeight ?? 0 : frame.naturalHeight) / (bounds.bottom - bounds.top)
}
const physical = ({ x, y }: Point) => {
  const bounds = frameBounds()
  return { x: Math.floor((x - bounds.left) * scale()), y: Math.floor((y - bounds.top) * verticalScale()) }
}
const errorMessage = (error: unknown) => typeof error === 'string' ? error : '截图操作未完成，请重试。'

function clear() {
  revision += 1
  drag = resizeDrag = markDrag = textDrag = undefined
  showTextOutline()
  editor = undefined
  tool = undefined
  if (textDraft) finishText(false)
  brushCursor.hidden = canvas.hidden = selection.hidden = toolbar.hidden = size.hidden = true
  canvas.width = canvas.height = 1
  delete capture.dataset.editing
  if (spanBounds) {
    spanBounds = undefined
    editableFrame = frameBeforeSpan
    frameBeforeSpan = undefined
    combinedFrame.hidden = true
    combinedFrame.removeAttribute('src')
    delete capture.dataset.spanning
  }
  hover = undefined
  paintedFinder = null
  delete capture.dataset.selected
  delete capture.dataset.selectedElsewhere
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

function rawPoint(event: PointerEvent): Point {
  return { x: event.clientX, y: event.clientY }
}

function outsideViewport(rect: Region) {
  return rect.left < 0 || rect.top < 0 || rect.right > innerWidth || rect.bottom > innerHeight
}

function previewSpan(rect: Region) {
  const across = multiDisplay && outsideViewport(rect)
  if ((!across && !spanPreviewActive) || spanPreviewPending) return
  spanPreviewActive = across
  spanPreviewPending = true
  void invoke('mac_shot_span', { region: across ? rect : null, commit: false })
    .catch(() => {}).finally(() => { spanPreviewPending = false })
}

function deleteSpanPreview() {
  if (!spanPreviewActive) return
  spanPreviewActive = false
  void invoke('mac_shot_span', { region: null, commit: false }).catch(() => {})
}

async function showSpan(pixels: Pixels, owner: number) {
  const ratio = Math.min(1, (innerWidth - 64) / pixels.width, (innerHeight - 160) / pixels.height)
  const width = Math.max(1, pixels.width * ratio)
  const height = Math.max(1, pixels.height * ratio)
  const left = (innerWidth - width) / 2
  const top = (innerHeight - height) / 2
  const bounds = { left, top, right: left + width, bottom: top + height }
  frameBeforeSpan = editableFrame
  editableFrame = undefined
  spanBounds = bounds
  capture.setAttribute('data-spanning', '')
  try {
    const bytes = await invoke<ArrayBuffer>('mac_shot_frame', { span: true })
    if (owner !== revision) return
    const url = URL.createObjectURL(new Blob([bytes], { type: 'image/png' }))
    try {
      combinedFrame.src = url
      await combinedFrame.decode()
    } finally { URL.revokeObjectURL(url) }
    if (owner !== revision) return
    combinedFrame.hidden = false
    Object.assign(combinedFrame.style, { left: `${left}px`, top: `${top}px`, width: `${width}px`, height: `${height}px` })
    editableFrame = combinedFrame
  } catch {
    if (owner !== revision) return
    status.textContent = '无法预览跨屏截图，仍可复制、保存或贴图。'
  }
  showActions(bounds, pixels)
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
    const hit = windowMode
      ? await invoke<ElementRegion | null>('mac_shot_window', { select: false })
      : await invoke<ElementRegion | null>('mac_shot_probe', { lock: null })
    if (owner !== revision || drag || selecting) return
    if (!hit) {
      if (windowMode) deleteSpanPreview()
      dismissHover()
      return
    }
    const prior = hover
    hover = hit
    if (hit.span) previewSpan(hit.span)
    else if (windowMode) deleteSpanPreview()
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

function arrangeToolbar(rect: Region): { space: Region; above: boolean } {
  const margin = 8
  if (pinToolbar) {
    const desiredRight = Math.max(rect.right, 344)
    toolbar.style.right = `${Math.max(margin, pinToolbar.right - desiredRight + margin)}px`
    toolbar.style.top = `${pinToolbar.top + 5}px`
    return { space: pinToolbar, above: pinToolbar.bottom <= rect.top }
  }
  // Reserve the same space whether the brush, text, or color settings are open.
  const height = 68
  const width = Math.min(292, Math.max(0, innerWidth - 2 * margin))
  const left = Math.max(margin, Math.min(rect.right - width, innerWidth - width - margin))
  const below = rect.bottom + margin
  const above = below + height > innerHeight - margin
  const top = above ? Math.max(margin, rect.top - height - margin) : below
  toolbar.style.left = `${left}px`
  toolbar.style.top = `${above ? Math.max(margin, rect.top - toolbar.offsetHeight - margin) : below}px`
  return { space: { left, right: left + width, top, bottom: top + height }, above }
}

function positionSize(rect: Region, { space, above }: ReturnType<typeof arrangeToolbar>) {
  const points = (extent: number) => Math.round(extent * 10) / 10
  size.value = spanBounds && editor ? `${editor.current.pixels.width} × ${editor.current.pixels.height} px`
    : `${points(rect.right - rect.left)} × ${points(rect.bottom - rect.top)} pt`
  size.setAttribute('aria-label', spanBounds ? '选区尺寸（像素）' : '选区尺寸（点）')
  size.hidden = false
  const width = size.offsetWidth, height = size.offsetHeight, gap = 6
  // A pin starts offscreen. Use the viewport assigned by AppKit during that handshake.
  const viewWidth = pinViewport?.width ?? innerWidth
  const viewHeight = pinViewport?.height ?? innerHeight
  const x = clamp(rect.left, viewWidth - width)
  const y = clamp(above ? rect.bottom - height : rect.top, viewHeight - height)
  const top = { x, y: rect.top - height - gap }
  const bottom = { x, y: rect.bottom + gap }
  const candidates = [
    above ? bottom : top,
    { x: rect.left - width - gap, y },
    { x: rect.right + gap, y },
    above ? top : bottom,
  ]
  const position = candidates.find(({ x, y }) => x >= 0 && y >= 0
    && x + width <= viewWidth && y + height <= viewHeight
    && !intersection({ left: x, top: y, right: x + width, bottom: y + height }, space))
  if (!position) {
    size.hidden = true
    return
  }
  size.style.left = `${position.x}px`
  size.style.top = `${position.y}px`
}

function pinChrome() {
  const visibleBounds = (node: HTMLElement): Region | null => {
    const { left, top, right, bottom, width, height } = node.getBoundingClientRect()
    return width > 0 && height > 0 ? { left, top, right, bottom } : null
  }
  return { toolbar: visibleBounds(toolbar), size: visibleBounds(size), status: visibleBounds(status) }
}

function schedulePinChrome() {
  if (!pinned || !ready || chromePaint) return
  chromePaint = requestAnimationFrame(() => {
    chromePaint = 0
    void invoke('mac_pin_edit_chrome', { chrome: pinChrome() }).catch(() => {})
  })
}

function refresh() {
  if (!editor) return
  const { region: bounds } = editor.current
  draw(bounds)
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
  positionSize(bounds, arrangeToolbar(bounds))
  schedulePinChrome()
  schedulePaint()
}

function showActions(rect: Region, pixels: Pixels) {
  editor = new ShotEditor(rect, pixels)
  capture.setAttribute('data-editing', '')
  hint.hidden = true
  toolbar.hidden = false
  refresh()
  ;(pinned ? apply : copy).focus({ preventScroll: true })
}

function paint() {
  if (!editor || !editableFrame) return
  const { pixels, edits } = editor.current
  let marks = markDrag ? [...edits, markDrag.edit] : edits
  if (textDrag) {
    const { hit, edit } = textDrag
    marks = marks.map((mark, index) => index === hit.index ? edit : mark)
  }
  if (textDraft?.index !== undefined) marks = marks.filter((_, index) => index !== textDraft?.index)
  if (!marks.length) { canvas.hidden = true; return }
  positionOnScreen(canvas, pixelBounds(pixels))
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

function positionOnScreen(node: HTMLElement, bounds: Region) {
  const image = frameBounds()
  Object.assign(node.style, {
    left: `${image.left + bounds.left / scale()}px`, top: `${image.top + bounds.top / verticalScale()}px`,
    width: `${(bounds.right - bounds.left) / scale()}px`, height: `${(bounds.bottom - bounds.top) / verticalScale()}px`,
  })
}

const textPadding = () => ({ x: 5 * scale(), y: 5 * verticalScale() })

function findText(at: Point) {
  if (!editor || !editableFrame || (tool && tool !== 'text') || !contains(editor.current.region, at)) return
  const ctx = canvas.getContext('2d')
  if (!ctx) return
  return textAt(editor.current.edits, pixelBounds(editor.current.pixels), physical(at), textPadding(),
    edit => measureTextEdit(ctx, edit))
}

function showTextOutline(bounds?: Region, part?: TextHit['part']) {
  textOutlineNode.hidden = !bounds
  if (bounds && part) {
    positionOnScreen(textOutlineNode, bounds)
    capture.dataset.textHit = part
  } else delete capture.dataset.textHit
}

function hoverText(at: Point) {
  const hit = findText(at)
  showTextOutline(hit?.outline, hit?.part)
}

const setTyping = (active: boolean) => invoke(pinned ? 'mac_pin_edit_typing' : 'mac_shot_typing', { active })

async function beginText(at: Point, hit?: TextHit) {
  if (!editor || textDraft) return
  const owner = editor
  const clip = pixelBounds(owner.current.pixels)
  const edit: TextEdit = hit ? { ...hit.edit } : {
    kind: 'text', clip, origin: physical(at), content: '', fontSize: Number(fontSize.value) * scale(), color: color.value,
  }
  selecting = true
  showTextOutline()
  try { await setTyping(true) }
  catch (error) { status.textContent = errorMessage(error); return }
  finally { selecting = false }
  if (editor !== owner) { void setTyping(false).catch(() => {}); return }
  textDraft = { edit, index: hit?.index }
  tool = 'text'
  textInput.textContent = edit.content
  fontSize.value = String(Math.round(edit.fontSize / scale()))
  color.value = edit.color
  textLayer.hidden = false
  layoutText()
  refresh()
  textInput.focus({ preventScroll: true })
  let caret = document.caretRangeFromPoint?.(at.x, at.y)
  if (!caret || !textInput.contains(caret.startContainer)) {
    caret = document.createRange()
    caret.selectNodeContents(textInput)
    caret.collapse(false)
  }
  const textSelection = document.getSelection()
  textSelection?.removeAllRanges()
  textSelection?.addRange(caret)
}

function layoutText() {
  if (!textDraft || !editor) return
  const { edit } = textDraft
  const clip = intersection(edit.clip, pixelBounds(editor.current.pixels))
  if (!clip) return
  positionOnScreen(textLayer, clip)
  Object.assign(textInput.style, {
    left: `${(edit.origin.x - clip.left) / scale()}px`,
    top: `${(edit.origin.y - clip.top) / verticalScale()}px`,
    fontSize: `${edit.fontSize / scale()}px`, fontFamily: textFontFamily,
    lineHeight: String(textLineHeight), color: edit.color,
  })
}

function finishText(saveText: boolean) {
  if (!textDraft) return
  const { edit, index } = textDraft
  const content = textInput.innerText.slice(0, textLimit).replace(/[\uD800-\uDBFF]$/u, '')
  const previous = index === undefined ? undefined : editor?.current.edits[index]
  textDraft = undefined
  tool = undefined
  textLayer.hidden = true
  void setTyping(false).catch(() => {})
  if (saveText && content.trim() && (previous?.kind !== 'text'
    || content !== previous.content || edit.fontSize !== previous.fontSize || edit.color !== previous.color)) {
    commitMark({ ...edit, content }, index)
  } else refresh()
  capture.focus({ preventScroll: true })
}

async function changeSelection(bounds: Region, restore?: boolean) {
  const owner = editor
  if (!owner || selecting) return
  selecting = true
  showTextOutline()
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
  if (!target || !ready || exporting || textDraft || textDrag || markDrag || resizeDrag) return
  if (pinned || spanBounds) {
    editor?.restore(forward, target.pixels)
    showTextOutline()
    refresh()
  } else void changeSelection(target.region, forward)
}

function editPointerDown(event: PointerEvent) {
  if (!editor) return false
  if (textDraft) { finishText(true); return true }
  const current = point(event)
  const edge = (event.target as HTMLElement).dataset.edge
  if (edge) {
    showTextOutline()
    resizeDrag = { pointer: event.pointerId, start: current, region: editor.current.region, edge }
    capture.setPointerCapture(event.pointerId)
    return true
  }
  const hit = findText(current)
  if (hit?.part === 'content') { void beginText(current, hit); return true }
  if (hit) {
    textDrag = { pointer: event.pointerId, start: physical(current), hit, edit: hit.edit }
    capture.setPointerCapture(event.pointerId)
    showTextOutline(hit.outline, 'border')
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
  if (editor && event.pointerId === textDrag?.pointer) {
    const { start, hit } = textDrag
    const p = physical(current)
    const delta = { x: p.x - start.x, y: p.y - start.y }
    const clip = pixelBounds(editor.current.pixels)
    textDrag.edit = delta.x || delta.y ? moveText(hit.edit, delta, hit.size, clip) : hit.edit
    showTextOutline(textOutline(textDrag.edit, hit.size, clip, textPadding())?.outline, 'border')
    schedulePaint()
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
  if (!ready || exporting || selecting || drag || resizeDrag || markDrag || textDrag || event.button !== 0
    || (event.target as HTMLElement).closest('#toolbar, #text-editor')) return
  event.preventDefault()
  if (editPointerDown(event) || pinned || windowMode) return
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
  if (resizeDrag || markDrag || textDrag) { editPointerMove(event); return }
  if (editor) {
    if (textDraft || exporting || selecting || overToolbar || (event.target as HTMLElement).dataset.edge)
      showTextOutline()
    else hoverText(cursorPoint)
    return
  }
  const current = point(event)
  if (drag && event.pointerId === drag.pointer) {
    if (!drag.element || Math.hypot(current.x - drag.start.x, current.y - drag.start.y) >= 3) drag.moved = true
    if (drag.moved) {
      draw(region(drag.start, current))
      previewSpan(region(drag.start, rawPoint(event)))
    }
  } else if (hover && !contains(hover.region, current)) {
    revision += 1
    dismissHover()
  }
})
capture.addEventListener('pointerleave', () => {
  brushCursor.hidden = true
  if (!textDrag) showTextOutline()
  if (drag || selecting || !toolbar.hidden) return
  revision += 1
  dismissHover()
})
function cancelPointer(event: PointerEvent) {
  if (event.pointerId === drag?.pointer) { deleteSpanPreview(); clear() }
  if (event.pointerId === textDrag?.pointer) {
    textDrag = undefined
    showTextOutline()
    schedulePaint()
  }
  if (event.pointerId === resizeDrag?.pointer || event.pointerId === markDrag?.pointer) {
    resizeDrag = markDrag = undefined
    refresh()
  }
}
capture.addEventListener('pointercancel', cancelPointer)
capture.addEventListener('lostpointercapture', cancelPointer)
capture.addEventListener('pointerup', async event => {
  if (windowMode && !editor && ready && !selecting && event.button === 0) {
    selecting = true
    const owner = ++revision
    try {
      const hit = await invoke<ElementRegion | null>('mac_shot_window', { select: true })
      if (owner !== revision) return
      if (hit?.span) {
        const pixels = await invoke<Pixels | null>('mac_shot_span', { region: hit.span, commit: true })
        if (owner === revision && pixels) await showSpan(pixels, owner)
      } else if (hit?.pixels) showActions(hit.region, hit.pixels)
    } catch (error) {
      if (owner === revision) status.textContent = errorMessage(error)
    } finally { selecting = false }
    return
  }
  if (resizeDrag?.pointer === event.pointerId) {
    const { region: original, edge, start } = resizeDrag
    resizeDrag = undefined
    const end = point(event)
    await changeSelection(resizeRegion(original, edge, { x: end.x - start.x, y: end.y - start.y }, innerWidth, innerHeight))
    return
  }
  if (textDrag?.pointer === event.pointerId) {
    editPointerMove(event)
    const { hit, edit } = textDrag
    textDrag = undefined
    if (edit.origin.x !== hit.edit.origin.x || edit.origin.y !== hit.edit.origin.y) commitMark(edit, hit.index)
    else schedulePaint()
    hoverText(point(event))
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
  const raw = region(start, rawPoint(event))
  const crossing = multiDisplay && outsideViewport(raw)
  drag = undefined
  spanPreviewActive = false
  const lock = !moved && element && contains(element.region, end)
    && Math.hypot(end.x - start.x, end.y - start.y) < 3 ? element.sequence ?? undefined : undefined
  if (!crossing && lock === undefined && (rect.right - rect.left < 1 || rect.bottom - rect.top < 1)) { clear(); return }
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
    } else if (crossing) {
      const pixels = await invoke<Pixels | null>('mac_shot_span', { region: raw, commit: true })
      if (owner !== revision) return
      if (pixels) await showSpan(pixels, owner)
      else {
        const local = await invoke<Pixels>('mac_shot_select', { region: rect })
        if (owner === revision) showActions(rect, local)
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
  if (!exporting) void invoke(pinned ? 'mac_pin_edit_cancel' : 'mac_shot_cancel').catch(error => { status.textContent = errorMessage(error) })
}

type Output = 'copy' | 'save' | 'pin' | 'apply'

async function output(action: Output) {
  if (!editor || exporting || selecting || markDrag || textDrag || resizeDrag) return
  finishText(true)
  showTextOutline()
  exporting = true
  toolbarControls.forEach(control => { control.disabled = true })
  status.textContent = ''
  brushCursor.hidden = true
  try {
    let buffer = new ArrayBuffer(0)
    if (editor.current.edits.length) {
      paint()
      const png = await new Promise<Blob>((resolve, reject) =>
        canvas.toBlob(blob => blob ? resolve(blob) : reject('无法编码标注截图。'), 'image/png'))
      if (png.size > 80 * 1024 * 1024) throw '标注截图过大，请缩小选区。'
      buffer = await png.arrayBuffer()
    }
    if (pinned || buffer.byteLength) {
      const packet = new Uint8Array(buffer.byteLength + 1)
      packet[0] = { copy: 0, save: 1, pin: 2, apply: 3 }[action]
      packet.set(new Uint8Array(buffer), 1)
      if (pinned) {
        if (await invoke<boolean>('mac_pin_edit_output', packet)) return
      } else {
        await invoke('mac_shot_output_edited', packet)
        return
      }
    } else {
      await invoke('mac_shot_output', { action })
      return
    }
  } catch (error) {
    status.textContent = errorMessage(error)
  }
  exporting = false
  toolbarControls.forEach(control => { control.disabled = false })
  refresh()
  ;({ copy, save, pin, apply }[action]).focus({ preventScroll: true })
}

for (const name of tools) document.getElementById(name)!.addEventListener('click', () => {
  const next = tool === name ? undefined : name
  finishText(true)
  tool = next
  showTextOutline()
  refresh()
})
undo.addEventListener('click', () => { finishText(true); history(false) })
redo.addEventListener('click', () => { finishText(true); history(true) })
copy.addEventListener('click', () => void output('copy'))
save.addEventListener('click', () => void output('save'))
pin.addEventListener('click', () => void output('pin'))
apply.addEventListener('click', () => void output('apply'))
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
  if (textDraft) {
    if (event.key === 'Escape'
      || (event.key === 'Enter' && event.metaKey && !event.altKey && !event.ctrlKey && !event.shiftKey)) {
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
    if (pinned && key === 'Enter' && !event.shiftKey) {
      event.preventDefault()
      if (!event.repeat) void output('apply')
      return
    }
    if (!['c', 's', 'z'].includes(key)) return
    event.preventDefault()
    if (event.repeat) return
    if (key === 'z') history(event.shiftKey)
    else if (!event.shiftKey) void output(key === 'c' ? 'copy' : 'save')
  } else if (!pinned && editor && !exporting && !event.metaKey && !event.ctrlKey && !event.altKey
    && !textDrag && (event.target === capture || event.target instanceof HTMLButtonElement)) {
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

type Theme = 'light' | 'dark' | 'system'
function setTheme(theme: Theme) {
  document.documentElement.dataset.colorScheme = theme === 'system'
    ? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light') : theme
}

async function initialize() {
  const info = await invoke<{ frame: string; theme: Theme; elements: boolean; windowMode?: boolean; multiDisplay?: boolean }>('mac_shot_info')
  windowMode = info.windowMode === true
  multiDisplay = info.multiDisplay === true
  setTheme(info.theme)
  const overlay = getCurrentWebviewWindow()
  await Promise.all([
    overlay.listen('mac-shot://clear', () => {
      if (drag || exporting) return
      clear()
      capture.setAttribute('data-selected-elsewhere', '')
    }),
    overlay.listen<Region | null>('mac-shot://span-preview', ({ payload }) => {
      if (drag || editor || selecting || exporting) return
      if (payload) draw(payload)
      else clear()
    }),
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
  if (multiDisplay && !windowMode) {
    hintText = info.elements ? '单击控件或拖动选择区域，可跨显示器 · Esc 取消' : '拖动选择区域，可跨显示器 · Esc 取消'
    hint.textContent = hintText
  }
  if (info.elements || windowMode) {
    if (windowMode) hintText = '单击选择窗口 · Esc 取消'
    else if (!multiDisplay) hintText = '单击可选控件或拖动选择区域 · Esc 取消'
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
      if (spanBounds) frameBeforeSpan = image
      else editableFrame = image
      refresh()
    } finally { URL.revokeObjectURL(url) }
  } catch {
    status.textContent = '无法载入标注画布，仍可复制、保存或贴图。'
  }
}

async function initializePin() {
  document.title = '贴图标注'
  capture.setAttribute('data-pin-editor', '')
  hint.hidden = true
  apply.hidden = false
  const [info, bytes] = await Promise.all([
    invoke<{ theme: Theme; image: Region; toolbar: Region; viewport: { width: number; height: number } }>('mac_pin_edit_info'),
    invoke<ArrayBuffer>('mac_pin_edit_frame'),
  ])
  setTheme(info.theme)
  await view.listen<boolean>('mac-shot://history', ({ payload }) => { if (typeof payload === 'boolean') history(payload) })
  const url = URL.createObjectURL(new Blob([bytes], { type: 'image/png' }))
  try {
    frame.src = url
    await frame.decode()
  } finally { URL.revokeObjectURL(url) }
  const { naturalWidth: width, naturalHeight: height } = frame
  if (!width || !height) throw '无法显示贴图。'
  pinBounds = info.image
  pinToolbar = info.toolbar
  pinViewport = info.viewport
  editableFrame = frame
  positionOnScreen(frame, { left: 0, top: 0, right: width, bottom: height })
  showActions(pinBounds, { x: 0, y: 0, width, height })
  await invoke('mac_pin_edit_ready', { loaded: true, chrome: pinChrome() })
  ready = true
  if (typeof ResizeObserver !== 'undefined') {
    const observer = new ResizeObserver(schedulePinChrome)
    for (const node of [toolbar, size, status]) observer.observe(node)
  }
}

void (pinned ? initializePin() : initialize()).catch(error => {
  status.textContent = errorMessage(error)
  if (pinned) void invoke('mac_pin_edit_ready', { loaded: false }).catch(() => {})
  else void invoke('mac_shot_ready', { report: { status: 'initializationFailed' } }).catch(() => {})
})
