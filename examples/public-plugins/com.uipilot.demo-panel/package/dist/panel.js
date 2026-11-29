const input = document.querySelector('#input')
const platform = document.querySelector('#platform')
const theme = document.querySelector('#theme')
const request = document.querySelector('#request')
const stored = document.querySelector('#stored')
const focusState = document.querySelector('#focus-state')
const latestKey = document.querySelector('#latest-key')
const keySource = document.querySelector('#key-source')
const keyCount = document.querySelector('#key-count')
const routeSequence = document.querySelector('#route-sequence')
const keyHistory = document.querySelector('#key-history')

const MAX_KEY_HISTORY = 5
const recentKeys = []
let recordedKeyCount = 0

function renderFocusState() {
  const focused = document.hasFocus()
  focusState.textContent = focused ? 'Focused' : 'Not focused'
  focusState.dataset.focused = String(focused)
}

function renderKeyHistory() {
  keyHistory.replaceChildren()
  if (recentKeys.length === 0) {
    const empty = document.createElement('li')
    empty.className = 'key-history-empty'
    empty.textContent = 'No key events yet'
    keyHistory.append(empty)
    return
  }

  for (const entry of recentKeys) {
    const item = document.createElement('li')
    const route = entry.routeSequence === null ? '' : ` | route ${entry.routeSequence}`
    item.textContent = `${entry.key} | ${entry.source}${route}`
    keyHistory.append(item)
  }
}

function recordKeyEvent({ key, source, routeSequence: nextRouteSequence = null }) {
  recordedKeyCount += 1
  recentKeys.unshift({ key, source, routeSequence: nextRouteSequence })
  recentKeys.length = Math.min(recentKeys.length, MAX_KEY_HISTORY)

  latestKey.textContent = key
  keySource.textContent = source
  keyCount.textContent = String(recordedKeyCount)
  routeSequence.textContent = nextRouteSequence ?? 'None'
  renderKeyHistory()
}

function formatHostKey(event) {
  const modifiers = []
  if (event.ctrlKey) modifiers.push('Ctrl')
  if (event.metaKey) modifiers.push('Meta')
  if (event.altKey) modifiers.push('Alt')
  if (event.shiftKey) modifiers.push('Shift')

  const key = event.key === ' '
    ? 'Space'
    : event.key.length === 1
      ? event.key.toUpperCase()
      : event.key
  return [...modifiers, key].join('+')
}

function formatContentKey(event) {
  const modifiers = []
  if (event.ctrlKey && event.key !== 'Control') modifiers.push('Ctrl')
  if (event.metaKey && event.key !== 'Meta') modifiers.push('Meta')
  if (event.altKey && event.key !== 'Alt') modifiers.push('Alt')
  if (event.shiftKey && event.key !== 'Shift') modifiers.push('Shift')

  const key = event.key === ' '
    ? 'Space'
    : event.key.length === 1
      ? event.key.toUpperCase()
      : event.key
  return [...modifiers, key].join('+')
}

renderFocusState()
renderKeyHistory()
window.addEventListener('focus', renderFocusState)
window.addEventListener('blur', renderFocusState)

window.uipilotPluginPanel.onHostKey((event) => {
  recordKeyEvent({
    key: formatHostKey(event),
    source: 'Host route',
    routeSequence: event.routeSequence,
  })
})

window.uipilotPluginPanel.onUpdate(async (update) => {
  document.documentElement.dataset.theme = update.theme
  input.textContent = update.input
  platform.textContent = update.platform
  theme.textContent = update.theme
  request.textContent = update.requestId

  const previous = await window.uipilotPluginPanel.storage.get('demo-panel.last-input')
  stored.textContent = typeof previous === 'string' ? previous : ''
  await window.uipilotPluginPanel.storage.set('demo-panel.last-input', update.input)
})

window.addEventListener('keydown', (event) => {
  recordKeyEvent({ key: formatContentKey(event), source: 'Panel content' })
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'f') {
    event.preventDefault()
    void window.uipilotPluginPanel.focusHostInput()
  }
  if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'h') {
    event.preventDefault()
    void window.uipilotPluginPanel.requestHide()
  }
}, true)

const viewport = document.querySelector('#panel-viewport')
const track = document.querySelector('#scroll-track')
const thumb = document.querySelector('#scroll-thumb')
let drag = null

function stopDrag() {
  if (!drag) return
  const id = drag.id
  drag = null
  if (track.hasPointerCapture(id)) track.releasePointerCapture(id)
}

function layoutScrollbar() {
  const max = viewport.scrollHeight - viewport.clientHeight
  const height = Math.max(0, viewport.clientHeight - 8)
  const length = Math.min(height, Math.max(24, height * viewport.clientHeight / viewport.scrollHeight))
  const travel = height - length
  track.hidden = max <= 0 || travel <= 0
  if (track.hidden) {
    stopDrag()
    return null
  }
  thumb.style.height = `${length}px`
  thumb.style.transform = `translateY(${travel * viewport.scrollTop / max}px)`
  return { max, travel, length }
}

function scrollAt(y, grab, geometry) {
  const offset = y - track.getBoundingClientRect().top - grab
  viewport.scrollTop = geometry.max * Math.max(0, Math.min(1, offset / geometry.travel))
}

track.addEventListener('pointerdown', (event) => {
  if (event.button !== 0 || (drag && drag.id !== event.pointerId)) return
  // A native capture loss can arrive without DOM pointerup or window blur.
  // A new press from the same mouse starts a new gesture at its actual position.
  stopDrag()
  const rect = track.getBoundingClientRect()
  if (event.clientX < rect.left || event.clientX >= rect.right ||
      event.clientY < rect.top || event.clientY >= rect.bottom) return
  const geometry = layoutScrollbar()
  if (!geometry) return
  event.preventDefault()
  const thumbRect = thumb.getBoundingClientRect()
  const onThumb = event.clientY >= thumbRect.top && event.clientY < thumbRect.bottom
  const grab = onThumb ? event.clientY - thumbRect.top : geometry.length / 2
  track.setPointerCapture(event.pointerId)
  drag = { id: event.pointerId, grab }
  scrollAt(event.clientY, grab, geometry)
})
track.addEventListener('pointermove', (event) => {
  if (drag?.id !== event.pointerId) return
  if (!(event.buttons & 1)) { stopDrag(); return }
  const geometry = layoutScrollbar()
  if (geometry) scrollAt(event.clientY, drag.grab, geometry)
})
for (const type of ['pointerup', 'pointercancel', 'lostpointercapture']) {
  track.addEventListener(type, (event) => {
    if (drag?.id === event.pointerId) stopDrag()
  })
}
window.addEventListener('blur', stopDrag)
window.addEventListener('pagehide', stopDrag)
viewport.addEventListener('scroll', layoutScrollbar, { passive: true })
const sizeObserver = new window.ResizeObserver(layoutScrollbar)
sizeObserver.observe(viewport)
sizeObserver.observe(document.querySelector('main'))
layoutScrollbar()
