import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { G0InputQueue } from './g0-input'
import { createG0LogView } from './g0-log-view'
import './ui-theme.css'
import './g0-validator.css'

type Rect = {x:number;y:number;width:number;height:number}
type View = {status?:string;rect?:Rect|null;kind?:string}
const media=matchMedia('(prefers-color-scheme: dark)')
function theme(){document.documentElement.dataset.colorScheme=media.matches?'dark':'light'}
theme();media.addEventListener('change',theme)
const root = document.querySelector<HTMLElement>('#g0')!
const overlay = location.pathname === '/g0-overlay.html'
function node<K extends keyof HTMLElementTagNameMap>(tag:K,text?:string) {const e=document.createElement(tag);if(text)e.textContent=text;return e}
const status = node('p','尚未执行原生测试；g0_pending')
status.setAttribute('role','status')
async function end() {await invoke('g0_end')}
if (!overlay) {
  document.documentElement.classList.add('g0-dashboard')

  const header = node('header')
  header.append(node('h1', 'UiPilot · G0 内部验证'))
  header.append(node('p', 'g0-candidate-2 · g0_pending · 仅供内部验证'))
  const toolbar = node('div')
  toolbar.className = 'g0-toolbar'
  const passive = node('button', '1. 被动握手')
  const begin = node('button', '2. 冻结屏幕并显示遮罩')
  const stop = node('button', '结束测试')
  passive.disabled = begin.disabled = stop.disabled = true
  toolbar.append(passive, begin, stop)
  header.append(toolbar)

  const logPanel = node('section')
  logPanel.className = 'g0-log-panel'
  logPanel.setAttribute('aria-label', '验证记录')
  const logToolbar = node('div')
  logToolbar.className = 'g0-log-toolbar'
  const mode = node('select')
  mode.setAttribute('aria-label', '查看内容')
  for (const [value, label] of [['events', '测试日志'], ['status', '完整状态'], ['directory', '完整 CG 目录']]) {
    const option = node('option', label)
    option.value = value
    mode.append(option)
  }
  const log = createG0LogView()
  const copy = node('button', '复制日志')
  const clear = node('button', '清空日志')
  copy.disabled = clear.disabled = true
  logToolbar.append(mode, log.search, log.count, log.previous, log.next, copy, clear)
  logPanel.append(logToolbar, log.text)
  const footer = node('footer')
  footer.append(status)
  root.append(header, logPanel, footer)

  type Dashboard = {
    busy: boolean
    active: boolean
    handshake: unknown
    events: unknown[]
    view?: View
  }
  let latest: Dashboard | undefined
  let pending = false
  let clearing = false
  let copying = false
  let statusRequest = 0
  let logMessage = ''

  function controls() {
    passive.disabled = !latest || pending || latest.busy || latest.active
    begin.disabled = passive.disabled || !latest?.handshake
    stop.disabled = !latest || !latest.busy && !latest.active
    passive.dataset.primary = String(!latest?.handshake)
    begin.dataset.primary = String(Boolean(latest?.handshake))
    copy.disabled = clear.disabled = copying || clearing || !latest?.events.length
  }
  function showLog(reset = false) {
    if (mode.value === 'directory') return
    const events = latest?.events
    const value = mode.value === 'status' ? latest : events?.length ? events : undefined
    log.text.placeholder = mode.value === 'status' ? '暂无状态' : '暂无日志'
    log.setText(value === undefined ? '' : JSON.stringify(value, null, 2), reset)
  }
  function showStatus() {
    const message = logMessage || latest?.view?.status || 'g0_pending'
    if (status.textContent !== message) status.textContent = message
  }
  async function refresh() {
    if (clearing) return
    const request = ++statusRequest
    try {
      const snapshot = await invoke<Dashboard>('g0_status')
      if (request !== statusRequest) return
      latest = snapshot
      if (snapshot.events.length && logMessage === '日志已清空。') logMessage = ''
      controls()
      showLog()
      showStatus()
    } catch {
      if (request === statusRequest) status.textContent = '无法读取验证器状态。'
    }
  }
  async function action(command: string) {
    if (pending) return
    pending = true
    logMessage = ''
    controls()
    try {
      await invoke(command)
    } catch (error) {
      status.textContent = String(error)
    } finally {
      pending = false
      controls()
      await refresh()
    }
  }
  copy.onclick = async () => {
    if (copying || clearing || !latest?.events.length) return
    copying = true
    controls()
    try {
      await invoke('g0_copy_logs')
      logMessage = '日志已复制。'
    } catch {
      logMessage = '无法复制日志，请重试。'
    } finally {
      copying = false
      controls()
      showStatus()
    }
  }
  clear.onclick = async () => {
    const snapshot = latest
    if (copying || clearing || !snapshot?.events.length) return
    clearing = true
    ++statusRequest
    controls()
    try {
      await invoke('g0_clear_logs')
      latest = { ...snapshot, events: [] }
      logMessage = '日志已清空。'
      showLog(true)
    } catch {
      logMessage = '无法清空日志。'
    } finally {
      clearing = false
      controls()
      showStatus()
      void refresh()
    }
  }

  let directoryRequest = 0
  mode.onchange = async () => {
    const request = ++directoryRequest
    log.text.setAttribute('aria-label', mode.selectedOptions[0].textContent + '文本')
    if (mode.value !== 'directory') {
      showLog(true)
      return
    }
    log.text.placeholder = '正在读取 CG 目录…'
    log.setText('', true)
    try {
      const snapshot = await invoke('g0_directory')
      if (request === directoryRequest) log.setText(JSON.stringify(snapshot, null, 2), true)
    } catch {
      if (request === directoryRequest) log.text.placeholder = '无法读取 CG 目录。'
    }
  }
  document.addEventListener('keydown', event => {
    if (event.metaKey && !event.altKey && !event.shiftKey && event.key.toLowerCase() === 'f' && !event.isComposing) {
      event.preventDefault()
      log.search.focus()
      log.search.select()
    }
  })
  passive.onclick = () => void action('g0_passive')
  begin.onclick = () => void action('g0_begin')
  stop.onclick = () => void end().then(refresh).catch(() => {
    status.textContent = '无法结束测试。'
  })
  async function poll() {
    await refresh()
    setTimeout(() => void poll(), 400)
  }
  void poll()
} else {
  document.documentElement.classList.add('g0-overlay')
  const image=node('img');image.alt='本次用户操作冻结的屏幕';image.draggable=false
  const selection=node('div');selection.className='g0-selection';selection.hidden=true
  const hud=node('div');hud.className='g0-hud';hud.setAttribute('role','status')
  root.append(image,selection,hud)
  let display:Rect|undefined
  let drawnOutline = ''
  function paint(view:View) {
    const message = `${view.status??'g0_pending'} · Esc 结束`
    if (hud.textContent !== message) hud.textContent = message
    const r = view.rect
    const shape = r && display ? `${view.kind}|${r.x}|${r.y}|${r.width}|${r.height}` : ''
    if (shape === drawnOutline) return
    drawnOutline = shape
    selection.hidden = !shape
    if(r&&display){selection.style.left=`${r.x-display.x}px`;selection.style.top=`${r.y-display.y}px`;selection.style.width=`${r.width}px`;selection.style.height=`${r.height}px`;selection.dataset.kind=view.kind??'window'}
  }
  const queue=new G0InputQueue(input=>invoke('g0_pointer',{input}),()=>{hud.textContent='输入队列已撤销；请按 Esc 结束并检查状态。'})
  function pointer(e:PointerEvent,event:string) {
    if(!display)return
    const input={x:e.clientX,y:e.clientY,event,timestamp_ms:Date.now()}
    queue.push(input)
  }
  // AppKit supplies hover points on every display. The WebView only sends
  // the captured drag stream and button transitions.
  root.addEventListener('pointermove',e=>{if(e.buttons&1)pointer(e,'move')})
  root.addEventListener('pointerdown',e=>{e.preventDefault();if(e.button===0){root.setPointerCapture(e.pointerId);pointer(e,'down')}})
  root.addEventListener('pointerup',e=>{e.preventDefault();if(e.button===0)pointer(e,'up')})
  document.addEventListener('contextmenu',e=>e.preventDefault())
  document.addEventListener('keydown',e=>{if(e.key==='Escape'&&!e.repeat){e.preventDefault();queue.stop();void end()}})
  void listen<View>('g0://view',event=>paint(event.payload))
  void invoke<{display:{bounds:Rect};image:string;view:View}>('g0_overlay_info').then(s=>{
    display=s.display.bounds;paint(s.view)
    image.onload=()=>requestAnimationFrame(()=>requestAnimationFrame(()=>void invoke('g0_overlay_ready',{width:innerWidth,height:innerHeight,dpr:devicePixelRatio}).catch(()=>{hud.textContent='遮罩坐标校验失败；按 Esc 结束。'})))
    image.onerror=()=>{hud.textContent='冻结图加载失败；AX 不会发布。按 Esc 结束。'}
    image.src=s.image
    window.addEventListener('resize',()=>{if(image.complete&&image.naturalWidth)void invoke('g0_overlay_ready',{width:innerWidth,height:innerHeight,dpr:devicePixelRatio}).catch(()=>{})})
  }).catch(()=>{hud.textContent='遮罩初始化失败；按 Esc 结束。'})
}
