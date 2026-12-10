import type { ClassifiedTextRecord } from './protocol'
import { useLayoutEffect, useRef, useState, type ClipboardEvent } from 'react'

export interface LauncherImagePreview {
  id: string
  mimeType: 'image/png'
  width: number
  height: number
  byteLength: number
  previewDataUrl: string
}

export type ImagePasteSource = { kind: 'bytes'; mimeType: string; bytes: number[] }

export interface ImageCommand { panel?: boolean; pluginId: string; commandId: string; name: string; displayName?: string; disabledReason?: string | null; runnable?: boolean }
export const canRunImageCommand = (command: ImageCommand) => command.runnable === true && !command.disabledReason
export interface MacLauncherImageClient {
  commands?(invocationId: string, sequence: number): Promise<ImageCommand[]>
  import(invocationId: string, sequence: number, source: ImagePasteSource, displayedImageId?: string, panelEpoch?: string): Promise<LauncherImagePreview>
  clear(invocationId: string, sequence: number): Promise<void>
}

const types = new Set(['image/png', 'image/jpeg', 'image/bmp', 'image/x-ms-bmp'])

export function useMacLauncherImage(client?: MacLauncherImageClient, owner?: string, submit?: (displayId: string, command: ImageCommand, current: () => boolean) => Promise<number | undefined>, resetSearch?: () => void, initialQuery = '') {
  const sequence = useRef(0)
  const [image, setImage] = useState<LauncherImagePreview>()
  const [status, setStatus] = useState('')
  const [query, setQuery] = useState('')
  const compositionDraft = useRef<string | null>(null)
  const [composingFilter, setComposingFilter] = useState(false)
  const launcherQuery = useRef(initialQuery)
  useLayoutEffect(() => { launcherQuery.current = initialQuery }, [initialQuery])
  const [commands, setCommands] = useState<ImageCommand[]>([])
  const [preferredCommand, setPreferredCommand] = useState<ImageCommand>()
  const [resultsSequence, setResultsSequence] = useState<number>()
  const recognizing = useRef(false)
  const searched = useRef(false)
  const active = useRef(false)
  const displayed = useRef<string | undefined>(undefined)
  useLayoutEffect(() => {
    displayed.current = undefined
    compositionDraft.current = null
    setComposingFilter(false)
    recognizing.current = searched.current = false
    setCommands([])
    setPreferredCommand(undefined)
    setResultsSequence(undefined)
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
    recognizing.current = false
    setResultsSequence(undefined)
    if (!file) {
      setStatus('当前粘贴未提供图片文件，请重新复制图片后粘贴。')
      return
    }
    active.current = true
    setStatus('正在读取图片')
    const read = async (): Promise<ImagePasteSource> => {
      if (file.size > 8 * 1024 * 1024) throw new Error('imageTooLarge')
      return { kind: 'bytes', mimeType: file.type || item!.type, bytes: Array.from(new Uint8Array(await file.arrayBuffer())) }
    }
    void read().then(source => {
      if (ticket !== sequence.current) return
      return client.import(owner, ticket, source, displayed.current)
    }).then(async result => {
      if (!result || ticket !== sequence.current) return
      if (!displayed.current) setQuery(launcherQuery.current)
      displayed.current = result.id
      setCommands([])
      setImage(result)
      setStatus('正在查找图片插件命令')
      try {
        const rows = await client.commands?.(owner, ticket) ?? []
        if (ticket === sequence.current) {
          setCommands(rows)
          setStatus(rows.length ? '选择图片插件命令' : '当前没有可用的图片插件命令')
        }
      } catch {
        if (ticket === sequence.current) setStatus('无法读取图片插件命令')
      }
    }).catch(() => {
      if (ticket === sequence.current) setStatus('无法读取这张图片')
    })
  }

  const run = async (command: ImageCommand) => {
    if (!image || !submit || recognizing.current || !canRunImageCommand(command) || !commands.includes(command)) return
    setPreferredCommand(command)
    const ticket = sequence.current
    recognizing.current = searched.current = true
    setResultsSequence(undefined)
    setStatus('正在识别图片')
    const current = () => sequence.current === ticket && displayed.current === image.id
    try {
      const accepted = await submit(image.id, command, current)
      if (current()) {
        setResultsSequence(accepted)
        setStatus(accepted === undefined ? '无法完成这次识别' : '')
      }
    } catch {
      if (current()) setStatus('无法完成这次识别')
    } finally {
      if (current()) recognizing.current = false
    }
  }
  const filter = query.trim().replace(/^\//, '').toLowerCase()
  const filtered = composingFilter ? [] : commands.filter(row => row.name.toLowerCase().startsWith(filter) ||
    row.displayName?.toLowerCase().includes(filter))
  const runnable = filtered.filter(canRunImageCommand)
  const selected = preferredCommand && runnable.includes(preferredCommand) ? preferredCommand : runnable[0]
  const move = (key: 'ArrowUp' | 'ArrowDown') => {
    if (!selected || recognizing.current) return
    const offset = key === 'ArrowUp' ? -1 : 1
    setPreferredCommand(runnable[(runnable.indexOf(selected) + offset + runnable.length) % runnable.length])
  }
  const returnToCommands = () => {
    setResultsSequence(undefined)
    setStatus('选择图片插件命令')
  }
  const edit = (record: ClassifiedTextRecord) => {
    let value: string
    if (record.kind === 'compositionStart') {
      compositionDraft.current = query
      setComposingFilter(true)
      value = query
    } else if (record.kind === 'compositionInput') {
      if (compositionDraft.current === null) return
      value = record.value
      compositionDraft.current = value
    } else {
      if (record.kind === 'compositionBoundary' && compositionDraft.current === null) return
      value = record.kind === 'ordinaryInput' ? record.value : compositionDraft.current ?? ''
      compositionDraft.current = null
      setComposingFilter(false)
    }
    setQuery(value)
    setResultsSequence(undefined)
    if (recognizing.current) { ++sequence.current; recognizing.current = false }
    setStatus('选择图片插件命令')
  }
  const clear = (refreshSearch = true) => {
    if (!client || !owner) return
    const ticket = ++sequence.current
    recognizing.current = false
    compositionDraft.current = null
    setComposingFilter(false)
    if (searched.current && refreshSearch) resetSearch?.()
    searched.current = false
    displayed.current = undefined
    setCommands([])
    setResultsSequence(undefined)
    setImage(undefined)
    void client.clear(owner, ticket).then(() => {
      if (ticket !== sequence.current) return
      active.current = false
      setImage(undefined)
      setStatus('')
    }).catch(() => {
      if (ticket === sequence.current) setStatus('无法清除图片')
    })
  }
  return { paste, image, status: composingFilter ? '' : status === '选择图片插件命令' && !filtered.length ? '没有匹配的图片插件命令' : status, clear, run, query, edit, composingFilter, commands: filtered, selected, move, returnToCommands, resultsSequence, capturing: status === '正在读取图片', busy: status === '正在识别图片' }
}
