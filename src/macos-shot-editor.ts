export type Point = { x: number; y: number }
export type Region = { left: number; top: number; right: number; bottom: number }
export type Pixels = { x: number; y: number; width: number; height: number }
export type Tool = 'mosaic' | 'rectangle' | 'text'
export type Edit =
  | { kind: 'mosaic'; clip: Region; points: readonly (Point | null)[]; radius: number }
  | { kind: 'rectangle'; clip: Region; bounds: Region; color: string }
  | { kind: 'text'; clip: Region; origin: Point; content: string; fontSize: number; color: string }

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

function intersection(a: Region, b: Region): Region | null {
  const left = Math.max(a.left, b.left), top = Math.max(a.top, b.top)
  const right = Math.min(a.right, b.right), bottom = Math.min(a.bottom, b.bottom)
  return right > left && bottom > top ? { left, top, right, bottom } : null
}

function configureText(ctx: CanvasRenderingContext2D, edit: Extract<Edit, { kind: 'text' }>) {
  ctx.textBaseline = 'top'
  ctx.font = `${edit.fontSize}px -apple-system, system-ui, sans-serif`
  ctx.fillStyle = edit.color
  return edit.content.split('\n')
}

export function textAt(canvas: HTMLCanvasElement, edits: readonly Edit[], point: Point) {
  const ctx = canvas.getContext('2d')
  if (!ctx) return -1
  for (let index = edits.length - 1; index >= 0; index--) {
    const edit = edits[index]
    if (edit.kind !== 'text' || !contains(edit.clip, point)) continue
    const lines = configureText(ctx, edit)
    if (contains({
      left: edit.origin.x, top: edit.origin.y,
      right: edit.origin.x + Math.max(...lines.map(line => ctx.measureText(line).width)),
      bottom: edit.origin.y + lines.length * edit.fontSize * 1.25,
    }, point)) return index
  }
  return -1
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
      configureText(ctx, edit).forEach((line, index) =>
        ctx.fillText(line, edit.origin.x, edit.origin.y + index * edit.fontSize * 1.25))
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
