import { describe, expect, it } from 'vitest'
import { ShotEditor, pixelBounds, resizeRegion, type Edit } from './macos-shot-editor'

const selected = { left: 20, top: 30, right: 60, bottom: 80 }
const pixels = { x: 40, y: 60, width: 80, height: 100 }
const mark: Edit = { kind: 'rectangle', clip: pixelBounds(pixels),
  bounds: { left: 42, top: 62, right: 60, bottom: 72 }, color: '#ffffff' }

describe('Mac screenshot editor', () => {
  it('resizes in reverse and stays on the originating display', () => {
    expect(resizeRegion(selected, 'nw', { x: 60, y: 80 }, 100, 100))
      .toEqual({ left: 60, top: 80, right: 80, bottom: 100 })
    expect(resizeRegion(selected, 'se', { x: 200, y: 200 }, 100, 100))
      .toEqual({ ...selected, right: 100, bottom: 100 })
    expect(resizeRegion(selected, 'move', { x: 90, y: -70 }, 100, 100))
      .toEqual({ left: 60, top: 0, right: 100, bottom: 50 })
  })

  it('undoes selection and annotation changes together without moving the marks', () => {
    const editor = new ShotEditor(selected, pixels)
    expect(editor.add(mark)).toBe(true)
    const resized = { ...selected, right: 70 }
    const resizedPixels = { ...pixels, width: 100 }
    editor.resize(resized, resizedPixels)
    expect(editor.current.edits).toEqual([mark])
    expect(editor.target(false)?.region).toEqual(selected)
    editor.restore(false, pixels)
    expect(editor.current).toEqual({ region: selected, pixels, edits: [mark] })
    editor.restore(false, pixels)
    expect(editor.current.edits).toEqual([])
    expect(editor.target(true)?.edits).toEqual([mark])
    editor.restore(true, pixels)
    editor.add({ ...mark, color: '#000000' }, 0)
    expect(editor.current.edits).toHaveLength(1)
    expect(editor.canRedo).toBe(false)
  })

  it('does not record a no-op resize or accept unbounded annotation history', () => {
    const editor = new ShotEditor(selected, pixels)
    editor.resize({ ...selected }, { ...pixels })
    expect(editor.canUndo).toBe(false)
    for (let i = 0; i < 48; i++) expect(editor.add(mark)).toBe(true)
    expect(editor.add(mark)).toBe(false)
    expect(editor.current.edits).toHaveLength(48)
  })
})
