type Match = { start: number; end: number }

function literalMatches(text: string, keyword: string): Match[] {
  if (!keyword) return []
  const escaped = keyword.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
  return Array.from(text.matchAll(new RegExp(escaped, 'giu')), match => ({
    start: match.index!,
    end: match.index! + match[0].length,
  }))
}

export function createG0LogView() {
  const search = document.createElement('input')
  search.type = 'search'
  search.placeholder = '搜索关键词'
  search.setAttribute('aria-label', '搜索日志关键词')
  search.setAttribute('aria-controls', 'g0-log-text')

  const previous = document.createElement('button')
  previous.textContent = '上一处'
  previous.title = '上一处匹配（Shift+Enter）'
  const next = document.createElement('button')
  next.textContent = '下一处'
  next.title = '下一处匹配（Enter）'

  const count = document.createElement('output')
  count.setAttribute('aria-live', 'polite')
  count.setAttribute('aria-atomic', 'true')
  const text = document.createElement('textarea')
  text.id = 'g0-log-text'
  text.setAttribute('aria-label', '验证日志文本')
  text.placeholder = '暂无日志'
  text.readOnly = true
  text.spellcheck = false
  text.wrap = 'off'

  let matches: Match[] = []
  let index = 0
  const meter = document.createElement('canvas')

  function reveal(match: Match) {
    if (!text.clientHeight) return
    const before = text.value.slice(0, match.start)
    const lines = before.split('\n')
    const style = getComputedStyle(text)
    const lineHeight = parseFloat(style.lineHeight)
    if (Number.isFinite(lineHeight)) {
      text.scrollTop = Math.max(0, (lines.length - 1) * lineHeight - (text.clientHeight - lineHeight) / 2)
    }
    const measure = meter.getContext('2d')
    if (measure) {
      measure.font = `${style.fontSize} ${style.fontFamily}`
      const left = measure.measureText(lines[lines.length - 1]).width
      const width = measure.measureText(text.value.slice(match.start, match.end)).width
      if (left < text.scrollLeft || left + width + 24 > text.scrollLeft + text.clientWidth) {
        text.scrollLeft = Math.max(0, left - text.clientWidth / 4)
      }
    }
  }

  function update(revealMatch: boolean) {
    previous.disabled = next.disabled = matches.length < 2
    const current = matches[index]
    const label = search.value ? `匹配 ${current ? index + 1 : 0} / ${matches.length}` : '输入关键词搜索'
    if (count.value !== label) count.value = label
    if (!current) return
    text.setSelectionRange(current.start, current.end)
    if (revealMatch) reveal(current)
  }

  function move(delta: number) {
    if (matches.length === 0) return
    index = (index + delta + matches.length) % matches.length
    update(true)
  }

  search.addEventListener('input', () => {
    index = 0
    matches = literalMatches(text.value, search.value)
    if (!matches.length) text.setSelectionRange(0, 0)
    update(true)
  })
  search.addEventListener('keydown', event => {
    if (event.key !== 'Enter' || event.isComposing || event.keyCode === 229) return
    event.preventDefault()
    move(event.shiftKey ? -1 : 1)
  })
  previous.onclick = () => move(-1)
  next.onclick = () => move(1)
  update(false)

  return {
    search, previous, next, count, text,
    setText(value: string, reset = false) {
      if (!reset && text.value === value) return
      const { scrollTop, scrollLeft, selectionStart, selectionEnd } = text
      text.value = value
      matches = literalMatches(value, search.value)
      index = reset ? 0 : Math.min(index, Math.max(0, matches.length - 1))
      if (!search.value && !reset) text.setSelectionRange(selectionStart, selectionEnd)
      update(reset)
      if (!reset) {
        text.scrollTop = scrollTop
        text.scrollLeft = scrollLeft
      } else if (!matches.length) {
        text.scrollTop = 0
        text.scrollLeft = 0
      }
    },
  }
}
