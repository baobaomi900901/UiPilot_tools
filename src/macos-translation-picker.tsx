import { Check, X } from 'lucide-react'
import { OverlayScrollbarsComponent } from 'overlayscrollbars-react'
import { useId, useLayoutEffect, useRef, useState, type KeyboardEvent } from 'react'
import { bindCompositionKeys, isCompositionKey } from './ime-keyboard'
import { launcherScrollbarOptions } from './launcher-scrollbar'
import { languages } from './macos-language-client'
import { isPrimaryShortcut } from './platform-shortcuts'
import './macos-translation-picker.css'

type PickerKind = 'source' | 'target' | 'provider'
type Choice = { id: string; label: string; englishName?: string; autoDetect?: boolean }
const options: Record<PickerKind, Choice[]> = {
  source: [{ id: 'auto', label: '自动检测' }, ...languages],
  target: languages,
  provider: [{ id: 'youdao', label: '有道翻译' }],
}
const titles = { source: '源语言', target: '目标语言', provider: '翻译源' }

export function TranslationPicker({ kind, value, onSelect, onClose }: {
  kind: PickerKind
  value: string
  onSelect: (id: string) => void
  onClose: () => void
}) {
  const dialog = useRef<HTMLDialogElement>(null)
  const search = useRef<HTMLInputElement>(null)
  const close = useRef<HTMLButtonElement>(null)
  const activeRow = useRef<HTMLButtonElement>(null)
  const id = useId()
  const [query, setQuery] = useState('')
  const [active, setActive] = useState(0)
  const placeholder = kind === 'provider' ? '搜索翻译源' : '搜索语言名称或代码'
  const needle = query.trim().toLowerCase()
  const choices = options[kind].filter(item =>
    `${item.id} ${item.label} ${item.englishName ?? ''}`.toLowerCase().includes(needle))

  useLayoutEffect(() => {
    const panel = dialog.current!
    const input = search.current!
    const unbind = bindCompositionKeys(input)
    if (panel.showModal) panel.showModal()
    else panel.open = true
    input.focus()
    return () => { unbind(); panel.close?.() }
  }, [])

  useLayoutEffect(() => {
    activeRow.current?.scrollIntoView?.({ block: 'nearest' })
  }, [active, query])

  function handleKey(event: KeyboardEvent<HTMLDialogElement>) {
    event.stopPropagation()
    if (isCompositionKey(event.nativeEvent)) return
    if (isPrimaryShortcut(event.nativeEvent, 'f', 'macos')) {
      event.preventDefault()
      search.current?.focus()
    } else if (event.key === 'Tab') {
      event.preventDefault()
      const next = event.target === search.current ? close : search
      next.current?.focus()
    } else if (event.key === 'Escape') {
      event.preventDefault()
      onClose()
    } else if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
      event.preventDefault()
      const step = event.key === 'ArrowDown' ? 1 : -1
      if (choices.length) setActive(index => (index + step + choices.length) % choices.length)
    } else if (event.key === 'Enter' && event.target !== close.current) {
      event.preventDefault()
      if (!event.repeat && choices[active]) onSelect(choices[active].id)
    }
  }

  return <dialog ref={dialog} className="mac-translation-picker" data-kind={kind} role="dialog" aria-labelledby={id + '-title'}
    onKeyDown={handleKey} onCancel={event => { event.preventDefault(); onClose() }}>
    <header>
      <h2 id={id + '-title'}>{titles[kind]}</h2>
      <button type="button" className="mac-language-tool" ref={close} aria-label="关闭选择面板" title="关闭" onClick={onClose}>
        <X size={16} aria-hidden="true" />
      </button>
    </header>
    <input ref={search} type="search" role="combobox" aria-label={placeholder} placeholder={placeholder}
      aria-controls={id + '-options'} aria-expanded="true" aria-autocomplete="list" aria-keyshortcuts="Meta+F"
      aria-activedescendant={choices[active] && id + '-' + choices[active].id}
      autoComplete="off" spellCheck={false} value={query}
      onChange={event => { setQuery(event.target.value); setActive(0) }} />
    <OverlayScrollbarsComponent className="mac-translation-choices" options={launcherScrollbarOptions}>
      <div role="listbox" aria-label={titles[kind]} id={id + '-options'}>
        {choices.map((item, index) => <button type="button" role="option" tabIndex={-1}
          key={item.id} id={id + '-' + item.id} ref={index === active ? activeRow : null}
          aria-selected={item.id === value} data-active={index === active}
          onPointerMove={() => setActive(index)} onMouseDown={event => event.preventDefault()} onClick={() => onSelect(item.id)}>
          <span>{item.label}{kind === 'source' && item.autoDetect === false && ' · 需手动选择'}</span>
          {item.id === value && <Check size={16} aria-hidden="true" />}
        </button>)}
      </div>
      {!choices.length && <p role="status">没有匹配项</p>}
    </OverlayScrollbarsComponent>
  </dialog>
}
