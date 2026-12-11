import { Input, Spin, type InputRef } from 'antd'
import { File, Folder, FolderOpen } from 'lucide-react'
import { OverlayScrollbarsComponent } from 'overlayscrollbars-react'
import { useCallback, useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode, type Ref } from 'react'

import type { ContextActionGroups } from './context-actions-ui'
import { fileSize, fileType, modified } from './file-preview-format'
import { isCompositionKey } from './ime-keyboard'
import { safeApplicationIcon } from './launcher-core'
import { launcherScrollbarOptions } from './launcher-scrollbar'
import type { MacHomeArtwork, MacHomeBrowserClient, MacHomeDirectory, MacHomeEntry } from './macos-home-browser-client'
import { bindMacTextNavigation, macTextNavigationKey } from './macos-text-navigation'
import { parseFindThumbnailDataUrl } from './protocol'

export interface MacHomeBrowserHandle {
  actions(): ContextActionGroups
}

type Listing = MacHomeDirectory
type Draft = { directory: string; fragment: string }
type Completion = { prefix: string; index: number }
type DirectoryFocus = 'input' | 'input-selection' | 'list'
type Icons = { listing: Listing; images: Record<string, string> }
type Preview = { listing: Listing; row: MacHomeEntry; artwork: MacHomeArtwork }

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: 'base' })
const normalize = (value: string) => value.normalize('NFC').toLocaleLowerCase()

function directoryKey(path: string): string {
  return path.replace(/\/{2,}/g, '/').replace(/\/$/, '') || '/'
}

function directoryInput(path: string): string {
  const directory = directoryKey(path)
  return directory === '/' ? '/' : directory + '/'
}

function parseDraft(value: string): Draft | undefined {
  if (!value.startsWith('/')) return
  const delimiter = value.lastIndexOf('/')
  return { directory: directoryKey(value.slice(0, delimiter + 1)), fragment: value.slice(delimiter + 1) }
}

function pathError(cause: unknown): string {
  if (cause === 'changed') return '路径已变更，请刷新后重试。'
  if (cause === 'denied') return '无法访问此路径，请检查 macOS 文件访问权限。'
  if (cause === 'notFound') return '找不到此路径。'
  if (cause === 'notDirectory') return '此路径不是文件夹。'
  return '无法读取此路径，请重试。'
}


export function MacHomeBrowser({ client, invocationId, commandTag, close, ref, onStatus }: {
  client: MacHomeBrowserClient
  invocationId: string
  commandTag: ReactNode
  close: () => void
  ref: Ref<MacHomeBrowserHandle>
  onStatus: (status: string) => void
}) {
  const input = useRef<InputRef>(null)
  const list = useRef<HTMLDivElement>(null)
  const rowNodes = useRef(new Map<string, HTMLButtonElement>())
  const revision = useRef(0)
  const opening = useRef(false)
  const reading = useRef<{ directory?: string; commitsPath: boolean }>(undefined)
  const loaded = useRef<Listing>(undefined)
  const [loadedListing, setListing] = useState<Listing>()
  const [value, setValue] = useState('')
  const [completion, setCompletion] = useState<Completion>()
  const pendingFocus = useRef<DirectoryFocus>(undefined)
  const [selected, setSelected] = useState<string>()
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState('')
  const [icons, setIcons] = useState<Icons>()
  const [preview, setPreview] = useState<Preview>()
  const [badThumbnail, setBadThumbnail] = useState<string>()
  const draft = parseDraft(value)
  const listing = draft && loadedListing && directoryKey(loadedListing.path) === draft.directory ? loadedListing : undefined
  const fragment = completion?.prefix ?? draft?.fragment ?? ''
  const rows = useMemo(() => {
    const term = normalize(fragment)
    return (listing?.entries ?? []).filter(row =>
      (term.startsWith('.') || !row.name.startsWith('.')) && normalize(row.name).includes(term),
    ).sort((a, b) => Number(b.directory) - Number(a.directory) || collator.compare(a.name, b.name))
  }, [listing, fragment])
  const activeIndex = Math.max(0, rows.findIndex(row => row.name === selected))
  const active = rows[activeIndex]

  const open = useCallback((directory: string, target: { name: string; id?: string }) => {
    const current = revision.current
    opening.current = true
    setError('')
    void client.open(invocationId, directory, target).then(() => {
      if (current === revision.current) opening.current = false
    }, cause => {
      if (current !== revision.current) return
      opening.current = false
      setError(cause === 'changed' || cause === 'denied' || cause === 'notFound' ? pathError(cause) : '无法打开文件。')
    })
  }, [client, invocationId])

  const load = useCallback((directory?: string, options?: {
    expectedId?: string; commit?: boolean; select?: string; file?: Draft; focus?: DirectoryFocus
  }) => {
    const next = ++revision.current
    opening.current = false
    reading.current = { directory, commitsPath: options?.commit === true }
    setLoading(true)
    setError('')
    void client.list(invocationId, directory, options?.expectedId).then(data => {
      if (next !== revision.current) return
      loaded.current = data
      reading.current = undefined
      setListing(data)
      if (options?.commit) {
        pendingFocus.current = options.focus ?? 'input'
        const path = directoryInput(data.path)
        setValue(path)
        setCompletion(undefined)
        setSelected(options.select)
      }
      setLoading(false)
    }, cause => {
      if (next !== revision.current) return
      reading.current = undefined
      setLoading(false)
      if (cause === 'notDirectory' && options?.file) {
        open(options.file.directory, { name: options.file.fragment })
      } else {
        setError(pathError(cause))
      }
    })
  }, [client, invocationId, open])

  useEffect(() => {
    load(undefined, { commit: true })
    return () => { revision.current++ }
  }, [load])

  const candidateDirectory = listing ? undefined : draft?.directory
  const pathPending = loading || (candidateDirectory !== undefined && !error)
  useEffect(() => {
    if (candidateDirectory !== undefined && !reading.current) load(candidateDirectory)
  }, [candidateDirectory, load, value])

  useEffect(() => () => onStatus(''), [onStatus])
  useEffect(() => {
    onStatus(error || (pathPending ? '正在读取路径…' : listing
      ? `${rows.length} 个项目${listing.partial ? ' · 仅显示部分项目' : ''}`
      : '输入绝对路径'))
  }, [error, pathPending, rows.length, listing, onStatus])

  function editPath(next: string) {
    const request = reading.current
    if (request && (request.commitsPath || request.directory !== parseDraft(next)?.directory)) {
      revision.current++
      reading.current = undefined
      setLoading(false)
    }
    setValue(next)
    setCompletion(undefined)
    setSelected(undefined)
    setError('')
  }

  function execute(row: MacHomeEntry | undefined, focus: DirectoryFocus = 'input-selection') {
    if (!row || !listing || reading.current || opening.current || loaded.current !== listing) return
    if (row.directory) {
      load(directoryInput(listing.path) + row.name, { expectedId: row.id, commit: true, focus })
      return
    }
    open(listing.path, row)
  }

  function submitPath() {
    if (!draft) { setError('请输入以 / 开头的路径。'); return }
    if (opening.current) return
    const target = selected && active?.name === selected ? active : rows.find(row => row.name === draft.fragment)
    if (target && !reading.current) { execute(target); return }
    load(value, { commit: true, file: draft.fragment ? draft : undefined, focus: 'input-selection' })
  }

  function completePath(): boolean {
    if (!listing || !draft || !fragment || reading.current) return false
    const prefix = normalize(fragment)
    const candidates = rows.filter(row => normalize(row.name).startsWith(prefix))
    if (!candidates.length) return false
    const index = completion ? (completion.index + 1) % candidates.length : 0
    const candidate = candidates[index]
    pendingFocus.current = 'input'
    setValue(directoryInput(draft.directory) + candidate.name)
    setCompletion({ prefix: fragment, index })
    setSelected(candidate.name)
    return true
  }

  function up() {
    const path = loadedListing && directoryKey(loadedListing.path)
    if (!path || path === '/') return
    const parent = parseDraft(path)
    if (parent) load(parent.directory, { commit: true, select: parent.fragment })
  }

  function move(key: string, focusRow: boolean) {
    if (!rows.length || loading) return
    const index = Math.max(0, Math.min(rows.length - 1, activeIndex + (key === 'ArrowUp' ? -1 : 1)))
    const name = rows[index].name
    setSelected(name)
    if (focusRow) rowNodes.current.get(name)?.focus()
  }

  const inputMove = useRef(move)
  useLayoutEffect(() => { inputMove.current = move })
  useLayoutEffect(() => {
    const element = input.current?.input
    if (!element) return
    const unbind = bindMacTextNavigation(element, (key, event) => {
      if (!['ArrowUp', 'ArrowDown'].includes(key) || event.altKey || event.metaKey || event.shiftKey) return false
      inputMove.current(key, false)
      return true
    })
    input.current?.focus()
    return unbind
  }, [])
  useLayoutEffect(() => {
    const focus = pendingFocus.current
    if (!focus) return
    pendingFocus.current = undefined
    if (focus === 'list' && active) {
      const row = rowNodes.current.get(active.name)
      if (row) { row.focus(); return }
    }
    if (focus === 'input-selection' && active) setSelected(active.name)
    input.current?.focus({ cursor: 'end' })
  }, [value, loadedListing, completion, active])
  useLayoutEffect(() => { if (active) rowNodes.current.get(active.name)?.scrollIntoView?.({ block: 'nearest' }) }, [active])

  useEffect(() => {
    if (!listing || !rows.length || !list.current) return
    let current = true
    let pending = false
    let timer: ReturnType<typeof setTimeout> | undefined
    const queue = new Set<MacHomeEntry>()
    const requested = new Set<string>()
    const request = () => {
      timer = undefined
      if (!current || pending || !queue.size) return
      const batch = [...queue].slice(0, 24)
      for (const row of batch) { queue.delete(row); requested.add(row.name) }
      pending = true
      void client.artwork(invocationId, listing.path, batch, false).then(artwork => {
        if (!current) return
        setIcons(previous => {
          const images = Object.assign(Object.create(null) as Record<string, string>, previous?.listing === listing ? previous.images : undefined)
          for (const item of artwork) {
            const icon = safeApplicationIcon(item.icon)
            if (icon) images[item.name] = icon
          }
          return { listing, images }
        })
      }, () => {}).finally(() => { pending = false; if (current && queue.size) schedule() })
    }
    const schedule = () => {
      if (timer === undefined) timer = setTimeout(request, 0)
    }
    const entries = new Map(rows.map(row => [rowNodes.current.get(row.name), row]))
    const observer = typeof IntersectionObserver === 'undefined' ? undefined : new IntersectionObserver(changes => {
      for (const change of changes) {
        const row = entries.get(change.target as HTMLButtonElement)
        if (!row || requested.has(row.name)) continue
        if (change.isIntersecting) queue.add(row)
        else queue.delete(row)
      }
      if (queue.size) schedule()
    }, { root: list.current.closest('[data-overlayscrollbars-viewport]') })
    if (observer) {
      for (const node of entries.keys()) if (node) observer.observe(node)
    } else {
      for (const row of rows.slice(0, 24)) queue.add(row)
      schedule()
    }
    return () => {
      current = false
      clearTimeout(timer)
      observer?.disconnect()
    }
  }, [client, invocationId, listing, rows])

  useEffect(() => {
    if (!listing || !active) return
    let current = true
    const timer = setTimeout(() => {
      void client.artwork(invocationId, listing.path, [active], true).then(([artwork]) => {
        if (current && artwork?.name === active.name) setPreview({ listing, row: active, artwork })
      }, () => {})
    }, 75)
    return () => { current = false; clearTimeout(timer) }
  }, [active, client, invocationId, listing])

  useImperativeHandle(ref, () => ({
    actions: () => ({
      context: active ? [{ id: 'home-enter', title: active.directory ? '进入文件夹' : '打开文件', shortcut: 'Enter', icon: 'arrow',
        disabledReason: loading ? '正在读取文件夹' : undefined, run: () => execute(active) }] : [],
      global: [
        ...(loadedListing && directoryKey(loadedListing.path) !== '/' ? [{ id: 'home-up', title: '返回上一级', icon: 'arrow' as const, run: up }] : []),
        { id: 'home-refresh', title: '刷新文件夹', icon: 'arrow', run: () => load(loadedListing?.path, { commit: true }) },
        { id: 'home-exit', title: '退出文件浏览', shortcut: 'Esc', icon: 'close', run: close },
      ],
    }),
  }))

  function onKeyDown(event: KeyboardEvent<HTMLElement>) {
    if (isCompositionKey(event.nativeEvent) || event.metaKey || event.ctrlKey || event.altKey) return
    const key = macTextNavigationKey(event.key)
    const inInput = event.target === input.current?.input
    const inList = event.target instanceof HTMLElement && list.current?.contains(event.target)
    if (key === 'Escape') { event.preventDefault(); if (!event.repeat) close() }
    else if (key === 'Backspace' && inInput && value === '' && !event.shiftKey) {
      event.preventDefault()
      if (!event.repeat) close()
    }
    else if (key === 'Tab' && inInput && !event.shiftKey && completePath()) { event.preventDefault() }
    else if (key === 'Enter' && (inList || inInput)) {
      event.preventDefault()
      if (!event.repeat) {
        if (inInput) submitPath()
        else {
          const target = event.target
          execute(rows.find(row => rowNodes.current.get(row.name) === target), 'list')
        }
      }
    }
    else if (inList && (key === 'ArrowDown' || key === 'ArrowUp')) { event.preventDefault(); move(key, true) }
  }

  const artwork = preview && preview.listing === listing && preview.row === active ? preview.artwork : undefined
  const thumbnail = parseFindThumbnailDataUrl(artwork?.thumbnail)
  const detailIcon = safeApplicationIcon(artwork?.icon)
  const activeKey = active ? `${listing?.path}/${active.name}:${active.id}` : undefined
  const detailPicture = thumbnail && activeKey !== badThumbnail ? thumbnail : detailIcon
  const kind = active?.directory ? 'folder' : 'file'
  const entryIcon = (row: MacHomeEntry) => icons?.listing === listing ? icons?.images[row.name] : undefined

  return (
    <section className="panel-launcher mac-home-browser" aria-label="文件浏览" onKeyDown={onKeyDown}>
      <div className="panel-input-region">
        <div className="panel-input-row panel-input-shell">
          {commandTag}
          <Input id="mac-home-query" ref={input} className="panel-suffix-input" aria-label="文件路径"
            role="combobox" aria-autocomplete="list" aria-controls="mac-home-list" aria-expanded={rows.length > 0}
            aria-activedescendant={active ? `mac-home-row-${activeIndex}` : undefined}
            autoComplete="off" spellCheck={false} placeholder="输入文件或文件夹路径" value={value}
            onChange={event => editPath(event.target.value)} />
        </div>
      </div>
      <div className="panel-content-divider" aria-hidden />
      <div className="mac-home-body">
        <OverlayScrollbarsComponent className="mac-home-scroll" options={launcherScrollbarOptions}>
          <div id="mac-home-list" ref={list} className="mac-home-list" role="listbox" aria-label="当前文件夹内容" aria-busy={pathPending}>
            {rows.map((row, index) => (
              <button id={`mac-home-row-${index}`} key={row.name} type="button" role="option" aria-selected={index === activeIndex}
                tabIndex={index === activeIndex ? 0 : -1} ref={node => { if (node) rowNodes.current.set(row.name, node); else rowNodes.current.delete(row.name) }}
                onMouseDown={event => { if (document.activeElement === input.current?.input) event.preventDefault() }}
                onClick={() => setSelected(row.name)} onFocus={() => setSelected(row.name)}
                onDoubleClick={() => execute(row)} title={row.name}>
                <EntryArt directory={row.directory} icon={entryIcon(row)} />
                <bdi>{row.name}</bdi>
              </button>
            ))}
          </div>
          {!rows.length && <div className="mac-home-empty">
            {pathPending ? <Spin size="small" /> : <FolderOpen aria-hidden size={24} />}
            {!pathPending && (error || (fragment ? '没有匹配的文件' : listing ? '文件夹为空' : ''))}
          </div>}
        </OverlayScrollbarsComponent>
        <OverlayScrollbarsComponent className="mac-home-detail-scroll" options={launcherScrollbarOptions}>
          <aside className="find-preview file-preview mac-home-detail" aria-label="文件预览">
            {active ? <>
              <h2 title={active.name}><bdi>{active.name}</bdi></h2>
              <div className="find-preview-media">
                {detailPicture && detailPicture === thumbnail
                  ? <img className="find-preview-thumbnail" alt={`${active.name} 缩略图`} src={detailPicture} onError={() => setBadThumbnail(activeKey)} />
                  : <EntryArt directory={active.directory} icon={detailPicture ?? entryIcon(active)} />}
              </div>
              <dl>
                <dt>类型</dt><dd>{fileType(kind, active.name)}</dd>
                {!active.directory && <><dt>大小</dt><dd>{fileSize(kind, active.sizeBytes)}</dd></>}
                {active.createdAt && <><dt>创建时间</dt><dd>{modified(active.createdAt)}</dd></>}
                {active.modifiedAt && <><dt>修改时间</dt><dd>{modified(active.modifiedAt)}</dd></>}
              </dl>
            </> : <div className="mac-home-empty">未选择文件</div>}
          </aside>
        </OverlayScrollbarsComponent>
      </div>
    </section>
  )
}

function EntryArt({ directory, icon }: { directory: boolean; icon?: string }) {
  const [failed, setFailed] = useState<string>()
  const Glyph = directory ? Folder : File
  return <span className="mac-home-entry-art" aria-hidden="true">
    {icon && icon !== failed
      ? <img src={icon} alt="" draggable={false} onError={() => setFailed(icon)} />
      : <Glyph />}
  </span>
}
