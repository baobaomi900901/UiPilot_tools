import { Share } from 'lucide-react'
import { OverlayScrollbarsComponent } from 'overlayscrollbars-react'
import { useEffect, useRef, useState, type KeyboardEvent } from 'react'
import { bindCompositionKeys, isCompositionKey } from './ime-keyboard'
import { launcherScrollbarOptions } from './launcher-scrollbar'
import { isPrimaryShortcut } from './platform-shortcuts'
import { LauncherResultContent } from './launcher-result-content'
import { installedMacPluginIcon } from './plugin-icon-url'
import type { PluginShareReceiver, PluginShareView, ViewResult } from './protocol'
import './plugin-share.css'

interface ShareSurfaceProps {
  share: PluginShareView
  select: (plugin: string, receiver: string) => void
  close: () => void
  macos?: boolean
}

function receiverResult(row: PluginShareReceiver): Pick<ViewResult, 'title' | 'subtitle' | 'iconKind' | 'pluginIconUrl'> {
  if (row.pluginId === '@builtin' && row.receiverId === 'translate') {
    return { title: '/translate', subtitle: '翻译文字', iconKind: 'translate' }
  }
  return {
    title: row.commandName ? '/' + row.commandName : row.title,
    subtitle: row.commandName ? row.title + ' · ' + row.pluginName : row.pluginName,
    pluginIconUrl: installedMacPluginIcon(row.iconUrl, row.pluginId) ? row.iconUrl : undefined,
  }
}

function MacReceiverContent({ row }: { row: PluginShareReceiver }) {
  const builtin = row.pluginId === '@builtin'
  return <>
    <LauncherResultContent item={receiverResult(row)} plugin={!builtin} />
    <span className="mac-share-meta">
      <span className="mac-share-kind">{builtin ? '内置' : '插件'}</span>
      {row.disabledReason && <small>{row.disabledReason}</small>}
    </span>
  </>
}

export function ShareSurface({ share, select, close, macos = false }: ShareSurfaceProps) {
  const [query, setQuery] = useState('')
  const [active, setActive] = useState(-1)
  const root = useRef<HTMLDivElement>(null)
  const search = useRef<HTMLInputElement>(null)
  const submitted = useRef(false)
  const needle = (macos ? query.trim() : query).toLocaleLowerCase()
  const rows = share.receivers.filter(row => {
    const label = row.pluginName + ' ' + row.title
    if (!needle || label.toLocaleLowerCase().includes(needle)) return true
    if (!macos) return false
    const result = receiverResult(row)
    return (result.title + ' ' + result.subtitle).toLocaleLowerCase().includes(needle)
  })
  const first = rows.findIndex(row => !row.disabledReason)
  const choosing = share.phase === 'choosing'

  useEffect(() => { setQuery(''); setActive(-1) }, [share.transferId])
  useEffect(() => {
    submitted.current = false
    if (search.current) {
      search.current.focus()
      if (macos) return bindCompositionKeys(search.current)
    } else root.current?.focus()
  }, [macos, share.phase, share.transferId])

  function choose(index: number) {
    const row = rows[index]
    if (!row || row.disabledReason || submitted.current) return
    if (macos) submitted.current = true
    select(row.pluginId, row.receiverId)
  }

  function move(step: number) {
    if (!rows.length) return
    let index = active < 0 && step < 0 ? 0 : active
    for (let i = 0; i < rows.length; i++) {
      index = (index + step + rows.length) % rows.length
      if (!macos) { setActive(index); return }
      if (rows[index].disabledReason) continue
      const option = root.current?.querySelector<HTMLElement>('#share-receiver-' + index)
      option?.focus({ preventScroll: true })
      option?.scrollIntoView?.({ block: 'nearest' })
      return
    }
  }

  function handleKey(event: KeyboardEvent<HTMLDivElement>) {
    event.stopPropagation()
    if (isCompositionKey(event.nativeEvent)) return
    // Launcher capture suppresses browser Find before the local search shortcut runs.
    if (macos && search.current && isPrimaryShortcut(event.nativeEvent, 'f', 'macos')) {
      event.preventDefault()
      search.current.focus()
      return
    }
    if (event.isDefaultPrevented()) return
    const toggle = macos ? isPrimaryShortcut(event.nativeEvent, 'k', 'macos') : event.ctrlKey && event.key.toLowerCase() === 'k'
    if (event.key === 'Escape' || toggle) {
      event.preventDefault()
      if (!event.repeat) close()
      return
    }
    if (event.key === 'Tab') {
      const items = [...event.currentTarget.querySelectorAll<HTMLElement>('input,button:not(:disabled)')].filter(item => item.tabIndex >= 0)
      const index = items.indexOf(document.activeElement as HTMLElement)
      event.preventDefault()
      items[(index + (event.shiftKey ? -1 : 1) + items.length) % items.length]?.focus()
      return
    }
    if (!choosing) return
    if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
      event.preventDefault()
      move(event.key === 'ArrowDown' ? 1 : -1)
    }
    if (event.key === 'Enter' && event.target === search.current) {
      event.preventDefault()
      if (event.repeat) return
      if (macos) move(1)
      else choose(active)
    }
  }

  const receivers = <div className="plugin-share-receivers" role="listbox" aria-label="分享接收者"
    aria-activedescendant={active < 0 ? undefined : `share-receiver-${active}`}>
    {rows.map((row, index) => <button type="button" role="option" id={`share-receiver-${index}`} aria-selected={active === index}
      className={macos ? (active === index ? 'result-row is-selected' : 'result-row') : undefined}
      key={`${row.pluginId}/${row.receiverId}`} disabled={!!row.disabledReason} title={row.disabledReason ?? undefined}
      tabIndex={macos ? (index === (active < 0 ? first : active) ? 0 : -1) : undefined}
      onMouseMove={macos ? undefined : () => setActive(index)} onFocus={() => setActive(index)}
      onKeyDown={event => {
        if (!macos || event.key !== 'Enter') return
        event.preventDefault()
        if (!event.repeat && !isCompositionKey(event.nativeEvent)) choose(index)
      }}
      onClick={() => { if (macos) setActive(index); choose(index) }}>
      {macos ? <MacReceiverContent row={row} /> : <>
        <span>{row.title}<small>{row.pluginName}</small></span>
        <small>{row.disabledReason ?? `${row.maxBytes} 字节`}</small>
      </>}
    </button>)}
    {!rows.length && (macos ? <div role="status" className="plugin-share-empty">
      <Share size={20} aria-hidden />
      {needle ? '没有匹配的接收者' : '没有兼容的接收者'}
      <small>{needle ? '请更换搜索词。' : '请启用支持接收文字的功能或插件。'}</small>
    </div> : <p role="status">没有兼容的接收者</p>)}
  </div>
  const loading = macos && share.phase === 'opening' && !share.targetLabel
  return <div className="plugin-share-surface" data-macos={macos || undefined} role="dialog" aria-modal="true"
    aria-label={choosing ? '分享文字' : '接收分享'} ref={root} tabIndex={-1} onKeyDown={handleKey}>
    {choosing ? <>
      <div className="plugin-share-toolbar">
        <input ref={search} aria-label="搜索分享接收者" placeholder="搜索接收者" value={query}
          aria-keyshortcuts={macos ? 'Meta+F' : undefined} onFocus={macos ? () => setActive(-1) : undefined}
          onChange={event => { setQuery(event.target.value); setActive(-1) }} />
        <button type="button" onClick={close}>取消</button>
      </div>
      {macos ? <OverlayScrollbarsComponent className="plugin-share-scroll" options={launcherScrollbarOptions}>
        {receivers}
      </OverlayScrollbarsComponent> : receivers}
    </> : <div className="plugin-share-message">
      <p role={share.phase === 'error' ? 'alert' : 'status'}>{share.phase === 'error' ? share.error :
        loading ? '正在加载接收者…' : '正在打开接收者…'}</p>
      <button type="button" onClick={close}>{loading ? '取消' : '关闭'}</button>
    </div>}
  </div>
}
