import { useLayoutEffect, useRef, useState, type ClipboardEvent } from 'react'

export interface LauncherImagePreview {
  id: string
  mimeType: 'image/png'
  width: number
  height: number
  byteLength: number
  previewDataUrl: string
}

export type ImagePasteSource = { kind: 'clipboard'; clipboardSequence: number } | { kind: 'bytes'; mimeType: string; bytes: number[] }

export interface MacLauncherImageClient {
  commands?(invocationId: string, sequence: number): Promise<{ pluginId: string; commandId: string; name: string }[]>
  clipboardSequence(invocationId: string): Promise<number>
  import(invocationId: string, sequence: number, source: ImagePasteSource): Promise<LauncherImagePreview>
  clear(invocationId: string, sequence: number): Promise<void>
}

const types = new Set(['image/png', 'image/jpeg', 'image/bmp', 'image/x-ms-bmp'])

export function useMacLauncherImage(client?: MacLauncherImageClient, owner?: string) {
  const sequence = useRef(0)
  const [image, setImage] = useState<LauncherImagePreview>()
  const [status, setStatus] = useState('')
  const active = useRef(false)
  useLayoutEffect(() => {
    setImage(undefined)
    setStatus('')
    return () => {
      const ticket = ++sequence.current
      if (owner && client && active.current) void client.clear(owner, ticket).catch(() => {})
      active.current = false
    }
  }, [client, owner])

  const paste = (event: ClipboardEvent<HTMLInputElement>) => {
    if (!owner || !client) return
    const item = Array.from(event.clipboardData.items).find(item => types.has(item.type))
    const file = item?.getAsFile?.() ?? Array.from(event.clipboardData.files ?? []).find(file => types.has(file.type))
    if (!item && !file) return
    event.preventDefault()
    const ticket = ++sequence.current
    active.current = true
    setStatus('正在读取图片')
    const read = async (): Promise<ImagePasteSource> => {
      if (!file) return { kind: 'clipboard', clipboardSequence: await client.clipboardSequence(owner) }
      if (file.size > 8 * 1024 * 1024) throw new Error('imageTooLarge')
      return { kind: 'bytes', mimeType: file.type || item!.type, bytes: Array.from(new Uint8Array(await file.arrayBuffer())) }
    }
    void read().then(source => {
      if (ticket !== sequence.current) return
      return client.import(owner, ticket, source)
    }).then(async result => {
      if (!result || ticket !== sequence.current) return
      setImage(result)
      setStatus('正在查找图片插件命令')
      try {
        const rows = await client.commands?.(owner, ticket) ?? []
        if (ticket === sequence.current) setStatus(rows.length ? rows.map(row => `/${row.name}（当前 Mac 版本暂不可运行）`).join('、') : '当前没有可用的图片插件命令')
      } catch {
        if (ticket === sequence.current) setStatus('无法读取图片插件命令')
      }
    }).catch(() => {
      if (ticket === sequence.current) setStatus('无法读取这张图片')
    })
  }

  const clear = () => {
    if (!client || !owner) return
    const ticket = ++sequence.current
    void client.clear(owner, ticket).then(() => {
      if (ticket !== sequence.current) return
      active.current = false
      setImage(undefined)
      setStatus('')
    }).catch(() => {
      if (ticket === sequence.current) setStatus('无法清除图片')
    })
  }
  return { paste, image, status, clear, capturing: status === '正在读取图片' }
}
