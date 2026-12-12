// @vitest-environment jsdom
import { act } from 'react'
import { createRoot } from 'react-dom/client'
import type { ClipboardEvent } from 'react'
import { expect, it, vi } from 'vitest'
import { useMacLauncherImage, type LauncherImagePreview } from './macos-launcher-image'

const image: LauncherImagePreview = { id: '1', width: 4, height: 5, mimeType: 'image/png', byteLength: 1, previewDataUrl: 'data:image/png;base64,AA==' }
function event(type: string, withFile = false) {
  return { clipboardData: { items: [{ type, getAsFile: () => withFile ? { type, size: 1, arrayBuffer: async () => Uint8Array.of(1).buffer } : null }] }, preventDefault: vi.fn() } as unknown as ClipboardEvent<HTMLInputElement>
}

it('leaves text paste alone, keeps a good image after a bad paste, and releases it on exit', async () => {
  const client = { commands: vi.fn(async () => []), clipboardSequence: vi.fn(async () => 42), import: vi.fn(async () => image), clear: vi.fn(async () => {}) }
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true })
  const root = createRoot(document.createElement('div'))
  let current!: ReturnType<typeof useMacLauncherImage>
  function View({ owner }: { owner: string }) {
    current = useMacLauncherImage(client, owner)
    return null
  }
  await act(async () => root.render(<View owner="1" />))
  const text = event('text/plain')
  await act(async () => current.paste(text))
  expect(text.preventDefault).not.toHaveBeenCalled()
  expect(client.clipboardSequence).not.toHaveBeenCalled()
  const png = event('image/png', true)
  await act(async () => current.paste(png))
  expect(current.image).toEqual(image)
  expect(png.preventDefault).toHaveBeenCalled()
  client.clipboardSequence.mockResolvedValue(99)
  await act(async () => current.paste(event('image/png')))
  expect(current.status).toContain('未提供图片文件')
  expect(current.image).toEqual(image)
  expect(client.clipboardSequence).not.toHaveBeenCalled()
  expect(client.import).toHaveBeenCalledTimes(1)
  let finish!: (value: LauncherImagePreview) => void
  client.import.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  await act(async () => current.paste(png))
  await act(async () => current.paste(event('image/png')))
  await act(async () => finish({ ...image, id: 'obsolete' }))
  expect(current.image).toEqual(image)
  expect(client.commands).toHaveBeenCalledTimes(1)
  client.import.mockRejectedValueOnce('invalidImage')
  await act(async () => current.paste(png))
  expect(current.status).toContain('无法读取')
  expect(current.image).toEqual(image)
  await act(async () => root.render(<View owner="2" />))
  expect(current.image).toBeUndefined()
  expect(client.clear).toHaveBeenCalledWith('1', expect.any(Number))
  await act(async () => root.unmount())
})

it('uses the current input after import and preserves an edited filter when replacing its image', async () => {
  let finish!: (preview: LauncherImagePreview) => void
  const client = { import: vi.fn(async () => ({...image,id:'replacement'})), clear: vi.fn(async () => {}) }
  client.import.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  const root = createRoot(document.createElement('div'))
  let current!: ReturnType<typeof useMacLauncherImage>
  function View({query}:{query:string}) {
    current=useMacLauncherImage(client,'owner',undefined,undefined,query)
    return null
  }
  try {
    await act(async () => root.render(<View query="first" />))
    await act(async () => current.paste(event('image/png',true)))
    await act(async () => root.render(<View query="changed while importing" />))
    await act(async () => finish(image))
    expect(current.query).toBe('changed while importing')
    await act(async () => current.edit({kind:'ordinaryInput',control:1,inputType:'insertText',value:'filter'}))
    await act(async () => current.paste(event('image/png',true)))
    expect(current.image?.id).toBe('replacement')
    expect(current.query).toBe('filter')
  } finally {await act(async () => root.unmount())}
})

it('cannot recognize the old image while its replacement is importing', async () => {
  let finish!: (preview: LauncherImagePreview) => void
  const client = { import: vi.fn(async () => image), clear: vi.fn(async () => {}) }
  const open = vi.fn()
  const root = createRoot(document.createElement('div'))
  let current!: ReturnType<typeof useMacLauncherImage>
  function View() { current = useMacLauncherImage(client, '1', undefined, undefined, '', open); return null }
  try {
    await act(async () => root.render(<View />))
    await act(async () => current.paste(event('image/png', true)))
    const previous = current.selected!
    client.import.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const next = event('image/jpeg', true)
    await act(async () => { current.paste(next); await current.run(previous) })
    expect(current.capturing).toBe(true)
    await act(async () => current.run(current.selected!))
    expect(open).not.toHaveBeenCalled()
    await act(async () => finish({ ...image, id: '2' }))
    await act(async () => current.run(current.selected!))
    expect(open).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ type: 'image/jpeg' }))
  } finally { await act(async () => root.unmount()) }
})
