import { describe, expect, it } from 'vitest'
import { ShotEditor, moveText, pixelBounds, resizeRegion, textAt, type Edit, type TextEdit } from './macos-shot-editor'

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
  it('hit-tests only the visible portion of the topmost text and clips its border to the selection', () => {
    const clip = pixelBounds(pixels)
    const text: TextEdit = { kind: 'text', clip, origin: { x: 35, y: 70 }, content: 'abc', fontSize: 18, color: '#ffffff' }
    const edits = [text, { ...text, color: '#000000' }]
    const measure = () => ({ width: 30, height: 18 })
    const padding = { x: 5, y: 5 }
    expect(textAt(edits, clip, { x: 39, y: 71 }, padding, measure)).toBeUndefined()
    expect(textAt(edits, clip, { x: 41, y: 71 }, padding, measure)).toMatchObject({
      index: 1, part: 'content', outline: { left: 40, top: 65, right: 70, bottom: 93 },
    })
    expect(textAt(edits, clip, { x: 67, y: 71 }, padding, measure)?.part).toBe('border')
  })

  it('limits text movement to the current selection and restores the original mark with one undo', () => {
    const clip = pixelBounds(pixels)
    const text: TextEdit = { kind: 'text', clip, origin: { x: 50, y: 70 }, content: 'abc', fontSize: 18, color: '#ffffff' }
    const editor = new ShotEditor(selected, pixels)
    editor.add(text)
    const moved = moveText(text, { x: 200, y: -200 }, { width: 30, height: 18 }, clip)
    expect(moved).toEqual({ ...text, origin: { x: 90, y: 60 } })
    editor.add(moved, 0)
    expect(editor.current.edits).toEqual([moved])
    editor.restore(false, pixels)
    expect(editor.current.edits).toEqual([text])
  })

})
