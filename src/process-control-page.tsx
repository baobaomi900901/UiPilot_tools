import { Button, Input, Tooltip, type InputRef } from 'antd'
import { ArrowLeft, ChevronDown, ChevronRight, ChevronUp, RefreshCw, SquareActivity } from 'lucide-react'
import { OverlayScrollbarsComponent } from 'overlayscrollbars-react'
import { useEffect, useImperativeHandle, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type Ref } from 'react'
import type { ContextAction } from './context-actions-ui'
import { bindCompositionKeys, isCompositionKey } from './ime-keyboard'
import { safeApplicationIcon } from './launcher-core'
import { bindMacTextNavigation, macTextNavigationKey } from './macos-text-navigation'
import { launcherScrollbarOptions } from './launcher-scrollbar'
import { isPrimaryShortcut, primaryShortcutLabel } from './platform-shortcuts'
import { ProcessStopDialog } from './process-control-dialog'
import type { LauncherClient, LauncherProcessCategory, LauncherProcessList, ProcessControlSource } from './protocol'

type Row = LauncherProcessList['rows'][number]
type StopRequest = { row: Row; force: boolean; members?: readonly Row[] }
export type ProcessStatus = { message: string; tone?: 'success' | 'error' }

export interface ProcessControlPageHandle {
  actions: () => { context: ContextAction[]; global: ContextAction[] }
  back: () => void
}

const errors: Record<string, string> = {
  disabled: '终止进程已停用。',
  stale: '启动器结果已更新，请重新打开 /kill。',
  exited: '进程已退出或已变化。',
  denied: '当前账户无法终止此进程。',
  gracefulUnavailable: '进程不支持正常退出。可在操作菜单选择强制终止。',
  pending: '已请求终止，尚未确认进程退出。',
}

const han = /\p{Script=Han}/u
const pinyin = new Intl.Collator('zh-Hans-u-co-pinyin', { sensitivity: 'base' })
const alphabet = new Intl.Collator('en', { sensitivity: 'base' })
const windowsNames = new Intl.Collator('zh-Hans-u-co-pinyin', { sensitivity: 'base', numeric: true })
const categoryOrder: readonly LauncherProcessCategory[] = ['application', 'background', 'windows']
const categoryLabels: Record<LauncherProcessCategory, string> = {
  application: '应用',
  background: '后台进程',
  windows: 'Windows 进程',
}

function displayName(row: Row): string {
  return row.displayName ?? row.name
}

function matchesTerm(term: string, value: string): boolean {
  if (value.includes(term)) return true
  let position = 0
  for (const character of term) {
    const index = value.indexOf(character, position)
    if (index === -1) return false
    position = index + character.length
  }
  return true
}

function matchesPath(term: string, path: string): boolean {
  if (path.includes(term)) return true
  if (!term.includes('/')) return false

  // Fuzzy path queries match whole components in order. A plain word can't
  // assemble a match from unrelated letters in a long path.
  const parts = term.split('/').filter(Boolean)
  const components = path.split('/')
  let next = 0
  return parts.length > 0 && parts.every(part => {
    const index = components.findIndex((component, index) => index >= next && matchesTerm(part, component))
    if (index === -1) return false
    next = index + 1
    return true
  })
}

function matchingRows(rows: readonly Row[], query: string): readonly Row[] {
  const normalize = (text: string) => text.toLowerCase().replaceAll('\\', '/')
  const exactPid = query.trim()
  const terms = normalize(exactPid).split(/\s+/).filter(Boolean)
  return rows.filter(row => {
    if (!terms.length) return true
    const fields = [String(row.pid), normalize(row.name), normalize(displayName(row))]
    const path = normalize(row.path ?? '')
    return terms.every(term => fields.some(value => matchesTerm(term, value)) || matchesPath(term, path))
  }).sort((a, b) => {
    const aName = displayName(a)
    const bName = displayName(b)
    const aChinese = han.test(aName)
    const bChinese = han.test(bName)
    return Number(String(b.pid) === exactPid) - Number(String(a.pid) === exactPid)
      || Number(bChinese) - Number(aChinese)
      || (aChinese ? pinyin : alphabet).compare(aName, bName)
      || a.pid - b.pid
  })
}

export function ProcessControlPage({ client, source, platform, ref, commandTag, close, onStatus }: {
  client: Pick<LauncherClient, 'listLauncherProcesses' | 'listLauncherProcessIcons' | 'stopLauncherProcess'>
  source: ProcessControlSource
  platform: 'macos' | 'windows'
  ref: Ref<ProcessControlPageHandle>
  commandTag: ReactNode
  close: () => void
  onStatus: (status: ProcessStatus | undefined) => void
}) {
  const filter = useRef<InputRef>(null)
  const list = useRef<HTMLDivElement>(null)
  const focusList = useRef<() => void>(() => {})
  const navigationFocus = useRef<{ path: string; pid?: number } | null>(null)
  const [query, setQuery] = useState(source.query)
  const [catalog, setCatalog] = useState<LauncherProcessList>()
  const [icons, setIcons] = useState<{ catalog: LauncherProcessList; byId: Map<number, string> }>()
  const [message, setMessage] = useState<ProcessStatus>()
  const [generation, setGeneration] = useState(0)
  const [loading, setLoading] = useState(true)
  const [stopping, setStopping] = useState(false)
  const [selected, setSelected] = useState<number>()
  const [confirmation, setConfirmation] = useState<StopRequest>()
  const [expanded, setExpanded] = useState<{ path: string; outerQuery: string }>()
  const [descending, setDescending] = useState(true)
  const categorized = platform === 'windows' && !expanded && Boolean(catalog?.rows.some(row => row.category))
  const groups = useMemo(() => {
    const result = new Map<number, Row[]>()
    if (platform === 'windows') for (const row of catalog?.rows ?? []) {
      if (row.groupId === undefined) continue
      const group = result.get(row.groupId)
      if (group) group.push(row)
      else result.set(row.groupId, [row])
    }
    return result
  }, [catalog, platform])
  const matched = useMemo(() => {
    const sourceRows = catalog?.rows ?? []
    const scope = expanded ? sourceRows.filter(row => row.path === expanded.path) : sourceRows
    const matches = matchingRows(scope, query)
    const exact = matches.find(row => String(row.pid) === query.trim())
    if (expanded) return { rows: matches, preferredId: exact?.id }
    const seen = new Set<number>()
    const rows = matches.flatMap(row => {
      const id = row.groupId
      if (id === undefined) return [row]
      const members = groups.get(id)
      if (!members || members.length < 2) return [row]
      if (seen.has(id)) return []
      seen.add(id)
      return [members.find(member => member.id === id) ?? row]
    })
    return { rows, preferredId: exact?.groupId ?? exact?.id }
  }, [catalog, expanded, groups, query])
  const sections = useMemo((): readonly { category?: LauncherProcessCategory; rows: readonly Row[] }[] => {
    if (!categorized) return [{ rows: matched.rows }]
    const ordered = [...matched.rows].sort((a, b) =>
      (descending ? -1 : 1) * windowsNames.compare(displayName(a), displayName(b)) || a.pid - b.pid)
    return categoryOrder.map(category => ({
      category,
      rows: ordered.filter(row => (row.category ?? 'background') === category),
    })).filter(section => section.rows.length > 0)
  }, [categorized, descending, matched])
  const rows = useMemo(() => sections.flatMap(section => section.rows), [sections])
  const active = rows.find(row => row.id === selected) ??
    (query.trim() ? rows.find(row => row.id === matched.preferredId) ?? rows[0] : undefined)
  const busy = loading || stopping

  useLayoutEffect(() => {
    focusList.current = () => {
      const row = active ?? rows[0]
      if (row && !busy && !confirmation) rowElement(row.id)?.focus()
    }
  })
  useLayoutEffect(() => {
    const input = filter.current?.input
    if (!input) return
    const unbind = platform === 'macos' ? bindMacTextNavigation(input, (key, event) => {
      if (key !== 'ArrowDown' || event.metaKey || event.altKey || event.shiftKey) return false
      focusList.current()
      return true
    }) : bindCompositionKeys(input)
    filter.current?.focus({ cursor: 'end' })
    return unbind
  }, [platform])
  useLayoutEffect(() => {
    if (active) rowElement(active.id)?.scrollIntoView?.({ block: 'nearest' })
    if (navigationFocus.current && !busy) {
      const { path, pid } = navigationFocus.current
      navigationFocus.current = null
      const row = rows.find(item => item.path === path && item.pid === pid)
        ?? rows.find(item => item.path === path) ?? rows[0]
      if (row) {
        setSelected(row.id)
        rowElement(row.id)?.focus()
      }
      else filter.current?.focus()
    }
  }, [active, busy, rows])

  useEffect(() => {
    let current = true
    const pending = client.listLauncherProcesses?.({ requestId: source.requestId, resultId: source.resultId })
    void (pending ?? Promise.reject('unavailable')).then(
      value => {
        if (!current) return
        setCatalog(value)
        setSelected(undefined)
        setLoading(false)
      },
      error => {
        if (!current) return
        setCatalog(undefined)
        setMessage({ message: errors[String(error)] ?? '无法读取进程列表。', tone: 'error' })
        setLoading(false)
      },
    )
    return () => { current = false }
  }, [client, source, generation])

  useEffect(() => {
    if (!catalog?.rows.length || !client.listLauncherProcessIcons) return
    let current = true
    void client.listLauncherProcessIcons({ revision: catalog.revision }).then(value => {
      if (!current) return
      const byId = new Map<number, string>()
      for (const [id, index] of value.rows) {
        const icon = safeApplicationIcon(value.images[index])
        if (icon) byId.set(id, icon)
      }
      setIcons({ catalog, byId })
    }, () => {})
    return () => { current = false }
  }, [catalog, client])

  useEffect(() => () => onStatus(undefined), [onStatus])
  useEffect(() => {
    const unit = expanded || groups.size === 0 ? '进程' : '结果'
    onStatus(message ?? { message: loading ? '正在读取进程…' : `${rows.length} 个${unit}` })
  }, [message, loading, rows.length, onStatus, expanded, groups.size])

  function rowElement(id: number) {
    return list.current?.querySelector<HTMLElement>(`#kill-process-${id}`)
  }

  function groupMembers(row: Row): readonly Row[] | undefined {
    if (expanded || row.groupId === undefined) return undefined
    const members = groups.get(row.groupId)
    return members && members.length > 1 ? members : undefined
  }

  function enterGroup(row: Row) {
    const members = groupMembers(row)
    if (busy || confirmation || !row.path || !members) return
    const matchedPid = members.find(member => String(member.pid) === query.trim())?.pid
    navigationFocus.current = { path: row.path, pid: matchedPid }
    setExpanded({ path: row.path, outerQuery: query })
    setQuery('')
    setSelected(undefined)
  }

  function leaveGroup() {
    if (!expanded || busy || confirmation) return
    navigationFocus.current = { path: expanded.path }
    setQuery(expanded.outerQuery)
    setExpanded(undefined)
    setSelected(undefined)
  }

  function startConfirmation(row: Row, force: boolean) {
    if (!busy && !confirmation) setConfirmation({ row, force, members: groupMembers(row) })
  }

  function reload() {
    setLoading(true)
    setGeneration(value => value + 1)
  }

  function refresh() {
    if (busy) return
    setMessage(undefined)
    reload()
  }

  function dismissConfirmation() {
    if (stopping || !confirmation) return
    const row = rowElement(confirmation.row.id)
    setConfirmation(undefined)
    requestAnimationFrame(() => row?.focus())
  }

  async function stop() {
    if (!confirmation || !catalog || !client.stopLauncherProcess || busy) return
    setStopping(true)
    try {
      const report = await client.stopLauncherProcess({
        revision: catalog.revision, id: confirmation.row.id, force: confirmation.force,
        ...(confirmation.members && { group: true as const }),
      })
      if (confirmation.members) {
        if (!report) throw 'unavailable'
        const { stopped, failed, remaining } = report
        setMessage({
          message: `已终止 ${stopped} 个，未能终止 ${failed} 个，未处理 ${remaining} 个。`,
          tone: failed || remaining ? 'error' : 'success',
        })
      } else {
        setMessage({ message: `已终止 ${displayName(confirmation.row)}（PID ${confirmation.row.pid}）。`, tone: 'success' })
      }
    } catch (error) {
      setMessage({ message: errors[String(error)] ?? '无法终止此进程。', tone: 'error' })
    } finally {
      setConfirmation(undefined)
      setStopping(false)
      reload()
      requestAnimationFrame(() => filter.current?.focus())
    }
  }

  useImperativeHandle(ref, () => ({
    back: () => { if (!stopping && !confirmation) { if (expanded) leaveGroup(); else close() } },
    actions: () => {
      const row = active && document.activeElement === rowElement(active.id) ? active : undefined
      const grouped = row && groupMembers(row)
      const disabledReason = busy ? '正在处理' : undefined
      return {
        context: row ? [
          { id: 'kill-stop', title: grouped ? '终止整组进程' : '终止进程', shortcut: 'Enter', icon: 'close', disabledReason, run: () => startConfirmation(row, false) },
          { id: 'kill-force', title: grouped ? '强制终止整组进程' : '强制终止进程', icon: 'close', disabledReason, run: () => startConfirmation(row, true) },
          ...(grouped ? [{ id: 'kill-open-group', title: '查看组内进程', shortcut: '→', icon: 'arrow' as const, disabledReason, run: () => enterGroup(row) }] : []),
        ] : [
          { id: 'kill-search', title: '搜索进程', shortcut: 'Enter', icon: 'search', disabledReason, run: () => { filter.current?.focus(); refresh() } },
        ],
        global: row ? [
          { id: 'kill-focus-search', title: '聚焦进程搜索', shortcut: primaryShortcutLabel(platform, 'F'), icon: 'search', run: () => filter.current?.focus() },
        ] : [],
      }
    },
  }), [active, busy, close, confirmation, expanded, groups, platform, query, stopping])

  return <section className="panel-launcher process-control-page" aria-label="终止进程" onKeyDown={event => {
    if (isCompositionKey(event.nativeEvent)) return
    if (isPrimaryShortcut(event.nativeEvent, 'f', platform)) {
      event.preventDefault()
      filter.current?.focus()
      return
    }
    const input = filter.current?.input
    const fromSearch = event.target === input
    const focusedRow = active && event.target === rowElement(active.id) ? active : undefined
    if (confirmation || (!fromSearch && !focusedRow)) return
    const key = platform === 'macos' ? macTextNavigationKey(event.key) : event.key
    if (key === 'Backspace' && fromSearch) {
      if (input?.selectionStart !== 0 || input.selectionEnd !== 0) return
      event.preventDefault()
      event.stopPropagation()
      if (expanded) leaveGroup()
      else close()
    } else if (key === 'Enter') {
      event.preventDefault()
      if (busy || event.repeat) return
      if (fromSearch) refresh()
      else if (focusedRow) startConfirmation(focusedRow, false)
    } else if (!busy && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey
      && key === 'ArrowLeft' && expanded
      && (focusedRow || (fromSearch && input?.selectionStart === 0 && input.selectionEnd === 0))) {
      event.preventDefault()
      event.stopPropagation()
      leaveGroup()
    } else if (!busy && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey
      && key === 'ArrowRight' && focusedRow && groupMembers(focusedRow)) {
      event.preventDefault()
      event.stopPropagation()
      enterGroup(focusedRow)
    } else if (!busy && !event.altKey && !event.ctrlKey && !event.metaKey && !event.shiftKey &&
        (key === 'ArrowDown' || (key === 'ArrowUp' && focusedRow))) {
      event.preventDefault()
      if (fromSearch) focusList.current()
      else if (focusedRow) {
        const index = rows.indexOf(focusedRow) + (key === 'ArrowDown' ? 1 : -1)
        if (index < 0) filter.current?.focus()
        else if (rows[index]) rowElement(rows[index].id)?.focus()
      }
    }
  }}>
    <div className="panel-input-region">
      <div className="panel-input-row panel-input-shell">
        {commandTag}
        {expanded && <Button type="text" size="small" aria-label="返回进程分组"
          icon={<ArrowLeft aria-hidden size={16} />} disabled={busy} onClick={leaveGroup} />}
        <Input ref={filter} id="kill-filter" className="panel-suffix-input" aria-label="搜索进程 PID、名称或路径"
          placeholder="搜索 PID、名称或程序路径" autoComplete="off" spellCheck={false}
          value={query} onChange={event => {
            setQuery(event.target.value)
            setSelected(undefined)
            if (catalog) setMessage(undefined)
          }} />
        <Tooltip title="刷新进程列表">
          <Button type="text" size="small" aria-label="刷新进程列表" icon={<RefreshCw aria-hidden size={16} />}
            disabled={busy} onClick={refresh} />
        </Tooltip>
      </div>
    </div>
    <div className="panel-content-divider" />
    <div className="process-control-content">
      <div className="process-control-columns">
        {categorized ? <button type="button" className="process-control-sort" disabled={busy}
          aria-label={descending ? '名称降序' : '名称升序'}
          title={descending ? '切换为名称升序' : '切换为名称降序'}
          onClick={() => setDescending(value => !value)}>
          名称 {descending ? <ChevronDown aria-hidden size={14} /> : <ChevronUp aria-hidden size={14} />}
        </button> : <span>名称</span>}
        <span>{!expanded && groups.size ? '进程 / PID' : 'PID'}</span>
        <span>程序路径</span>
      </div>
      <OverlayScrollbarsComponent className="process-control-scroll" options={launcherScrollbarOptions}>
        <div className="process-control-list" ref={list} role="listbox" aria-label="进程列表" aria-busy={loading}>
          {sections.map(section => <div key={section.category ?? 'all'}
            role={section.category ? 'group' : undefined}
            aria-label={section.category ? categoryLabels[section.category] : undefined}>
            {section.category && <div className="process-control-section-heading" aria-hidden="true">
              {categoryLabels[section.category]} ({section.rows.length})
            </div>}
            {section.rows.map(row => {
            const members = groupMembers(row)
            return <div id={`kill-process-${row.id}`} key={row.id} role="option" aria-selected={row.id === active?.id}
              tabIndex={row === (active ?? rows[0]) ? 0 : -1} onFocus={() => setSelected(row.id)}
              aria-label={`${displayName(row)}，${members ? `${members.length} 个进程` : `PID ${row.pid}`}，${row.path ?? '路径不可用'}`}
              aria-keyshortcuts={members ? 'ArrowRight Enter' : expanded ? 'ArrowLeft Enter' : undefined}
              onDoubleClick={() => enterGroup(row)}
              onClick={event => { if (!busy) event.currentTarget.focus() }}>
              <span className="process-control-name">
                <ProcessIcon icon={icons?.catalog === catalog ? icons?.byId.get(row.id) : undefined} />
                <bdi title={row.name}>{displayName(row)}</bdi>
              </span>
              <span>{members ? `${members.length} 个进程` : row.pid}</span>
              <bdi title={row.path ?? undefined} dir="ltr">{row.path ?? '路径不可用'}</bdi>
              {members && <ChevronRight aria-hidden size={14} className="process-control-group-chevron" />}
            </div>
            })}
          </div>)}
        </div>
      </OverlayScrollbarsComponent>
      {!rows.length && <div className="process-control-empty">
        <SquareActivity size={22} aria-hidden />
        <span>{loading ? '正在读取进程…' : !catalog ? '进程列表不可用' : query.trim() ? '没有匹配的进程' : '没有可用进程'}</span>
      </div>}
    </div>
    {confirmation && <ProcessStopDialog target={{ ...confirmation.row, name: displayName(confirmation.row) }} force={confirmation.force}
      members={confirmation.members}
      stopping={stopping} cancel={dismissConfirmation} confirm={() => void stop()} />}
  </section>
}

function ProcessIcon({ icon }: { icon?: string }) {
  return <span className="process-control-icon" aria-hidden="true">
    {icon && <img src={icon} key={icon} alt="" draggable={false}
      onError={event => { event.currentTarget.hidden = true }} />}
    <SquareActivity size={16} />
  </span>
}
