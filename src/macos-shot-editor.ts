export type Point = { x: number; y: number }
export type Region = { left: number; top: number; right: number; bottom: number }
export type Pixels = { x: number; y: number; width: number; height: number }
export type Tool = 'mosaic' | 'rectangle' | 'text'
export type TextEdit = { kind: 'text'; clip: Region; origin: Point; content: string; fontSize: number; color: string }
export type Edit =
  | { kind: 'mosaic'; clip: Region; points: readonly (Point | null)[]; radius: number }
  | { kind: 'rectangle'; clip: Region; bounds: Region; color: string }
  | TextEdit

type State = { region: Region; pixels: Pixels; edits: readonly Edit[] }
const historyLimit = 48
export const strokeLimit = 2048
export const textLimit = 2048

export const clamp = (value: number, max: number) => Math.max(0, Math.min(value, max))
export const contains = (rect: Region, p: Point) =>
  p.x >= rect.left && p.x < rect.right && p.y >= rect.top && p.y < rect.bottom
export const regionBetween = (a: Point, b: Point): Region => ({
  left: Math.min(a.x, b.x), top: Math.min(a.y, b.y),
  right: Math.max(a.x, b.x), bottom: Math.max(a.y, b.y),
})
export const pixelBounds = ({ x, y, width, height }: Pixels): Region =>
  ({ left: x, top: y, right: x + width, bottom: y + height })

export function resizeRegion(rect: Region, edge: string, delta: Point, width: number, height: number) {
  const x = edge === 'move' || /[ew]/.test(edge)
  const y = edge === 'move' || /[ns]/.test(edge)
  if (edge === 'move') {
    const left = clamp(rect.left + delta.x, width - (rect.right - rect.left))
    const top = clamp(rect.top + delta.y, height - (rect.bottom - rect.top))
    return { left, top, right: left + rect.right - rect.left, bottom: top + rect.bottom - rect.top }
  }
  const axis = (low: number, high: number, moveLow: boolean, amount: number, max: number) => {
    const fixed = moveLow ? high : low
    let moving = clamp((moveLow ? low : high) + amount, max)
    if (Math.abs(moving - fixed) < 1) {
      moving = fixed + 1 > max || (fixed >= 1 && moving <= fixed && moveLow) ? fixed - 1 : fixed + 1
    }
    return [Math.min(fixed, moving), Math.max(fixed, moving)]
  }
  const [left, right] = x ? axis(rect.left, rect.right, edge.includes('w'), delta.x, width) : [rect.left, rect.right]
  const [top, bottom] = y ? axis(rect.top, rect.bottom, edge.includes('n'), delta.y, height) : [rect.top, rect.bottom]
  return { left, top, right, bottom }
}

export class ShotEditor {
  private past: State[] = []
  private future: State[] = []
  current: State

  constructor(region: Region, pixels: Pixels) { this.current = { region, pixels, edits: [] } }
  get canUndo() { return this.past.length > 0 }
  get canRedo() { return this.future.length > 0 }

  private commit(next: State) {
    this.past.push(this.current)
    if (this.past.length > historyLimit) this.past.shift()
    this.current = next
    this.future = []
  }

  resize(region: Region, pixels: Pixels) {
    if (Object.keys(region).every(key => region[key as keyof Region] === this.current.region[key as keyof Region])) return
    this.commit({ ...this.current, region, pixels })
  }

  add(edit: Edit, replace?: number) {
    const edits = [...this.current.edits]
    if (replace === undefined) {
      if (edits.length >= historyLimit) return false
      edits.push(edit)
    } else {
      edits[replace] = edit
    }
    this.commit({ ...this.current, edits })
    return true
  }

  target(redo: boolean) {
    const states = redo ? this.future : this.past
    return states[states.length - 1]
  }

  restore(redo: boolean, pixels: Pixels) {
    const from = redo ? this.future : this.past
    const to = redo ? this.past : this.future
    const target = from.pop()
    if (!target) return
    to.push(this.current)
    this.current = { ...target, pixels }
  }
}

export function intersection(a: Region, b: Region): Region | null {
  const left = Math.max(a.left, b.left), top = Math.max(a.top, b.top)
  const right = Math.min(a.right, b.right), bottom = Math.min(a.bottom, b.bottom)
  return right > left && bottom > top ? { left, top, right, bottom } : null
}

export const textFontFamily = '-apple-system, system-ui, sans-serif'
export const textLineHeight = 1.25

export function measureTextEdit(ctx: CanvasRenderingContext2D, edit: TextEdit) {
  ctx.font = `${edit.fontSize}px ${textFontFamily}`
  ctx.textBaseline = 'alphabetic'
  const lines = edit.content.split('\n')
  const lineHeight = edit.fontSize * textLineHeight
  const font = ctx.measureText('Mg字')
  const ascent = font.fontBoundingBoxAscent ?? edit.fontSize * 0.8
  const descent = font.fontBoundingBoxDescent ?? edit.fontSize * 0.2
  return {
    lines,
    lineHeight,
    firstBaseline: (lineHeight - ascent - descent) / 2 + ascent,
    width: Math.max(...lines.map(line => ctx.measureText(line).width)),
    height: lines.length * lineHeight,
  }
}

type TextSize = { width: number; height: number }
export type TextHit = {
  index: number
  edit: TextEdit
  part: 'content' | 'border'
  size: TextSize
  outline: Region
}

export function textOutline(edit: TextEdit, size: TextSize, selection: Region, padding: Point) {
  const visible = intersection(edit.clip, selection)
  if (!visible) return null
  const { x, y } = edit.origin
  const content = intersection(visible, { left: x, top: y, right: x + size.width, bottom: y + size.height })
  if (!content) return null
  const outline = intersection(selection, {
    left: content.left - padding.x, top: content.top - padding.y,
    right: content.right + padding.x, bottom: content.bottom + padding.y,
  })
  return outline ? { content, outline } : null
}

export function textAt(
  edits: readonly Edit[], selection: Region, point: Point, padding: Point,
  measure: (edit: TextEdit) => TextSize,
): TextHit | undefined {
  for (let index = edits.length - 1; index >= 0; index--) {
    const edit = edits[index]
    if (edit.kind !== 'text') continue
    const size = measure(edit)
    const boxes = textOutline(edit, size, selection, padding)
    if (boxes && contains(boxes.outline, point)) {
      return { index, edit, size, outline: boxes.outline, part: contains(boxes.content, point) ? 'content' : 'border' }
    }
  }
}

export function moveText(edit: TextEdit, delta: Point, size: TextSize, selection: Region): TextEdit {
  const position = (start: number, amount: number, low: number, high: number, extent: number) =>
    low + clamp(start + amount - low, high - low - Math.min(extent, high - low))
  return {
    ...edit,
    clip: selection,
    origin: {
      x: position(edit.origin.x, delta.x, selection.left, selection.right, size.width),
      y: position(edit.origin.y, delta.y, selection.top, selection.bottom, size.height),
    },
  }
}

export function renderEdits(
  canvas: HTMLCanvasElement, frame: HTMLImageElement, pixels: Pixels, edits: readonly Edit[],
) {
  const { x, y, width, height } = pixels
  if (canvas.width !== width) canvas.width = width
  if (canvas.height !== height) canvas.height = height
  const ctx = canvas.getContext('2d')
  if (!ctx) throw new Error('Canvas unavailable')
  const selection = pixelBounds(pixels)
  ctx.setTransform(1, 0, 0, 1, 0, 0)
  ctx.drawImage(frame, x, y, width, height, 0, 0, width, height)
  ctx.translate(-x, -y)
  const sample = document.createElement('canvas')
  sample.width = sample.height = 1
  const sampleCtx = sample.getContext('2d')
  for (const edit of edits) {
    const clip = intersection(edit.clip, selection)
    if (!clip) continue
    ctx.save()
    ctx.beginPath()
    ctx.rect(clip.left, clip.top, clip.right - clip.left, clip.bottom - clip.top)
    ctx.clip()
    if (edit.kind === 'rectangle') {
      const r = edit.bounds
      ctx.fillStyle = edit.color
      ctx.fillRect(r.left, r.top, r.right - r.left, r.bottom - r.top)
    } else if (edit.kind === 'text') {
      const layout = measureTextEdit(ctx, edit)
      ctx.fillStyle = edit.color
      layout.lines.forEach((line, index) =>
        ctx.fillText(line, edit.origin.x, edit.origin.y + layout.firstBaseline + index * layout.lineHeight))
    } else if (sampleCtx) {
      const cells = new Set<string>()
      const block = Math.max(4, Math.round(edit.radius / 2))
      const stamp = (p: Point) => {
        const minX = Math.floor((p.x - edit.radius) / block), maxX = Math.floor((p.x + edit.radius) / block)
        const minY = Math.floor((p.y - edit.radius) / block), maxY = Math.floor((p.y + edit.radius) / block)
        for (let cy = minY; cy <= maxY; cy++) for (let cx = minX; cx <= maxX; cx++) {
          const bx = cx * block, by = cy * block
          const key = `${cx}/${cy}`
          if (cells.has(key) || Math.hypot(bx + block / 2 - p.x, by + block / 2 - p.y) > edit.radius) continue
          const area = intersection(clip, { left: bx, top: by, right: bx + block, bottom: by + block })
          if (!area) continue
          cells.add(key)
          const w = area.right - area.left, h = area.bottom - area.top
          sampleCtx.drawImage(canvas, area.left - x, area.top - y, w, h, 0, 0, 1, 1)
          ctx.imageSmoothingEnabled = false
          ctx.drawImage(sample, area.left, area.top, w, h)
        }
      }
      let last: Point | null = null
      for (const p of edit.points) {
        if (p) {
          if (last) {
            const from = last
            const steps = Math.ceil(Math.hypot(p.x - from.x, p.y - from.y) / Math.max(1, block / 2))
            for (let i = 1; i <= steps; i++) stamp({ x: from.x + (p.x - from.x) * i / steps, y: from.y + (p.y - from.y) * i / steps })
          } else stamp(p)
        }
        last = p
      }
    }
    ctx.restore()
  }
}
