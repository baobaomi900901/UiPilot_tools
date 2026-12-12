import { Languages, ScanText, ArrowRightLeft, Calculator, Calendar, Clock, FolderSearch, Link2, PanelsTopLeft, Ruler, ScanLine, Search, SquareActivity } from 'lucide-react'
import type { ResultIconKind } from './protocol'

export function BuiltInResultIcon({ kind }: { kind: ResultIconKind }) {
  if (kind === 'ocr' || kind === 'translate') {
    const Icon = kind === 'ocr' ? ScanText : Languages
    return <span className={`built-in-result-icon built-in-result-icon-${kind}`} data-result-icon-kind={kind}>
      <Icon aria-hidden size={26} strokeWidth={1.8} />
    </span>
  }
  if (kind === 'kill') return <span className="built-in-result-icon built-in-result-icon-kill" data-result-icon-kind={kind}>
    <SquareActivity aria-hidden size={26} strokeWidth={1.8} />
  </span>
  if (kind === 'calculator') {
    return (
      <span className="built-in-result-icon built-in-result-icon-calculator" data-result-icon-kind={kind}>
        <Calculator aria-hidden size={27} strokeWidth={1.8} />
      </span>
    )
  }
  if (kind === 'currency') {
    return (
      <span className="built-in-result-icon built-in-result-icon-currency" data-result-icon-kind={kind}>
        <ArrowRightLeft aria-hidden size={26} strokeWidth={1.8} />
      </span>
    )
  }
  if (kind === 'date') {
    return (
      <span className="built-in-result-icon built-in-result-icon-date" data-result-icon-kind={kind}>
        <Calendar aria-hidden size={26} strokeWidth={1.8} />
      </span>
    )
  }
  if (kind === 'timeZone') {
    return (
      <span className="built-in-result-icon built-in-result-icon-time-zone" data-result-icon-kind={kind}>
        <Clock aria-hidden size={26} strokeWidth={1.8} />
      </span>
    )
  }
  if (kind === 'unit') {
    return (
      <span className="built-in-result-icon built-in-result-icon-unit" data-result-icon-kind={kind}>
        <Ruler aria-hidden size={26} strokeWidth={1.8} />
      </span>
    )
  }
  if (kind === 'find' || kind === 'quicklinks' || kind === 'screenshot') {
    const Icon = kind === 'screenshot' ? ScanLine : kind === 'find' ? FolderSearch : Link2
    return (
      <span className={`built-in-result-icon built-in-result-icon-${kind === 'screenshot' ? 'find' : kind}`} data-result-icon-kind={kind}>
        <Icon aria-hidden size={26} strokeWidth={1.8} />
      </span>
    )
  }
  return (
    <span
      className="built-in-result-icon built-in-result-icon-web-search"
      data-result-icon-kind={kind}
    >
      <PanelsTopLeft aria-hidden size={25} strokeWidth={1.8} />
      <Search aria-hidden className="built-in-result-icon-badge" size={12} strokeWidth={2} />
    </span>
  )
}
